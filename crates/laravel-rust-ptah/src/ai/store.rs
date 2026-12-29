//! As tabelas do modulo (as mesmas do PHP): `ptah_ai_model_configs` (a chave cifrada com o
//! `APP_KEY`, como o cast `encrypted`; soft delete) e `ptah_ai_conversations` (as mensagens em JSON,
//! por usuario). O `AiProviderConfigService` e as consultas do `AiChatService`.

use laravel::crypt;
use laravel::db::{self, Values, col};
use serde_json::{Map, Value, json};

use crate::row::JsonRow;

pub const CONFIGS: &str = "ptah_ai_model_configs";
pub const CONVERSATIONS: &str = "ptah_ai_conversations";

/// Uma configuracao de provedor (`AiModelConfig`).
#[derive(Debug, Clone, Default)]
pub struct ModelConfig {
    pub id: i64,
    pub name: String,
    pub provider: String,
    pub model: String,
    /// Cifrada como no banco; `key()` decifra.
    pub api_key_enc: String,
    pub api_endpoint: String,
    pub max_tokens: i64,
    pub temperature: f64,
    pub system_prompt: String,
    pub notes: Option<String>,
    pub is_active: bool,
    pub is_default: bool,
}

fn text(row: &Map<String, Value>, key: &str) -> String {
    row.get(key).filter(|v| !v.is_null()).map(crate::config::scalar_text).unwrap_or_default()
}

fn flag(row: &Map<String, Value>, key: &str) -> bool {
    match row.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::String(s)) => matches!(s.as_str(), "1" | "t" | "true"),
        _ => false,
    }
}

impl ModelConfig {
    pub fn from_row(row: &Map<String, Value>) -> Self {
        Self {
            id: row.get("id").and_then(Value::as_i64).unwrap_or(0),
            name: text(row, "name"),
            provider: text(row, "provider"),
            model: text(row, "model"),
            api_key_enc: text(row, "api_key"),
            api_endpoint: text(row, "api_endpoint"),
            max_tokens: row.get("max_tokens").and_then(Value::as_i64).unwrap_or(1024),
            temperature: row.get("temperature").map_or(0.7, crate::php::float_of),
            system_prompt: text(row, "system_prompt"),
            notes: row.get("notes").filter(|v| !v.is_null()).map(crate::config::scalar_text),
            is_active: flag(row, "is_active"),
            is_default: flag(row, "is_default"),
        }
    }

    /// A chave decifrada (vazia se nao houver ou se o `APP_KEY` mudou).
    pub fn key(&self) -> String {
        if self.api_key_enc.is_empty() {
            return String::new();
        }
        crypt::decrypt_string(&self.api_key_enc).unwrap_or_default()
    }
}

fn alive() -> db::Builder {
    db::table(CONFIGS).filter(col("deleted_at").is_null())
}

pub async fn find(id: i64) -> laravel::Result<Option<ModelConfig>> {
    Ok(alive().filter(col("id").eq(id)).first::<JsonRow>().await?.map(|JsonRow(r)| ModelConfig::from_row(&r)))
}

/// `findDefault`: a ativa marcada como padrao.
pub async fn find_default() -> laravel::Result<Option<ModelConfig>> {
    Ok(alive().filter(col("is_active").eq(true) & col("is_default").eq(true)).order_by(col("id").asc()).first::<JsonRow>().await?.map(|JsonRow(r)| ModelConfig::from_row(&r)))
}

/// `resolveForTurn`: a escolhida se for uma ativa; senao, a padrao (um id forjado ou velho cai nela).
pub async fn resolve_for_turn(id: Option<i64>) -> laravel::Result<Option<ModelConfig>> {
    if let Some(id) = id
        && let Some(found) = alive().filter(col("id").eq(id) & col("is_active").eq(true)).first::<JsonRow>().await?
    {
        return Ok(Some(ModelConfig::from_row(&found.0)));
    }
    find_default().await
}

/// `hasActiveProvider`.
pub async fn has_active() -> laravel::Result<bool> {
    if !crate::catalog::Catalog::with("", Vec::new()).has_table(CONFIGS).await.unwrap_or(false) {
        return Ok(false);
    }
    Ok(alive().filter(col("is_active").eq(true)).exists().await?)
}

/// `listActive`: o seletor do chat — nunca a chave.
pub async fn list_active() -> laravel::Result<Vec<Value>> {
    let rows = alive().filter(col("is_active").eq(true)).order_by(col("is_default").desc()).order_by(col("name").asc()).get::<JsonRow>().await?;
    Ok(rows
        .iter()
        .map(|JsonRow(r)| {
            let c = ModelConfig::from_row(r);
            json!({ "id": c.id, "name": c.name, "provider": c.provider, "model": c.model, "is_default": c.is_default })
        })
        .collect())
}

/// A pagina da tela de provedores: busca (nome, provedor, modelo), ordem e 20 por pagina.
pub async fn page(search: &str, sort: &str, desc: bool, page: u64) -> laravel::Result<(Vec<ModelConfig>, u64, u64)> {
    let base = || {
        let mut q = alive();
        if !search.is_empty() {
            let like = format!("%{search}%");
            q = q.filter(col("name").like(like.clone()) | col("provider").like(like.clone()) | col("model").like(like));
        }
        q
    };
    let total = base().count().await?;
    let per = 20u64;
    let last = total.div_ceil(per).max(1);
    // Uma pagina depois da ultima (a ultima linha foi excluida) mostra a ultima.
    let page = page.max(1).min(last);
    let column = col(if sort == "name" { "name" } else { "name" });
    let rows = base().order_by(if desc { column.desc() } else { column.asc() }).order_by(col("id").asc()).limit(per).offset((page - 1) * per).get::<JsonRow>().await?;
    Ok((rows.iter().map(|JsonRow(r)| ModelConfig::from_row(r)).collect(), total, page))
}

/// Grava (cria ou atualiza). `is_default` tira a marca das outras. `api_key` None mantem a atual.
pub async fn save(id: Option<i64>, data: &Map<String, Value>, api_key: Option<&str>, user: Option<i64>) -> laravel::Result<i64> {
    let s = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    let opt = |k: &str| {
        let v = s(k);
        db::Value::Text((!v.is_empty()).then(|| v.into()))
    };
    let is_default = data.get("is_default").and_then(Value::as_bool).unwrap_or(false);
    if is_default {
        let mut others = db::table(CONFIGS).filter(col("is_default").eq(true));
        if let Some(id) = id {
            others = others.filter(col("id").ne(id));
        }
        others.update(Values::new().set("is_default", false)).await?;
    }
    let mut values = Values::new()
        .set("name", s("name"))
        .set("provider", s("provider"))
        .set("model", s("model"))
        .set("api_endpoint", opt("api_endpoint"))
        .set("max_tokens", data.get("max_tokens").and_then(Value::as_i64).unwrap_or(1024))
        .set("temperature", data.get("temperature").and_then(Value::as_f64).unwrap_or(0.7))
        .set("system_prompt", opt("system_prompt"))
        .set("notes", opt("notes"))
        .set("is_active", data.get("is_active").and_then(Value::as_bool).unwrap_or(true))
        .set("is_default", is_default)
        .set("updated_by", db::Value::BigInteger(user))
        .set("updated_at", crate::dialect::now());
    if let Some(key) = api_key {
        values = values.set("api_key", crypt::encrypt_string(key)?);
    }
    match id {
        Some(id) => {
            db::table(CONFIGS).filter(col("id").eq(id)).update(values).await?;
            Ok(id)
        }
        None => {
            if api_key.is_none() {
                values = values.set("api_key", crypt::encrypt_string("")?);
            }
            let values = values.set("created_by", db::Value::BigInteger(user)).set("created_at", crate::dialect::now());
            Ok(db::table(CONFIGS).insert_get_id(values, "id").await?)
        }
    }
}

/// Soft delete (o `SoftDeletes` do model PHP).
pub async fn delete(id: i64, user: Option<i64>) -> laravel::Result<bool> {
    let n = alive().filter(col("id").eq(id)).update(Values::new().set("deleted_at", crate::dialect::now()).set("deleted_by", db::Value::BigInteger(user)).set("is_default", false)).await?;
    Ok(n > 0)
}

/// `setDefault`: as outras perdem a marca; um id que nao existe nao deixa o sistema sem padrao.
pub async fn set_default(id: i64) -> laravel::Result<bool> {
    if find(id).await?.is_none() {
        return Ok(false);
    }
    db::table(CONFIGS).filter(col("is_default").eq(true) & col("id").ne(id)).update(Values::new().set("is_default", false)).await?;
    alive().filter(col("id").eq(id)).update(Values::new().set("is_default", true).set("updated_at", crate::dialect::now())).await?;
    Ok(true)
}

// ── Conversas ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct Conversation {
    pub id: i64,
    #[allow(dead_code)]
    pub title: Option<String>,
    pub messages: Vec<Value>,
    pub tokens_used: i64,
}

fn conversation_of(row: &Map<String, Value>) -> Conversation {
    let messages = match row.get("messages") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default(),
        _ => Vec::new(),
    };
    Conversation {
        id: row.get("id").and_then(Value::as_i64).unwrap_or(0),
        title: row.get("title").and_then(Value::as_str).map(str::to_owned),
        messages,
        tokens_used: row.get("tokens_used").and_then(Value::as_i64).unwrap_or(0),
    }
}

/// `loadConversation`: so a do usuario.
pub async fn conversation(id: i64, user: i64) -> laravel::Result<Option<Conversation>> {
    Ok(db::table(CONVERSATIONS).filter(col("id").eq(id) & col("user_id").eq(user)).first::<JsonRow>().await?.map(|JsonRow(r)| conversation_of(&r)))
}

/// `findLatestConversation`: a mais recente com titulo (`latest()` = `created_at`).
pub async fn latest(user: i64) -> laravel::Result<Option<Conversation>> {
    Ok(db::table(CONVERSATIONS)
        .filter(col("user_id").eq(user) & col("title").is_not_null())
        .order_by(col("created_at").desc())
        .order_by(col("id").desc())
        .first::<JsonRow>()
        .await?
        .map(|JsonRow(r)| conversation_of(&r)))
}

/// `getUserConversations`: o painel de historico (id, titulo, "ha 2 horas").
pub async fn list(user: i64, limit: u64) -> laravel::Result<Vec<Value>> {
    let limit = limit as i64;
    let rows: Vec<JsonRow> = (if crate::dialect::mysql() { db::query!(
                "SELECT id, title, TIMESTAMPDIFF(SECOND, updated_at, LOCALTIMESTAMP) AS age, updated_at FROM ptah_ai_conversations \
                WHERE user_id = {user} AND title IS NOT NULL ORDER BY created_at DESC, id DESC LIMIT {limit}"
                ) } else { db::query!(
        "SELECT id, title, CAST(EXTRACT(EPOCH FROM (LOCALTIMESTAMP - updated_at)) AS bigint) AS age, updated_at FROM ptah_ai_conversations \
         WHERE user_id = {user} AND title IS NOT NULL ORDER BY created_at DESC, id DESC LIMIT {limit}"
    ) })
    .select_as::<JsonRow>()
    .await?;
    let lang = crate::lang::current();
    Ok(rows
        .iter()
        .map(|JsonRow(r)| {
            let title = r.get("title").and_then(Value::as_str).filter(|t| !t.is_empty()).map_or_else(|| super::t("ai_widget_untitled"), str::to_owned);
            let date = if r.get("updated_at").is_some_and(|v| !v.is_null()) { crate::lang::ago(lang, r.get("age").and_then(Value::as_i64).unwrap_or(0).max(0) as u64) } else { String::new() };
            json!({ "id": r.get("id").and_then(Value::as_i64).unwrap_or(0), "title": title, "date": date })
        })
        .collect())
}

/// `Str::limit($message, 60)`.
pub fn title_of(message: &str) -> String {
    if message.chars().count() <= 60 {
        return message.to_owned();
    }
    format!("{}...", message.chars().take(60).collect::<String>().trim_end())
}

/// Grava as mensagens de uma conversa (criando-a no primeiro turno que deu certo).
pub async fn persist(id: Option<i64>, user: i64, session: &str, title: &str, messages: &[Value], provider: &str, model: &str, tokens: i64) -> laravel::Result<i64> {
    let base = Values::new()
        .set("messages", db::Value::json(&Value::Array(messages.to_vec())))
        .set("provider_used", provider.to_owned())
        .set("model_used", model.to_owned())
        .set("updated_at", crate::dialect::now());
    match id {
        Some(id) => {
            db::table(CONVERSATIONS).filter(col("id").eq(id)).update(base.set("tokens_used", tokens.max(0))).await?;
            // Uma conversa ainda sem titulo ganha o da primeira mensagem.
            db::table(CONVERSATIONS).filter(col("id").eq(id) & col("title").is_null()).update(Values::new().set("title", title_of(title))).await?;
            Ok(id)
        }
        None => Ok(db::table(CONVERSATIONS)
            .insert_get_id(
                base.set("user_id", user)
                    .set("session_id", session.chars().take(64).collect::<String>())
                    .set("title", title_of(title))
                    .set("tokens_used", tokens.max(0))
                    .set("created_at", crate::dialect::now()),
                "id",
            )
            .await?),
    }
}

/// So as mensagens (a confirmacao de um cartao).
pub async fn save_messages(id: i64, messages: &[Value]) -> laravel::Result<()> {
    db::table(CONVERSATIONS).filter(col("id").eq(id)).update(Values::new().set("messages", db::Value::json(&Value::Array(messages.to_vec()))).set("updated_at", crate::dialect::now())).await?;
    Ok(())
}

/// Os tokens do dia (o orcamento diario).
pub async fn tokens_today(user: i64) -> laravel::Result<i64> {
    let rows: Vec<JsonRow> = (if crate::dialect::mysql() { db::query!("SELECT CAST(COALESCE(SUM(tokens_used), 0) AS signed) AS total FROM ptah_ai_conversations WHERE user_id = {user} AND CAST(updated_at AS date) = CURRENT_DATE") } else { db::query!("SELECT CAST(COALESCE(SUM(tokens_used), 0) AS bigint) AS total FROM ptah_ai_conversations WHERE user_id = {user} AND CAST(updated_at AS date) = CURRENT_DATE") }).select_as::<JsonRow>().await?;
    Ok(rows.first().and_then(|JsonRow(r)| r.get("total").and_then(Value::as_i64)).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titulo_e_linha() {
        assert_eq!(title_of("oi"), "oi");
        let long = "a".repeat(70);
        assert_eq!(title_of(&long), format!("{}...", "a".repeat(60)));
        let mut row = Map::new();
        row.insert("id".into(), json!(3));
        row.insert("temperature".into(), json!("0.70"));
        row.insert("is_active".into(), json!(true));
        row.insert("max_tokens".into(), json!(512));
        let c = ModelConfig::from_row(&row);
        assert_eq!((c.id, c.temperature, c.is_active, c.max_tokens, c.key()), (3, 0.7, true, 512, String::new()));
        let conv = conversation_of(&serde_json::from_value::<Map<String, Value>>(json!({ "id": 1, "messages": "[{\"role\":\"user\",\"content\":\"x\"}]" })).unwrap());
        assert_eq!(conv.messages.len(), 1);
    }
}
