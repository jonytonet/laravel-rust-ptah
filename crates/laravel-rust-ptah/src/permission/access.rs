//! Usuarios e o log de auditoria (UserPermissionList, AuditList e o AccessApiController do ptah
//! PHP), no contrato do `core/admin/access.ts`: a lista de usuarios com os roles de cada um, criar
//! e editar um usuario (uma senha em branco: o link para a pessoa escolher), o link de senha, os
//! roles de um usuario por empresa (global = sem empresa) e a auditoria. So MASTER.

use laravel::auth::Passwords;
use laravel::db::{self, Values, col};
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use super::service;
use crate::admin::{self, toast};
use crate::auth::AuthUser;
use crate::lang::{t, tr};
use crate::row::JsonRow;

const USERS_PER_PAGE: u64 = 25;
const AUDIT_PER_PAGE: u64 = 50;

fn s(row: &Map<String, Value>, key: &str) -> String {
    row.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn users() -> (&'static str, &'static str) {
    crate::auth::store::users_table()
}

/// O meta do AccessApiController (`current_page`).
fn meta(page: u64, per_page: u64, total: u64, count: usize) -> Value {
    let mut m = admin::meta(page, per_page, total, count, true);
    let map = m.as_object_mut().expect("meta");
    let current = map.remove("page").unwrap_or(json!(1));
    map.insert("current_page".into(), current);
    m
}

async fn user_row(id: i64) -> laravel::Result<Option<Map<String, Value>>> {
    let (table, key) = users();
    Ok(db::table(table).filter(col(key).eq(id)).first::<JsonRow>().await?.map(|JsonRow(r)| r))
}

/// `GET /ptah/api/admin/access/users?search&role&page`.
pub async fn index(request: Request) -> laravel::Result<Response> {
    let (table, key) = users();
    let query = admin::query(&request);
    let search = admin::text(&query, "search");
    let role = admin::integer(&query, "role");
    let build = || {
        let mut q = db::table(table);
        if !search.is_empty() {
            q = q.filter(col("name").contains(search.as_str()) | col("email").contains(search.as_str()));
        }
        if role > 0 {
            q = q.filter(col(format!("{table}.{key}")).is_in(
                db::table("ptah_user_roles").select(["user_id"]).filter(col("role_id").eq(role) & col("is_active").eq(true) & col("deleted_at").is_null()),
            ));
        }
        q
    };
    let total = build().count().await?;
    let (page, _) = admin::clamp_page(admin::page_of(&query), total, USERS_PER_PAGE);
    let rows = build().select([col(key).alias("id"), col("name").alias("name"), col("email").alias("email")]).order_by(col("name").asc()).for_page(page, USERS_PER_PAGE).get::<JsonRow>().await?;
    let ids: Vec<i64> = rows.iter().filter_map(|JsonRow(r)| r.get("id").and_then(Value::as_i64)).collect();
    let bindings = if ids.is_empty() { Vec::new() } else { db::query!(
        "SELECT ur.id, ur.user_id, r.name, r.is_master, c.name AS company FROM ptah_user_roles ur \
         JOIN ptah_roles r ON r.id = ur.role_id LEFT JOIN ptah_companies c ON c.id = ur.company_id \
         WHERE ur.user_id IN ({...ids}) AND ur.is_active = true AND ur.deleted_at IS NULL ORDER BY ur.id"
    )
    .select_as::<JsonRow>()
    .await? };
    // "Entrar como este usuario": so para quem pode, e nunca na linha de um MASTER ou na propria.
    let enter = crate::impersonation::allowed(&request).await?;
    let mut enterable = std::collections::HashMap::new();
    if enter {
        let me = service::user_of(&request).await?;
        for id in &ids {
            enterable.insert(*id, crate::impersonation::may_enter(me, *id).await?);
        }
    }
    let data: Vec<Value> = rows
        .iter()
        .map(|JsonRow(u)| {
            let id = u.get("id").and_then(Value::as_i64);
            let roles: Vec<Value> = bindings
                .iter()
                .filter(|JsonRow(b)| b.get("user_id").and_then(Value::as_i64) == id)
                .map(|JsonRow(b)| json!({ "id": b.get("id"), "name": s(b, "name"), "master": b.get("is_master") == Some(&json!(true)), "company": b.get("company").cloned().unwrap_or(Value::Null) }))
                .collect();
            let mut person = json!({ "id": id, "name": s(u, "name"), "email": s(u, "email"), "roles": roles });
            if enter {
                person["impersonate"] = json!(id.and_then(|id| enterable.get(&id)).copied().unwrap_or(false));
            }
            person
        })
        .collect();
    let roles: Vec<Value> = db::table("ptah_roles")
        .filter(col("is_active").eq(true) & col("deleted_at").is_null())
        .order_by(col("is_master").desc())
        .order_by(col("name").asc())
        .get::<JsonRow>()
        .await?
        .iter()
        .map(|JsonRow(r)| json!({ "id": r.get("id"), "name": s(r, "name"), "master": r.get("is_master") == Some(&json!(true)) }))
        .collect();
    let companies: Vec<Value> = db::table(crate::company::TABLE)
        .filter(col("is_active").eq(true) & col("deleted_at").is_null())
        .order_by(col("name").asc())
        .get::<JsonRow>()
        .await?
        .iter()
        .map(|JsonRow(c)| json!({ "id": c.get("id"), "name": s(c, "name") }))
        .collect();
    let mut body = json!({
        "data": data, "meta": meta(page, USERS_PER_PAGE, total, rows.len()), "roles": roles, "companies": companies,
        "can_send_link": crate::auth::enabled(),
    });
    if enter {
        body["impersonate_url"] = json!(crate::impersonation::URL);
    }
    Ok(Json(body).into_response())
}

/// `GET /ptah/api/admin/access/users/{id}`.
pub async fn show(Params(id): Params<i64>) -> laravel::Result<Response> {
    let Some(u) = user_row(id).await? else { laravel::abort!(404) };
    Ok(Json(json!({ "id": id, "name": s(&u, "name"), "email": s(&u, "email") })).into_response())
}

/// O link de "definir a senha": o mesmo do "esqueci a senha" (so com o modulo de auth).
async fn send_link<U: AuthUser>(passwords: &Passwords<U>, email: &str, request: &Request) -> bool {
    if !crate::auth::enabled() {
        return false;
    }
    match crate::auth::send_reset_link(passwords, email, &request.origin()).await {
        Ok(()) => true,
        Err(error) => {
            laravel::report(error);
            false
        }
    }
}

async fn save<U: AuthUser>(passwords: Passwords<U>, request: Request, editing: Option<Map<String, Value>>) -> laravel::Result<Response> {
    let (table, key) = users();
    let body = admin::body(&request);
    let name = admin::text(&body, "name");
    let email = admin::text(&body, "email");
    let password = admin::text(&body, "password");
    let send = admin::boolean(&body, "send_link", false) && crate::auth::enabled();
    let editing_id = editing.as_ref().and_then(|u| u.get(key).and_then(Value::as_i64));

    let mut errors = Map::new();
    let attr = |k: &str| t(k).to_owned();
    if name.trim().is_empty() {
        errors.insert("name".into(), json!(admin::rule("v_required", &attr("users_field_name"), None)));
    } else if name.chars().count() > 255 {
        errors.insert("name".into(), json!(admin::rule("v_max", &attr("users_field_name"), Some(255))));
    }
    if email.trim().is_empty() {
        errors.insert("email".into(), json!(admin::rule("v_required", &attr("users_field_email"), None)));
    } else if !crate::auth::looks_like_email(&email) || email.chars().count() > 255 {
        errors.insert("email".into(), json!(admin::rule("v_email", &attr("users_field_email"), None)));
    } else {
        let mut taken = db::table(table).filter(col("email").eq(email.clone()));
        if let Some(id) = editing_id {
            taken = taken.filter(col(key).ne(id));
        }
        if taken.exists().await? {
            errors.insert("email".into(), json!(admin::rule("v_unique", &attr("users_field_email"), None)));
        }
    }
    if !password.is_empty() && password.chars().count() < 8 {
        errors.insert("password".into(), json!(admin::rule("v_min", &attr("users_field_password"), Some(8))));
    } else if password.len() > 72 {
        errors.insert("password".into(), json!(admin::rule("v_max", &attr("users_field_password"), Some(72))));
    }
    if !errors.is_empty() {
        return Ok(admin::outcome(Vec::new(), errors, Map::new(), true));
    }

    let mut values = Values::new().set("name", name).set("email", email.clone()).set("updated_at", crate::dialect::now());
    if !password.is_empty() {
        values = values.set("password", laravel::hash::make(&password).await?.into_string());
    } else if editing.is_none() {
        // Sem senha: uma aleatoria longa; a pessoa define a dela pelo link.
        let mut random = [0u8; 30];
        getrandom::fill(&mut random).expect("system random generator");
        let secret: String = random.iter().map(|b| format!("{b:02x}")).collect();
        values = values.set("password", laravel::hash::make(&secret).await?.into_string());
    }
    let mut message = match editing_id {
        Some(id) => {
            db::table(table).filter(col(key).eq(id)).update(values).await?;
            t("users_saved").to_owned()
        }
        None => {
            db::table(table).insert(values.set("created_at", crate::dialect::now())).await?;
            t("users_created").to_owned()
        }
    };
    if send {
        message = format!("{message} {}", if send_link(&passwords, &email, &request).await { t("users_link_sent") } else { t("users_link_failed") });
    }
    Ok(admin::outcome(vec![toast(message, "success")], Map::new(), Map::new(), true))
}

/// `POST /ptah/api/admin/access/users`.
pub async fn store<U: AuthUser>(passwords: Passwords<U>, request: Request) -> laravel::Result<Response> {
    save::<U>(passwords, request, None).await
}

/// `PUT /ptah/api/admin/access/users/{id}`: uma senha em branco mantem a atual.
pub async fn update<U: AuthUser>(Params(id): Params<i64>, passwords: Passwords<U>, request: Request) -> laravel::Result<Response> {
    let Some(u) = user_row(id).await? else { laravel::abort!(404) };
    save::<U>(passwords, request, Some(u)).await
}

/// `POST /ptah/api/admin/access/users/{id}/password-link`.
pub async fn password_link<U: AuthUser>(Params(id): Params<i64>, passwords: Passwords<U>, request: Request) -> laravel::Result<Response> {
    let Some(u) = user_row(id).await? else { laravel::abort!(404) };
    let ok = send_link(&passwords, &s(&u, "email"), &request).await;
    let message = if ok { toast(t("users_link_sent"), "success") } else { toast(t("users_link_failed"), "danger") };
    Ok(admin::outcome(vec![message], Map::new(), Map::new(), true))
}

/// Os roles de um usuario (`loadAssignedRoles`).
async fn assigned(user: i64) -> laravel::Result<Value> {
    let rows = db::query!(
        "SELECT ur.id, ur.role_id, r.name AS role_name, r.is_master, ur.company_id, c.name AS company_name FROM ptah_user_roles ur \
         LEFT JOIN ptah_roles r ON r.id = ur.role_id LEFT JOIN ptah_companies c ON c.id = ur.company_id \
         WHERE ur.user_id = {user} AND ur.is_active = true AND ur.deleted_at IS NULL ORDER BY ur.id"
    )
    .select_as::<JsonRow>()
    .await?;
    Ok(Value::Array(
        rows.iter()
            .map(|JsonRow(r)| {
                let company = r.get("company_id").and_then(Value::as_i64);
                json!({
                    "id": r.get("id"), "role_id": r.get("role_id"),
                    "role_name": Some(s(r, "role_name")).filter(|n| !n.is_empty()).unwrap_or_else(|| "—".into()),
                    "role_master": r.get("is_master") == Some(&json!(true)),
                    "company_id": company, "company_name": company.map(|_| Some(s(r, "company_name")).filter(|n| !n.is_empty()).unwrap_or_else(|| "Global".into())),
                })
            })
            .collect(),
    ))
}

async fn modal(user: i64, row: &Map<String, Value>) -> laravel::Result<Map<String, Value>> {
    let mut out = Map::new();
    out.insert("user".into(), json!({ "id": user, "name": s(row, "name") }));
    out.insert("assigned".into(), assigned(user).await?);
    Ok(out)
}

/// `GET /ptah/api/admin/access/users/{id}/roles`.
pub async fn roles(Params(id): Params<i64>) -> laravel::Result<Response> {
    let Some(u) = user_row(id).await? else { laravel::abort!(404) };
    Ok(Json(Value::Object(modal(id, &u).await?)).into_response())
}

/// `POST /ptah/api/admin/access/users/{id}/roles {role_id, company_id}` (0 = global).
pub async fn add_role(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    let Some(u) = user_row(id).await? else { laravel::abort!(404) };
    let body = admin::body(&request);
    let role = admin::integer(&body, "role_id");
    let company = admin::integer(&body, "company_id");
    if role <= 0 {
        let message = t("acl_select_role").to_owned();
        let mut errors = Map::new();
        errors.insert("role_id".into(), json!(message));
        return Ok(admin::outcome(vec![toast(message, "danger")], errors, modal(id, &u).await?, true));
    }
    let exists = db::table("ptah_roles").filter(col("id").eq(role) & col("deleted_at").is_null()).exists().await?;
    let messages = if exists {
        let companies: Vec<i64> = if company > 0 { vec![company] } else { Vec::new() };
        service::sync_role(id, role, &companies).await?;
        vec![toast(t("acl_role_added"), "success")]
    } else {
        vec![toast(tr("acl_error", &[("message", t("record_not_found"))]), "danger")]
    };
    Ok(admin::outcome(messages, Map::new(), modal(id, &u).await?, true))
}

/// `DELETE /ptah/api/admin/access/users/{id}/roles/{binding}`: o MASTER nao sai por aqui.
pub async fn remove_role(Params((id, binding)): Params<(i64, i64)>) -> laravel::Result<Response> {
    let Some(u) = user_row(id).await? else { laravel::abort!(404) };
    let found = db::query!(
        "SELECT ur.id, r.is_master FROM ptah_user_roles ur LEFT JOIN ptah_roles r ON r.id = ur.role_id \
         WHERE ur.id = {binding} AND ur.user_id = {id} AND ur.deleted_at IS NULL"
    )
    .select_as::<JsonRow>()
    .await?;
    let messages = match found.first() {
        None => vec![toast(tr("acl_error", &[("message", t("record_not_found"))]), "danger")],
        Some(JsonRow(r)) if r.get("is_master") == Some(&json!(true)) => vec![toast(t("acl_master_cannot_remove"), "danger")],
        Some(_) => {
            db::table("ptah_user_roles").filter(col("id").eq(binding)).update(Values::new().set("deleted_at", crate::dialect::now())).await?;
            service::bump_user(id).await;
            vec![toast(t("acl_role_removed"), "success")]
        }
    };
    Ok(admin::outcome(messages, Map::new(), modal(id, &u).await?, true))
}

/// `GET /ptah/api/admin/access/audit?search&result&action&date_from&date_to&page` (somente leitura).
pub async fn audit(request: Request) -> laravel::Result<Response> {
    let query = admin::query(&request);
    let search = admin::text(&query, "search");
    let result = admin::text(&query, "result");
    let action = admin::text(&query, "action");
    let from = admin::text(&query, "date_from");
    let to = admin::text(&query, "date_to");
    let date = |s: &str| s.len() == 10 && s.chars().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() });
    let build = || {
        let mut q = db::table("ptah_permission_audits");
        if !search.is_empty() {
            let mut any = col("resource_key").contains(search.as_str()) | col("ip_address").contains(search.as_str());
            if let Ok(user) = search.trim().parse::<i64>() {
                any = any | col("user_id").eq(user);
            }
            q = q.filter(any);
        }
        if !result.is_empty() {
            q = q.filter(col("result").eq(result.clone()));
        }
        if !action.is_empty() {
            q = q.filter(col("action").eq(action.clone()));
        }
        if date(&from) {
            q = q.filter(if crate::dialect::mysql() { db::raw!("created_at >= CAST({from} AS datetime)") } else { db::raw!("created_at >= CAST({from} AS timestamp)") });
        }
        if date(&to) {
            let end = format!("{to} 23:59:59");
            q = q.filter(if crate::dialect::mysql() { db::raw!("created_at <= CAST({end} AS datetime)") } else { db::raw!("created_at <= CAST({end} AS timestamp)") });
        }
        q
    };
    let total = build().count().await?;
    let (page, _) = admin::clamp_page(admin::page_of(&query), total, AUDIT_PER_PAGE);
    let rows = build().order_by(col("created_at").desc()).order_by(col("id").desc()).for_page(page, AUDIT_PER_PAGE).get::<JsonRow>().await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|JsonRow(r)| {
            let at = s(r, "created_at");
            let display = crate::php::parse_datetime(&at).map(|dt| crate::php::date_format(dt, "d/m/Y H:i:s", crate::lang::Lang::PtBr));
            let mut entry = json!({
                "id": r.get("id"), "created_at": if at.is_empty() { Value::Null } else { json!(at) }, "created_at_display": display,
                "user_id": r.get("user_id"), "resource_key": r.get("resource_key"), "action": s(r, "action"), "result": s(r, "result"),
                "ip_address": r.get("ip_address"),
            });
            // Em quem se entrou e por que, so nestas entradas.
            if let Some(detail) = crate::impersonation::detail(r) {
                entry["detail"] = json!(detail);
            }
            entry
        })
        .collect();
    Ok(Json(json!({ "data": data, "meta": meta(page, AUDIT_PER_PAGE, total, rows.len()) })).into_response())
}

/// As rotas, com o tipo do usuario do app (o link de senha usa o `Passwords<U>`).
pub(crate) fn routes<U: AuthUser>(route: &mut Router) {
    route.get("/ptah/api/admin/access/users", index);
    route.post("/ptah/api/admin/access/users", store::<U>);
    route.get("/ptah/api/admin/access/users/{id}", show);
    route.put("/ptah/api/admin/access/users/{id}", update::<U>);
    route.post("/ptah/api/admin/access/users/{id}/password-link", password_link::<U>);
    route.get("/ptah/api/admin/access/users/{id}/roles", roles);
    route.post("/ptah/api/admin/access/users/{id}/roles", add_role);
    route.delete("/ptah/api/admin/access/users/{id}/roles/{binding}", remove_role);
    route.get("/ptah/api/admin/access/audit", audit);
}
