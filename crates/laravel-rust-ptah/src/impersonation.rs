//! Entrar como outro usuario, para ver o que a pessoa ve e ajudar (`Ptah\Support\Impersonation`).
//!
//! Desligado por padrao (`PTAH_IMPERSONATION`). Um MASTER, ou quem tem `read` no objeto
//! `ptah.impersonate`, entra pela tela de usuarios: nunca como um MASTER, nunca como si mesmo,
//! nunca de dentro de outra conta, e sempre com um motivo. O inicio e o fim vao para
//! `ptah_permission_audits` mesmo com a auditoria desligada, e o historico dos registros guarda as
//! duas pessoas. A sessao e o unico estado: quem esta ali de verdade e a empresa para onde voltar.
//!
//! O login do framework emite `LoggedIn` nas duas idas; quem grava o "ultimo acesso" pergunta antes
//! ao `ptah::impersonator`.

use laravel::auth::Auth;
use laravel::db::{self, col};
use laravel::http::{Next, middleware};
use laravel::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::admin;
use crate::auth::AuthUser;
use crate::auth::store;
use crate::lang::{t, tr};
use crate::modules;
use crate::permission::service::{self, Origin};
use crate::row::JsonRow;

const SESSION: &str = "ptah.impersonation";
const OBJECT: &str = "ptah.impersonate";
pub(crate) const URL: &str = "/ptah-impersonation";
const STOP_URL: &str = "/ptah-impersonation/stop";
/// A chave da segunda pessoa nas `changes` do historico: `[id, nome]`.
pub(crate) const HISTORY_KEY: &str = "@by";
const REASON_MAX: usize = 500;

/// Quem esta ali de verdade, enquanto alguem esta dentro da conta de outra pessoa.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Impersonator {
    pub id: i64,
    pub name: String,
    /// A pessoa de quem e a conta.
    pub user_id: i64,
    pub user_name: String,
    /// A empresa ativa para onde voltar.
    pub company: Option<i64>,
}

/// O estado da sessao para este usuario: so enquanto a sessao ainda e da conta em que se entrou.
pub(crate) fn inside(request: &Request, user: Option<i64>) -> Option<Impersonator> {
    let state: Impersonator = request.session().ok()?.get(SESSION)?;
    (user == Some(state.user_id)).then_some(state)
}

/// Quem esta por tras deste pedido, ou `None`.
pub async fn impersonator(request: &Request) -> laravel::Result<Option<Impersonator>> {
    Ok(inside(request, service::user_of(request).await?))
}

/// Pode entrar como outra pessoa: um MASTER, ou quem tem `read` em `ptah.impersonate`.
pub(crate) async fn allowed(request: &Request) -> laravel::Result<bool> {
    let settings = modules::current();
    if !settings.impersonation || !settings.permissions || impersonator(request).await?.is_some() {
        return Ok(false);
    }
    Ok(crate::permission::is_master(request).await? || crate::permission::can(request, OBJECT, "read").await?)
}

/// Esta conta pode ser usada: nunca a propria, nunca a de um MASTER.
pub(crate) async fn may_enter(me: Option<i64>, user: i64) -> laravel::Result<bool> {
    Ok(me.is_some() && me != Some(user) && !service::is_master(user).await?)
}

async fn person(id: i64) -> laravel::Result<Option<Map<String, Value>>> {
    let (table, key) = store::users_table();
    Ok(db::table(table).filter(col(key).eq(id)).first::<JsonRow>().await?.map(|JsonRow(row)| row))
}

fn refused(message: &str) -> Response {
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "message": message, "errors": { "reason": [message] } }))).into_response()
}

fn go(url: &str) -> Response {
    Json(json!({ "ok": true, "redirect": url })).into_response()
}

/// `POST /ptah-impersonation {user_id, reason}`.
pub async fn start<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    if !allowed(&request).await? {
        return Err(laravel::abort_with(403, t("permission_denied")));
    }
    let body = admin::body(&request);
    let id = admin::integer(&body, "user_id");
    let Some(target) = person(id).await? else { laravel::abort!(404) };
    let reason = admin::text(&body, "reason").trim().to_owned();
    if reason.is_empty() || reason.chars().count() > REASON_MAX {
        return Ok(refused(&tr("impersonate_reason_required", &[("max", &REASON_MAX.to_string())])));
    }
    let Some(me) = service::user_of(&request).await? else { laravel::abort!(401) };
    let name = |row: &Map<String, Value>| store::text(row, "name").unwrap_or_default();
    let state = Impersonator {
        id: me,
        name: person(me).await?.as_ref().map(name).unwrap_or_default(),
        user_id: id,
        user_name: name(&target),
        company: crate::company::session_company(&request),
    };
    if !may_enter(Some(me), id).await? {
        record(&request, &state, "impersonate_start", Some(&reason), "denied").await?;
        return Ok(refused(t("impersonate_refused")));
    }
    let Some(user) = find::<U>(id).await? else { laravel::abort!(404) };
    record(&request, &state, "impersonate_start", Some(&reason), "granted").await?;
    leave_behind(&request)?;
    // Antes do login: quem ouve o `LoggedIn` consegue distinguir.
    request.session()?.put(SESSION, &state);
    auth.login(&user).await?;
    Ok(go(&crate::auth::options().home))
}

/// `POST /ptah-impersonation/stop`: volta para a propria conta; se ela nao existe mais, ninguem fica
/// logado.
pub async fn stop<U: AuthUser>(auth: Auth<U>, request: Request) -> laravel::Result<Response> {
    let mut me = service::user_of(&request).await?;
    if let Some(state) = end(&request).await? {
        let Some(user) = find::<U>(state.id).await? else {
            auth.logout_current_device().await?;
            return Ok(go("/login"));
        };
        leave_behind(&request)?;
        auth.login(&user).await?;
        if let Some(company) = state.company {
            request.session()?.put(&modules::current().company_session_key, company);
        }
        me = Some(state.id);
    }
    let master = match me {
        Some(id) => service::is_master(id).await?,
        None => false,
    };
    Ok(go(if master { "/ptah-users-acl" } else { &crate::auth::options().home }))
}

async fn find<U: AuthUser>(id: i64) -> laravel::Result<Option<U>> {
    let typed: U::Id = serde_json::from_value(json!(id))?;
    U::find_by_id(&typed).await
}

/// O que e da pessoa de antes nao vem junto.
fn leave_behind(request: &Request) -> laravel::Result<()> {
    let session = request.session()?;
    let company = modules::current().company_session_key;
    for key in [SESSION, company.as_str(), "url.intended", store::PENDING, store::NOTICE, store::PENDING_TOTP] {
        session.forget(key);
    }
    Ok(())
}

/// Fecha a auditoria, tambem quando a pessoa sai (logout) de dentro da outra conta.
async fn end(request: &Request) -> laravel::Result<Option<Impersonator>> {
    let state = impersonator(request).await?;
    if let Some(state) = &state {
        record(request, state, "impersonate_stop", None, "granted").await?;
        request.session()?.forget(SESSION);
    }
    Ok(state)
}

/// Sair. De dentro de outra conta, so deste navegador: o logout completo tambem derruba o
/// "lembrar-me" da dona da conta nos aparelhos dela.
pub(crate) async fn sign_out<U: AuthUser>(auth: &Auth<U>, request: &Request) -> laravel::Result<()> {
    match end(request).await? {
        Some(_) => auth.logout_current_device().await,
        None => auth.logout().await,
    }
}

/// Nao e opcional: sem esta linha ninguem entra.
async fn record(request: &Request, state: &Impersonator, action: &str, reason: Option<&str>, result: &str) -> laravel::Result<()> {
    let company = crate::company::current(request).await?;
    let mut about = json!({ "user_id": state.user_id, "user_name": state.user_name });
    if let Some(reason) = reason {
        about["reason"] = json!(reason);
    }
    service::insert_audit(state.id, company, OBJECT, action, result, &Origin::of(request), &about).await
}

/// O que a tela de auditoria diz de uma destas entradas: `Maria (#5): o motivo`.
pub(crate) fn detail(row: &Map<String, Value>) -> Option<String> {
    if row.get("resource_key").and_then(Value::as_str) != Some(OBJECT) {
        return None;
    }
    let about = match row.get("context")? {
        Value::String(text) => serde_json::from_str(text).ok()?,
        other => other.clone(),
    };
    let user = about.get("user_id").filter(|id| !id.is_null())?;
    let name = format!("{} (#{})", about.get("user_name").and_then(Value::as_str).unwrap_or_default(), crate::config::scalar_text(user));
    let name = name.trim();
    Some(match about.get("reason").and_then(Value::as_str) {
        Some(reason) => format!("{name}: {reason}"),
        None => name.to_owned(),
    })
}

/// A segunda pessoa de uma entrada do historico: ` (por Admin)`; vazio sem ela.
pub(crate) fn by_whom(changes: &Map<String, Value>) -> String {
    let Some(pair) = changes.get(HISTORY_KEY).and_then(Value::as_array).filter(|p| p.len() > 1) else { return String::new() };
    let name = pair[1].as_str().filter(|n| !n.is_empty()).map_or_else(|| format!("#{}", crate::config::scalar_text(&pair[0])), str::to_owned);
    format!(" {}", tr("history_by", &[("name", &name)]))
}

/// O que `GET /ptah/api/me` diz enquanto alguem esta dentro desta conta: a barra com a volta.
pub(crate) fn bar(state: &Impersonator) -> Value {
    json!({ "by": state.name, "url": STOP_URL })
}

/// Tranca as mudancas do perfil enquanto alguem esta dentro da conta.
#[middleware]
pub(crate) async fn own_profile(request: Request, next: Next) -> laravel::Result<Response> {
    let user = service::user_of(&request).await?;
    let (Some(id), Some(_)) = (user, inside(&request, user)) else { return Ok(next.run(request).await) };
    crate::auth::locked_profile(&request, id, t("impersonate_locked")).await
}

/// O middleware `ptah.own-account`: recusa uma rota enquanto alguem esta dentro da conta de outra
/// pessoa. Para as paginas sensiveis do app (tokens de API, pagamentos); o perfil do ptah ja e
/// trancado.
#[middleware]
pub async fn require_own_account(request: Request, next: Next) -> laravel::Result<Response> {
    if impersonator(&request).await?.is_none() {
        return Ok(next.run(request).await);
    }
    let message = t("impersonate_locked");
    if request.wants_json() {
        return Ok((StatusCode::FORBIDDEN, Json(json!({ "message": message, "error": "impersonating" }))).into_response());
    }
    Err(laravel::abort_with(403, message))
}

pub(crate) fn routes<U: AuthUser>(route: &mut Router) {
    route.post(URL, start::<U>);
    route.post(STOP_URL, stop::<U>);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn a_auditoria_diz_em_quem_e_por_que() {
        let entry = |context: Value| row(json!({ "resource_key": OBJECT, "context": context }));
        assert_eq!(detail(&entry(json!({ "user_id": 5, "user_name": "Maria", "reason": "chamado 42" }))).as_deref(), Some("Maria (#5): chamado 42"));
        assert_eq!(detail(&entry(json!("{\"user_id\":5,\"user_name\":\"Maria\"}"))).as_deref(), Some("Maria (#5)"));
        assert_eq!(detail(&entry(json!({ "user_id": 5, "user_name": "" }))).as_deref(), Some("(#5)"));
        assert_eq!(detail(&row(json!({ "resource_key": "orders", "context": { "user_id": 5 } }))), None);
    }

    #[test]
    fn o_historico_mostra_as_duas_pessoas() {
        assert_eq!(by_whom(&row(json!({ "@by": [9, "Admin"] }))), format!(" {}", tr("history_by", &[("name", "Admin")])));
        assert_eq!(by_whom(&row(json!({ "@by": [9, ""] }))), format!(" {}", tr("history_by", &[("name", "#9")])));
        assert_eq!(by_whom(&row(json!({ "name": ["a", "b"] }))), "");
    }
}
