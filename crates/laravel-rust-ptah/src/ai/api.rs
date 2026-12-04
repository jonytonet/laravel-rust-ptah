//! A API do assistente para o @ptah-ui/kit (o `AiApiController` do PHP, `routes/api/ai.php`):
//! `/ptah/api/admin/ai/models*` (a tela de provedores, `read` em `ai.config` ou MASTER) e
//! `/ptah/api/admin/ai/chat*` (o chat, para quem esta logado com um provedor ativo). Mesmo
//! contrato JSON; `POST chat/messages` com `Accept: text/event-stream` (ou `stream=1`) responde
//! em SSE: eventos `delta` (`{html}`) e um `done` com o mesmo corpo da resposta JSON + `status`.

use laravel::http::UploadedFile;
use laravel::http::sse::{Event, EventStream};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use super::attachments::{self, Incoming};
use super::providers;
use super::store::{self, ModelConfig};
use super::turn::{self, Emitter, TurnError, Who};
use super::{AiConfig, t};
use crate::auth::respond::Rules;

const HISTORY_STEP: u64 = 5;
const HISTORY_MAX: u64 = 100;

fn query_of(request: &Request) -> Map<String, Value> {
    crate::qs::listify(crate::qs::parse(request.uri().query().unwrap_or_default())).as_object().cloned().unwrap_or_default()
}

fn body(request: &Request) -> Map<String, Value> {
    request.json::<Value>().ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// `$request->input()` escalar como texto (um array ou objeto vira vazio).
fn text(body: &Map<String, Value>, key: &str) -> String {
    match body.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => if *b { "1".into() } else { "0".into() },
        _ => String::new(),
    }
}

fn filled(body: &Map<String, Value>, key: &str) -> bool {
    !matches!(body.get(key), None | Some(Value::Null)) && !text(body, key).trim().is_empty()
}

fn boolean(body: &Map<String, Value>, key: &str) -> bool {
    matches!(text(body, key).to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes")
}

/// `nullable|integer|min:1`: None (vazio), Some(n) ou o erro de campo.
fn int_rule(rules: &mut Rules, body: &Map<String, Value>, key: &str, max: Option<i64>) -> Option<i64> {
    if !filled(body, key) {
        return None;
    }
    let raw = text(body, key);
    match raw.trim().parse::<i64>() {
        Ok(n) if n >= 1 && max.is_none_or(|m| n <= m) => Some(n),
        Ok(n) if n < 1 => {
            rules.add(key, crate::lang::tr("v_min_number", &[("attribute", &key.replace('_', " ")), ("n", "1")]));
            None
        }
        Ok(_) => {
            rules.add(key, crate::lang::tr("v_max_number", &[("attribute", &key.replace('_', " ")), ("n", &max.unwrap_or(0).to_string())]));
            None
        }
        Err(_) => {
            rules.add(key, crate::lang::tr("v_integer", &[("attribute", &key.replace('_', " "))]));
            None
        }
    }
}

// ── Quem ─────────────────────────────────────────────────────────────────────────

async fn who(request: &Request) -> laravel::Result<Option<Who<'_>>> {
    let Some(user) = crate::permission::service::user_of(request).await? else { return Ok(None) };
    let company = if crate::modules::current().company_on() { crate::company::current(request).await?.unwrap_or(0) } else { 0 };
    let session = request.session().map(|s| s.id().to_string()).unwrap_or_default();
    Ok(Some(Who { request, user, company, session }))
}

/// O widget que renderiza (`availableWidget`): logado, modulo ligado e um provedor ativo; senao 404.
async fn available(request: &Request) -> laravel::Result<Who<'_>> {
    let cfg = super::current();
    if !cfg.enabled || !store::has_active().await? {
        return Err(laravel::abort_with(404, t("ai_widget_no_provider")));
    }
    match who(request).await? {
        Some(who) => Ok(who),
        None => Err(laravel::abort_with(404, t("ai_widget_no_provider"))),
    }
}

/// `authorizeAiConfig`: `read` em `ai.config`, ou MASTER — a cada acao.
async fn authorize_config(request: &Request) -> laravel::Result<()> {
    if !super::current().enabled {
        laravel::abort!(404);
    }
    if turn::manages_ai_config(request).await {
        return Ok(());
    }
    Err(laravel::abort_with(403, crate::lang::t("permission_denied")))
}

// ── A tela de provedores ────────────────────────────────────────────────────────

/// `/ptah-ai/models`: a pagina Inertia `Ptah/Admin/AiModels` (o `PtahAiModels`), dentro do layout.
pub async fn page(request: Request) -> laravel::Result<Page> {
    authorize_config(&request).await?;
    let ptah = crate::shell::layout_props(&request).await?;
    Ok(inertia::render("Ptah/Admin/AiModels", props! { title => t("ai_config_title"), ptah => ptah, locale => crate::lang::current().code() }))
}

fn provider_options(cfg: &AiConfig) -> Vec<Value> {
    providers::providers(cfg.fake_provider).iter().map(|(v, l)| json!({ "value": v, "label": if *v == providers::FAKE.0 { super::t("ai_provider_fake") } else { (*l).to_owned() } })).collect()
}

/// Uma linha da lista: nunca a chave, nem mascarada.
fn model_row(c: &ModelConfig) -> Value {
    json!({
        "id": c.id,
        "name": c.name,
        "provider": c.provider,
        "provider_label": providers::label(&c.provider),
        "model": c.model,
        "notes": c.notes,
        "is_active": c.is_active,
        "is_default": c.is_default,
    })
}

/// `GET models`.
pub async fn models(request: Request) -> laravel::Result<Response> {
    authorize_config(&request).await?;
    let query: Map<String, Value> = query_of(&request);
    let mut rules = Rules::new();
    let search = text(&query, "search");
    rules.max("search", &search, 255);
    let sort = text(&query, "sort");
    if !sort.is_empty() && sort != "name" {
        rules.selected("sort");
    }
    let direction = text(&query, "direction");
    if !direction.is_empty() && direction != "asc" && direction != "desc" {
        rules.selected("direction");
    }
    let page = int_rule(&mut rules, &query, "page", None).unwrap_or(1) as u64;
    if !rules.passes() {
        return Ok(rules.response());
    }
    let sort = if sort.is_empty() { "name".to_owned() } else { sort };
    let direction = if direction.is_empty() { "asc".to_owned() } else { direction };
    let (rows, total, page) = store::page(&search, &sort, direction == "desc", page).await?;
    let per = 20u64;
    let from = if rows.is_empty() { Value::Null } else { json!((page - 1) * per + 1) };
    let to = if rows.is_empty() { Value::Null } else { json!((page - 1) * per + rows.len() as u64) };
    Ok(Json(json!({
        "data": rows.iter().map(model_row).collect::<Vec<_>>(),
        "meta": { "page": page, "last_page": total.div_ceil(per).max(1), "per_page": per, "total": total, "from": from, "to": to },
        "state": { "search": search, "sort": sort, "direction": direction },
        "providers": provider_options(&super::current()),
    }))
    .into_response())
}

fn form_of(c: &ModelConfig) -> Value {
    json!({
        "name": c.name,
        // Sempre vazia: deixada em branco ao editar, a chave guardada fica.
        "api_key": "",
        "provider": c.provider,
        "model": c.model,
        "api_endpoint": c.api_endpoint,
        "max_tokens": c.max_tokens,
        "temperature": format!("{:.2}", c.temperature),
        "system_prompt": c.system_prompt,
        "notes": c.notes.clone().unwrap_or_default(),
        "is_active": c.is_active,
        "is_default": c.is_default,
    })
}

/// `GET models/{id}`.
pub async fn model(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    authorize_config(&request).await?;
    let Some(config) = store::find(id).await? else { laravel::abort!(404) };
    Ok(Json(json!({ "id": id, "form": form_of(&config) })).into_response())
}

fn outcome(ok: bool, error: Option<String>, message: Option<String>) -> Response {
    let body = json!({
        "ok": ok,
        "error": if ok { Value::Null } else { error.map_or(Value::Null, Value::String) },
        "messages": if ok { message.map(|m| vec![json!({ "text": m, "level": "success" })]).unwrap_or_default() } else { Vec::new() },
    });
    (if ok { StatusCode::OK } else { StatusCode::UNPROCESSABLE_ENTITY }, Json(body)).into_response()
}

fn valid_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"));
    rest.is_some_and(|r| !r.is_empty() && !r.starts_with('/') && !r.contains(char::is_whitespace))
}

/// `save()`: os campos, o trim (1.56.1), as regras do componente e a gravacao.
async fn save_model(request: &Request, id: Option<i64>) -> laravel::Result<Response> {
    let cfg = super::current();
    let input = body(request);
    let existing = match id {
        Some(id) => match store::find(id).await? {
            Some(c) => Some(c),
            None => laravel::abort!(404),
        },
        None => None,
    };
    let base = existing.as_ref().map(form_of).unwrap_or_else(|| {
        json!({ "name": "", "provider": "openai", "model": "gpt-4o-mini", "api_key": "", "api_endpoint": "", "max_tokens": 1024, "temperature": "0.70", "system_prompt": "", "notes": "", "is_active": true, "is_default": false })
    });
    let mut form = base.as_object().cloned().unwrap_or_default();

    // Os dois campos tipados: o tipo errado e recusado com o campo nomeado.
    let mut rules = Rules::new();
    if input.contains_key("max_tokens") && !matches!(input.get("max_tokens"), Some(Value::Number(n)) if n.is_i64()) && text(&input, "max_tokens").trim().parse::<i64>().is_err() {
        rules.add("max_tokens", crate::lang::tr("v_integer", &[("attribute", "max tokens")]));
    }
    if matches!(input.get("temperature"), Some(v) if !v.is_null()) && text(&input, "temperature").trim().parse::<f64>().is_err() {
        rules.add("temperature", crate::lang::tr("v_numeric", &[("attribute", "temperature")]));
    }
    if !rules.passes() {
        return Ok(rules.response());
    }
    for field in ["name", "provider", "model", "api_key", "api_endpoint", "temperature", "system_prompt", "notes"] {
        if input.contains_key(field) {
            form.insert(field.into(), Value::String(text(&input, field)));
        }
    }
    if input.contains_key("max_tokens") {
        form.insert("max_tokens".into(), json!(text(&input, "max_tokens").trim().parse::<i64>().unwrap_or(0)));
    }
    for field in ["is_active", "is_default"] {
        if input.contains_key(field) {
            form.insert(field.into(), Value::Bool(boolean(&input, field)));
        }
    }
    let s = |k: &str| form.get(k).map(|v| if let Value::String(s) = v { s.clone() } else { v.to_string() }).unwrap_or_default();
    let name = s("name");
    let provider = s("provider");
    let model = s("model").trim().to_owned();
    let api_key = s("api_key").trim().to_owned();
    let endpoint = s("api_endpoint").trim().to_owned();
    let temperature = s("temperature");
    let max_tokens = form.get("max_tokens").and_then(Value::as_i64).unwrap_or(0);

    let allowed: Vec<&str> = providers::providers(cfg.fake_provider).iter().map(|(v, _)| *v).collect();
    rules.required("name", &name).max("name", &name, 255);
    if provider.trim().is_empty() {
        rules.required("provider", &provider);
    } else if !allowed.contains(&provider.as_str()) {
        rules.selected("provider");
    }
    rules.required("model", &model).max("model", &model, 100);
    let keyless = matches!(provider.as_str(), "ollama" | "fake");
    if existing.is_none() && !keyless {
        rules.required("api_key", &api_key);
    }
    if provider == "openai_compatible" {
        rules.required("api_endpoint", &endpoint);
    }
    if !endpoint.is_empty() && !valid_url(&endpoint) {
        rules.add("api_endpoint", crate::lang::tr("v_url", &[("attribute", "api endpoint")]));
    }
    rules.max("api_endpoint", &endpoint, 500);
    if !(1..=128_000).contains(&max_tokens) {
        rules.add("max_tokens", crate::lang::tr("v_between_number", &[("attribute", "max tokens"), ("min", "1"), ("max", "128000")]));
    }
    match temperature.trim().parse::<f64>() {
        Ok(v) if (0.0..=2.0).contains(&v) => {}
        Ok(_) => {
            rules.add("temperature", crate::lang::tr("v_between_number", &[("attribute", "temperature"), ("min", "0"), ("max", "2")]));
        }
        Err(_) if temperature.trim().is_empty() => {
            rules.required("temperature", "");
        }
        Err(_) => {
            rules.add("temperature", crate::lang::tr("v_numeric", &[("attribute", "temperature")]));
        }
    }
    rules.max("system_prompt", &s("system_prompt"), 5000).max("notes", &s("notes"), 1000);
    if !rules.passes() {
        return Ok(rules.response());
    }
    let mut data = Map::new();
    data.insert("name".into(), json!(name));
    data.insert("provider".into(), json!(provider));
    data.insert("model".into(), json!(model));
    data.insert("api_endpoint".into(), json!(endpoint));
    data.insert("max_tokens".into(), json!(max_tokens));
    data.insert("temperature".into(), json!(temperature.trim().parse::<f64>().unwrap_or(0.7)));
    data.insert("system_prompt".into(), json!(s("system_prompt")));
    data.insert("notes".into(), json!(s("notes")));
    data.insert("is_active".into(), form.get("is_active").cloned().unwrap_or(json!(true)));
    data.insert("is_default".into(), form.get("is_default").cloned().unwrap_or(json!(false)));
    let user = crate::permission::service::user_of(request).await?;
    // Em branco ao editar: a chave guardada fica.
    let key = if api_key.is_empty() && existing.is_some() { None } else { Some(api_key.as_str()) };
    store::save(id, &data, key, user).await?;
    Ok(outcome(true, None, Some(t(if id.is_some() { "ai_config_updated" } else { "ai_config_created" }))))
}

/// `POST models`.
pub async fn store_model(request: Request) -> laravel::Result<Response> {
    authorize_config(&request).await?;
    save_model(&request, None).await
}

/// `PUT models/{id}`.
pub async fn update_model(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    authorize_config(&request).await?;
    save_model(&request, Some(id)).await
}

/// `DELETE models/{id}` (soft delete).
pub async fn destroy_model(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    authorize_config(&request).await?;
    let user = crate::permission::service::user_of(&request).await?;
    Ok(if store::delete(id, user).await? { outcome(true, None, Some(t("ai_config_deleted"))) } else { outcome(false, Some(t("ai_config_not_found")), None) })
}

/// `POST models/{id}/default`.
pub async fn default_model(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    authorize_config(&request).await?;
    Ok(if store::set_default(id).await? { outcome(true, None, Some(t("ai_config_set_default_ok"))) } else { outcome(false, Some(t("ai_config_not_found")), None) })
}

// ── O chat ──────────────────────────────────────────────────────────────────────

/// O provedor do seletor: o padrao (ou o primeiro ativo) quando nada foi escolhido.
async fn selected_config(requested: Option<i64>, options: &[Value]) -> laravel::Result<Option<i64>> {
    if requested.is_some() {
        return Ok(requested);
    }
    Ok(store::find_default().await?.map(|c| c.id).or_else(|| options.first().and_then(|o| o["id"].as_i64())))
}

async fn current_provider(selected: Option<i64>) -> laravel::Result<String> {
    Ok(store::resolve_for_turn(selected).await?.map(|c| c.provider).unwrap_or_default())
}

fn attachment_rules(cfg: &AiConfig, provider: &str) -> Value {
    let (extensions, blocked) = if cfg.attachments { (attachments::allowed(cfg, provider), attachments::blocked(cfg, provider)) } else { (Vec::new(), Vec::new()) };
    let accept = extensions.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(",");
    json!({
        "enabled": cfg.attachments,
        "extensions": extensions,
        "blocked": blocked,
        "accept": accept,
        "max_files": attachments::max_files(cfg),
        "max_size_kb": attachments::max_size_kb(cfg),
    })
}

/// `GET chat`: o que o widget mostra ao abrir.
pub async fn chat(request: Request) -> laravel::Result<Response> {
    let query: Map<String, Value> = query_of(&request);
    let mut rules = Rules::new();
    let requested = int_rule(&mut rules, &query, "config_id", None);
    if !rules.passes() {
        return Ok(rules.response());
    }
    let cfg = super::current();
    let Some(who) = who(&request).await? else { return Ok(Json(json!({ "available": false })).into_response()) };
    if !cfg.enabled || !store::has_active().await? {
        return Ok(Json(json!({ "available": false })).into_response());
    }
    let conversation = store::latest(who.user).await?;
    let providers = store::list_active().await?;
    let selected = selected_config(requested, &providers).await?;
    let provider = current_provider(selected).await?;
    Ok(Json(json!({
        "available": true,
        "conversation_id": conversation.as_ref().map(|c| c.id),
        "messages": turn::message_list(&turn::displayable(&conversation.map(|c| c.messages).unwrap_or_default())),
        "providers": providers,
        "selected_config_id": selected,
        "commands": turn::available_commands(&who).await,
        "history": true,
        "conversations": store::list(who.user, HISTORY_STEP).await?,
        "history_limit": HISTORY_STEP,
        "attachments": attachment_rules(&cfg, &provider),
        "stream": cfg.stream,
        "max_message_chars": cfg.max_message_chars(),
    }))
    .into_response())
}

/// `GET chat/conversations?limit=`: o painel de historico (5 a mais por "ver mais", ate 100).
pub async fn conversations(request: Request) -> laravel::Result<Response> {
    let query: Map<String, Value> = query_of(&request);
    let mut rules = Rules::new();
    let limit = int_rule(&mut rules, &query, "limit", Some(1000)).map_or(HISTORY_STEP, |n| n as u64);
    if !rules.passes() {
        return Ok(rules.response());
    }
    let who = available(&request).await?;
    let limit = if limit <= HISTORY_STEP { HISTORY_STEP } else { limit.min(HISTORY_MAX) };
    Ok(Json(json!({ "conversations": store::list(who.user, limit).await?, "limit": limit })).into_response())
}

/// `GET chat/conversations/{id}`: a de outra pessoa nao existe.
pub async fn conversation(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    let who = available(&request).await?;
    let Some(c) = store::conversation(id, who.user).await? else { laravel::abort!(404) };
    Ok(Json(json!({ "conversation_id": c.id, "messages": turn::message_list(&turn::displayable(&c.messages)) })).into_response())
}

/// `POST chat/conversations`: a proxima mensagem comeca um registro novo.
pub async fn new_conversation(request: Request) -> laravel::Result<Response> {
    available(&request).await?;
    Ok(Json(json!({ "conversation_id": null, "messages": [] })).into_response())
}

/// Um turno que o widget nao comecou: nada foi ao provedor nem foi gravado.
fn refused(error: String) -> Response {
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "accepted": false, "error": error }))).into_response()
}

/// O corpo multipart do envio com anexos.
#[laravel::input]
#[validate(authenticated)]
pub struct ChatUpload {
    message: Option<String>,
    conversation_id: Option<String>,
    config_id: Option<String>,
    stream: Option<String>,
    #[serde(default)]
    attachments: Vec<UploadedFile>,
}

/// O fim de um turno (`turnAnswer`).
fn turn_answer(error: Option<String>, conversation_id: Option<i64>, messages: &[Value], conversations: Vec<Value>) -> (StatusCode, Value) {
    let ok = error.is_none();
    (
        if ok { StatusCode::OK } else { StatusCode::UNPROCESSABLE_ENTITY },
        json!({ "ok": ok, "accepted": true, "error": error, "conversation_id": conversation_id, "messages": turn::message_list(messages), "conversations": conversations }),
    )
}

struct TurnInput {
    message: String,
    conversation_id: Option<i64>,
    config_id: Option<i64>,
    files: Vec<Incoming>,
    stream: bool,
}

/// O processamento do turno e a resposta final (JSON, ou o `done` do SSE).
async fn process(cfg: &AiConfig, who: &Who<'_>, input: &TurnInput, shown: Vec<Value>, emitter: &Emitter) -> (StatusCode, Value) {
    let mut messages = shown;
    let mut conversation_id = input.conversation_id;
    let result = if !store::has_active().await.unwrap_or(false) {
        Err(TurnError::Provider(t("ai_widget_no_provider")))
    } else {
        let can_stream = input.stream && cfg.stream && providers::supports_streaming(&current_provider(input.config_id).await.unwrap_or_default());
        match turn::command_name(&input.message) {
            Some(name) => turn::run_command(cfg, who, &name, input.conversation_id, input.config_id, emitter).await,
            None => turn::run(cfg, who, &input.message, input.conversation_id, input.config_id, &input.files, emitter, can_stream).await,
        }
    };
    let error = match result {
        Ok(outcome) => {
            conversation_id = Some(outcome.conversation_id);
            let mut reply = json!({ "role": "assistant", "content": outcome.text });
            if !outcome.confirmations.is_empty() {
                reply["confirmations"] = Value::Array(outcome.confirmations);
            }
            messages.push(reply);
            None
        }
        Err(error) => Some(error.message()),
    };
    let conversations = store::list(who.user, HISTORY_STEP).await.unwrap_or_default();
    turn_answer(error, conversation_id, &messages, conversations)
}

/// `POST chat/messages`: o envio (JSON, ou multipart com `attachments[]`).
pub async fn send(request: Request) -> laravel::Result<Response> {
    let multipart = request.header("content-type").is_some_and(|t| t.to_ascii_lowercase().starts_with("multipart/form-data"));
    let mut uploads = Vec::new();
    let fields: Map<String, Value> = if multipart {
        let form: ChatUpload = request.validate().await?;
        let mut map = Map::new();
        for (k, v) in [("message", form.message), ("conversation_id", form.conversation_id), ("config_id", form.config_id), ("stream", form.stream)] {
            if let Some(v) = v {
                map.insert(k.into(), Value::String(v));
            }
        }
        for file in &form.attachments {
            let mime = file.content_type().or_else(|| file.client_content_type()).unwrap_or_default().to_owned();
            uploads.push(Incoming { name: file.client_name().to_owned(), mime, data: file.bytes().await? });
        }
        map
    } else {
        body(&request)
    };
    let mut rules = Rules::new();
    if matches!(fields.get("message"), Some(v) if !v.is_null() && !v.is_string()) {
        rules.add("message", crate::lang::tr("v_string", &[("attribute", "message")]));
    }
    let conversation_id = int_rule(&mut rules, &fields, "conversation_id", None);
    let config_id = int_rule(&mut rules, &fields, "config_id", None);
    if !rules.passes() {
        return Ok(rules.response());
    }
    let cfg = super::current();
    let who = available(&request).await?;
    // A conversa aberta no cliente: a de outra pessoa e 404 (nunca a mais recente no lugar).
    let stored = match conversation_id {
        Some(id) => match store::conversation(id, who.user).await? {
            Some(c) => c.messages,
            None => laravel::abort!(404),
        },
        None => Vec::new(),
    };
    let options = store::list_active().await?;
    let selected = selected_config(config_id, &options).await?;

    // Um arquivo por vez pela regra do widget: quantidade, extensao (pelo provedor) e tamanho.
    let mut files = Vec::new();
    if cfg.attachments {
        let provider = current_provider(selected).await?;
        for file in uploads {
            if let Some(error) = attachments::refusal(&cfg, &provider, &file, files.len()) {
                return Ok(refused(error));
            }
            files.push(file);
        }
    }

    let message = text(&fields, "message").trim().to_owned();
    if message.chars().count() > cfg.max_message_chars() {
        return Ok(refused(super::tr("ai_message_too_long", &[("max", &cfg.max_message_chars().to_string())])));
    }
    if message.is_empty() && files.is_empty() {
        return Ok(refused(crate::lang::tr("v_required", &[("attribute", "message")])));
    }

    // O que o widget ja mostra + a mensagem enviada (com os nomes dos anexos).
    let mut shown = turn::displayable(&stored);
    let mut user = json!({ "role": "user", "content": message });
    if !files.is_empty() {
        user["attachments"] = json!(files.iter().map(|f| f.name.clone()).collect::<Vec<_>>());
    }
    shown.push(user);
    let wants_stream = boolean(&fields, "stream") || request.header("accept").is_some_and(|a| a.contains("text/event-stream"));
    let user_id = who.user;
    let company = who.company;
    let session = who.session.clone();
    drop(who);
    let input = TurnInput { message, conversation_id, config_id: selected, files, stream: wants_stream };

    if !wants_stream {
        let who = Who { request: &request, user: user_id, company, session };
        let (status, body) = process(&cfg, &who, &input, shown, &Emitter::silent()).await;
        return Ok((status, Json(body)).into_response());
    }
    Ok(EventStream::channel(async move |sender| {
        let emitter = Emitter::streaming(sender.clone());
        let who = Who { request: &request, user: user_id, company, session };
        let (status, mut body) = process(&cfg, &who, &input, shown, &emitter).await;
        body["status"] = json!(status.as_u16());
        sender.send(Event::new("done", Json(body))).await?;
        Ok(())
    })
    .without_end_event()
    .with_header("cache-control", "no-cache")
    .into_response())
}

/// `POST chat/confirmations`: Confirmar / Cancelar num cartao — a escrita roda uma vez, sem o modelo.
pub async fn confirmation(request: Request) -> laravel::Result<Response> {
    let fields = body(&request);
    let mut rules = Rules::new();
    let conversation_id = int_rule(&mut rules, &fields, "conversation_id", None);
    if conversation_id.is_none() {
        rules.required("conversation_id", "");
    }
    let token = text(&fields, "token");
    rules.required("token", &token).max("token", &token, 128);
    let confirm = match fields.get("confirm") {
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::Number(n)) if n.as_i64() == Some(0) || n.as_i64() == Some(1) => Some(n.as_i64() == Some(1)),
        Some(Value::String(s)) if ["0", "1", "true", "false"].contains(&s.as_str()) => Some(s == "1" || s == "true"),
        None | Some(Value::Null) => {
            rules.required("confirm", "");
            None
        }
        _ => {
            rules.add("confirm", crate::lang::tr("v_boolean", &[("attribute", "confirm")]));
            None
        }
    };
    if !rules.passes() {
        return Ok(rules.response());
    }
    let (Some(conversation_id), Some(confirm)) = (conversation_id, confirm) else { return Ok(rules.response()) };
    let cfg = super::current();
    let who = available(&request).await?;
    let Some(conversation) = store::conversation(conversation_id, who.user).await? else { laravel::abort!(404) };
    let messages = match turn::resolve_confirmation(&cfg, &who, &conversation, &token, confirm).await {
        Ok(Ok(messages)) => messages,
        Ok(Err(error)) => return Ok(refused(error)),
        Err(error) => {
            tracing::error!(error = %error, "[Ptah AI] Confirmation failed");
            return Ok(refused(t("ai_widget_error")));
        }
    };
    Ok(Json(json!({ "ok": true, "error": null, "conversation_id": conversation.id, "messages": turn::message_list(&turn::displayable(&messages)) })).into_response())
}

pub(crate) fn routes(route: &mut Router) {
    route.get("/ptah-ai/models", page);
    route.get("/ptah/api/admin/ai/models", models);
    route.post("/ptah/api/admin/ai/models", store_model);
    route.get("/ptah/api/admin/ai/models/{id}", model);
    route.put("/ptah/api/admin/ai/models/{id}", update_model);
    route.delete("/ptah/api/admin/ai/models/{id}", destroy_model);
    route.post("/ptah/api/admin/ai/models/{id}/default", default_model);
    route.get("/ptah/api/admin/ai/chat", chat);
    route.get("/ptah/api/admin/ai/chat/conversations", conversations);
    route.post("/ptah/api/admin/ai/chat/conversations", new_conversation);
    route.get("/ptah/api/admin/ai/chat/conversations/{id}", conversation);
    route.post("/ptah/api/admin/ai/chat/messages", send);
    route.post("/ptah/api/admin/ai/chat/confirmations", confirmation);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regras_dos_campos() {
        let mut rules = Rules::new();
        let body: Map<String, Value> = serde_json::from_value(json!({ "a": "7", "b": "x", "c": 0, "d": null, "e": "" })).unwrap();
        assert_eq!(int_rule(&mut rules, &body, "a", None), Some(7));
        assert_eq!(int_rule(&mut rules, &body, "d", None), None);
        assert_eq!(int_rule(&mut rules, &body, "e", None), None);
        assert!(rules.passes());
        int_rule(&mut rules, &body, "b", None);
        int_rule(&mut rules, &body, "c", None);
        assert!(!rules.passes());
        assert!(valid_url("http://127.0.0.1:9911/v1") && valid_url("https://api.together.xyz/v1"));
        assert!(!valid_url("ftp://x") && !valid_url("http://") && !valid_url("javascript:alert(1)"));
        let (status, body) = turn_answer(Some("x".into()), None, &[], Vec::new());
        assert_eq!((status, body["ok"].clone(), body["accepted"].clone()), (StatusCode::UNPROCESSABLE_ENTITY, json!(false), json!(true)));
        let cfg = AiConfig::defaults();
        let rules = attachment_rules(&cfg, "xai");
        assert_eq!(rules["blocked"], json!(["pdf", "docx"]));
        assert!(rules["accept"].as_str().unwrap().starts_with(".png,.jpg"));
    }
}
