//! Um turno do chat (o `AiChatService` do PHP): as travas (limite por minuto, orcamento diario,
//! provedor), o historico mandado ao modelo, o laco de ferramentas, o streaming, a resposta que
//! falta, a gravacao, os `/comandos` e os cartoes de confirmacao.

use std::sync::{Arc, Mutex};

use laravel::cache;
use laravel::http::sse::{Event, Sender};
use laravel::prelude::*;
use laravel::rate_limit::{self, Limit};
use serde_json::{Value, json};

use super::attachments::{self, Incoming};
use super::failure::ProviderError;
use super::providers::{self, Ask, Msg, StepOut, Target, ToolCall, ToolSpec};
use super::store::{self, Conversation, ModelConfig};
use super::tools::{self as tooling, AiToolContext};
use super::{AiConfig, markdown, t, tr};

/// `Str::random(n)`: letras e digitos.
pub fn random_token(len: usize) -> String {
    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut out = String::with_capacity(len);
    while out.len() < len {
        let mut bytes = [0u8; 64];
        getrandom::fill(&mut bytes).expect("gerador do sistema");
        for b in bytes {
            if b < 248 && out.len() < len {
                out.push(ALNUM[(b % 62) as usize] as char);
            }
        }
    }
    out
}

// ── O streaming ─────────────────────────────────────────────────────────────────

/// Junta o texto do turno e, no streaming, manda o evento `delta` com a resposta ate aqui em HTML
/// (o mesmo renderizador da bolha final: o texto nao muda de cara quando o streaming termina).
pub struct Emitter {
    text: Mutex<String>,
    sender: Option<Sender>,
}

impl Emitter {
    pub fn silent() -> Self {
        Self { text: Mutex::new(String::new()), sender: None }
    }

    pub fn streaming(sender: Sender) -> Self {
        Self { text: Mutex::new(String::new()), sender: Some(sender) }
    }

    pub fn text(&self) -> String {
        self.text.lock().map(|t| t.clone()).unwrap_or_default()
    }

    pub async fn push(&self, chunk: &str) {
        let html = {
            let Ok(mut text) = self.text.lock() else { return };
            text.push_str(chunk);
            self.sender.as_ref().map(|_| markdown::render(&text))
        };
        self.send(html).await;
    }

    /// Troca o texto inteiro (a resposta refeita sem streaming, o aviso de turno vazio).
    pub async fn replace(&self, full: &str) {
        let html = {
            let Ok(mut text) = self.text.lock() else { return };
            *text = full.to_owned();
            self.sender.as_ref().map(|_| markdown::render(full))
        };
        self.send(html).await;
    }

    async fn send(&self, html: Option<String>) {
        if let (Some(sender), Some(html)) = (&self.sender, html) {
            // Quem fechou a aba nao interrompe o turno: ele termina e e gravado.
            let _ = sender.send(Event::new("delta", Json(json!({ "html": html })))).await;
        }
    }
}

// ── O erro do turno ─────────────────────────────────────────────────────────────

/// O que vira `errorMsg` no widget: limite, provedor, ou um erro inesperado.
#[derive(Debug)]
pub enum TurnError {
    RateLimit,
    Provider(String),
    Unexpected(laravel::Error),
}

impl From<laravel::Error> for TurnError {
    fn from(error: laravel::Error) -> Self {
        Self::Unexpected(error)
    }
}

impl TurnError {
    pub fn message(&self) -> String {
        match self {
            Self::RateLimit => t("ai_widget_rate_limit"),
            Self::Provider(message) => message.clone(),
            Self::Unexpected(error) => {
                tracing::error!(error = %error, "[Ptah AI] Unexpected error in the chat turn");
                if laravel::config().app.debug { format!("[Error] {error}") } else { t("ai_widget_error") }
            }
        }
    }
}

// ── O contexto ───────────────────────────────────────────────────────────────────

/// Quem conversa e onde.
pub struct Who<'r> {
    pub request: &'r Request,
    pub user: i64,
    pub company: i64,
    pub session: String,
}

impl Who<'_> {
    pub fn context(&self) -> AiToolContext<'_> {
        AiToolContext { request: self.request, user_id: Some(self.user), company_id: self.company }
    }
}

/// Os cartoes de previa preparados neste turno (o `$staged` estatico do PHP, por turno aqui).
#[derive(Default, Clone)]
pub struct Staged(Arc<Mutex<Vec<Value>>>);

impl Staged {
    fn push(&self, card: Value) {
        if let Ok(mut list) = self.0.lock() {
            list.push(card);
        }
    }

    fn take(&self) -> Vec<Value> {
        self.0.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default()
    }
}

/// O registro de uma ferramenta que rodou (o `ToolResult` do Prism).
#[derive(Debug, Clone)]
pub struct ToolRun {
    pub id: String,
    pub name: String,
    pub arguments: Value,
    pub result: String,
}

/// O resultado de um turno.
pub struct Outcome {
    pub text: String,
    pub conversation_id: i64,
    pub confirmations: Vec<Value>,
}

struct Prepared {
    config: ModelConfig,
    target: Target,
    conversation: Option<Conversation>,
    system: String,
    messages: Vec<Msg>,
    tools: Vec<ToolSpec>,
    attachment_names: Vec<String>,
}

fn target_of(config: &ModelConfig, cfg: &AiConfig) -> Target {
    Target {
        provider: config.provider.clone(),
        model: config.model.clone(),
        key: config.key(),
        endpoint: config.api_endpoint.clone(),
        max_tokens: config.max_tokens.max(1),
        temperature: config.temperature,
        timeout: cfg.timeout(),
    }
}

/// O texto de um resultado (`resultText`).
fn result_text(value: &Value) -> String {
    if let Value::String(s) = value { s.clone() } else { value.to_string() }
}

/// `clip`: corta em `bytes` (sem partir um caractere) e marca.
pub fn clip(text: &str, bytes: usize) -> String {
    if text.len() <= bytes {
        return text.to_owned();
    }
    let mut end = bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…[truncated]", &text[..end])
}

/// O que as ferramentas de um turno antigo devolveram, como texto que o modelo le (`toolContext`).
pub fn tool_context(tools: &[Value]) -> String {
    let lines: Vec<String> = tools
        .iter()
        .map(|t| {
            let args = t.get("arguments").filter(|a| a.is_object()).map_or_else(|| "{}".to_owned(), Value::to_string);
            format!("- {} {} => {}", t["name"].as_str().unwrap_or_default(), args, t.get("result").map(result_text).unwrap_or_default())
        })
        .collect();
    format!("[Internal note, not shown to the user: tools I ran in this turn and what they returned. They already ran; call a tool again only for new data.]\n{}", lines.join("\n"))
}

/// O historico guardado como mensagens do modelo (`buildPrismMessages`): as ferramentas de um turno
/// voltam como CONTEXTO EM TEXTO, nunca como pares chamada/resultado (1.58.4).
pub fn history_messages(history: &[Value]) -> Vec<Msg> {
    let mut out = Vec::new();
    for msg in history {
        let content = msg.get("content").map(result_text).unwrap_or_default();
        if msg.get("role").and_then(Value::as_str) != Some("assistant") {
            out.push(Msg::user(content));
            continue;
        }
        let tools: Vec<Value> = msg.get("tools").and_then(Value::as_array).into_iter().flatten().filter(|t| t.get("id").is_some() && t.get("name").is_some()).cloned().collect();
        if !tools.is_empty() {
            out.push(Msg::assistant(tool_context(&tools)));
        }
        out.push(Msg::assistant(content));
    }
    out
}

/// As ferramentas que este usuario pode usar, descritas ao modelo.
async fn offered_tools(cfg: &AiConfig, who: &Who<'_>) -> Vec<ToolSpec> {
    let ctx = who.context();
    let mut out = Vec::new();
    for tool in super::tools() {
        if tooling::allows(tool.as_ref(), &ctx).await {
            out.push(ToolSpec { name: tool.name(), description: tool.description(), parameters: tooling::normalized_parameters(&tool.parameters(), cfg.normalize_tool_schema) });
        }
    }
    out
}

/// `prepareTurn`: as travas, a config, a conversa e as mensagens.
async fn prepare(cfg: &AiConfig, who: &Who<'_>, message: &str, conversation_id: Option<i64>, config_id: Option<i64>, files: &[Incoming], with_tools: bool) -> Result<Prepared, TurnError> {
    // Por usuario (nao pela sessao: largar o cookie nao zera o limite).
    let key = format!("ptah:ai:user:{}", who.user);
    let limit = Limit::per_minute(cfg.rate_limit.max(1) as u32);
    if rate_limit::check(&key, limit).await?.is_err() {
        return Err(TurnError::RateLimit);
    }
    rate_limit::hit(&key, limit).await?;

    if cfg.daily_token_limit > 0 && store::tokens_today(who.user).await? >= cfg.daily_token_limit {
        return Err(TurnError::RateLimit);
    }

    let Some(config) = store::resolve_for_turn(config_id).await? else { return Err(TurnError::Provider(t("ai_widget_no_provider"))) };
    let conversation = match conversation_id {
        Some(id) => Some(store::conversation(id, who.user).await?.ok_or_else(|| TurnError::Unexpected(laravel::abort_with(404, "")))?),
        None => None,
    };
    let stored = conversation.as_ref().map(|c| c.messages.clone()).unwrap_or_default();
    let max_history = cfg.max_history.max(0) as usize;
    let history = &stored[stored.len().saturating_sub(max_history)..];
    let mut messages = history_messages(history);
    let parts = if files.is_empty() { Vec::new() } else { attachments::parts(cfg, files, &config.provider) };
    messages.push(Msg::User { text: message.to_owned(), parts });
    let system = if config.system_prompt.trim().is_empty() { cfg.system_prompt.clone() } else { config.system_prompt.clone() };
    let tools = if with_tools { offered_tools(cfg, who).await } else { Vec::new() };
    Ok(Prepared { target: target_of(&config, cfg), config, conversation, system, messages, tools, attachment_names: files.iter().map(|f| f.name.clone()).filter(|n| !n.is_empty()).collect() })
}

/// O erro que o widget mostra (`providerException`): a frase que se resolve, mais o detalhe para
/// `APP_DEBUG` ou para quem administra os provedores.
async fn provider_failure(who: &Who<'_>, config: &ModelConfig, error: &ProviderError) -> TurnError {
    tracing::error!(provider = %config.provider, model = %config.model, reason = error.reason(), status = ?error.status, response_body = ?error.body, message = %error.message, "[Ptah AI] Provider call failed");
    let mut message = t(&format!("ai_error_{}", error.reason()));
    if laravel::config().app.debug || manages_ai_config(who.request).await {
        let detail = error.detail();
        if !detail.is_empty() {
            message.push_str(" — ");
            message.push_str(&detail);
        }
    }
    TurnError::Provider(message)
}

/// A mesma regra da tela de provedores: `read` em `ai.config`, ou MASTER.
pub async fn manages_ai_config(request: &Request) -> bool {
    crate::permission::can(request, "ai.config", "read").await.unwrap_or(false) || crate::permission::is_master(request).await.unwrap_or(false)
}

/// Roda uma chamada de ferramenta pedida pelo modelo: a permissao conferida de novo, a confirmavel
/// so prepara a previa, um erro vira dado para o modelo (nunca derruba o turno).
async fn run_tool(cfg: &AiConfig, who: &Who<'_>, staged: &Staged, call: &ToolCall) -> String {
    let ctx = who.context();
    let Some(tool) = super::tool(&call.name) else {
        return json!({ "error": true, "message": tr("ai_tool_failed", &[("tool", &call.name)]) }).to_string();
    };
    if !tooling::allows(tool.as_ref(), &ctx).await {
        return json!({ "error": true, "code": "forbidden", "message": tr("ai_tool_forbidden", &[("tool", &call.name)]) }).to_string();
    }
    let arguments = tooling::decode_structured(&tool.parameters(), call.arguments.clone());
    let result = if tool.confirmable() { stage(cfg, who, staged, tool.as_ref(), arguments).await } else { tool.execute(arguments, &ctx).await };
    match result {
        Ok(value) => value.to_string(),
        Err(error) => {
            tracing::error!(tool = %call.name, error = %error, "ptah: tool de IA falhou durante a execucao.");
            json!({ "error": true, "message": tr("ai_tool_failed", &[("tool", &call.name)]) }).to_string()
        }
    }
}

/// O laco do modelo: ate `max_steps` pedidos; cada pedido de ferramenta roda e volta.
async fn agent(cfg: &AiConfig, who: &Who<'_>, prepared: &Prepared, stream: bool, emitter: &Emitter, staged: &Staged) -> Result<(Vec<ToolRun>, u64, u64, usize), ProviderError> {
    let mut messages = prepared.messages.clone();
    let mut runs = Vec::new();
    let (mut input, mut output, mut steps) = (0u64, 0u64, 0usize);
    for step in 1..=cfg.max_steps() {
        let StepOut { text, calls, input_tokens, output_tokens } = providers::step(&prepared.target, &Ask { system: &prepared.system, messages: &messages, tools: &prepared.tools }, stream, emitter).await?;
        input += input_tokens;
        output += output_tokens;
        steps = step;
        if calls.is_empty() {
            break;
        }
        messages.push(Msg::Assistant { text, calls: calls.clone() });
        for call in &calls {
            let result = run_tool(cfg, who, staged, call).await;
            messages.push(Msg::Tool { call_id: call.id.clone(), name: call.name.clone(), output: result.clone() });
            runs.push(ToolRun { id: call.id.clone(), name: call.name.clone(), arguments: call.arguments.clone(), result });
        }
    }
    Ok((runs, input, output, steps))
}

/// `composeFromToolResults`: as ferramentas rodaram e o modelo nao escreveu — um pedido SEM
/// ferramentas so para redigir (nada roda de novo). Uma falha aqui vira o aviso, nunca um erro
/// depois de uma gravacao.
async fn compose(cfg: &AiConfig, prepared: &Prepared, runs: &[ToolRun]) -> (String, u64, u64) {
    let bytes = if cfg.tool_result_history_bytes > 0 { cfg.tool_result_history_bytes as usize } else { 8000 };
    let summary: Vec<Value> = runs
        .iter()
        .map(|r| {
            let text = clip(&r.result, bytes);
            let result = serde_json::from_str::<Value>(&text).ok().filter(|v| v.is_object() || v.is_array()).unwrap_or(Value::String(text));
            json!({ "tool": r.name, "arguments": r.arguments, "result": result })
        })
        .collect();
    let mut messages = prepared.messages.clone();
    messages.push(Msg::user(format!(
        "The tools below already ran in this turn — do not call any tool again. Using only their results, write the answer to the user's last message, in the user's language.\n\n{}",
        Value::Array(summary)
    )));
    match providers::once(&prepared.target, &Ask { system: &prepared.system, messages: &messages, tools: &[] }).await {
        Ok(out) => (out.text, out.input_tokens, out.output_tokens),
        Err(error) => {
            tracing::error!(provider = %prepared.config.provider, reason = error.reason(), message = %error.message, "[Ptah AI] Provider call failed");
            (String::new(), 0, 0)
        }
    }
}

/// `orEmptyTurnNotice`: um turno sem texto vira um aviso guardado (nunca uma bolha vazia).
fn or_empty_notice(config: &ModelConfig, text: String, steps: usize, mode: &str, runs: &[ToolRun]) -> String {
    if !text.trim().is_empty() {
        return text;
    }
    let mut tools: Vec<String> = Vec::new();
    for r in runs {
        if !tools.contains(&r.name) {
            tools.push(r.name.clone());
        }
    }
    tracing::error!(provider = %config.provider, model = %config.model, steps, mode, tools_run = ?tools, "[Ptah AI] Turn ended without text");
    if tools.is_empty() { t("ai_empty_turn") } else { tr("ai_empty_turn_after_tools", &[("tools", &tools.join(", "))]) }
}

/// `toolRecords`: o que fica guardado com a resposta (ate os bytes da config; a ferramenta que
/// pede para nao guardar fica de fora).
fn tool_records(cfg: &AiConfig, runs: &[ToolRun]) -> Vec<Value> {
    if cfg.tool_result_history_bytes <= 0 {
        return Vec::new();
    }
    runs.iter()
        .filter(|r| super::tool(&r.name).is_none_or(|t| t.keep_result_in_history()))
        .map(|r| json!({ "id": r.id, "result_id": r.id, "name": r.name, "arguments": r.arguments, "result": clip(&r.result, cfg.tool_result_history_bytes as usize) }))
        .collect()
}

/// `persistTurn`: a mensagem do usuario e a resposta no fim da conversa (relida do banco), o teto
/// de mensagens guardadas, os tokens e os cartoes ligados a conversa.
async fn persist(cfg: &AiConfig, who: &Who<'_>, prepared: &Prepared, message: &str, text: &str, tokens: u64, runs: &[ToolRun], staged: &Staged) -> laravel::Result<Outcome> {
    let mut user = json!({ "role": "user", "content": message });
    if !prepared.attachment_names.is_empty() {
        user["attachments"] = json!(prepared.attachment_names);
    }
    let mut assistant = json!({ "role": "assistant", "content": text });
    let records = tool_records(cfg, runs);
    if !records.is_empty() {
        assistant["tools"] = Value::Array(records);
    }
    let confirmations = staged.take();
    if !confirmations.is_empty() {
        assistant["confirmations"] = Value::Array(confirmations.clone());
    }
    let fresh = match &prepared.conversation {
        Some(c) => store::conversation(c.id, who.user).await?,
        None => None,
    };
    let mut messages = fresh.as_ref().map(|c| c.messages.clone()).unwrap_or_default();
    messages.push(user);
    messages.push(assistant);
    let max = cfg.max_stored_messages.max(0) as usize;
    if max > 0 && messages.len() > max {
        messages.drain(..messages.len() - max);
    }
    let total = fresh.as_ref().map_or(0, |c| c.tokens_used) + tokens as i64;
    let id = store::persist(prepared.conversation.as_ref().map(|c| c.id), who.user, &who.session, message, &messages, &prepared.config.provider, &prepared.config.model, total).await?;
    if !confirmations.is_empty() {
        bind(cfg, &confirmations, id).await?;
    }
    Ok(Outcome { text: text.to_owned(), conversation_id: id, confirmations })
}

/// `send()`/`stream()`: um turno inteiro. `emitter` com `Sender` = streaming.
pub async fn run(cfg: &AiConfig, who: &Who<'_>, message: &str, conversation_id: Option<i64>, config_id: Option<i64>, files: &[Incoming], emitter: &Emitter, stream: bool) -> Result<Outcome, TurnError> {
    let prepared = prepare(cfg, who, message, conversation_id, config_id, files, true).await?;
    let staged = Staged::default();
    let (mut runs, mut input, mut output, mut steps) = match agent(cfg, who, &prepared, stream, emitter, &staged).await {
        Ok(done) => done,
        Err(error) => return Err(provider_failure(who, &prepared.config, &error).await),
    };
    let mut full = emitter.text();

    // O streaming acabou sem texto e sem ferramenta: o mesmo turno uma vez sem streaming. Nunca
    // depois de uma ferramenta (repetiria o efeito dela).
    if stream && full.trim().is_empty() && runs.is_empty() {
        tracing::warn!(provider = %prepared.config.provider, model = %prepared.config.model, steps, "[Ptah AI] Stream ended without text; retrying the turn without streaming");
        let silent = Emitter::silent();
        match agent(cfg, who, &prepared, false, &silent, &staged).await {
            Ok((r, i, o, s)) => {
                runs = r;
                input += i;
                output += o;
                steps = s;
                full = silent.text();
                if !full.is_empty() {
                    emitter.replace(&full).await;
                }
            }
            Err(error) => return Err(provider_failure(who, &prepared.config, &error).await),
        }
    }
    if full.trim().is_empty() && !runs.is_empty() {
        let (text, i, o) = compose(cfg, &prepared, &runs).await;
        input += i;
        output += o;
        full = text;
        if !full.is_empty() {
            emitter.replace(&full).await;
        }
    }
    let last = full.clone();
    let final_text = or_empty_notice(&prepared.config, full, steps, if stream { "stream" } else { "send" }, &runs);
    if final_text != last {
        emitter.replace(&final_text).await;
    }
    Ok(persist(cfg, who, &prepared, message, &final_text, input + output, &runs, &staged).await?)
}

// ── Os /comandos ────────────────────────────────────────────────────────────────

/// `/nome` sozinho na linha e um comando; o resto vai ao modelo como digitado.
pub fn command_name(message: &str) -> Option<String> {
    let rest = message.trim().strip_prefix('/')?;
    let mut chars = rest.chars();
    let first = chars.next()?;
    (first.is_ascii_alphanumeric() && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')).then(|| rest.to_ascii_lowercase())
}

async fn command_allowed(command: &super::AiCommand, who: &Who<'_>) -> bool {
    let Some(tool) = super::tool(&command.tool) else { return false };
    let ctx = who.context();
    if let Some((key, action)) = &command.permission
        && crate::modules::current().permissions
        && !tooling::permission_allows(key, action, &ctx).await
    {
        return false;
    }
    tooling::allows(tool.as_ref(), &ctx).await
}

/// `availableCommands`: os que esta pessoa pode rodar (o autocompletar do `/`).
pub async fn available_commands(who: &Who<'_>) -> Vec<Value> {
    let mut out = Vec::new();
    for (name, command) in super::commands() {
        if command_allowed(&command, who).await {
            out.push(json!({ "name": name, "description": command.description }));
        }
    }
    out
}

/// `runCommand`: a ferramenta roda direto; o modelo so redige a resposta.
pub async fn run_command(cfg: &AiConfig, who: &Who<'_>, name: &str, conversation_id: Option<i64>, config_id: Option<i64>, emitter: &Emitter) -> Result<Outcome, TurnError> {
    let command = super::commands().into_iter().find(|(n, _)| n == name).map(|(_, c)| c);
    let unknown = || TurnError::Provider(tr("ai_command_unknown", &[("command", &format!("/{name}"))]));
    let Some(command) = command else { return Err(unknown()) };
    if !command_allowed(&command, who).await {
        return Err(unknown());
    }
    let slash = format!("/{name}");
    let prepared = prepare(cfg, who, &slash, conversation_id, config_id, &[], false).await?;
    let staged = Staged::default();
    let tool = super::tool(&command.tool).ok_or_else(unknown)?;
    let ctx = who.context();
    let output = if tool.confirmable() { stage(cfg, who, &staged, tool.as_ref(), command.arguments.clone()).await } else { tool.execute(command.arguments.clone(), &ctx).await };
    let output = match output {
        Ok(v) => v,
        Err(error) => {
            tracing::error!(command = name, error = %error, "[Ptah AI] Command failed");
            return Err(TurnError::Provider(tr("ai_tool_failed", &[("tool", &slash)])));
        }
    };
    let run = ToolRun { id: format!("cmd_{}", random_token(12)), name: tool.name(), arguments: command.arguments.clone(), result: output.to_string() };
    let (mut text, input, out_tokens) = compose(cfg, &prepared, std::slice::from_ref(&run)).await;
    if text.trim().is_empty() {
        text = output.get("summary").and_then(Value::as_str).filter(|s| !s.is_empty()).map_or_else(|| tr("ai_empty_turn_after_tools", &[("tools", &slash)]), str::to_owned);
    }
    emitter.replace(&text).await;
    Ok(persist(cfg, who, &prepared, &slash, &text, input + out_tokens, &[run], &staged).await?)
}

// ── As previas e a confirmacao (o AiConfirmationService) ──────────────────────────

const CONFIRM_PREFIX: &str = "ptah:ai:confirm:";

/// `stage`: guarda o payload no servidor sob um token aleatorio (ligado ao usuario, a empresa e,
/// gravado o turno, a conversa) e devolve ao modelo um "aguardando confirmacao" — nada e gravado.
async fn stage(cfg: &AiConfig, who: &Who<'_>, staged: &Staged, tool: &dyn super::AiTool, arguments: Value) -> laravel::Result<Value> {
    let ctx = who.context();
    let preview = tool.preview(arguments, &ctx).await?;
    if preview.is_empty() {
        return Ok(json!({ "status": "nothing_to_confirm", "summary": preview.summary }));
    }
    let token = random_token(40);
    let max_rows = cfg.max_preview_rows.max(1) as usize;
    let columns: Vec<Value> = if preview.columns.is_empty() {
        preview.rows.first().map(|r| r.keys().map(|k| json!([k, k])).collect()).unwrap_or_default()
    } else {
        preview.columns.iter().map(|(k, l)| json!([k, l])).collect()
    };
    let card = json!({
        "token": token,
        "tool": tool.name(),
        "summary": preview.summary,
        "columns": columns,
        "rows": preview.rows.iter().take(max_rows).cloned().map(Value::Object).collect::<Vec<_>>(),
        "total_rows": preview.rows.len(),
        "status": "pending",
    });
    let entry = json!({ "tool": tool.name(), "payload": preview.payload, "user": who.user, "guard": "web", "company": who.company, "conversation": null, "card": card });
    cache::put(&format!("{CONFIRM_PREFIX}{token}"), &entry, cfg.confirmation_ttl.max(1).minutes()).await?;
    staged.push(card);
    Ok(json!({
        "status": "awaiting_confirmation",
        "summary": preview.summary,
        "rows": preview.rows.len(),
        "instruction": "Nothing was written. The user sees this preview as a card with Confirm and Cancel buttons and must click Confirm. Tell them so in one or two sentences; do not call this tool again and do not ask them to type \"yes\".",
    }))
}

/// `bindToConversation`.
async fn bind(cfg: &AiConfig, cards: &[Value], conversation: i64) -> laravel::Result<()> {
    for card in cards {
        let key = format!("{CONFIRM_PREFIX}{}", card["token"].as_str().unwrap_or_default());
        if let Some(mut entry) = cache::get::<Value>(&key).await? {
            entry["conversation"] = json!(conversation);
            cache::put(&key, &entry, cfg.confirmation_ttl.max(1).minutes()).await?;
        }
    }
    Ok(())
}

fn same_owner(entry: &Value, who: &Who<'_>, conversation: i64) -> bool {
    entry["user"].as_i64() == Some(who.user) && entry["guard"] == "web" && entry["company"].as_i64().unwrap_or(0) == who.company && entry["conversation"].as_i64() == Some(conversation)
}

/// `commit`: roda a escrita confirmada uma vez por token (o dono conferido ANTES de consumir; o
/// `pull` garante que dois cliques nao gravam duas vezes; a permissao conferida de novo).
async fn commit(who: &Who<'_>, token: &str, conversation: i64) -> laravel::Result<(String, String, String, Value)> {
    let key = format!("{CONFIRM_PREFIX}{token}");
    let expired = || ("expired".to_owned(), t("ai_confirm_expired"), String::new(), json!({}));
    let Some(entry) = cache::get::<Value>(&key).await? else { return Ok(expired()) };
    let name = entry["card"]["tool"].as_str().unwrap_or_default().to_owned();
    if !same_owner(&entry, who, conversation) {
        return Ok(("denied".into(), t("ai_confirm_denied"), name, json!({})));
    }
    if cache::pull::<Value>(&key).await?.is_none() {
        return Ok(expired());
    }
    let ctx = who.context();
    let tool = super::tool(&name).filter(|t| t.confirmable());
    let Some(tool) = tool else { return Ok(("denied".into(), tr("ai_tool_forbidden", &[("tool", &name)]), name, json!({}))) };
    if !tooling::allows(tool.as_ref(), &ctx).await {
        return Ok(("denied".into(), tr("ai_tool_forbidden", &[("tool", &name)]), name, json!({})));
    }
    match tool.commit(entry["payload"].clone(), &ctx).await {
        Ok(result) => {
            let message = result.get("message").and_then(Value::as_str).filter(|m| !m.is_empty()).map_or_else(|| t("ai_confirm_done"), str::to_owned);
            Ok(("confirmed".into(), message, name, result))
        }
        Err(error) => {
            tracing::error!(tool = %name, error = %error, "[Ptah AI] Confirmed action failed");
            Ok(("failed".into(), tr("ai_tool_failed", &[("tool", &name)]), name, json!({})))
        }
    }
}

async fn cancel(who: &Who<'_>, token: &str, conversation: i64) -> laravel::Result<bool> {
    let key = format!("{CONFIRM_PREFIX}{token}");
    let Some(entry) = cache::get::<Value>(&key).await? else { return Ok(false) };
    if !same_owner(&entry, who, conversation) {
        return Ok(false);
    }
    cache::forget(&key).await?;
    Ok(true)
}

/// `resolveConfirmation`: o cartao da conversa (de outra, nao existe; ja resolvido, nada muda), a
/// escrita uma vez, o status no cartao e o resultado na conversa. `Err(msg)`: recusado.
pub async fn resolve_confirmation(cfg: &AiConfig, who: &Who<'_>, conversation: &Conversation, token: &str, confirm: bool) -> laravel::Result<Result<Vec<Value>, String>> {
    let mut messages = store::conversation(conversation.id, who.user).await?.map(|c| c.messages).unwrap_or_default();
    let mut at = None;
    for (i, msg) in messages.iter().enumerate() {
        for (j, card) in msg.get("confirmations").and_then(Value::as_array).into_iter().flatten().enumerate() {
            if card.get("token").and_then(Value::as_str) == Some(token) {
                at = Some((i, j));
            }
        }
    }
    let Some((i, j)) = at else { return Ok(Err(t("ai_confirm_denied"))) };
    let current = messages[i]["confirmations"][j]["status"].as_str().unwrap_or("pending").to_owned();
    if current != "pending" {
        return Ok(Ok(messages));
    }
    let (status, message, tool, result) = if confirm {
        commit(who, token, conversation.id).await?
    } else if cancel(who, token, conversation.id).await? {
        ("cancelled".into(), t("ai_confirm_cancelled"), String::new(), json!({}))
    } else {
        ("expired".into(), t("ai_confirm_expired"), String::new(), json!({}))
    };
    if status == "denied" {
        return Ok(Err(message));
    }
    messages[i]["confirmations"][j]["status"] = json!(status);
    let mut reply = json!({ "role": "assistant", "content": message });
    if status == "confirmed" {
        let run = ToolRun { id: format!("confirm_{}", &token[..token.len().min(12)]), name: tool, arguments: json!({}), result: result.to_string() };
        let records = tool_records(cfg, std::slice::from_ref(&run));
        if !records.is_empty() {
            reply["tools"] = Value::Array(records);
        }
    }
    messages.push(reply);
    store::save_messages(conversation.id, &messages).await?;
    Ok(Ok(messages))
}

/// `complete`: uma chamada ao modelo configurado, sem ferramentas e sem conversa.
pub async fn complete(system: &str, prompt: &str, config_id: Option<i64>) -> laravel::Result<String> {
    let cfg = super::current();
    let Some(config) = store::resolve_for_turn(config_id).await? else { return Err(laravel::Error::msg(t("ai_widget_no_provider"))) };
    let target = target_of(&config, &cfg);
    let messages = [Msg::user(prompt)];
    providers::once(&target, &Ask { system, messages: &messages, tools: &[] }).await.map(|o| o.text).map_err(|e| {
        tracing::error!(provider = %config.provider, reason = e.reason(), message = %e.message, "[Ptah AI] Provider call failed");
        laravel::Error::msg(t(&format!("ai_error_{}", e.reason())))
    })
}

// ── O que o widget mostra ───────────────────────────────────────────────────────

/// `displayable`: usuario e assistente, sem os registros de ferramenta.
pub fn displayable(stored: &[Value]) -> Vec<Value> {
    stored
        .iter()
        .filter(|m| matches!(m.get("role").and_then(Value::as_str), Some("user" | "assistant")))
        .map(|m| {
            let mut m = m.clone();
            if let Some(obj) = m.as_object_mut() {
                obj.remove("tools");
            }
            m
        })
        .collect()
}

fn token_ok(token: &str) -> bool {
    (20..=64).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Um cartao como o `confirmation-card.blade.php` le (o payload nunca esteve nele).
pub fn card(card: &Value) -> Value {
    let token = card.get("token").and_then(Value::as_str).unwrap_or_default();
    let status = card.get("status").and_then(Value::as_str).unwrap_or("pending");
    // As colunas: pares [chave, rotulo] (Rust) ou o objeto chave => rotulo (PHP).
    let columns: Vec<(String, String)> = match card.get("columns") {
        Some(Value::Array(items)) => items.iter().filter_map(|p| Some((result_text(p.get(0)?), result_text(p.get(1)?)))).collect(),
        Some(Value::Object(map)) => map.iter().map(|(k, v)| (k.clone(), result_text(v))).collect(),
        _ => Vec::new(),
    };
    let rows: Vec<Value> = card
        .get("rows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|row| Value::Array(columns.iter().map(|(k, _)| Value::String(row.get(k).map_or_else(String::new, |v| if v.is_null() { String::new() } else { result_text(v) }))).collect()))
        .collect();
    let total = card.get("total_rows").and_then(Value::as_u64).unwrap_or(rows.len() as u64);
    json!({
        "token": if token_ok(token) { token } else { "" },
        "summary": card.get("summary").map(result_text).unwrap_or_default(),
        "columns": columns.iter().map(|(k, l)| json!({ "key": k, "label": l })).collect::<Vec<_>>(),
        "rows": rows,
        "total_rows": total,
        "status": if ["pending", "confirmed", "cancelled", "expired", "failed"].contains(&status) { status } else { "expired" },
    })
}

/// `messageList`: o texto do usuario como digitado (o cliente escapa); o do assistente com o HTML.
pub fn message_list(messages: &[Value]) -> Vec<Value> {
    messages
        .iter()
        .filter(|m| m.is_object())
        .map(|m| {
            let content = m.get("content").map(result_text).unwrap_or_default();
            if m.get("role").and_then(Value::as_str) == Some("user") {
                let attachments: Vec<Value> = m.get("attachments").and_then(Value::as_array).into_iter().flatten().map(|a| Value::String(result_text(a))).collect();
                return json!({ "role": "user", "content": content, "attachments": attachments });
            }
            let cards: Vec<Value> = m.get("confirmations").and_then(Value::as_array).into_iter().flatten().filter(|c| c.is_object()).map(card).collect();
            json!({ "role": "assistant", "content": content, "html": markdown::render(&content), "confirmations": cards })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comandos_cartoes_e_historico() {
        assert_eq!(command_name(" /corrige-regra "), Some("corrige-regra".into()));
        assert_eq!(command_name("/Resumo_2"), Some("resumo_2".into()));
        assert_eq!(command_name("/usr/bin"), None, "um caminho vai ao modelo");
        assert_eq!(command_name("/ola mundo"), None);
        assert_eq!(command_name("ola"), None);

        let token = "A".repeat(40);
        let c = card(&json!({ "token": token, "summary": "2 produtos", "columns": [["id", "ID"], ["ncm", "NCM"]], "rows": [{ "id": 1, "ncm": "1234", "x": "fora" }, { "id": 2, "ncm": null }], "total_rows": 9, "status": "pending" }));
        assert_eq!(c["rows"], json!([["1", "1234"], ["2", ""]]));
        assert_eq!(c["columns"][1], json!({ "key": "ncm", "label": "NCM" }));
        assert_eq!(c["total_rows"], 9);
        assert_eq!(card(&json!({ "token": "curto<script>", "status": "hackeado" }))["token"], "", "token fora do formato: sem botoes");
        assert_eq!(card(&json!({ "status": "hackeado" }))["status"], "expired");
        // O formato do PHP (objeto chave => rotulo) tambem e lido.
        assert_eq!(card(&json!({ "columns": { "a": "A" }, "rows": [{ "a": 1 }] }))["rows"], json!([["1"]]));

        let stored = vec![
            json!({ "role": "user", "content": "oi", "attachments": ["a.png"] }),
            json!({ "role": "assistant", "content": "**ola**", "tools": [{ "id": "1", "name": "find_menu", "arguments": { "query": "x" }, "result": "{\"found\":0}" }] }),
            json!({ "role": "system", "content": "x" }),
        ];
        let shown = displayable(&stored);
        assert_eq!(shown.len(), 2);
        assert!(shown[1].get("tools").is_none(), "os registros de ferramenta nao vao para a tela");
        let list = message_list(&shown);
        assert_eq!(list[0], json!({ "role": "user", "content": "oi", "attachments": ["a.png"] }));
        assert!(list[1]["html"].as_str().unwrap().contains("<strong>ola</strong>"));
        let history = history_messages(&stored[..2]);
        assert_eq!(history.len(), 3, "o resultado da ferramenta volta como nota em texto antes da resposta");
        let Msg::Assistant { text, .. } = &history[1] else { panic!() };
        assert!(text.starts_with("[Internal note") && text.contains("- find_menu {\"query\":\"x\"} => {\"found\":0}"), "{text}");
        assert_eq!(clip("ação", 3), "aç…[truncated]");
        assert_eq!(clip("ação", 2), "a…[truncated]", "nunca parte um caractere");
        assert_eq!(clip("abc", 3), "abc");
    }
}
