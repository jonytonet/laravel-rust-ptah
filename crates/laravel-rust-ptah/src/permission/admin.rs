//! As telas de roles (com a matriz de permissoes), paginas/objetos e o guia (RoleList, PageList,
//! PermissionGuide, RoleService e o RolesApiController do ptah PHP), no contrato do
//! `core/admin/roles.ts` do @ptah-ui/kit. As rotas passam pelo `require_master` (o `ptah.master`).
//!
//! Regras do RoleService: um so MASTER, o MASTER nao e desativado nem excluido. Toda mudanca de
//! role, permissao, pagina ou objeto sobe a geracao global do cache de permissoes.

use laravel::db::{self, Values, col};
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use super::service;
use crate::admin::{self, toast};
use crate::lang::{t, tr};
use crate::row::JsonRow;

/// `PageObject::TYPES`.
pub const OBJECT_TYPES: [&str; 8] = ["page", "button", "field", "link", "section", "api", "report", "tab"];
const PER_PAGE: u64 = 20;
const FLAGS: [&str; 4] = ["can_create", "can_read", "can_update", "can_delete"];

fn id_of(row: &Map<String, Value>) -> Option<i64> {
    row.get("id").and_then(Value::as_i64)
}

fn truthy(row: &Map<String, Value>, key: &str) -> bool {
    matches!(row.get(key), Some(Value::Bool(true)))
}

fn s(row: &Map<String, Value>, key: &str) -> String {
    row.get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn nullable(value: String) -> db::Value<'static> {
    if value.is_empty() { db::Value::Text(None) } else { db::Value::Text(Some(value.into())) }
}

// ── Roles ───────────────────────────────────────────────────────────────────

/// `GET /ptah/api/admin/roles`: o MASTER primeiro, depois pelo nome; os departamentos ativos.
pub async fn roles(request: Request) -> laravel::Result<Response> {
    let query = admin::query(&request);
    let search = admin::text(&query, "search");
    let build = || {
        let mut q = db::table("ptah_roles").filter(col("ptah_roles.deleted_at").is_null());
        if !search.is_empty() {
            q = q.filter(col("ptah_roles.name").contains(search.as_str()));
        }
        q
    };
    let total = build().count().await?;
    let (page, _) = admin::clamp_page(admin::page_of(&query), total, PER_PAGE);
    let rows = build()
        .select([col("ptah_roles.*")])
        .add_select([
            db::raw!("(SELECT d.name FROM ptah_departments d WHERE d.id = ptah_roles.department_id AND d.deleted_at IS NULL)").alias("department"),
            db::raw!("(SELECT COUNT(*) FROM ptah_role_permissions rp WHERE rp.role_id = ptah_roles.id AND rp.deleted_at IS NULL)").alias("permissions_count"),
        ])
        .order_by(col("ptah_roles.is_master").desc())
        .order_by(col("ptah_roles.name").asc())
        .for_page(page, PER_PAGE)
        .get::<JsonRow>()
        .await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|JsonRow(r)| {
            json!({
                "id": id_of(r), "name": s(r, "name"), "description": r.get("description").cloned().unwrap_or(Value::Null),
                "color": r.get("color").cloned().unwrap_or(Value::Null), "department_id": r.get("department_id").cloned().unwrap_or(Value::Null),
                "department": r.get("department").cloned().unwrap_or(Value::Null),
                "is_master": truthy(r, "is_master"), "is_active": truthy(r, "is_active"),
                "permissions_count": r.get("permissions_count").and_then(Value::as_i64).unwrap_or(0),
            })
        })
        .collect();
    let departments: Vec<Value> = db::table("ptah_departments")
        .filter(col("is_active").eq(true) & col("deleted_at").is_null())
        .order_by(col("name").asc())
        .get::<JsonRow>()
        .await?
        .iter()
        .map(|JsonRow(d)| json!({ "id": id_of(d), "name": s(d, "name") }))
        .collect();
    Ok(Json(json!({ "data": data, "meta": admin::meta(page, PER_PAGE, total, rows.len(), false), "departments": departments })).into_response())
}

async fn role_row(id: i64) -> laravel::Result<Option<Map<String, Value>>> {
    Ok(db::table("ptah_roles").filter(col("id").eq(id) & col("deleted_at").is_null()).first::<JsonRow>().await?.map(|JsonRow(r)| r))
}

/// `GET /ptah/api/admin/roles/{id}`.
pub async fn role(Params(id): Params<i64>) -> laravel::Result<Response> {
    let Some(r) = role_row(id).await? else { laravel::abort!(404) };
    Ok(Json(json!({ "data": {
        "id": id, "name": s(&r, "name"), "description": s(&r, "description"), "color": s(&r, "color"),
        "department_id": r.get("department_id").cloned().unwrap_or(Value::Null),
        "is_master": truthy(&r, "is_master"), "is_active": truthy(&r, "is_active"),
    } }))
    .into_response())
}

async fn master_exists() -> laravel::Result<bool> {
    Ok(db::table("ptah_roles").filter(col("is_master").eq(true) & col("deleted_at").is_null()).exists().await?)
}

fn refusal(message: impl Into<String>) -> Response {
    admin::outcome(vec![toast(message, "danger")], Map::new(), Map::new(), true)
}

async fn save_role(request: &Request, editing: Option<Map<String, Value>>) -> laravel::Result<Response> {
    let body = admin::body(request);
    let name = admin::text(&body, "name");
    let description = admin::text(&body, "description");
    let mut color = admin::text(&body, "color");
    let department = body.get("department_id").filter(|v| crate::php::value_is_numeric(v)).map(|v| crate::php::float_of(v) as i64);
    let is_active = admin::boolean(&body, "is_active", true);
    // O MASTER sendo editado continua MASTER (fillRole).
    let editing_master = editing.as_ref().is_some_and(|r| truthy(r, "is_master"));
    let is_master = if editing_master { true } else { admin::boolean(&body, "is_master", false) };

    let mut errors = Map::new();
    let attr = t("attr_name").to_owned();
    if name.trim().is_empty() {
        errors.insert("name".into(), json!(admin::rule("v_required", &attr, None)));
    } else if name.chars().count() > 255 {
        errors.insert("name".into(), json!(admin::rule("v_max", &attr, Some(255))));
    }
    if description.chars().count() > 500 {
        errors.insert("description".into(), json!(admin::rule("v_max", "description", Some(500))));
    }
    if color.chars().count() > 20 {
        errors.insert("color".into(), json!(admin::rule("v_max", "color", Some(20))));
    }
    if let Some(d) = department {
        if !db::table("ptah_departments").filter(col("id").eq(d)).exists().await? {
            errors.insert("department_id".into(), json!(admin::rule("v_selected", "department id", None)));
        }
    }
    if !errors.is_empty() {
        return Ok(admin::outcome(Vec::new(), errors, Map::new(), true));
    }

    // RoleService: um so MASTER; o MASTER nao e desativado.
    let becomes_master = is_master && !editing_master;
    if becomes_master && master_exists().await? {
        return Ok(refusal(t("role_master_already_exists")));
    }
    if editing_master && !is_active {
        return Ok(refusal(t("role_master_cannot_deactivate")));
    }
    if is_master && color.is_empty() && editing.is_none() {
        color = "#fbbf24".into();
    }
    let values = Values::new()
        .set("name", name)
        .set("description", nullable(description))
        .set("color", nullable(color))
        .set("department_id", db::Value::BigInteger(department))
        .set("is_master", is_master)
        .set("is_active", is_active)
        .set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
    let message = match &editing {
        Some(r) => {
            db::table("ptah_roles").filter(col("id").eq(id_of(r).unwrap_or(0))).update(values).await?;
            t("acl_role_updated")
        }
        None => {
            db::table("ptah_roles").insert(values.set("created_at", db::raw!("CURRENT_TIMESTAMP"))).await?;
            t("acl_role_created")
        }
    };
    service::bump_global().await;
    Ok(admin::outcome(vec![toast(message, "success")], Map::new(), Map::new(), true))
}

/// `POST /ptah/api/admin/roles`.
pub async fn store_role(request: Request) -> laravel::Result<Response> {
    save_role(&request, None).await
}

/// `PUT /ptah/api/admin/roles/{id}`.
pub async fn update_role(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    let Some(r) = role_row(id).await? else { return Ok(refusal(tr("acl_error", &[("message", t("record_not_found"))]))) };
    save_role(&request, Some(r)).await
}

/// `DELETE /ptah/api/admin/roles/{id}`: lixeira; o MASTER nao sai.
pub async fn destroy_role(Params(id): Params<i64>) -> laravel::Result<Response> {
    let Some(r) = role_row(id).await? else { return Ok(refusal(tr("acl_error", &[("message", t("record_not_found"))]))) };
    if truthy(&r, "is_master") {
        return Ok(refusal(t("role_master_cannot_delete")));
    }
    db::table("ptah_roles").filter(col("id").eq(id)).update(Values::new().set("deleted_at", db::raw!("CURRENT_TIMESTAMP"))).await?;
    service::bump_global().await;
    Ok(admin::outcome(vec![toast(t("acl_role_deleted"), "success")], Map::new(), Map::new(), true))
}

/// A matriz (`openBind`): todo objeto ativo, com as flags que o role tem nele.
async fn matrix(role: i64) -> laravel::Result<Vec<Value>> {
    let rows = db::query!(
        "SELECT po.id, po.page_id, COALESCE(p.name, '—') AS page_name, po.section, po.obj_key, po.obj_label, po.obj_type, \
         COALESCE(rp.can_create, false) AS can_create, COALESCE(rp.can_read, false) AS can_read, \
         COALESCE(rp.can_update, false) AS can_update, COALESCE(rp.can_delete, false) AS can_delete \
         FROM ptah_page_objects po LEFT JOIN ptah_pages p ON p.id = po.page_id \
         LEFT JOIN ptah_role_permissions rp ON rp.page_object_id = po.id AND rp.role_id = {role} AND rp.deleted_at IS NULL \
         WHERE po.is_active = true ORDER BY po.obj_order, po.id"
    )
    .select_as::<JsonRow>()
    .await?;
    Ok(rows
        .into_iter()
        .map(|JsonRow(r)| {
            json!({
                "id": id_of(&r), "page_id": r.get("page_id").and_then(Value::as_i64), "page_name": s(&r, "page_name"),
                "section": s(&r, "section"), "obj_key": s(&r, "obj_key"), "obj_label": s(&r, "obj_label"), "obj_type": s(&r, "obj_type"),
                "can_create": truthy(&r, "can_create"), "can_read": truthy(&r, "can_read"), "can_update": truthy(&r, "can_update"), "can_delete": truthy(&r, "can_delete"),
            })
        })
        .collect())
}

/// `GET /ptah/api/admin/roles/{id}/permissions`.
pub async fn permissions(Params(id): Params<i64>) -> laravel::Result<Response> {
    let Some(r) = role_row(id).await? else { laravel::abort!(404) };
    Ok(Json(json!({ "role": { "id": id, "name": s(&r, "name") }, "data": matrix(id).await? })).into_response())
}

/// `bindPageObject`: cria ou atualiza (e tira da lixeira) o vinculo role x objeto.
pub(crate) async fn bind(role: i64, object: i64, flags: [bool; 4]) -> laravel::Result<()> {
    let [create, read, update, delete] = flags;
    let existing = db::query!("SELECT id FROM ptah_role_permissions WHERE role_id = {role} AND page_object_id = {object} LIMIT 1").scalar::<i64>().await?;
    match existing {
        Some(id) => {
            db::query!(
                "UPDATE ptah_role_permissions SET can_create = {create}, can_read = {read}, can_update = {update}, can_delete = {delete}, \
                 deleted_at = NULL, deleted_by = NULL, updated_at = CURRENT_TIMESTAMP WHERE id = {id}"
            )
            .update()
            .await?;
        }
        None => {
            db::query!(
                "INSERT INTO ptah_role_permissions (role_id, page_object_id, can_create, can_read, can_update, can_delete, created_at, updated_at) \
                 VALUES ({role}, {object}, {create}, {read}, {update}, {delete}, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)"
            )
            .insert()
            .await?;
        }
    }
    Ok(())
}

/// `PUT /ptah/api/admin/roles/{id}/permissions {objects: [{id, can_*}]}`: a matriz inteira
/// (`syncPageBindings`) — o objeto sem nenhuma flag sai do role (lixeira); os enviados entram.
pub async fn save_permissions(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    let Some(r) = role_row(id).await? else { return Ok(refusal(tr("acl_error", &[("message", t("record_not_found"))]))) };
    let body = admin::body(&request);
    let mut sent: Vec<(i64, [bool; 4])> = Vec::new();
    for item in body.get("objects").and_then(Value::as_array).into_iter().flatten() {
        let Some(map) = item.as_object() else { continue };
        let Some(object) = map.get("id").filter(|v| crate::php::value_is_numeric(v)).map(|v| crate::php::float_of(v) as i64) else { continue };
        let flag = |k: &str| admin::boolean(map, k, false);
        sent.push((object, [flag(FLAGS[0]), flag(FLAGS[1]), flag(FLAGS[2]), flag(FLAGS[3])]));
    }
    // Os objetos ativos com as flags atuais; os enviados por cima.
    let mut bindings: Vec<(i64, [bool; 4])> = Vec::new();
    for row in matrix(id).await? {
        let Some(object) = row["id"].as_i64() else { continue };
        let flags = sent.iter().find(|(o, _)| *o == object).map(|(_, f)| *f).unwrap_or_else(|| FLAGS.map(|f| row[f] == json!(true)));
        if flags.iter().any(|f| *f) {
            bindings.push((object, flags));
        }
    }
    let keep: Vec<i64> = bindings.iter().map(|(o, _)| *o).collect();
    db::table("ptah_role_permissions")
        .filter(col("role_id").eq(id) & col("deleted_at").is_null() & col("page_object_id").is_not_in(&keep))
        .update(Values::new().set("deleted_at", db::raw!("CURRENT_TIMESTAMP")))
        .await?;
    for (object, flags) in bindings {
        bind(id, object, flags).await?;
    }
    service::bump_global().await;
    Ok(admin::outcome(vec![toast(tr("acl_role_permissions_saved", &[("role", &s(&r, "name"))]), "success")], Map::new(), Map::new(), true))
}

// ── Paginas e objetos ───────────────────────────────────────────────────────

/// `GET /ptah/api/admin/pages`.
pub async fn pages(request: Request) -> laravel::Result<Response> {
    let query = admin::query(&request);
    let search = admin::text(&query, "search");
    let build = || {
        let mut q = db::table("ptah_pages");
        if !search.is_empty() {
            q = q.filter(col("name").contains(search.as_str()) | col("slug").contains(search.as_str()));
        }
        q
    };
    let total = build().count().await?;
    let (page, _) = admin::clamp_page(admin::page_of(&query), total, PER_PAGE);
    let rows = build()
        .select([col("ptah_pages.*")])
        .add_select([db::raw!("(SELECT COUNT(*) FROM ptah_page_objects o WHERE o.page_id = ptah_pages.id)").alias("page_objects_count")])
        .order_by(col("name").asc())
        .for_page(page, PER_PAGE)
        .get::<JsonRow>()
        .await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|JsonRow(r)| {
            json!({
                "id": id_of(r), "slug": s(r, "slug"), "name": s(r, "name"), "description": r.get("description").cloned().unwrap_or(Value::Null),
                "route": r.get("route").cloned().unwrap_or(Value::Null), "icon": r.get("icon").cloned().unwrap_or(Value::Null),
                "is_active": truthy(r, "is_active"), "sort_order": r.get("sort_order").and_then(Value::as_i64).unwrap_or(0),
                "objects_count": r.get("page_objects_count").and_then(Value::as_i64).unwrap_or(0),
            })
        })
        .collect();
    Ok(Json(json!({ "data": data, "meta": admin::meta(page, PER_PAGE, total, rows.len(), false), "types": OBJECT_TYPES })).into_response())
}

async fn page_row(id: i64) -> laravel::Result<Option<Map<String, Value>>> {
    Ok(db::table("ptah_pages").filter(col("id").eq(id)).first::<JsonRow>().await?.map(|JsonRow(r)| r))
}

fn max_len(errors: &mut Map<String, Value>, field: &str, value: &str, n: usize) {
    if value.chars().count() > n {
        errors.entry(field.to_owned()).or_insert(json!(admin::rule("v_max", &field.replace('_', " "), Some(n))));
    }
}

fn required(errors: &mut Map<String, Value>, field: &str, value: &str) {
    if value.trim().is_empty() {
        errors.entry(field.to_owned()).or_insert(json!(admin::rule("v_required", &field.replace('_', " "), None)));
    }
}

async fn save_page(request: &Request, editing: Option<i64>) -> laravel::Result<Response> {
    let body = admin::body(request);
    let slug = admin::text(&body, "slug");
    let name = admin::text(&body, "name");
    let description = admin::text(&body, "description");
    let route = admin::text(&body, "route");
    let icon = admin::text(&body, "icon");
    let is_active = admin::boolean(&body, "is_active", true);
    let order = admin::integer(&body, "sort_order");
    // Os nomes das propriedades do componente (`page_slug`): o cliente os traduz para o campo.
    let mut errors = Map::new();
    required(&mut errors, "page_slug", &slug);
    max_len(&mut errors, "page_slug", &slug, 100);
    required(&mut errors, "page_name", &name);
    max_len(&mut errors, "page_name", &name, 255);
    max_len(&mut errors, "page_description", &description, 500);
    max_len(&mut errors, "page_route", &route, 255);
    max_len(&mut errors, "page_icon", &icon, 100);
    if order < 0 {
        errors.insert("page_sort_order".into(), json!(admin::rule("v_min_number", "page sort order", Some(0))));
    }
    if !errors.is_empty() {
        return Ok(admin::outcome(Vec::new(), errors, Map::new(), true));
    }
    let mut taken = db::table("ptah_pages").filter(col("slug").eq(slug.clone()));
    if let Some(id) = editing {
        taken = taken.filter(col("id").ne(id));
    }
    if taken.exists().await? {
        return Ok(refusal(tr("acl_error", &[("message", &admin::rule("v_unique", "slug", None))])));
    }
    let values = Values::new()
        .set("slug", slug)
        .set("name", name)
        .set("description", nullable(description))
        .set("route", nullable(route))
        .set("icon", nullable(icon))
        .set("is_active", is_active)
        .set("sort_order", order)
        .set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
    let message = match editing {
        Some(id) => {
            db::table("ptah_pages").filter(col("id").eq(id)).update(values).await?;
            t("acl_page_updated")
        }
        None => {
            db::table("ptah_pages").insert(values.set("created_at", db::raw!("CURRENT_TIMESTAMP"))).await?;
            t("acl_page_created")
        }
    };
    service::bump_global().await;
    Ok(admin::outcome(vec![toast(message, "success")], Map::new(), Map::new(), true))
}

/// `POST /ptah/api/admin/pages`.
pub async fn store_page(request: Request) -> laravel::Result<Response> {
    save_page(&request, None).await
}

/// `PUT /ptah/api/admin/pages/{id}`.
pub async fn update_page(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    if page_row(id).await?.is_none() {
        return Ok(refusal(tr("acl_error", &[("message", t("record_not_found"))])));
    }
    save_page(&request, Some(id)).await
}

/// `DELETE /ptah/api/admin/pages/{id}`: a pagina e os objetos dela (cascade).
pub async fn destroy_page(Params(id): Params<i64>) -> laravel::Result<Response> {
    if page_row(id).await?.is_none() {
        return Ok(refusal(tr("acl_error", &[("message", t("record_not_found"))])));
    }
    db::table("ptah_pages").filter(col("id").eq(id)).delete().await?;
    service::bump_global().await;
    Ok(admin::outcome(vec![toast(t("acl_page_deleted"), "success")], Map::new(), Map::new(), true))
}

/// `GET /ptah/api/admin/pages/{id}/objects`.
pub async fn objects(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    let Some(page_row) = page_row(id).await? else { laravel::abort!(404) };
    let query = admin::query(&request);
    let search = admin::text(&query, "search");
    let build = || {
        let mut q = db::table("ptah_page_objects").filter(col("page_id").eq(id));
        if !search.is_empty() {
            q = q.filter(col("obj_key").contains(search.as_str()) | col("obj_label").contains(search.as_str()));
        }
        q
    };
    let total = build().count().await?;
    let (page, _) = admin::clamp_page(admin::page_of(&query), total, PER_PAGE);
    let rows = build().order_by(col("obj_order").asc()).order_by(col("id").asc()).for_page(page, PER_PAGE).get::<JsonRow>().await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|JsonRow(r)| {
            json!({
                "id": id_of(r), "page_id": r.get("page_id").and_then(Value::as_i64), "section": s(r, "section"), "obj_key": s(r, "obj_key"),
                "obj_label": s(r, "obj_label"), "obj_type": s(r, "obj_type"), "obj_order": r.get("obj_order").and_then(Value::as_i64).unwrap_or(0),
                "is_active": truthy(r, "is_active"),
            })
        })
        .collect();
    Ok(Json(json!({ "page": { "id": id, "name": s(&page_row, "name") }, "data": data, "meta": admin::meta(page, PER_PAGE, total, rows.len(), false) })).into_response())
}

async fn save_object(request: &Request, page: i64, editing: Option<i64>) -> laravel::Result<Response> {
    let body = admin::body(request);
    let section = if body.contains_key("section") { admin::text(&body, "section") } else { "main".into() };
    let key = admin::text(&body, "obj_key");
    let label = admin::text(&body, "obj_label");
    let kind = if body.contains_key("obj_type") { admin::text(&body, "obj_type") } else { "button".into() };
    let order = admin::integer(&body, "obj_order");
    let is_active = admin::boolean(&body, "is_active", true);
    let mut errors = Map::new();
    required(&mut errors, "obj_section", &section);
    max_len(&mut errors, "obj_section", &section, 100);
    required(&mut errors, "obj_key", &key);
    max_len(&mut errors, "obj_key", &key, 255);
    required(&mut errors, "obj_label", &label);
    max_len(&mut errors, "obj_label", &label, 255);
    if !OBJECT_TYPES.contains(&kind.as_str()) {
        errors.insert("obj_type".into(), json!(admin::rule("v_selected", "obj type", None)));
    }
    if order < 0 {
        errors.insert("obj_order".into(), json!(admin::rule("v_min_number", "obj order", Some(0))));
    }
    if !errors.is_empty() {
        return Ok(admin::outcome(Vec::new(), errors, Map::new(), true));
    }
    let mut taken = db::table("ptah_page_objects").filter(col("page_id").eq(page) & col("section").eq(section.clone()) & col("obj_key").eq(key.clone()));
    if let Some(id) = editing {
        taken = taken.filter(col("id").ne(id));
    }
    if taken.exists().await? {
        return Ok(refusal(tr("acl_error", &[("message", &admin::rule("v_unique", "obj key", None))])));
    }
    let values = Values::new()
        .set("page_id", page)
        .set("section", section)
        .set("obj_key", key)
        .set("obj_label", label)
        .set("obj_type", kind)
        .set("obj_order", order)
        .set("is_active", is_active)
        .set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
    let message = match editing {
        Some(id) => {
            db::table("ptah_page_objects").filter(col("id").eq(id)).update(values).await?;
            t("acl_object_updated")
        }
        None => {
            db::table("ptah_page_objects").insert(values.set("created_at", db::raw!("CURRENT_TIMESTAMP"))).await?;
            t("acl_object_created")
        }
    };
    service::bump_global().await;
    Ok(admin::outcome(vec![toast(message, "success")], Map::new(), Map::new(), true))
}

/// O objeto e desta pagina (um id de outra pagina e 404: o save gravaria a pagina selecionada).
async fn object_of(page: i64, object: i64) -> laravel::Result<()> {
    if page_row(page).await?.is_none() || !db::table("ptah_page_objects").filter(col("id").eq(object) & col("page_id").eq(page)).exists().await? {
        laravel::abort!(404);
    }
    Ok(())
}

/// `POST /ptah/api/admin/pages/{id}/objects`.
pub async fn store_object(Params(page): Params<i64>, request: Request) -> laravel::Result<Response> {
    if page_row(page).await?.is_none() {
        laravel::abort!(404);
    }
    save_object(&request, page, None).await
}

/// `PUT /ptah/api/admin/pages/{page}/objects/{object}`.
pub async fn update_object(Params((page, object)): Params<(i64, i64)>, request: Request) -> laravel::Result<Response> {
    object_of(page, object).await?;
    save_object(&request, page, Some(object)).await
}

/// `DELETE /ptah/api/admin/pages/{page}/objects/{object}` (as permissoes dele saem em cascata).
pub async fn destroy_object(Params((page, object)): Params<(i64, i64)>) -> laravel::Result<Response> {
    object_of(page, object).await?;
    db::table("ptah_page_objects").filter(col("id").eq(object)).delete().await?;
    service::bump_global().await;
    Ok(admin::outcome(vec![toast(t("acl_object_deleted"), "success")], Map::new(), Map::new(), true))
}

/// `GET /ptah/api/admin/permission-guide`: a versao e os enderecos dos botoes "Ir para...".
pub async fn guide() -> Json<Value> {
    Json(json!({
        "version": concat!("laravel-rust-ptah ", env!("CARGO_PKG_VERSION")),
        "urls": {
            "departments": "/ptah-departments", "pages": "/ptah-pages", "roles": "/ptah-roles",
            "users": "/ptah-users-acl", "audit": "/ptah-audit",
        },
    }))
}
