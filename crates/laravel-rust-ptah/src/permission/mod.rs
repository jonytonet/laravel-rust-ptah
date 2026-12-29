//! O modulo de permissoes (RBAC) do ptah PHP: Empresa -> Role (MASTER passa tudo) -> Pagina ->
//! Objeto -> acao (create/read/update/delete).
//!
//! - `ptah::can(&request, "vendas.exportar", "read")` e o `ptah_can()`; `ptah::is_master`,
//!   `ptah::has_role`, `ptah::company_id` os outros helpers.
//! - `ptah::require_permission("vendas.exportar", "read")` e `ptah::require_master` sao os
//!   middlewares `ptah.can` e `ptah.master`.
//! - Uma tela com `permissions.permissionIdentifier` na config tira as permissoes de criar, ler,
//!   editar e excluir do RBAC (alem do `Gate` da tela); `colsPermission` numa coluna a esconde de
//!   quem nao tem `read` na chave (schema, celulas, exportacao, placeholders, cartoes, gravacao).
//! - `PTAH_PERMISSION_DRIVER=gate`: as permissoes da tela e das colunas perguntam ao `Gate` do app
//!   (`PtahServiceProvider::gate`) — `{identifier}.{action}` e a chave da coluna — e nao as tabelas.

pub(crate) mod access;
pub(crate) mod admin;
pub(crate) mod commands;
pub mod engine;
pub(crate) mod service;

use std::sync::{Arc, OnceLock};

use laravel::db::{self, col};
use laravel::http::{Next, middleware};
use laravel::prelude::*;
use serde_json::{Map, Value};

use crate::config::{ScreenConfig, scalar_text};
use crate::gate::{Action, Gate};
use crate::modules;
use crate::screens::Screen;

pub use service::Origin;

static APP_GATE: OnceLock<Arc<dyn Gate>> = OnceLock::new();

/// O `Gate` do app (`PtahServiceProvider::gate`): o driver `gate` e as habilidades sem gate na tela.
pub(crate) fn set_app_gate(gate: Arc<dyn Gate>) {
    let _ = APP_GATE.set(gate);
}

pub(crate) fn app_gate() -> Option<Arc<dyn Gate>> {
    APP_GATE.get().cloned()
}

pub(crate) fn action_name(action: Action) -> &'static str {
    match action {
        Action::Read => "read",
        Action::Create => "create",
        Action::Update => "update",
        Action::Delete => "delete",
    }
}

/// Uma habilidade no `Gate`: o da tela, senao o do app; sem nenhum, nega (como o Laravel).
async fn gate_ability(screen: Option<&Screen>, request: &Request, ability: &str) -> laravel::Result<bool> {
    if let Some(gate) = app_gate() {
        return gate.allows_ability(request, ability).await;
    }
    match screen.and_then(|s| s.gate.clone()) {
        Some(gate) => gate.allows_ability(request, ability).await,
        None => Ok(false),
    }
}

/// `permissions.permissionIdentifier` da config da tela.
pub(crate) async fn identifier(table: &str) -> laravel::Result<Option<String>> {
    let config: Option<Value> = db::table("crud_configs")
        .select(["config"])
        .filter(col("model").eq(table.to_owned()) & col("route").eq(""))
        .first::<Value>()
        .await?;
    Ok(config.as_ref().and_then(identifier_of))
}

/// O mesmo para a config da rota de uma tela (caindo na global, como o runtime le a config).
pub(crate) async fn identifier_for(screen: &Screen) -> laravel::Result<Option<String>> {
    let stored = crate::crud_store::current(&screen.table, &screen.route()).await?;
    Ok(if stored.is_null() { screen.defaults.as_ref().and_then(identifier_of) } else { identifier_of(&stored) })
}

/// A chave do RBAC da config (so `permissionIdentifier`: o legado `identifier` nao gateia, como
/// no runtime do PHP — o `ptah:config:doctor` dele avisa).
pub fn identifier_of(config: &Value) -> Option<String> {
    let raw = match config {
        Value::String(s) => serde_json::from_str::<Value>(s).ok()?,
        other => other.clone(),
    };
    raw.get("permissions")?.get("permissionIdentifier").map(scalar_text).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// A parte do RBAC (ou do driver `gate`) numa acao da tela — `getEffectivePermissions` /
/// `authorizeCrudAction` do PHP: sem o modulo, ou sem `permissionIdentifier`, livre; com a chave
/// e sem usuario, nega.
pub(crate) async fn screen_allows(screen: &Screen, request: &Request, action: Action) -> laravel::Result<bool> {
    let settings = modules::current();
    if !settings.enforced() {
        return Ok(true);
    }
    let Some(key) = identifier_for(screen).await? else { return Ok(true) };
    let user = service::user_of(request).await?;
    if user.is_none() {
        return Ok(false);
    }
    let verb = action_name(action);
    if settings.gate_driver() {
        return gate_ability(Some(screen), request, &settings.ability(&key, verb)).await;
    }
    can_as(request, user, &key, verb, None).await
}

/// Uma habilidade nomeada da config (`actionPermission`, `bulkActions[].permission`,
/// `permissions.create|edit|...`): o `objeto:acao` do ACL do ptah com o modulo ligado vai ao
/// RBAC (como o `rowActionAllowed` do PHP); o resto e um Gate (o da tela, senao o do app).
pub(crate) async fn ability(screen: &Screen, request: &Request, ability: &str) -> laravel::Result<bool> {
    let settings = modules::current();
    if settings.permissions {
        if let Some((key, verb)) = engine::acl_ability(ability) {
            let user = service::user_of(request).await?;
            return Ok(user.is_some() && can_as(request, user, &key, verb, None).await?);
        }
    }
    gate_ability(Some(screen), request, ability).await
}

async fn can_as(request: &Request, user: Option<i64>, key: &str, action: &str, company: Option<i64>) -> laravel::Result<bool> {
    if !modules::current().permissions {
        return Ok(false);
    }
    let company = service::resolve_company(company, Some(request)).await?;
    let origin = Origin { impersonator: crate::impersonation::inside(request, user).map(|by| by.id), ..Origin::of(request) };
    service::check(user, key, action, company, &origin).await
}

// ── Os helpers publicos ─────────────────────────────────────────────────────

/// `ptah_can($key, $action)`: o RBAC para quem esta logado, na empresa ativa (e as globais).
/// Sem o modulo de permissoes, nega (nao ha concessao nenhuma); MASTER passa tudo; uma chave
/// que ninguem cadastrou nega para todo o resto.
pub async fn can(request: &Request, key: &str, action: &str) -> laravel::Result<bool> {
    let user = service::user_of(request).await?;
    can_as(request, user, key, action, None).await
}

/// `ptah_can($key, $action, companyId: $id)`: numa empresa explicita.
pub async fn can_in(request: &Request, key: &str, action: &str, company: i64) -> laravel::Result<bool> {
    let user = service::user_of(request).await?;
    can_as(request, user, key, action, Some(company)).await
}

/// `ptah_is_master()`.
pub async fn is_master(request: &Request) -> laravel::Result<bool> {
    if !modules::current().permissions {
        return Ok(false);
    }
    match service::user_of(request).await? {
        Some(user) => service::is_master(user).await,
        None => Ok(false),
    }
}

/// `ptah_has_role($roles)`: identidade, nao gate — o MASTER nao "tem" todo nome de papel.
pub async fn has_role(request: &Request, roles: &[&str]) -> laravel::Result<bool> {
    if !modules::current().permissions {
        return Ok(false);
    }
    let Some(user) = service::user_of(request).await? else { return Ok(false) };
    let company = service::resolve_company(None, Some(request)).await?;
    let mine = service::role_names(user, company).await?;
    Ok(roles.iter().any(|want| mine.iter().any(|have| engine::role_names_match(want, have))))
}

/// `ptah_permissions()`: o mapa `obj_key -> {create, read, update, delete}` de quem esta logado.
pub async fn permissions(request: &Request) -> laravel::Result<Value> {
    if !modules::current().permissions {
        return Ok(Value::Object(Map::new()));
    }
    let Some(user) = service::user_of(request).await? else { return Ok(Value::Object(Map::new())) };
    let company = service::resolve_company(None, Some(request)).await?;
    Ok(serde_json::to_value(service::permissions(user, company).await?)?)
}

/// `clearCache()`: `None` esquece o cache de todos; `Some(id)`, o de um usuario. As telas de
/// administracao ja fazem isto; chame depois de mexer nas tabelas do RBAC por fora.
pub async fn clear_permission_cache(user: Option<i64>) {
    match user {
        Some(id) => service::bump_user(id).await,
        None => service::bump_global().await,
    }
}

/// `syncRole`: vincula um role ao usuario — global (`companies` vazio) ou em cada empresa. Um
/// role MASTER e sempre global.
pub async fn sync_role(user: i64, role: i64, companies: &[i64]) -> laravel::Result<()> {
    service::sync_role(user, role, companies).await
}

/// `detachRole`: tira o role do usuario numa empresa (ou em todas, com `None`).
pub async fn detach_role(user: i64, role: i64, company: Option<i64>) -> laravel::Result<()> {
    service::detach_role(user, role, company).await
}

/// `getCompaniesForResource`: as empresas onde quem esta logado pode a acao na chave.
pub async fn companies_for_resource(request: &Request, key: &str, action: &str) -> laravel::Result<Vec<i64>> {
    match service::user_of(request).await? {
        Some(user) if modules::current().permissions => service::companies_for_resource(user, key, action).await,
        _ => Ok(Vec::new()),
    }
}

/// `ptah_can_manage_structure()`: empresas (e menu) — com o modulo de permissoes, so MASTER;
/// sem, `PTAH_STRUCTURE_EDITOR` (fechado por padrao).
pub async fn can_manage_structure(request: &Request) -> laravel::Result<bool> {
    let settings = modules::current();
    if settings.permissions {
        return is_master(request).await;
    }
    Ok(settings.structure_editor)
}

/// `ptah_can_manage_config()`: o editor do CrudConfig — MASTER ou `read` em `crud.config` com o
/// modulo; sem ele, `PTAH_CONFIG_EDITOR` (fechado por padrao).
pub async fn can_manage_config(request: &Request) -> laravel::Result<bool> {
    let settings = modules::current();
    if settings.permissions {
        return Ok(is_master(request).await? || can(request, "crud.config", "read").await?);
    }
    Ok(settings.config_editor)
}

fn forbidden(request: &Request, key: Option<(&str, &str)>) -> laravel::Result<Response> {
    let message = crate::lang::t("permission_denied").to_owned();
    if request.wants_json() {
        let mut body = serde_json::json!({ "message": message, "error": "permission_denied" });
        if let Some((key, action)) = key {
            body["key"] = Value::String(key.to_owned());
            body["action"] = Value::String(action.to_owned());
        }
        return Ok((StatusCode::FORBIDDEN, Json(body)).into_response());
    }
    laravel::abort!(403)
}

/// O middleware `ptah.can:{obj_key},{acao}` do PHP: `route.get(..).middleware(ptah::require_permission("vendas.exportar".into(), "read".into()))`.
/// Recusa com 403 (JSON com `error: permission_denied`, `key` e `action` para quem pede JSON).
#[middleware]
pub async fn require_permission(request: Request, next: Next, key: String, action: String) -> laravel::Result<Response> {
    let action = if action.trim().is_empty() { "read".to_owned() } else { action };
    if !can(&request, &key, &action).await? {
        return forbidden(&request, Some((&key, &action)));
    }
    Ok(next.run(request).await)
}

/// O middleware `ptah.master`: so quem tem um papel MASTER ativo.
#[middleware]
pub async fn require_master(request: Request, next: Next) -> laravel::Result<Response> {
    if !is_master(&request).await? {
        return forbidden(&request, None);
    }
    Ok(next.run(request).await)
}

/// A config da tela para este pedido, sem as colunas que esta pessoa nao le.
pub(crate) async fn screen_config(screen: &Screen, request: &Request) -> laravel::Result<Option<ScreenConfig>> {
    let Some(mut cfg) = crate::config::load(screen).await? else { return Ok(None) };
    if modules::current().enforced() {
        let user = service::user_of(request).await?;
        let company = service::resolve_company(None, Some(request)).await?;
        let denied = denied_columns(&cfg, screen, Some(request), user, company).await?;
        apply_denied(&mut cfg, denied);
    }
    Ok(Some(cfg))
}

/// O mesmo fora de um pedido (o worker da exportacao): o dono e a empresa gravados no pedido.
pub(crate) async fn owner_config(screen: &Screen, user: Option<i64>, company: Option<i64>) -> laravel::Result<Option<ScreenConfig>> {
    let Some(mut cfg) = crate::config::load(screen).await? else { return Ok(None) };
    if modules::current().enforced() {
        let denied = denied_columns(&cfg, screen, None, user, company).await?;
        apply_denied(&mut cfg, denied);
    }
    Ok(Some(cfg))
}

// ── Permissao por coluna (ColumnPermissionService) ──────────────────────────

/// A chave `colsPermission` de uma coluna crua (vazia, ausente ou nao texto: publica).
fn column_key(col: &Value) -> String {
    col.get("colsPermission").and_then(Value::as_str).map(str::trim).unwrap_or_default().to_owned()
}

/// Os campos (`colsNomeFisico`) que esta pessoa nao pode ler. Sem o modulo (driver `ptah`)
/// nada muda; o MASTER le tudo (mesmo uma chave nunca cadastrada); o visitante segue o
/// `allow_guest`; os outros leem o mapa uma vez (sem auditoria por coluna).
pub(crate) async fn denied_columns(cfg: &ScreenConfig, screen: &Screen, request: Option<&Request>, user: Option<i64>, company: Option<i64>) -> laravel::Result<Vec<String>> {
    let settings = modules::current();
    if !settings.enforced() {
        return Ok(Vec::new());
    }
    let cols: Vec<Value> = cfg.raw.get("cols").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut keys: Vec<String> = cols.iter().map(column_key).filter(|k| !k.is_empty()).collect();
    keys.dedup();
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let mut granted: Vec<(String, bool)> = Vec::new();
    if settings.gate_driver() {
        for key in &keys {
            // Sem pedido (o worker da exportacao) nao ha quem perguntar ao Gate: nega.
            let ok = match request {
                Some(request) => gate_ability(Some(screen), request, key).await?,
                None => false,
            };
            granted.push((key.clone(), ok));
        }
    } else {
        match user {
            None => granted.extend(keys.iter().map(|k| (k.clone(), settings.allow_guest))),
            Some(user) if service::is_master(user).await? => granted.extend(keys.iter().map(|k| (k.clone(), true))),
            Some(user) => {
                let bare = service::permissions(user, company).await?;
                let mut qualified = None;
                for key in &keys {
                    let ok = if bare.contains_key(key) || !key.contains(engine::KEY_QUALIFIER) {
                        engine::decide(&bare, || None, key, "read")
                    } else {
                        if qualified.is_none() {
                            qualified = Some(service::qualified(user, company).await?);
                        }
                        engine::decide(&bare, || qualified.clone(), key, "read")
                    };
                    granted.push((key.clone(), ok));
                }
            }
        }
    }
    Ok(cols
        .iter()
        .filter(|c| {
            let key = column_key(c);
            !key.is_empty() && !granted.iter().any(|(k, ok)| *k == key && *ok)
        })
        .filter_map(|c| c.get("colsNomeFisico").map(scalar_text).filter(|f| !f.is_empty()))
        .collect())
}

/// `applyColumnPermissions`: tira as colunas negadas da config e de toda parte que tira a propria
/// lista de campos dela (totalizadores, estilos condicionais, customFilters, groupBy/groupBreak).
pub fn apply_denied(cfg: &mut ScreenConfig, denied: Vec<String>) {
    if denied.is_empty() {
        cfg.denied = denied;
        return;
    }
    cfg.cols.retain(|c| !denied.contains(&c.field));
    let is_denied = |v: Option<&Value>| v.map(scalar_text).is_some_and(|f| denied.contains(&f));
    if let Some(raw) = cfg.raw.as_object_mut() {
        if let Some(Value::Array(cols)) = raw.get_mut("cols") {
            cols.retain(|c| !is_denied(c.get("colsNomeFisico")));
        }
        if let Some(Value::Array(items)) = raw.get_mut("totalizadores").and_then(|t| t.get_mut("columns")) {
            items.retain(|t| !is_denied(t.get("field")));
        }
        for key in ["contitionStyles", "conditionStyles"] {
            if let Some(Value::Array(rules)) = raw.get_mut(key) {
                rules.retain(|rule| {
                    let field = ["field", "colsNomeFisico", "styleField"].iter().map(|k| rule.get(*k).map(scalar_text).unwrap_or_default()).find(|f| !f.is_empty());
                    !field.is_some_and(|f| denied.contains(&f))
                });
            }
        }
        if let Some(Value::Array(filters)) = raw.get_mut("customFilters") {
            filters.retain(|cf| !is_denied(cf.get("field")) && !is_denied(cf.get("colRelation")));
        }
        for key in ["groupBy", "groupBreak"] {
            if is_denied(raw.get(key)) {
                raw.insert(key.to_owned(), Value::Null);
            }
        }
    }
    cfg.denied = denied;
}

/// Uma linha sem os atributos negados: placeholders (`%campo%`, `{{campo}}`), links e estilos
/// nunca veem o valor de uma coluna negada.
pub fn strip_denied(row: &mut Map<String, Value>, denied: &[String]) {
    for field in denied {
        row.remove(field);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cfg(stored: Value) -> ScreenConfig {
        let screen = Screen::new("contracts", "contracts");
        let columns: Vec<(String, String, String)> =
            ["id", "title", "valor", "status"].iter().map(|c| ((*c).to_owned(), "text".to_owned(), "YES".to_owned())).collect();
        crate::config::build(&screen, &columns, stored)
    }

    #[test]
    fn identificador_so_permission_identifier() {
        assert_eq!(identifier_of(&json!({"permissions": {"permissionIdentifier": " contratos "}})).as_deref(), Some("contratos"));
        assert_eq!(identifier_of(&json!({"permissions": {"identifier": "legado"}})), None, "o legado nao gateia");
        assert_eq!(identifier_of(&json!("{\"permissions\":{\"permissionIdentifier\":\"x\"}}")).as_deref(), Some("x"));
        assert_eq!(identifier_of(&json!({"permissions": {"permissionIdentifier": ""}})), None);
    }

    #[test]
    fn coluna_negada_some_de_tudo() {
        let mut c = cfg(json!({
            "cols": [
                {"colsNomeFisico": "title", "colsTipo": "text"},
                {"colsNomeFisico": "valor", "colsTipo": "number", "colsPermission": "contratos.valor"},
                {"colsNomeFisico": "status", "colsTipo": "select"}
            ],
            "totalizadores": {"enabled": true, "columns": [{"field": "valor", "aggregate": "sum"}, {"field": "id", "aggregate": "count"}]},
            "contitionStyles": [{"field": "valor", "condition": ">", "value": 1, "style": "x"}, {"styleField": "status", "condition": "==", "value": "a", "style": "y"}],
            "customFilters": [{"field": "valor"}, {"field": "status"}],
            "groupBreak": "valor",
            "groupBy": "status"
        }));
        apply_denied(&mut c, vec!["valor".into()]);
        assert!(c.find("valor").is_none());
        assert_eq!(c.denied, ["valor"]);
        assert_eq!(c.raw["totalizadores"]["columns"].as_array().unwrap().len(), 1);
        assert_eq!(c.raw["contitionStyles"].as_array().unwrap().len(), 1);
        assert_eq!(c.raw["customFilters"].as_array().unwrap().len(), 1);
        assert!(c.raw["groupBreak"].is_null());
        assert_eq!(c.raw["groupBy"], json!("status"));
        assert_eq!(c.raw["cols"].as_array().unwrap().len(), 2);
        let mut row = json!({"id": 1, "valor": "10.00", "title": "a"}).as_object().unwrap().clone();
        strip_denied(&mut row, &c.denied);
        assert!(!row.contains_key("valor") && row.contains_key("title"));
    }

    #[test]
    fn sem_negadas_nada_muda() {
        let mut c = cfg(json!({"cols": [{"colsNomeFisico": "title"}], "groupBy": "title"}));
        let before = c.raw.clone();
        apply_denied(&mut c, Vec::new());
        assert_eq!(c.raw, before);
        assert_eq!(column_key(&json!({"colsPermission": "  "})), "", "vazio e publico");
        assert_eq!(column_key(&json!({"colsPermission": 5})), "", "nao texto e publico");
    }
}
