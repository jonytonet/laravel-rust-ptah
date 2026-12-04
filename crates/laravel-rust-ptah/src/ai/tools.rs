//! As ferramentas do assistente (`AiToolInterface`, `AiToolAuthorizable`, `AiToolContextAware`,
//! `AiConfirmableTool` do PHP numa trait so) e as tres embutidas: `getSystemInfo`,
//! `getCurrentDateTime` e `find_menu`.

use std::future::Future;
use std::pin::Pin;

use laravel::prelude::*;
use serde_json::{Map, Value, json};

/// O futuro que uma ferramenta devolve.
pub type AiFuture<'a, T> = Pin<Box<dyn Future<Output = laravel::Result<T>> + Send + 'a>>;

/// Quem pergunta (o `AiToolContext` do PHP): o pedido (sessao, empresa ativa, RBAC), o usuario e
/// a empresa ativa (0 sem empresa). Uma ferramenta que consulta dados escopa por `company_id`.
pub struct AiToolContext<'a> {
    pub request: &'a Request,
    pub user_id: Option<i64>,
    pub company_id: i64,
}

/// Uma ferramenta que o modelo pode chamar.
///
/// - `permission()`: `None` deixa a ferramenta aberta a quem usa o chat (as embutidas);
///   `Some(("financeiro.receber", "read"))` a tira da lista de quem nao pode e confere de novo na
///   chamada (o modelo recebe `{"error": true, "code": "forbidden"}`). Sem o modulo de permissoes,
///   uma permissao declarada ainda exige alguem logado.
/// - `confirmable()`: uma ferramenta de escrita mostra a PREVIA (`preview`) num cartao com
///   Confirmar/Cancelar; so o clique grava (`commit`, com o payload exato da previa, uma vez).
pub trait AiTool: Send + Sync + 'static {
    fn name(&self) -> String;
    fn description(&self) -> String;
    /// O JSON Schema dos argumentos (`{"type": "object", "properties": {...}, "required": [...]}`).
    fn parameters(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }
    fn permission(&self) -> Option<(String, String)> {
        None
    }
    /// O resultado fica na conversa (ate `PTAH_AI_TOOL_RESULT_HISTORY_BYTES`) para os proximos turnos.
    fn keep_result_in_history(&self) -> bool {
        true
    }
    fn execute<'a>(&'a self, arguments: Value, context: &'a AiToolContext<'a>) -> AiFuture<'a, Value> {
        let _ = (arguments, context);
        Box::pin(async { Ok(Value::Object(Map::new())) })
    }
    fn confirmable(&self) -> bool {
        false
    }
    /// O que seria gravado — sem gravar nada.
    fn preview<'a>(&'a self, arguments: Value, context: &'a AiToolContext<'a>) -> AiFuture<'a, AiPreview> {
        let _ = (arguments, context);
        Box::pin(async { Ok(AiPreview::new("")) })
    }
    /// Grava exatamente o payload da previa. `{"message": "..."}` vira a resposta no chat.
    fn commit<'a>(&'a self, payload: Value, context: &'a AiToolContext<'a>) -> AiFuture<'a, Value> {
        let _ = (payload, context);
        Box::pin(async { Ok(Value::Object(Map::new())) })
    }
}

/// A previa de uma ferramenta confirmavel (`AiPreview`): o resumo, as linhas do cartao (as
/// primeiras `PTAH_AI_MAX_PREVIEW_ROWS`), o payload (so no servidor) e as colunas (chave, rotulo;
/// vazias = as chaves da primeira linha).
#[derive(Debug, Clone, Default)]
pub struct AiPreview {
    pub summary: String,
    pub rows: Vec<Map<String, Value>>,
    pub payload: Value,
    pub columns: Vec<(String, String)>,
}

impl AiPreview {
    pub fn new(summary: impl Into<String>) -> Self {
        Self { summary: summary.into(), ..Self::default() }
    }

    #[must_use]
    pub fn rows(mut self, rows: Vec<Map<String, Value>>) -> Self {
        self.rows = rows;
        self
    }

    #[must_use]
    pub fn payload(mut self, payload: Value) -> Self {
        self.payload = payload;
        self
    }

    #[must_use]
    pub fn column(mut self, key: impl Into<String>, label: impl Into<String>) -> Self {
        self.columns.push((key.into(), label.into()));
        self
    }

    /// Nada a confirmar: sem cartao, e o modelo e avisado.
    pub fn is_empty(&self) -> bool {
        let payload_empty = match &self.payload {
            Value::Null => true,
            Value::Object(m) => m.is_empty(),
            Value::Array(a) => a.is_empty(),
            _ => false,
        };
        self.rows.is_empty() && payload_empty
    }
}

/// Um `/comando` do chat (`ptah.ai_agent.commands`): roda a ferramenta direto (o modelo nao
/// escolhe) e o modelo so redige a resposta. Com uma ferramenta confirmavel, mostra a previa.
#[derive(Debug, Clone)]
pub struct AiCommand {
    pub tool: String,
    pub arguments: Value,
    pub description: String,
    pub permission: Option<(String, String)>,
}

impl AiCommand {
    pub fn new(tool: impl Into<String>) -> Self {
        Self { tool: tool.into(), arguments: Value::Object(Map::new()), description: String::new(), permission: None }
    }

    #[must_use]
    pub fn arguments(mut self, arguments: Value) -> Self {
        self.arguments = arguments;
        self
    }

    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// `ptah_can(key, action)` (com o modulo de permissoes).
    #[must_use]
    pub fn permission(mut self, key: impl Into<String>, action: impl Into<String>) -> Self {
        self.permission = Some((key.into(), action.into()));
        self
    }
}

/// `AiToolRegistry::allows`: sem permissao declarada, aberta; chave vazia, fechada; sem o modulo
/// de permissoes, so quem esta logado; com ele, o `ptah_can` na empresa ativa.
pub(crate) async fn allows(tool: &dyn AiTool, context: &AiToolContext<'_>) -> bool {
    let Some((key, action)) = tool.permission() else { return true };
    permission_allows(&key, &action, context).await
}

pub(crate) async fn permission_allows(key: &str, action: &str, context: &AiToolContext<'_>) -> bool {
    if key.trim().is_empty() {
        return false;
    }
    let action = if action.trim().is_empty() { "read" } else { action };
    if !crate::modules::current().permissions {
        return context.user_id.is_some();
    }
    crate::permission::can(context.request, key, action).await.unwrap_or(false)
}

/// O schema dos argumentos como os provedores estritos aceitam: um objeto com `properties` objeto
/// (o `"properties": []` do PHP vira `{}` — o `ToolSchemaNormalizer`).
pub(crate) fn normalized_parameters(parameters: &Value, normalize: bool) -> Value {
    let mut schema = if parameters.is_object() { parameters.clone() } else { json!({ "type": "object" }) };
    if normalize {
        match schema.get("properties") {
            Some(Value::Object(_)) => {}
            _ => schema["properties"] = Value::Object(Map::new()),
        }
        if schema.get("type").is_none() {
            schema["type"] = json!("object");
        }
    }
    schema
}

/// As propriedades `array`/`object` que chegaram como texto JSON viram estrutura (um provedor que
/// ainda manda a lista como texto).
pub(crate) fn decode_structured(parameters: &Value, mut arguments: Value) -> Value {
    let Some(props) = parameters.get("properties").and_then(Value::as_object) else { return arguments };
    let Some(args) = arguments.as_object_mut() else { return arguments };
    for (name, def) in props {
        if matches!(def.get("type").and_then(Value::as_str), Some("array" | "object"))
            && let Some(Value::String(text)) = args.get(name)
            && let Ok(decoded) = serde_json::from_str::<Value>(text)
            && (decoded.is_array() || decoded.is_object())
        {
            args.insert(name.clone(), decoded);
        }
    }
    arguments
}

// ── As embutidas ──────────────────────────────────────────────────────────────

/// `getSystemInfo`: nome, fuso e idioma; versao e ambiente so com `PTAH_AI_EXPOSE_SYSTEM_DETAILS`.
pub struct GetSystemInfo;

impl AiTool for GetSystemInfo {
    fn name(&self) -> String {
        "getSystemInfo".into()
    }
    fn description(&self) -> String {
        "Returns information about the system: application name, framework version and current environment.".into()
    }
    fn execute<'a>(&'a self, _arguments: Value, _context: &'a AiToolContext<'a>) -> AiFuture<'a, Value> {
        Box::pin(async {
            let app = &laravel::config().app;
            let mut info = json!({ "app_name": app.name, "timezone": "UTC", "locale": crate::lang::current().code() });
            if super::current().expose_system_details {
                info["framework"] = json!("Laravel for Rust 0.1");
                info["ptah_version"] = json!(env!("CARGO_PKG_VERSION"));
                info["environment"] = json!(app.env.to_string());
            }
            Ok(info)
        })
    }
}

/// `getCurrentDateTime`: a data e a hora do servidor.
pub struct GetCurrentDateTime;

pub(crate) fn weekday_name(day: i8, lang: crate::lang::Lang) -> &'static str {
    const PT: [&str; 7] = ["segunda-feira", "terça-feira", "quarta-feira", "quinta-feira", "sexta-feira", "sábado", "domingo"];
    const EN: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    let i = (day.clamp(1, 7) - 1) as usize;
    if lang == crate::lang::Lang::PtBr { PT[i] } else { EN[i] }
}

impl AiTool for GetCurrentDateTime {
    fn name(&self) -> String {
        "getCurrentDateTime".into()
    }
    fn description(&self) -> String {
        "Returns the current date and time in the application timezone. Use this whenever the user asks about the current date, time, day of the week, etc.".into()
    }
    fn execute<'a>(&'a self, _arguments: Value, _context: &'a AiToolContext<'a>) -> AiFuture<'a, Value> {
        Box::pin(async {
            let now = laravel::now();
            Ok(json!({
                "datetime": now.strftime("%Y-%m-%d %H:%M:%S").to_string(),
                "date": now.strftime("%Y-%m-%d").to_string(),
                "time": now.strftime("%H:%M:%S").to_string(),
                "day_of_week": weekday_name(now.weekday().to_monday_one_offset(), crate::lang::current()),
                "timezone": "UTC",
                "unix": now.timestamp().as_second(),
            }))
        })
    }
}

/// `find_menu`: onde uma tela fica no menu — o mesmo menu que a sidebar desenha para quem pergunta
/// (telas sem permissao ja ficam de fora). So para quem esta logado.
pub struct FindMenu;

const BROWSE_LIMIT: usize = 60;
const SEARCH_LIMIT: usize = 8;

/// `MenuResolver::search`: todas as palavras (sem acento e sem caixa), em qualquer ordem.
pub(crate) fn search_menu(links: &[Value], query: &str, limit: usize) -> Vec<Value> {
    let words: Vec<String> = crate::menu::fold(query.trim()).split_whitespace().map(str::to_owned).collect();
    let hits: Vec<Value> = links.iter().filter(|l| words.iter().all(|w| l["search"].as_str().unwrap_or_default().contains(w.as_str()))).cloned().collect();
    hits.into_iter().take(limit.max(1)).collect()
}

/// A resposta do `find_menu` sobre os links do menu.
pub(crate) fn find_menu_answer(links: &[Value], query: &str) -> Value {
    let query = query.trim();
    let (found, total) = if query.is_empty() { (links.iter().take(BROWSE_LIMIT).cloned().collect::<Vec<_>>(), Some(links.len())) } else { (search_menu(links, query, SEARCH_LIMIT), None) };
    if found.is_empty() {
        return json!({ "query": query, "found": 0, "note": "No menu entry matches. Say so instead of guessing a path, and suggest other words." });
    }
    let results: Vec<Value> = found.iter().map(|l| json!({ "screen": l["label"], "path": l["path"], "url": l["url"] })).collect();
    let mut out = json!({ "query": query, "found": results.len(), "results": results });
    if let Some(total) = total.filter(|t| *t > found.len()) {
        out["truncated"] = json!(true);
        out["total"] = json!(total);
        out["note"] = json!("The menu has more entries than shown. Ask for a narrower query.");
    }
    out
}

impl AiTool for FindMenu {
    fn name(&self) -> String {
        "find_menu".into()
    }
    fn description(&self) -> String {
        "Finds where a screen or feature lives in this application's navigation menu. Use it whenever the user asks where something is, how to reach a screen, or what screens exist. Returns the trail to click, from the top level down, and the URL. Call it with no query to see the menu.".into()
    }
    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Words to look for in the menu, e.g. \"cotacao\" or \"cadastro cliente\". Accents and case are ignored. Omit to list the menu." }
            }
        })
    }
    fn execute<'a>(&'a self, arguments: Value, context: &'a AiToolContext<'a>) -> AiFuture<'a, Value> {
        Box::pin(async move {
            if context.user_id.is_none() {
                return Ok(json!({ "available": false, "reason": "The navigation menu is only described for a signed-in user." }));
            }
            let settings = crate::menu::settings();
            let tree = crate::menu::tree(context.request, &settings).await?;
            let links = crate::menu::flat(&tree);
            Ok(find_menu_answer(&links, arguments.get("query").and_then(Value::as_str).unwrap_or_default()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(label: &str, path: &str, url: &str) -> Value {
        json!({ "label": label, "path": path, "url": url, "search": crate::menu::fold(&path.replace(" > ", " ")) })
    }

    #[test]
    fn find_menu_como_o_php() {
        // FindMenuToolTest
        let links = vec![link("Cotação", "Compras > Cotação", "/compras/cotacao"), link("Divergências Cotação", "Compras > Divergências Cotação", "/compras/divergencias"), link("Clientes", "Cadastros > Clientes", "/customers")];
        let a = find_menu_answer(&links, "compras cotacao");
        assert_eq!(a["found"], 2);
        assert_eq!(a["results"][0], json!({ "screen": "Cotação", "path": "Compras > Cotação", "url": "/compras/cotacao" }));
        assert_eq!(find_menu_answer(&links, "COTAÇÃO compras")["found"], 2, "palavras em qualquer ordem, sem acento/caixa");
        let miss = find_menu_answer(&links, "faturamento");
        assert_eq!(miss["found"], 0);
        assert!(miss["note"].as_str().unwrap().contains("instead of guessing"));
        let many: Vec<Value> = (0..70).map(|i| link(&format!("T{i}"), &format!("G > T{i}"), &format!("/t{i}"))).collect();
        let browse = find_menu_answer(&many, "");
        assert_eq!((browse["found"].clone(), browse["truncated"].clone(), browse["total"].clone()), (json!(60), json!(true), json!(70)));
    }

    #[test]
    fn schema_e_argumentos_estruturados() {
        assert_eq!(normalized_parameters(&json!({ "type": "object", "properties": [] }), true)["properties"], json!({}));
        assert_eq!(normalized_parameters(&json!([]), true), json!({ "type": "object", "properties": {} }));
        assert_eq!(normalized_parameters(&json!({ "type": "object", "properties": [] }), false)["properties"], json!([]));
        let params = json!({ "type": "object", "properties": { "ids": { "type": "array" }, "nome": { "type": "string" } } });
        let args = decode_structured(&params, json!({ "ids": "[1,2]", "nome": "[x]" }));
        assert_eq!(args, json!({ "ids": [1, 2], "nome": "[x]" }));
        assert!(AiPreview::new("x").is_empty());
        assert!(!AiPreview::new("x").payload(json!({ "ids": [1] })).is_empty());
        assert_eq!(weekday_name(7, crate::lang::Lang::PtBr), "domingo");
    }
}
