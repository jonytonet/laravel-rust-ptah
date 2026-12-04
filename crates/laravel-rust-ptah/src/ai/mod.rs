//! O assistente de IA (o modulo `ai_agent` do ptah PHP, docs/AiAgent.md): o chat flutuante do
//! layout, a tela de provedores (`/ptah-ai/models`), as ferramentas (function calling), as
//! previas com Confirmar/Cancelar, os `/comandos`, os anexos, o limite por minuto e o orcamento
//! diario, o historico de conversas — no mesmo contrato JSON e no mesmo streaming (SSE `delta` e
//! `done`) que o `core/admin/ai.ts` do @ptah-ui/kit le.
//!
//! Desligado por padrao, como no PHP (`PTAH_MODULE_AI_AGENT=false`, ou `ptah:module ai_agent`):
//! ligado, as tabelas `ptah_ai_model_configs` e `ptah_ai_conversations` entram no `migrate`, as
//! rotas `/ptah/api/admin/ai/*` existem e o layout mostra o chat.
//!
//! Ferramentas do app sao registradas no provider (sem reflexao: nada de nome de classe vindo de
//! config):
//!
//! ```ignore
//! ptah::PtahServiceProvider::new()
//!     .ai_tool(ContarClientes)                       // impl ptah::AiTool
//!     .ai_command("lembrete", ptah::AiCommand::new("criar_lembrete").description("Cria um lembrete"))
//! ```

pub(crate) mod api;
pub(crate) mod attachments;
pub(crate) mod fake;
pub(crate) mod failure;
pub(crate) mod markdown;
pub(crate) mod providers;
pub(crate) mod store;
pub(crate) mod tools;
pub(crate) mod turn;

use std::sync::{Arc, OnceLock};

use laravel::config::Section;

pub use tools::{AiCommand, AiFuture, AiPreview, AiTool, AiToolContext};

/// `ptah.ai_agent.*` e `ptah.modules.ai_agent` do PHP, com os mesmos nomes de variavel.
#[derive(Debug, Clone, Section)]
pub struct AiConfig {
    /// `ptah.modules.ai_agent`: o modulo (tabelas, rotas, o chat do layout).
    #[env("PTAH_MODULE_AI_AGENT", default = false)]
    pub enabled: bool,
    /// O prompt de sistema padrao (o da config do provedor vence).
    #[env("PTAH_AI_SYSTEM_PROMPT", default = "You are a helpful assistant.")]
    pub system_prompt: String,
    /// Mensagens mandadas ao modelo como contexto a cada turno (a conversa fica inteira).
    #[env("PTAH_AI_MAX_HISTORY", default = 20)]
    pub max_history: i64,
    /// Mensagens guardadas por conversa. 0 = sem limite.
    #[env("PTAH_AI_MAX_STORED_MESSAGES", default = 500)]
    pub max_stored_messages: i64,
    /// Bytes de cada resultado de ferramenta guardados na conversa. 0 = nenhum.
    #[env("PTAH_AI_TOOL_RESULT_HISTORY_BYTES", default = 8000)]
    pub tool_result_history_bytes: i64,
    /// Minutos em que uma previa pode ser confirmada.
    #[env("PTAH_AI_CONFIRMATION_TTL", default = 30)]
    pub confirmation_ttl: i64,
    /// Linhas da previa mostradas no cartao (o payload guarda todas).
    #[env("PTAH_AI_MAX_PREVIEW_ROWS", default = 50)]
    pub max_preview_rows: i64,
    /// Pedidos por minuto por usuario.
    #[env("PTAH_AI_RATE_LIMIT", default = 30)]
    pub rate_limit: i64,
    /// Responder token a token quando o provedor sabe.
    #[env("PTAH_AI_STREAM", default = true)]
    pub stream: bool,
    /// A maior mensagem aceita.
    #[env("PTAH_AI_MAX_MESSAGE_CHARS", default = 8000)]
    pub max_message_chars: i64,
    /// Rodadas de ferramenta por turno (1-50).
    #[env("PTAH_AI_MAX_STEPS", default = 5)]
    pub max_steps: i64,
    /// Orcamento diario de tokens por usuario. 0 = sem limite.
    #[env("PTAH_AI_DAILY_TOKEN_LIMIT", default = 0)]
    pub daily_token_limit: i64,
    /// Visitantes no chat. A API do chat (como a do PHP para React/Vue) exige login: sem efeito aqui.
    #[env("PTAH_AI_ALLOW_GUESTS", default = false)]
    pub allow_guests: bool,
    /// O `getSystemInfo` conta versao e ambiente.
    #[env("PTAH_AI_EXPOSE_SYSTEM_DETAILS", default = false)]
    pub expose_system_details: bool,
    /// `"properties": []` vira `{}` nas ferramentas (o `ToolSchemaNormalizer`).
    #[env("PTAH_AI_NORMALIZE_TOOL_SCHEMA", default = true)]
    pub normalize_tool_schema: bool,
    /// Anexos no chat.
    #[env("PTAH_AI_ATTACHMENTS", default = true)]
    pub attachments: bool,
    #[env("PTAH_AI_ATTACH_MAX_KB", default = 8192)]
    pub attach_max_kb: i64,
    #[env("PTAH_AI_ATTACH_MAX_FILES", default = 4)]
    pub attach_max_files: i64,
    #[env("PTAH_AI_ATTACH_MAX_CHARS", default = 60000)]
    pub attach_max_chars: i64,
    /// As extensoes aceitas (`ptah.ai_agent.attachments.allowed_extensions`), separadas por virgula.
    #[env("PTAH_AI_ATTACH_EXTENSIONS", default = "png,jpg,jpeg,gif,webp,pdf,txt,md,csv,json,docx")]
    pub attach_extensions: String,
    /// Segundos de espera pelo provedor (o `PRISM_REQUEST_TIMEOUT` do PHP, que tambem e lido).
    #[env("PTAH_AI_REQUEST_TIMEOUT")]
    pub request_timeout: Option<i64>,
    /// Extensao do Rust: o provedor `fake` (sem chave e sem rede), para testar o chat.
    #[env("PTAH_AI_FAKE_PROVIDER", default = false)]
    pub fake_provider: bool,
}

impl AiConfig {
    pub fn defaults() -> Self {
        Self {
            enabled: false,
            system_prompt: "You are a helpful assistant.".into(),
            max_history: 20,
            max_stored_messages: 500,
            tool_result_history_bytes: 8000,
            confirmation_ttl: 30,
            max_preview_rows: 50,
            rate_limit: 30,
            stream: true,
            max_message_chars: 8000,
            max_steps: 5,
            daily_token_limit: 0,
            allow_guests: false,
            expose_system_details: false,
            normalize_tool_schema: true,
            attachments: true,
            attach_max_kb: 8192,
            attach_max_files: 4,
            attach_max_chars: 60000,
            attach_extensions: "png,jpg,jpeg,gif,webp,pdf,txt,md,csv,json,docx".into(),
            request_timeout: None,
            fake_provider: false,
        }
    }

    pub fn max_steps(&self) -> usize {
        self.max_steps.clamp(1, 50) as usize
    }

    pub fn max_message_chars(&self) -> usize {
        self.max_message_chars.max(1) as usize
    }

    pub fn timeout(&self) -> u64 {
        self.request_timeout
            .or_else(|| std::env::var("PRISM_REQUEST_TIMEOUT").ok().and_then(|v| v.trim().parse().ok()))
            .filter(|s| *s > 0)
            .unwrap_or(30) as u64
    }
}

/// A config atual; fora de uma requisicao (testes), os padroes.
pub(crate) fn current() -> AiConfig {
    if laravel::context::Context::current().is_none() {
        return AiConfig::defaults();
    }
    laravel::config().section::<AiConfig>().clone()
}

// ── O que o app registrou ───────────────────────────────────────────────────────

static TOOLS: OnceLock<Vec<Arc<dyn AiTool>>> = OnceLock::new();
static COMMANDS: OnceLock<Vec<(String, AiCommand)>> = OnceLock::new();

/// As ferramentas: as tres embutidas do PHP (`getSystemInfo`, `getCurrentDateTime`, `find_menu`)
/// e as do app.
pub(crate) fn register(app_tools: Vec<Arc<dyn AiTool>>, commands: Vec<(String, AiCommand)>) {
    let mut all: Vec<Arc<dyn AiTool>> = vec![Arc::new(tools::GetSystemInfo), Arc::new(tools::GetCurrentDateTime), Arc::new(tools::FindMenu)];
    for tool in app_tools {
        let name = tool.name();
        all.retain(|t| t.name() != name);
        all.push(tool);
    }
    let _ = TOOLS.set(all);
    let _ = COMMANDS.set(commands.into_iter().map(|(n, c)| (n.trim().to_ascii_lowercase(), c)).collect());
}

pub(crate) fn tools() -> Vec<Arc<dyn AiTool>> {
    TOOLS.get().cloned().unwrap_or_else(|| vec![Arc::new(tools::GetSystemInfo), Arc::new(tools::GetCurrentDateTime), Arc::new(tools::FindMenu)])
}

pub(crate) fn tool(name: &str) -> Option<Arc<dyn AiTool>> {
    tools().into_iter().find(|t| t.name() == name)
}

pub(crate) fn commands() -> Vec<(String, AiCommand)> {
    COMMANDS.get().cloned().unwrap_or_default()
}

/// Uma chamada so ao modelo configurado (o `AiChatService::complete` do PHP): sem ferramentas, sem
/// conversa — para uma ferramenta, um job ou um comando que precisa da ajuda do modelo.
pub async fn complete(system: &str, prompt: &str) -> laravel::Result<String> {
    turn::complete(system, prompt, None).await
}

// ── Os textos (as chaves `ai_*` do ui.php do PHP) ──────────────────────────────────

/// O texto de `key` no idioma configurado (as chaves do modulo; o resto vem do catalogo geral).
pub(crate) fn t(key: &str) -> String {
    let lang = crate::lang::current();
    match AI_UI.iter().find(|(k, _, _)| *k == key) {
        Some((_, pt, en)) => (if lang == crate::lang::Lang::PtBr { *pt } else { *en }).to_owned(),
        None => crate::lang::t(key).to_owned(),
    }
}

pub(crate) fn tr(key: &str, replace: &[(&str, &str)]) -> String {
    crate::lang::fill(&t(key), replace)
}

/// (chave, pt_BR, en) — os textos do PHP (resources/lang/{pt_BR,en}/ui.php). `ai_widget_no_provider`,
/// `ai_config_created` e `ai_config_updated` entraram no PHP na 1.67.5; os textos sao os de la.
pub(crate) const AI_UI: &[(&str, &str, &str)] = &[
    ("ai_error_auth", "O provedor de IA recusou a credencial. Verifique a chave de API salva para este provedor.", "The AI provider rejected the credential. Check the API key saved for this provider."),
    ("ai_error_endpoint", "O endereço do provedor de IA não foi encontrado. Verifique o endpoint salvo para este provedor.", "The AI provider address was not found. Check the endpoint saved for this provider."),
    ("ai_error_rate_limit", "O provedor de IA está limitando as requisições. Aguarde um instante e tente de novo.", "The AI provider is throttling requests. Wait a moment and try again."),
    ("ai_error_model", "O provedor de IA não atende o modelo configurado. Verifique o nome do modelo.", "The AI provider does not serve the configured model. Check the model name."),
    ("ai_error_schema", "O provedor de IA recusou o formato da requisição. É problema de configuração, não algo que você fez — os detalhes estão no log da aplicação.", "The AI provider refused the request format. This is a configuration problem, not something you did — the details are in the application log."),
    ("ai_error_unreachable", "Não foi possível alcançar o provedor de IA. Verifique o endpoint e se o serviço está no ar.", "Could not reach the AI provider. Check the endpoint and whether the service is running."),
    ("ai_error_overloaded", "O provedor de IA está indisponível agora. Tente novamente em instantes.", "The AI provider is unavailable right now. Try again in a moment."),
    ("ai_error_rejected", "O provedor de IA recusou a requisição. Os detalhes estão no log da aplicação.", "The AI provider refused the request. The details are in the application log."),
    ("ai_error_generic", "Não foi possível concluir a requisição de IA. Os detalhes estão no log da aplicação.", "The AI request could not be completed. The details are in the application log."),
    ("ai_tool_failed", "A ferramenta :tool esta indisponivel neste momento.", "The tool :tool is unavailable right now."),
    ("ai_tool_forbidden", "Sem permissão para usar :tool. Diga isso ao usuário em vez de tentar outra tool.", "You do not have permission to use :tool. Tell the user instead of trying another tool."),
    ("ai_message_too_long", "A mensagem é longa demais (máx. :max caracteres).", "The message is too long (max. :max characters)."),
    ("ai_attach_provider_no_docs", ":name foi recusado: o provedor :provider não recebe documentos. Anexe imagem ou arquivo de texto, ou escolha outro provedor acima.", ":name was refused: the provider :provider cannot receive documents. Attach an image or a text file, or pick another provider above."),
    ("ai_attach_note_unsupported", "OBSERVAÇÃO: :name não pôde ser enviado ao :provider, que não recebe documentos; diga isso em vez de supor o conteúdo.", "NOTE: :name could not be sent to :provider, which does not receive documents; say so instead of guessing its content."),
    ("ai_attach_manifest", "O usuário anexou o seguinte a esta mensagem: :list.", "The user attached the following to this message: :list."),
    ("ai_attach_manifest_image", ":name (imagem)", ":name (image)"),
    ("ai_attach_manifest_document", ":name (documento)", ":name (document)"),
    ("ai_attach_manifest_text", ":name (arquivo de texto, conteúdo incluído abaixo)", ":name (text file, content included below)"),
    ("ai_attach_too_many", "No máximo :max arquivos por mensagem.", "At most :max files per message."),
    ("ai_attach_too_big", ":name passa do limite de :max KB.", ":name is over the :max KB limit."),
    ("ai_attach_bad_type", ":name não é de um tipo aceito (:allowed).", ":name is not an accepted type (:allowed)."),
    ("ai_attach_note_missing", "OBSERVAÇÃO: o arquivo :name não chegou; não responda sobre o conteúdo dele.", "NOTE: the file :name did not arrive; do not answer about its content."),
    ("ai_attach_note_unreadable", "OBSERVAÇÃO: :name não pôde ser lido neste provedor; diga isso em vez de supor o conteúdo.", "NOTE: :name could not be read on this provider; say so instead of guessing its content."),
    ("ai_attach_note_empty", "OBSERVAÇÃO: :name não rendeu texto legível; diga isso em vez de supor.", "NOTE: :name yielded no readable text; say so instead of guessing."),
    ("ai_attach_inline_header", "Conteúdo do arquivo anexado :name:", "Content of the attached file :name:"),
    ("ai_attach_truncated", "[... documento truncado, ele continua além deste ponto ...]", "[... document truncated, it continues beyond this point ...]"),
    ("ai_widget_unavailable", "Assistente de IA indisponível. Configure um provedor primeiro.", "AI assistant not available. Please configure a provider first."),
    ("ai_widget_no_provider", "O assistente não está disponível: nenhum provedor de IA está ativo. Peça a um administrador para ativar um.", "The assistant is not available: no AI provider is active. Ask an administrator to activate one."),
    ("ai_widget_rate_limit", "Muitas requisições. Aguarde um momento.", "Too many requests. Please wait a moment."),
    ("ai_widget_error", "Ocorreu um erro. Tente novamente.", "An error occurred. Please try again."),
    ("ai_widget_untitled", "Nova conversa", "New conversation"),
    ("ai_config_title", "Configuração de Modelos de IA", "AI Model Configuration"),
    ("ai_config_set_default_ok", "Modelo padrão atualizado.", "Default model updated."),
    ("ai_config_created", "Provedor de IA adicionado.", "AI provider added."),
    ("ai_config_updated", "Provedor de IA atualizado.", "AI provider updated."),
    ("ai_config_deleted", "Configuração excluída.", "Configuration deleted."),
    ("ai_config_not_found", "Configuração não encontrada.", "Configuration not found."),
    ("ai_confirm_done", "Pronto — a ação confirmada foi executada.", "Done — the confirmed action was executed."),
    ("ai_confirm_cancelled", "Cancelado — nada foi gravado.", "Cancelled — nothing was written."),
    ("ai_confirm_expired", "Esta prévia expirou ou já foi usada. Peça uma nova.", "This preview has expired or was already used. Ask again for a new one."),
    ("ai_confirm_denied", "Esta prévia não pertence a esta conversa ou usuário.", "This preview does not belong to this conversation or user."),
    ("ai_command_unknown", "Comando :command desconhecido (ou sem permissão para usá-lo).", "Unknown command :command (or you cannot use it)."),
    ("ai_empty_turn_after_tools", "A ação foi executada (:tools), mas não consegui redigir a resposta. Confira o resultado antes de repetir.", "The action was executed (:tools), but I could not write the answer. Check the result before repeating it."),
    ("ai_empty_turn", "Não consegui concluir a resposta. Tente de novo.", "I could not finish this answer. Please try again."),
    ("navbar_admin_ai_models", "Modelos de IA", "AI Models"),
    // So do Rust: o provedor de teste (PTAH_AI_FAKE_PROVIDER) na lista do formulario.
    ("ai_provider_fake", "Fake (testes, sem chave)", "Fake (tests, no key)"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desligado_por_padrao_e_os_mesmos_envs_do_php() {
        let cfg = AiConfig::defaults();
        assert!(!cfg.enabled && cfg.stream && cfg.rate_limit == 30 && cfg.max_steps() == 5);
        assert_eq!(AiConfig { max_steps: 99, ..AiConfig::defaults() }.max_steps(), 50);
        assert_eq!(AiConfig { max_steps: 0, ..AiConfig::defaults() }.max_steps(), 1);
        let source = include_str!("mod.rs");
        for env in [
            "PTAH_MODULE_AI_AGENT\", default = false",
            "PTAH_AI_SYSTEM_PROMPT",
            "PTAH_AI_MAX_HISTORY\", default = 20",
            "PTAH_AI_MAX_STORED_MESSAGES\", default = 500",
            "PTAH_AI_TOOL_RESULT_HISTORY_BYTES\", default = 8000",
            "PTAH_AI_CONFIRMATION_TTL\", default = 30",
            "PTAH_AI_MAX_PREVIEW_ROWS\", default = 50",
            "PTAH_AI_RATE_LIMIT\", default = 30",
            "PTAH_AI_STREAM\", default = true",
            "PTAH_AI_MAX_MESSAGE_CHARS\", default = 8000",
            "PTAH_AI_MAX_STEPS\", default = 5",
            "PTAH_AI_DAILY_TOKEN_LIMIT\", default = 0",
            "PTAH_AI_ALLOW_GUESTS\", default = false",
            "PTAH_AI_EXPOSE_SYSTEM_DETAILS\", default = false",
            "PTAH_AI_NORMALIZE_TOOL_SCHEMA\", default = true",
            "PTAH_AI_ATTACHMENTS\", default = true",
            "PTAH_AI_ATTACH_MAX_KB\", default = 8192",
            "PTAH_AI_ATTACH_MAX_FILES\", default = 4",
            "PTAH_AI_ATTACH_MAX_CHARS\", default = 60000",
        ] {
            assert!(source.contains(env), "{env}");
        }
        assert_eq!(t("ai_widget_rate_limit"), "Muitas requisições. Aguarde um momento.");
        assert_eq!(tr("ai_message_too_long", &[("max", "10")]), "A mensagem é longa demais (máx. 10 caracteres).");
    }
}
