//! O PermissionService do ptah PHP sobre as tabelas do RBAC: MASTER (global, passa tudo), o
//! mapa de permissoes do usuario no escopo de empresa (as concessoes da empresa ativa mais as
//! globais), o mapa qualificado, a auditoria, e o cache por geracao com o memo do pedido.
//!
//! Cache: toda chave leva a geracao global e a do usuario (`ptah_perm_gver`,
//! `ptah_perm_uver:{id}`, as mesmas do PHP). Mudar um papel, uma permissao, uma pagina ou um
//! objeto sobe a global; mudar os papeis de um usuario sobe a dele — a chave antiga fica
//! inalcancavel na hora, em qualquer driver de cache. O memo do pedido (`request_memo`) evita
//! reler o mesmo mapa duas vezes numa requisicao; ele e esvaziado quando esta requisicao sobe
//! uma geracao (uma revogacao no meio do pedido vale na proxima checagem).

use laravel::cache;
use laravel::db;
use laravel::prelude::*;
use laravel::time::ToSpan;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::engine::{self, Flags, Grant, PermissionMap};
use crate::modules;
use crate::request_memo;
use crate::row::JsonRow;

const GLOBAL_VERSION: &str = "ptah_perm_gver";

// ── Quem pede ───────────────────────────────────────────────────────────────

/// O id inteiro do usuario (as colunas `user_id` do RBAC sao bigint, como no PHP).
pub(crate) fn int_id(user: Option<&Value>) -> Option<i64> {
    match user? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// O id de quem esta logado neste pedido.
pub(crate) async fn user_of(request: &Request) -> laravel::Result<Option<i64>> {
    Ok(int_id(crate::shell::user_id(request).await?.as_ref()))
}

/// `resolveCompanyId`: a empresa explicita; sem ela, a da sessao (com `multi_company`). None so
/// conta os papeis globais.
pub(crate) async fn resolve_company(explicit: Option<i64>, request: Option<&Request>) -> laravel::Result<Option<i64>> {
    if explicit.is_some() {
        return Ok(explicit);
    }
    if !modules::current().multi_company {
        return Ok(None);
    }
    match request {
        Some(request) => crate::company::current(request).await,
        None => Ok(None),
    }
}

// ── O memo do pedido ────────────────────────────────────────────────────────

/// O prefixo das chaves do RBAC em `request_memo`.
const MEMO: &str = "rbac:";

async fn memo_get<T: Clone + 'static>(key: &str) -> Option<T> {
    request_memo::get(&format!("{MEMO}{key}")).await
}

async fn memo_put<T: Send + Sync + 'static>(key: &str, value: T) {
    request_memo::put(&format!("{MEMO}{key}"), value).await;
}

async fn memo_clear() {
    request_memo::forget(MEMO).await;
}

// ── Cache por geracao ───────────────────────────────────────────────────────

fn user_version_key(user: i64) -> String {
    format!("ptah_perm_uver:{user}")
}

/// Uma geracao (1 quando nunca subiu, ou sem cache).
async fn version(key: &str) -> i64 {
    let memo = format!("v:{key}");
    if let Some(v) = memo_get::<i64>(&memo).await {
        return v;
    }
    let value = if modules::current().cache { cache::get::<i64>(key).await.ok().flatten().unwrap_or(1) } else { 1 };
    memo_put(&memo, value).await;
    value
}

/// Sobe uma geracao: tudo o que foi guardado com a anterior fica inalcancavel.
async fn bump(key: &str) {
    let next = match cache::increment(key, 1).await {
        Ok(Some(v)) => v,
        Ok(None) => {
            // Como o `Cache::forever(1)` + `increment` do PHP: a primeira subida vira 2.
            if let Err(error) = cache::put(key, 2_i64, 3650.days()).await {
                tracing::warn!(%error, "ptah: could not bump the generation of the permission cache");
            }
            2
        }
        Err(error) => {
            tracing::warn!(%error, "ptah: could not bump the generation of the permission cache");
            return memo_clear().await;
        }
    };
    memo_clear().await;
    memo_put(&format!("v:{key}"), next).await;
}

/// `clearCache(null)`: todos os usuarios (mudou um papel, uma permissao, uma pagina, um objeto).
pub async fn bump_global() {
    bump(GLOBAL_VERSION).await;
}

/// `clearCache($user)`: so este usuario (os papeis dele mudaram, ou a empresa ativa).
pub async fn bump_user(user: i64) {
    bump(&user_version_key(user)).await;
}

async fn cache_key(kind: &str, user: i64, company: Option<i64>) -> String {
    let g = version(GLOBAL_VERSION).await;
    let u = version(&user_version_key(user)).await;
    format!("ptah_{kind}:g{g}:u{u}:{user}:{}:", company.map(|c| c.to_string()).unwrap_or_default())
}

/// O valor do memo, senao o do cache, senao o calculado (e guardado nos dois).
async fn remember<T, F>(key: &str, compute: F) -> laravel::Result<T>
where
    T: Serialize + DeserializeOwned + Clone + Send + Sync + 'static,
    F: AsyncFnOnce() -> laravel::Result<T>,
{
    if let Some(found) = memo_get::<T>(key).await {
        return Ok(found);
    }
    let settings = modules::current();
    if settings.cache {
        if let Ok(Some(found)) = cache::get::<T>(key).await {
            memo_put(key, found.clone()).await;
            return Ok(found);
        }
    }
    let value = compute().await?;
    if settings.cache {
        if let Err(error) = cache::put(key, &value, settings.cache_ttl.max(1).seconds()).await {
            tracing::debug!(%error, "ptah: permission cache unavailable");
        }
    }
    memo_put(key, value.clone()).await;
    Ok(value)
}

// ── As consultas ────────────────────────────────────────────────────────────

/// MASTER e global por definicao: um papel MASTER ativo em qualquer empresa (ou nenhuma).
async fn query_is_master(user: i64) -> laravel::Result<bool> {
    let found = db::query!(
        "SELECT 1 AS hit FROM ptah_user_roles ur JOIN ptah_roles r ON r.id = ur.role_id \
         WHERE ur.user_id = {user} AND ur.is_active = true AND ur.deleted_at IS NULL \
         AND r.is_master = true AND r.is_active = true AND r.deleted_at IS NULL LIMIT 1"
    )
    .select_as::<JsonRow>()
    .await?;
    Ok(!found.is_empty())
}

/// As linhas que concedem algo a este usuario neste escopo (`grantRowsFor`): papel ativo do
/// usuario (o vinculo ativo, sem lixeira), permissao sem lixeira, objeto ativo, pagina ativa.
/// Com empresa: os vinculos dela mais os globais; sem: so os globais (`scopeForCompany`).
async fn grant_rows(user: i64, company: Option<i64>) -> laravel::Result<Vec<Grant>> {
    let rows = match company {
        Some(company) => db::query!(
            "SELECT po.obj_key, po.section, p.slug, rp.can_create, rp.can_read, rp.can_update, rp.can_delete \
             FROM ptah_user_roles ur \
             JOIN ptah_roles r ON r.id = ur.role_id AND r.is_active = true AND r.deleted_at IS NULL \
             JOIN ptah_role_permissions rp ON rp.role_id = r.id AND rp.deleted_at IS NULL \
             JOIN ptah_page_objects po ON po.id = rp.page_object_id AND po.is_active = true \
             JOIN ptah_pages p ON p.id = po.page_id AND p.is_active = true \
             WHERE ur.user_id = {user} AND ur.is_active = true AND ur.deleted_at IS NULL \
             AND (ur.company_id = {company} OR ur.company_id IS NULL)"
        )
        .select_as::<JsonRow>()
        .await?,
        None => db::query!(
            "SELECT po.obj_key, po.section, p.slug, rp.can_create, rp.can_read, rp.can_update, rp.can_delete \
             FROM ptah_user_roles ur \
             JOIN ptah_roles r ON r.id = ur.role_id AND r.is_active = true AND r.deleted_at IS NULL \
             JOIN ptah_role_permissions rp ON rp.role_id = r.id AND rp.deleted_at IS NULL \
             JOIN ptah_page_objects po ON po.id = rp.page_object_id AND po.is_active = true \
             JOIN ptah_pages p ON p.id = po.page_id AND p.is_active = true \
             WHERE ur.user_id = {user} AND ur.is_active = true AND ur.deleted_at IS NULL AND ur.company_id IS NULL"
        )
        .select_as::<JsonRow>()
        .await?,
    };
    Ok(rows.into_iter().map(|JsonRow(r)| grant_of(&r)).collect())
}

fn text(row: &Map<String, Value>, key: &str) -> String {
    match row.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn flag(row: &Map<String, Value>, key: &str) -> bool {
    match row.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        _ => false,
    }
}

fn grant_of(row: &Map<String, Value>) -> Grant {
    Grant {
        obj_key: text(row, "obj_key"),
        section: text(row, "section"),
        page_slug: text(row, "slug"),
        flags: Flags { create: flag(row, "can_create"), read: flag(row, "can_read"), update: flag(row, "can_update"), delete: flag(row, "can_delete") },
    }
}

/// Todo objeto ativo numa pagina ativa (o mapa do MASTER e a lista das chaves conhecidas).
async fn active_objects() -> laravel::Result<Vec<Grant>> {
    let rows = db::query!(
        "SELECT po.obj_key, po.section, p.slug FROM ptah_page_objects po \
         JOIN ptah_pages p ON p.id = po.page_id AND p.is_active = true WHERE po.is_active = true"
    )
    .select_as::<JsonRow>()
    .await?;
    Ok(rows.into_iter().map(|JsonRow(r)| grant_of(&r)).collect())
}

// ── O contrato ──────────────────────────────────────────────────────────────

/// `isMaster` (por id, em cache).
pub async fn is_master(user: i64) -> laravel::Result<bool> {
    let key = cache_key("is_master", user, None).await;
    remember(&key, async || query_is_master(user).await).await
}

async fn master_maps() -> laravel::Result<(PermissionMap, PermissionMap)> {
    let g = version(GLOBAL_VERSION).await;
    remember(&format!("ptah_master_maps:g{g}"), async || Ok(engine::master_maps(&active_objects().await?))).await
}

/// `getPermissions`: o mapa `obj_key -> flags` no escopo (MASTER: todo objeto ativo, tudo liberado).
pub async fn permissions(user: i64, company: Option<i64>) -> laravel::Result<PermissionMap> {
    if is_master(user).await? {
        return Ok(master_maps().await?.0);
    }
    let key = cache_key("perms_map", user, company).await;
    remember(&key, async || Ok(engine::bare_map(&grant_rows(user, company).await?))).await
}

/// `getQualifiedPermissions`: o mesmo, por `pagina::obj_key` e `pagina::secao::obj_key`.
pub async fn qualified(user: i64, company: Option<i64>) -> laravel::Result<PermissionMap> {
    if is_master(user).await? {
        return Ok(master_maps().await?.1);
    }
    let key = cache_key("perms_qmap", user, company).await;
    remember(&key, async || Ok(engine::qualified_map(&grant_rows(user, company).await?))).await
}

/// `isKnownKey`: a chave (simples ou qualificada) nomeia um objeto ativo.
pub async fn is_known_key(key: &str) -> laravel::Result<bool> {
    let (bare, qualified) = master_maps().await?;
    Ok(bare.contains_key(key) || qualified.contains_key(key))
}

/// O que a auditoria guarda do pedido (ip, user agent, uri, metodo).
#[derive(Debug, Clone, Default)]
pub struct Origin {
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub uri: Option<String>,
    pub method: Option<String>,
    /// Quem esta de verdade dentro da conta deste usuario (`ptah::impersonator`).
    pub impersonator: Option<i64>,
}

impl Origin {
    pub fn of(request: &Request) -> Self {
        Self {
            ip: Some(request.ip().to_string()),
            user_agent: request.header("user-agent").map(str::to_owned),
            uri: Some(request.uri().to_string()),
            method: Some(request.method().as_str().to_owned()),
            impersonator: None,
        }
    }
}

/// `check()`: visitante -> `allow_guest`; acao fora da lista -> nega; MASTER -> passa (e
/// audita so com `audit_master`); senao o mapa do escopo (o simples, depois o qualificado), e a
/// auditoria (concedido com `audit`; negado tambem com `audit_denied`). Uma chave que ninguem
/// cadastrou nega para todo nao-MASTER (em debug, um aviso no log por chave e pedido).
pub async fn check(user: Option<i64>, key: &str, action: &str, company: Option<i64>, origin: &Origin) -> laravel::Result<bool> {
    let settings = modules::current();
    let Some(user) = user else { return Ok(settings.allow_guest) };
    let Some(action) = engine::action(action) else { return Ok(false) };

    if is_master(user).await? {
        if settings.audit && settings.audit_master {
            audit(user, company, key, action, "granted", origin).await;
        }
        return Ok(true);
    }

    let bare = permissions(user, company).await?;
    let result = if bare.contains_key(key) || !key.contains(engine::KEY_QUALIFIER) {
        engine::decide(&bare, || None, key, action)
    } else {
        let qualified = qualified(user, company).await?;
        engine::decide(&bare, || Some(qualified), key, action)
    };

    if !result && laravel::context::Context::current().is_some() && laravel::config().app.debug {
        warn_unknown(key).await;
    }
    if settings.audit && (result || settings.audit_denied) {
        audit(user, company, key, action, if result { "granted" } else { "denied" }, origin).await;
    }
    Ok(result)
}

async fn warn_unknown(key: &str) {
    let memo = format!("warned:{key}");
    if memo_get::<bool>(&memo).await.is_some() {
        return;
    }
    memo_put(&memo, true).await;
    if let Ok(false) = is_known_key(key).await {
        tracing::warn!(
            "Ptah: permission key \"{key}\" is not a registered page object - ptah::can() denies it to every non-master user. Register it (ptah:permission:sync, /ptah-pages) or fix the key."
        );
    }
}

/// Uma linha em `ptah_permission_audits`; uma falha nunca derruba o pedido.
async fn audit(user: i64, company: Option<i64>, key: &str, action: &str, result: &str, origin: &Origin) {
    let mut about = json!({ "uri": origin.uri, "method": origin.method });
    if let Some(by) = origin.impersonator {
        about["impersonator_id"] = json!(by);
    }
    if let Err(error) = insert_audit(user, company, key, action, result, origin, &about).await {
        tracing::debug!(%error, "ptah: the permission audit failed");
    }
}

pub(crate) async fn insert_audit(user: i64, company: Option<i64>, key: &str, action: &str, result: &str, origin: &Origin, about: &Value) -> laravel::Result<()> {
    let context = about.to_string();
    let ip = origin.ip.clone();
    let agent = origin.user_agent.clone();
    (if crate::dialect::mysql() { db::query!(
                "INSERT INTO ptah_permission_audits (user_id, company_id, resource_key, action, result, ip_address, user_agent, context, created_at) \
                VALUES ({user}, {company}, {key}, {action}, {result}, {ip}, {agent}, {context}, CURRENT_TIMESTAMP(6))"
                ) } else { db::query!(
        "INSERT INTO ptah_permission_audits (user_id, company_id, resource_key, action, result, ip_address, user_agent, context, created_at) \
         VALUES ({user}, {company}, {key}, {action}, {result}, {ip}, {agent}, CAST({context} AS json), CURRENT_TIMESTAMP)"
    ) })
    .insert()
    .await?;
    Ok(())
}

/// `getRoleNames`: os nomes dos papeis ativos do usuario no escopo (identidade, nao gate).
pub async fn role_names(user: i64, company: Option<i64>) -> laravel::Result<Vec<String>> {
    let rows = match company {
        Some(company) => db::query!(
            "SELECT r.name FROM ptah_user_roles ur JOIN ptah_roles r ON r.id = ur.role_id AND r.is_active = true AND r.deleted_at IS NULL \
             WHERE ur.user_id = {user} AND ur.is_active = true AND ur.deleted_at IS NULL AND (ur.company_id = {company} OR ur.company_id IS NULL)"
        )
        .select_as::<String>()
        .await?,
        None => db::query!(
            "SELECT r.name FROM ptah_user_roles ur JOIN ptah_roles r ON r.id = ur.role_id AND r.is_active = true AND r.deleted_at IS NULL \
             WHERE ur.user_id = {user} AND ur.is_active = true AND ur.deleted_at IS NULL AND ur.company_id IS NULL"
        )
        .select_as::<String>()
        .await?,
    };
    Ok(rows)
}

/// `syncRole`: vincula (ou reativa) o papel, global ou em cada empresa. Um papel MASTER e
/// global: a empresa e ignorada (gravada nula) e fica no log.
pub async fn sync_role(user: i64, role: i64, companies: &[i64]) -> laravel::Result<()> {
    let master = db::query!("SELECT is_master FROM ptah_roles WHERE id = {role}").scalar::<bool>().await?.unwrap_or(false);
    let targets: Vec<Option<i64>> = if companies.is_empty() || master {
        if master && !companies.is_empty() {
            tracing::warn!(user, role, ?companies, "Ptah: company_id ignored for a MASTER role binding — MASTER is global by definition.");
        }
        vec![None]
    } else {
        companies.iter().copied().map(Some).collect()
    };
    for company in targets {
        let existing = match company {
            Some(c) => db::query!("SELECT id FROM ptah_user_roles WHERE user_id = {user} AND role_id = {role} AND company_id = {c} ORDER BY id LIMIT 1").scalar::<i64>().await?,
            None => db::query!("SELECT id FROM ptah_user_roles WHERE user_id = {user} AND role_id = {role} AND company_id IS NULL ORDER BY id LIMIT 1").scalar::<i64>().await?,
        };
        match existing {
            Some(id) => {
                db::query!("UPDATE ptah_user_roles SET is_active = true, deleted_at = NULL, deleted_by = NULL, updated_at = CURRENT_TIMESTAMP WHERE id = {id}").update().await?;
            }
            None => {
                db::query!(
                    "INSERT INTO ptah_user_roles (user_id, role_id, company_id, is_active, created_at, updated_at) \
                     VALUES ({user}, {role}, {company}, true, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)"
                )
                .insert()
                .await?;
            }
        }
    }
    bump_user(user).await;
    Ok(())
}

/// `detachRole`: tira o papel (lixeira), numa empresa ou em todas.
pub async fn detach_role(user: i64, role: i64, company: Option<i64>) -> laravel::Result<()> {
    match company {
        Some(c) => db::query!("UPDATE ptah_user_roles SET deleted_at = CURRENT_TIMESTAMP WHERE user_id = {user} AND role_id = {role} AND company_id = {c} AND deleted_at IS NULL").update().await?,
        None => db::query!("UPDATE ptah_user_roles SET deleted_at = CURRENT_TIMESTAMP WHERE user_id = {user} AND role_id = {role} AND deleted_at IS NULL").update().await?,
    };
    bump_user(user).await;
    Ok(())
}

/// `getCompaniesForResource`: as empresas onde algum papel ativo do usuario concede a acao no
/// objeto (a chave qualificada vira o mesmo filtro de pagina/secao).
pub async fn companies_for_resource(user: i64, key: &str, action: &str) -> laravel::Result<Vec<i64>> {
    let Some(action) = engine::action(action) else { return Ok(Vec::new()) };
    let literal = db::query!("SELECT 1 FROM ptah_page_objects WHERE obj_key = {key} LIMIT 1").select_as::<JsonRow>().await?;
    let (bare, page, section) = engine::decompose(key, !literal.is_empty());
    let rows = db::query!(
        "SELECT DISTINCT ur.company_id, po.section, p.slug, rp.can_create, rp.can_read, rp.can_update, rp.can_delete \
         FROM ptah_user_roles ur \
         JOIN ptah_roles r ON r.id = ur.role_id AND r.is_active = true AND r.deleted_at IS NULL \
         JOIN ptah_role_permissions rp ON rp.role_id = r.id AND rp.deleted_at IS NULL \
         JOIN ptah_page_objects po ON po.id = rp.page_object_id AND po.is_active = true AND po.obj_key = {bare} \
         JOIN ptah_pages p ON p.id = po.page_id AND p.is_active = true \
         WHERE ur.user_id = {user} AND ur.is_active = true AND ur.deleted_at IS NULL AND ur.company_id IS NOT NULL"
    )
    .select_as::<JsonRow>()
    .await?;
    let mut out: Vec<i64> = Vec::new();
    for JsonRow(row) in rows {
        let g = grant_of(&row);
        if !g.flags.get(action) || page.as_deref().is_some_and(|p| p != g.page_slug) || section.as_deref().is_some_and(|s| s != g.section) {
            continue;
        }
        if let Some(id) = row.get("company_id").and_then(Value::as_i64) {
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    Ok(out)
}
