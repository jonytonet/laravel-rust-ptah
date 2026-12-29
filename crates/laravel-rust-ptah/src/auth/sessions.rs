//! As sessoes ativas do perfil (Services/Auth/SessionService do ptah PHP),
//! na tabela `sessions` do driver `database`.
//!
//! O id que vai para a tela e um hash do id da sessao, nao o id: o id da
//! sessao e o proprio cookie, e listar o de outro aparelho entregaria a
//! sessao dele a quem le a resposta. Revogar compara o hash, sempre com o
//! `user_id` de quem esta logado (sem IDOR).

use laravel::auth::Auth;
use laravel::db::{self, Values, col};
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel::time::civil::DateTime;
use laravel::time::tz::TimeZone;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::codes;
use crate::lang::t;
use super::respond::{Outcome, answer, msg};
use super::store::{self, UserRef, db_key, now_unix};
use super::{AuthUser, options};
use crate::row::JsonRow;

fn table() -> String {
    let table = laravel::config().session.table.clone();
    if table.is_empty() { "sessions".into() } else { table }
}

/// O id publico de uma sessao.
pub fn public_id(session_id: &str) -> String {
    let digest = Sha256::digest(session_id.as_bytes());
    digest.iter().take(20).map(|b| format!("{b:02x}")).collect()
}

/// O navegador e o sistema pelo user agent (a mesma tabela do ptah PHP).
pub fn parse_agent(agent: &str) -> (&'static str, &'static str) {
    const BROWSERS: [(&str, &str); 7] = [
        ("Edg", "Edge"),
        ("OPR", "Opera"),
        ("Chrome", "Chrome"),
        ("Firefox", "Firefox"),
        ("Safari", "Safari"),
        ("MSIE", "Internet Explorer"),
        ("Trident", "Internet Explorer"),
    ];
    const PLATFORMS: [(&str, &str); 6] = [
        ("Windows NT", "Windows"),
        ("Macintosh", "macOS"),
        ("Linux", "Linux"),
        ("Android", "Android"),
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
    ];
    let browser = BROWSERS.iter().find(|(k, _)| agent.contains(k)).map_or(t(msg::UNKNOWN), |(_, v)| v);
    let platform = PLATFORMS.iter().find(|(k, _)| agent.contains(k)).map_or(t(msg::UNKNOWN), |(_, v)| v);
    (browser, platform)
}

/// "há 5 minutos" / "5 minutes ago" (o diffForHumans do Carbon), no idioma do ptah.
pub fn human_ago(seconds: u64) -> String {
    crate::lang::ago(crate::lang::current(), seconds)
}

/// `last_activity` em segundos desde 1970: timestamptz, timestamp (UTC) ou numero.
fn unix_of(value: &Value) -> Option<u64> {
    match value {
        Value::Number(n) => n.as_u64(),
        Value::String(text) => text
            .parse::<Timestamp>()
            .ok()
            .or_else(|| text.parse::<DateTime>().ok().and_then(|dt| TimeZone::UTC.to_timestamp(dt).ok()))
            .and_then(|ts| u64::try_from(ts.as_second()).ok()),
        _ => None,
    }
}

async fn rows(account: &UserRef) -> laravel::Result<Vec<Map<String, Value>>> {
    let rows = db::table(table().as_str())
        .select(["id", "ip_address", "user_agent", "last_activity"])
        .filter(col("user_id").eq(db_key(&account.id)))
        .order_by(col("last_activity").desc())
        .get::<JsonRow>()
        .await?;
    Ok(rows.into_iter().map(|JsonRow(row)| row).collect())
}

pub(super) async fn list(account: &UserRef, current: &str) -> laravel::Result<Vec<Value>> {
    if !options().session_protection {
        return Ok(Vec::new());
    }
    let now = now_unix();
    Ok(rows(account)
        .await?
        .into_iter()
        .map(|row| {
            let id = store::text(&row, "id").unwrap_or_default();
            let agent = store::text(&row, "user_agent").unwrap_or_default();
            let (browser, platform) = parse_agent(&agent);
            let ago = row.get("last_activity").and_then(unix_of).map_or(0, |at| now.saturating_sub(at));
            json!({
                "id": public_id(&id),
                "ip_address": store::text(&row, "ip_address").unwrap_or_else(|| t(msg::UNKNOWN).into()),
                "user_agent": agent,
                "browser": browser,
                "platform": platform,
                "last_activity_human": human_ago(ago),
                "is_current": id == current,
            })
        })
        .collect())
}

async fn account_of<U: AuthUser>(auth: &Auth<U>) -> laravel::Result<UserRef> {
    let Some(user) = auth.user().await? else { laravel::abort!(401) };
    UserRef::of::<U>(&user.auth_id())
}

/// O aparelho revogado com "lembrar-me" entraria de novo sozinho: um
/// remember_token novo invalida todos os cookies (o ptah PHP faz o mesmo).
async fn cycle_remember_token(account: &UserRef) -> laravel::Result<()> {
    let row = account.row().await?;
    if row.contains_key("remember_token") {
        account.update(Values::new().set("remember_token", codes::random_string(60)?), &row).await?;
    }
    Ok(())
}

async fn reply(account: &UserRef, current: &str, outcome: Outcome) -> laravel::Result<Response> {
    let sessions = list(account, current).await?;
    let profile = super::profile::payload_of(account).await?;
    Ok(answer(
        outcome.ok(),
        json!({
            "error": outcome.error,
            "errors": Value::Object(outcome.errors.clone()),
            "messages": outcome.messages,
            "profile": profile,
            "sessions": sessions,
        }),
    ))
}

pub async fn index<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Json<Value>> {
    let account = account_of(&auth).await?;
    let current = request.session()?.id();
    Ok(Json(json!({ "data": list(&account, &current).await? })))
}

pub async fn revoke<U: AuthUser>(auth: Auth<U>, Params(session): Params<String>, request: Request) -> laravel::Result<Response> {
    let account = account_of(&auth).await?;
    let current = request.session()?.id();
    let mut outcome = Outcome::default();
    if options().session_protection {
        // A sessao atual nao sai por aqui (o "Sair" e o logout).
        let target = rows(&account)
            .await?
            .into_iter()
            .filter_map(|row| store::text(&row, "id"))
            .find(|id| *id != current && public_id(id) == session);
        if let Some(id) = target {
            db::table(table().as_str())
                .filter(col("id").eq(id) & col("user_id").eq(db_key(&account.id)))
                .delete()
                .await?;
        }
        cycle_remember_token(&account).await?;
        outcome.toast(t(msg::SESSION_REVOKED));
    }
    reply(&account, &current, outcome).await
}

pub async fn revoke_others<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let account = account_of(&auth).await?;
    let current = request.session()?.id();
    let mut outcome = Outcome::default();
    if options().session_protection {
        let count = db::table(table().as_str())
            .filter(col("user_id").eq(db_key(&account.id)) & col("id").ne(current.clone()))
            .delete()
            .await?;
        cycle_remember_token(&account).await?;
        outcome.toast(t(msg::SESSIONS_REVOKED).replace(":count", &count.to_string()));
    }
    reply(&account, &current, outcome).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navegador_e_sistema() {
        let chrome = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
        assert_eq!(parse_agent(chrome), ("Chrome", "Windows"));
        assert_eq!(parse_agent("Mozilla/5.0 (Macintosh) Edg/120"), ("Edge", "macOS"));
        assert_eq!(parse_agent(""), ("Desconhecido", "Desconhecido"));
    }

    #[test]
    fn tempo_humano() {
        assert_eq!(human_ago(0), "há 1 segundo");
        assert_eq!(human_ago(5), "há 5 segundos");
        assert_eq!(human_ago(60), "há 1 minuto");
        assert_eq!(human_ago(7200), "há 2 horas");
        assert_eq!(human_ago(3 * 86400), "há 3 dias");
    }

    #[test]
    fn id_publico_nao_e_o_id() {
        let id = "abcdefghijklmnopqrstuvwxyz0123456789ABCD";
        let public = public_id(id);
        assert_eq!(public.len(), 40);
        assert!(!public.contains(id));
        assert_eq!(public, public_id(id));
        assert_eq!(unix_of(&json!("2026-01-01T00:00:00")), Some(1_767_225_600));
        assert_eq!(unix_of(&json!("2026-01-01T00:00:00Z")), Some(1_767_225_600));
    }
}
