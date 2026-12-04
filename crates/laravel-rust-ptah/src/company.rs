//! O modulo de empresas do ptah PHP (CompanyService, CompanySwitcher, CompanyList, DepartmentList
//! e o CompanyApiController): as tabelas `ptah_companies`/`ptah_departments` (o mesmo esquema: os
//! dados vao de um para o outro), a empresa ativa na sessao (`PTAH_COMPANY_SESSION_KEY`), o seletor
//! de empresa e as rotas de administracao que o `core/admin/company.ts` do @ptah-ui/kit chama.
//!
//! O motor das telas escopa por `companyField` (padrao `company_id`) toda tela cuja tabela tem a
//! coluna: a listagem, o registro aberto, a gravacao (a coluna e sempre a empresa ativa), a
//! exclusao, a restauracao, as acoes em massa e o searchdropdown (as linhas sem empresa — um
//! catalogo comum — continuam). As preferencias de cada tela ficam por empresa
//! (`crud.{tabela}@company:{id}`).

use laravel::db::{self, Values, col};
use laravel::http::UploadedFile;
use laravel::prelude::*;
use laravel::storage;
use serde_json::{Map, Value, json};

use crate::admin::{self, toast};
use crate::catalog::is_plain;
use crate::config::ScreenConfig;
use crate::lang::{t, tr};
use crate::modules;
use crate::permission::{self, engine, service};
use crate::row::JsonRow;

pub const TABLE: &str = "ptah_companies";
pub const DEPARTMENTS: &str = "ptah_departments";
/// Os tipos de documento do formulario (`CompanyApiController::TAX_TYPES`).
pub const TAX_TYPES: [&str; 5] = ["cnpj", "cpf", "ein", "vat", "other"];
const PER_PAGE: u64 = 20;

// ── A empresa ativa ─────────────────────────────────────────────────────────

fn session_key() -> String {
    modules::current().company_session_key
}

/// O valor da sessao (0/ausente: nenhuma). Sem sessao (uma rota sem o grupo `web`): nenhuma.
pub(crate) fn session_company(request: &Request) -> Option<i64> {
    let session = request.session().ok()?;
    session.get::<i64>(&session_key()).filter(|id| *id > 0)
}

/// `ptah_company_id()` com o `initSession()` do seletor: a empresa da sessao; sem nenhuma (o
/// primeiro pedido depois do login), a padrao entre as que esta pessoa pode usar. Sem o modulo,
/// nenhuma.
pub(crate) async fn current(request: &Request) -> laravel::Result<Option<i64>> {
    if !modules::current().company_on() {
        return Ok(None);
    }
    if let Some(id) = session_company(request) {
        return Ok(Some(id));
    }
    init_session(request).await
}

/// `initSession()`: a sessao aponta para uma empresa desta pessoa (ou nao ha nenhuma para ela);
/// senao vai para a padrao (`is_default`) das que ela pode usar — ou de todas, para quem nao
/// pertence a nenhuma (nunca a sessao vazia: sem escopo, veria todas as empresas).
pub(crate) async fn init_session(request: &Request) -> laravel::Result<Option<i64>> {
    if !modules::current().company_on() || request.session().is_err() {
        return Ok(None);
    }
    let user = service::user_of(request).await?;
    let active = session_company(request);
    let switchable = switchable(user).await?;
    if let Some(id) = active {
        if switchable.is_empty() || switchable.iter().any(|c| id_of(c) == Some(id)) {
            return Ok(Some(id));
        }
    }
    let pool = if switchable.is_empty() { all_active().await? } else { switchable };
    let Some(chosen) = pool.iter().find(|c| truthy(c, "is_default")).or_else(|| pool.first()).and_then(id_of) else {
        return Ok(active);
    };
    request.session()?.put(&session_key(), chosen);
    Ok(Some(chosen))
}

fn id_of(row: &Map<String, Value>) -> Option<i64> {
    row.get("id").and_then(Value::as_i64)
}

fn truthy(row: &Map<String, Value>, key: &str) -> bool {
    matches!(row.get(key), Some(Value::Bool(true)))
}

fn text(row: &Map<String, Value>, key: &str) -> Option<String> {
    row.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// `getAll()`: as empresas ativas, a padrao primeiro e depois pelo nome.
pub(crate) async fn all_active() -> laravel::Result<Vec<Map<String, Value>>> {
    Ok(db::table(TABLE)
        .filter(col("is_active").eq(true) & col("deleted_at").is_null())
        .order_by(col("is_default").desc())
        .order_by(col("name").asc())
        .get::<JsonRow>()
        .await?
        .into_iter()
        .map(|JsonRow(r)| r)
        .collect())
}

/// `switchableCompanies()`: sem o modulo de permissoes, todas as ativas; com ele, o MASTER e quem
/// tem um papel global ativo veem todas; os outros, as empresas dos proprios papeis ativos.
pub(crate) async fn switchable(user: Option<i64>) -> laravel::Result<Vec<Map<String, Value>>> {
    let all = all_active().await?;
    if !modules::current().permissions {
        return Ok(all);
    }
    let Some(user) = user else { return Ok(Vec::new()) };
    if service::is_master(user).await? || has_global_role(user).await? {
        return Ok(all);
    }
    let mine = db::query!(
        "SELECT DISTINCT company_id FROM ptah_user_roles WHERE user_id = {user} AND is_active = true AND company_id IS NOT NULL AND deleted_at IS NULL"
    )
    .select_as::<i64>()
    .await?;
    Ok(all.into_iter().filter(|c| id_of(c).is_some_and(|id| mine.contains(&id))).collect())
}

async fn has_global_role(user: i64) -> laravel::Result<bool> {
    Ok(!db::query!("SELECT 1 FROM ptah_user_roles WHERE user_id = {user} AND is_active = true AND company_id IS NULL AND deleted_at IS NULL LIMIT 1")
        .select_as::<JsonRow>()
        .await?
        .is_empty())
}

/// O payload do seletor (`StackBoot::companySwitcher`): as empresas desta pessoa e a ativa.
pub(crate) async fn switcher_payload(request: &Request) -> laravel::Result<Value> {
    let active = current(request).await?.unwrap_or(0);
    let user = service::user_of(request).await?;
    let companies: Vec<Value> = switchable(user)
        .await?
        .iter()
        .map(|c| {
            let name = text(c, "name").unwrap_or_default();
            let label = engine::label_display(text(c, "label").as_deref(), &name);
            let label = if label.is_empty() { name.chars().take(4).collect::<String>().to_uppercase() } else { label };
            json!({ "id": id_of(c), "name": name, "label": label, "is_default": truthy(c, "is_default") })
        })
        .collect();
    Ok(json!({ "companies": companies, "active_id": active }))
}

/// `GET /ptah/api/admin/company-switcher`.
pub async fn switcher(request: Request) -> laravel::Result<Json<Value>> {
    Ok(Json(switcher_payload(&request).await?))
}

/// `POST /ptah/api/admin/company-switcher {id}`: so uma empresa desta pessoa (403 para outra);
/// o cache de permissoes dela e esquecido (`setActive`).
pub async fn switch(request: Request) -> laravel::Result<Response> {
    let body = admin::body(&request);
    let id = admin::integer(&body, "id");
    if id < 1 {
        return Ok(admin::invalid(&[("id".into(), admin::rule("v_required", "id", None))]));
    }
    let user = service::user_of(&request).await?;
    if !switchable(user).await?.iter().any(|c| id_of(c) == Some(id)) {
        laravel::abort!(403);
    }
    request.session()?.put(&session_key(), id);
    if let Some(user) = user {
        service::bump_user(user).await;
    }
    let mut payload = switcher_payload(&request).await?;
    payload["ok"] = json!(true);
    payload["active_id"] = json!(id);
    Ok(Json(payload).into_response())
}

// ── O escopo das telas ──────────────────────────────────────────────────────

/// A coluna de empresa da tela (`companyField`, padrao `company_id`) quando a tabela a tem.
pub(crate) fn field(cfg: &ScreenConfig) -> Option<String> {
    let name = cfg.key("companyField").map(crate::config::scalar_text).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "company_id".into());
    (is_plain(&name) && cfg.has_column(&name)).then_some(name)
}

/// O escopo (coluna, empresa) desta tela neste pedido; None sem modulo, sem empresa ou sem a coluna.
pub(crate) async fn scope(cfg: &ScreenConfig, request: &Request) -> laravel::Result<Option<(String, i64)>> {
    let Some(company) = current(request).await? else { return Ok(None) };
    Ok(field(cfg).map(|f| (f, company)))
}

/// A chave das preferencias da tela: por empresa com o modulo e uma empresa ativa.
/// A chave das preferencias de uma tela: a da TABELA (`crud.{Model}` do PHP, documentado em
/// BaseCrud.md): as telas de uma mesma tabela (outra `config_route`, a tela de detalhe de cada
/// linha) dividem pagina, ordem, filtros e colunas, como no PHP. Era a chave da tela.
pub(crate) fn screen_preferences_key(screen: &crate::screens::Screen, company: Option<i64>) -> String {
    preferences_key(&screen.table, company)
}

pub(crate) fn preferences_key(screen: &str, company: Option<i64>) -> String {
    match company.filter(|c| *c > 0) {
        Some(id) if modules::current().company_on() => format!("crud.{screen}@company:{id}"),
        _ => crate::prefs::key(screen),
    }
}

// ── Empresas (CompanyList) ──────────────────────────────────────────────────

async fn structure_gate(request: &Request) -> laravel::Result<()> {
    if !permission::can_manage_structure(request).await? {
        laravel::abort!(403);
    }
    Ok(())
}

/// O estado da listagem (`listState`): busca, ordem so por `name`, direcao, pagina.
fn list_state(query: &Map<String, Value>) -> Result<(String, String, String, u64), Response> {
    let sort = admin::text(query, "sort");
    let direction = admin::text(query, "direction");
    let mut errors = Vec::new();
    if !sort.is_empty() && sort != "name" {
        errors.push(("sort".to_owned(), admin::rule("v_selected", "sort", None)));
    }
    if !direction.is_empty() && direction != "asc" && direction != "desc" {
        errors.push(("direction".to_owned(), admin::rule("v_selected", "direction", None)));
    }
    let search = admin::text(query, "search");
    if search.chars().count() > 255 {
        errors.push(("search".to_owned(), admin::rule("v_max", "search", Some(255))));
    }
    if !errors.is_empty() {
        return Err(admin::invalid(&errors));
    }
    Ok((search, "name".into(), if direction.is_empty() { "asc".into() } else { direction }, admin::page_of(query)))
}

async fn logo_url(row: &Map<String, Value>) -> Option<String> {
    let path = text(row, "logo_path").filter(|p| !p.is_empty())?;
    storage::disk(&modules::current().logo_disk).ok()?.url(&path).await.ok()
}

async fn company_row(row: &Map<String, Value>) -> Value {
    let name = text(row, "name").unwrap_or_default();
    json!({
        "id": id_of(row),
        "name": name,
        "label": row.get("label").cloned().unwrap_or(Value::Null),
        "label_display": engine::label_display(text(row, "label").as_deref(), &name),
        "email": row.get("email").cloned().unwrap_or(Value::Null),
        "phone": row.get("phone").cloned().unwrap_or(Value::Null),
        "tax_id": row.get("tax_id").cloned().unwrap_or(Value::Null),
        "tax_type": row.get("tax_type").cloned().unwrap_or(Value::Null),
        "is_default": truthy(row, "is_default"),
        "is_active": truthy(row, "is_active"),
        // Extensao do Rust: o logo (`PTAH_LOGO_DISK`), que o @ptah-ui/kit ainda nao desenha.
        "logo_url": logo_url(row).await,
    })
}

/// `GET /ptah/api/admin/companies`.
pub async fn companies(request: Request) -> laravel::Result<Response> {
    structure_gate(&request).await?;
    let query = admin::query(&request);
    let (search, sort, direction, page) = match list_state(&query) {
        Ok(state) => state,
        Err(response) => return Ok(response),
    };
    let build = || {
        let mut q = db::table(TABLE).filter(col("deleted_at").is_null());
        if !search.is_empty() {
            q = q.filter(col("name").contains(search.as_str()) | col("email").contains(search.as_str()) | col("tax_id").contains(search.as_str()));
        }
        q
    };
    let total = build().count().await?;
    let (page, _) = admin::clamp_page(page, total, PER_PAGE);
    let ordered = build().order_by(if direction == "desc" { col("name").desc() } else { col("name").asc() });
    let rows = ordered.for_page(page, PER_PAGE).get::<JsonRow>().await?;
    let mut data = Vec::new();
    for JsonRow(row) in &rows {
        data.push(company_row(row).await);
    }
    Ok(Json(json!({
        "data": data,
        "meta": admin::meta(page, PER_PAGE, total, rows.len(), true),
        "state": { "search": search, "sort": sort, "direction": direction },
        "tax_types": TAX_TYPES,
    }))
    .into_response())
}

async fn find(table: &str, id: i64) -> laravel::Result<Option<Map<String, Value>>> {
    Ok(db::table(table).filter(col("id").eq(id) & col("deleted_at").is_null()).first::<JsonRow>().await?.map(|JsonRow(r)| r))
}

fn str_or_empty(row: &Map<String, Value>, key: &str) -> String {
    text(row, key).unwrap_or_default()
}

/// `GET /ptah/api/admin/companies/{id}`.
pub async fn company(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    structure_gate(&request).await?;
    let Some(row) = find(TABLE, id).await? else { laravel::abort!(404) };
    Ok(Json(json!({
        "id": id,
        "form": {
            "name": str_or_empty(&row, "name"), "label": str_or_empty(&row, "label"), "email": str_or_empty(&row, "email"),
            "phone": str_or_empty(&row, "phone"), "tax_id": str_or_empty(&row, "tax_id"),
            "tax_type": text(&row, "tax_type").filter(|s| !s.is_empty()).unwrap_or_else(|| "cnpj".into()),
            "is_default": truthy(&row, "is_default"), "is_active": truthy(&row, "is_active"),
        },
    }))
    .into_response())
}

/// `Str::slug` (ascii, minusculas, hifens).
pub(crate) fn slug(text: &str) -> String {
    let folded = crate::menu::fold(text);
    let mut out = String::new();
    for c in folded.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// Um slug livre (1.50.1: dois nomes iguais nao derrubam o `unique`): `acme`, `acme-2`...
async fn unique_slug(name: &str) -> laravel::Result<String> {
    let base = Some(slug(name)).filter(|s| !s.is_empty()).unwrap_or_else(|| "company".into());
    let mut candidate = base.clone();
    let mut n = 2;
    while db::table(TABLE).filter(col("slug").eq(candidate.clone())).exists().await? {
        candidate = format!("{base}-{n}");
        n += 1;
    }
    Ok(candidate)
}

/// O valor ou NULL (texto vazio).
fn nullable(value: String) -> db::Value<'static> {
    if value.is_empty() { db::Value::Text(None) } else { db::Value::Text(Some(value.into())) }
}

async fn save_company(request: &Request, editing: Option<Map<String, Value>>) -> laravel::Result<Response> {
    let body = admin::body(request);
    let current = editing.clone().unwrap_or_default();
    let pick = |key: &str| if body.contains_key(key) { admin::text(&body, key) } else { str_or_empty(&current, key) };
    let name = pick("name");
    let label = pick("label");
    let email = pick("email");
    let phone = pick("phone");
    let tax_id = pick("tax_id");
    let tax_type = if body.contains_key("tax_type") { admin::text(&body, "tax_type") } else { text(&current, "tax_type").unwrap_or_else(|| "cnpj".into()) };
    let is_default = admin::boolean(&body, "is_default", truthy(&current, "is_default"));
    let is_active = admin::boolean(&body, "is_active", editing.as_ref().is_none_or(|r| truthy(r, "is_active")));

    let mut errors: Vec<(String, String)> = Vec::new();
    let attr = |f: &str| crate::lang::t(&format!("attr_{f}")).to_owned();
    if name.trim().is_empty() {
        errors.push(("name".into(), admin::rule("v_required", &attr("name"), None)));
    } else if name.chars().count() > 255 {
        errors.push(("name".into(), admin::rule("v_max", &attr("name"), Some(255))));
    }
    if label.chars().count() > 4 {
        errors.push(("label".into(), admin::rule("v_max", "label", Some(4))));
    } else if !label.trim().is_empty() {
        let upper = label.trim().to_uppercase();
        let mut taken = db::table(TABLE).filter(col("label").eq(upper.clone()) | col("label").eq(label.clone()));
        if let Some(id) = editing.as_ref().and_then(id_of) {
            taken = taken.filter(col("id").ne(id));
        }
        if taken.exists().await? {
            errors.push(("label".into(), admin::rule("v_unique", "label", None)));
        }
    }
    if !email.is_empty() && !crate::auth::looks_like_email(&email) {
        errors.push(("email".into(), admin::rule("v_email", &attr("email"), None)));
    }
    if phone.chars().count() > 30 {
        errors.push(("phone".into(), admin::rule("v_max", "phone", Some(30))));
    }
    if tax_id.chars().count() > 50 {
        errors.push(("tax_id".into(), admin::rule("v_max", "tax_id", Some(50))));
    }
    if !tax_type.is_empty() && !TAX_TYPES.contains(&tax_type.as_str()) {
        errors.push(("tax_type".into(), admin::rule("v_selected", "tax_type", None)));
    }
    if !errors.is_empty() {
        return Ok(admin::invalid(&errors));
    }

    let label = label.trim().to_uppercase();
    let values = Values::new()
        .set("name", name.clone())
        .set("label", nullable(label))
        .set("email", nullable(email))
        .set("phone", nullable(phone))
        .set("tax_id", nullable(tax_id))
        .set("tax_type", nullable(tax_type))
        .set("is_default", is_default)
        .set("is_active", is_active)
        .set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
    let message = match &editing {
        Some(row) => {
            db::table(TABLE).filter(col("id").eq(id_of(row).unwrap_or(0))).update(values).await?;
            t("company_updated")
        }
        None => {
            let values = values.set("slug", unique_slug(&name).await?).set("created_at", db::raw!("CURRENT_TIMESTAMP"));
            db::table(TABLE).insert(values).await?;
            t("company_created")
        }
    };
    Ok(admin::outcome(vec![toast(message, "success")], Map::new(), Map::new(), false))
}

/// `POST /ptah/api/admin/companies`.
pub async fn store_company(request: Request) -> laravel::Result<Response> {
    structure_gate(&request).await?;
    save_company(&request, None).await
}

/// `PUT /ptah/api/admin/companies/{id}`.
pub async fn update_company(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    structure_gate(&request).await?;
    let Some(row) = find(TABLE, id).await? else { laravel::abort!(404) };
    save_company(&request, Some(row)).await
}

/// `DELETE /ptah/api/admin/companies/{id}`: a padrao nao sai; o resto vai para a lixeira.
pub async fn destroy_company(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    structure_gate(&request).await?;
    let messages = match find(TABLE, id).await? {
        None => vec![toast(tr("company_delete_error", &[("message", t("record_not_found"))]), "danger")],
        Some(row) if truthy(&row, "is_default") => vec![toast(t("company_default_cannot_delete"), "danger")],
        Some(_) => {
            db::table(TABLE).filter(col("id").eq(id)).update(Values::new().set("deleted_at", db::raw!("CURRENT_TIMESTAMP"))).await?;
            vec![toast(t("company_deleted"), "success")]
        }
    };
    Ok(admin::outcome(messages, Map::new(), Map::new(), false))
}

#[laravel::input]
#[validate(authenticated)]
pub struct LogoForm {
    logo: Option<UploadedFile>,
}

/// Os tipos da regra `image` (sem SVG).
const IMAGE_TYPES: [&str; 5] = ["image/jpeg", "image/png", "image/gif", "image/bmp", "image/webp"];

/// `POST /ptah/api/admin/companies/{id}/logo` (multipart `logo`): extensao do Rust — grava no
/// disco `PTAH_LOGO_DISK` (`ptah.company.logo_disk`), pasta `company-logos`, em `logo_path`; o
/// anterior sai do disco.
pub async fn logo(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    structure_gate(&request).await?;
    let Some(row) = find(TABLE, id).await? else { laravel::abort!(404) };
    let form: LogoForm = request.validate().await?;
    let Some(file) = form.logo else { return Ok(admin::invalid(&[("logo".into(), admin::rule("v_required", "logo", None))])) };
    if !file.content_type().is_some_and(|t| IMAGE_TYPES.contains(&t)) {
        return Ok(admin::invalid(&[("logo".into(), admin::rule("v_image", "logo", None))]));
    }
    if file.size() > 2048 * 1024 {
        return Ok(admin::invalid(&[("logo".into(), admin::rule("v_max_kb", "logo", Some(2048)))]));
    }
    let disk = modules::current().logo_disk;
    let path = file.store("company-logos").disk(disk.clone()).await?;
    db::table(TABLE).filter(col("id").eq(id)).update(Values::new().set("logo_path", path.clone()).set("updated_at", db::raw!("CURRENT_TIMESTAMP"))).await?;
    if let Some(old) = text(&row, "logo_path").filter(|p| !p.is_empty() && !p.contains("://") && !p.starts_with('/')) {
        let _ = storage::disk(&disk)?.delete(&old).await;
    }
    let fresh = find(TABLE, id).await?.unwrap_or_default();
    let mut extra = Map::new();
    extra.insert("logo_url".into(), json!(logo_url(&fresh).await));
    Ok(admin::outcome(vec![toast(t("company_updated"), "success")], Map::new(), extra, false))
}

/// `DELETE /ptah/api/admin/companies/{id}/logo`.
pub async fn remove_logo(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    structure_gate(&request).await?;
    let Some(row) = find(TABLE, id).await? else { laravel::abort!(404) };
    if let Some(old) = text(&row, "logo_path").filter(|p| !p.is_empty()) {
        if !old.contains("://") && !old.starts_with('/') {
            let _ = storage::disk(&modules::current().logo_disk)?.delete(&old).await;
        }
        db::table(TABLE).filter(col("id").eq(id)).update(Values::new().set("logo_path", db::Value::Text(None))).await?;
    }
    Ok(admin::outcome(vec![toast(t("company_updated"), "success")], Map::new(), Map::new(), false))
}

// ── Departamentos (DepartmentList, so MASTER) ───────────────────────────────

/// `GET /ptah/api/admin/departments`.
pub async fn departments(request: Request) -> laravel::Result<Response> {
    let query = admin::query(&request);
    let (search, sort, direction, page) = match list_state(&query) {
        Ok(state) => state,
        Err(response) => return Ok(response),
    };
    let build = || {
        let mut q = db::table(DEPARTMENTS).filter(col("deleted_at").is_null());
        if !search.is_empty() {
            q = q.filter(col("name").contains(search.as_str()));
        }
        q
    };
    let total = build().count().await?;
    let (page, _) = admin::clamp_page(page, total, PER_PAGE);
    let rows = build()
        .select([col("ptah_departments.*")])
        .add_select([db::raw!("(SELECT COUNT(*) FROM ptah_roles r WHERE r.department_id = ptah_departments.id AND r.deleted_at IS NULL)").alias("roles_count")])
        .order_by(if direction == "desc" { col("name").desc() } else { col("name").asc() })
        .for_page(page, PER_PAGE)
        .get::<JsonRow>()
        .await?;
    let data: Vec<Value> = rows
        .iter()
        .map(|JsonRow(r)| {
            json!({
                "id": id_of(r), "name": str_or_empty(r, "name"), "description": r.get("description").cloned().unwrap_or(Value::Null),
                "roles_count": r.get("roles_count").and_then(Value::as_i64).unwrap_or(0), "is_active": truthy(r, "is_active"),
            })
        })
        .collect();
    Ok(Json(json!({
        "data": data,
        "meta": admin::meta(page, PER_PAGE, total, rows.len(), true),
        "state": { "search": search, "sort": sort, "direction": direction },
    }))
    .into_response())
}

/// `GET /ptah/api/admin/departments/{id}`.
pub async fn department(Params(id): Params<i64>) -> laravel::Result<Response> {
    let Some(row) = find(DEPARTMENTS, id).await? else { laravel::abort!(404) };
    Ok(Json(json!({ "id": id, "form": { "name": str_or_empty(&row, "name"), "description": str_or_empty(&row, "description"), "is_active": truthy(&row, "is_active") } })).into_response())
}

async fn save_department(request: &Request, editing: Option<Map<String, Value>>) -> laravel::Result<Response> {
    let body = admin::body(request);
    let current = editing.clone().unwrap_or_default();
    let name = if body.contains_key("name") { admin::text(&body, "name") } else { str_or_empty(&current, "name") };
    let description = if body.contains_key("description") { admin::text(&body, "description") } else { str_or_empty(&current, "description") };
    let is_active = admin::boolean(&body, "is_active", editing.as_ref().is_none_or(|r| truthy(r, "is_active")));
    let mut errors = Vec::new();
    let attr_name = t("attr_name").to_owned();
    if name.trim().is_empty() {
        errors.push(("name".to_owned(), admin::rule("v_required", &attr_name, None)));
    } else if name.chars().count() > 255 {
        errors.push(("name".to_owned(), admin::rule("v_max", &attr_name, Some(255))));
    }
    if description.chars().count() > 500 {
        errors.push(("description".to_owned(), admin::rule("v_max", "description", Some(500))));
    }
    if !errors.is_empty() {
        return Ok(admin::invalid(&errors));
    }
    let values = Values::new().set("name", name).set("description", nullable(description)).set("is_active", is_active).set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
    let message = match &editing {
        Some(row) => {
            db::table(DEPARTMENTS).filter(col("id").eq(id_of(row).unwrap_or(0))).update(values).await?;
            t("department_updated")
        }
        None => {
            db::table(DEPARTMENTS).insert(values.set("created_at", db::raw!("CURRENT_TIMESTAMP"))).await?;
            t("department_created")
        }
    };
    Ok(admin::outcome(vec![toast(message, "success")], Map::new(), Map::new(), false))
}

/// `POST /ptah/api/admin/departments`.
pub async fn store_department(request: Request) -> laravel::Result<Response> {
    save_department(&request, None).await
}

/// `PUT /ptah/api/admin/departments/{id}`.
pub async fn update_department(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    let Some(row) = find(DEPARTMENTS, id).await? else { laravel::abort!(404) };
    save_department(&request, Some(row)).await
}

/// `DELETE /ptah/api/admin/departments/{id}`: lixeira; os roles perdem o departamento.
pub async fn destroy_department(Params(id): Params<i64>) -> laravel::Result<Response> {
    let messages = if find(DEPARTMENTS, id).await?.is_some() {
        db::table(DEPARTMENTS).filter(col("id").eq(id)).update(Values::new().set("deleted_at", db::raw!("CURRENT_TIMESTAMP"))).await?;
        db::table("ptah_roles").filter(col("department_id").eq(id)).update(Values::new().set("department_id", db::Value::BigInteger(None))).await?;
        vec![toast(t("department_deleted"), "success")]
    } else {
        vec![toast(tr("company_delete_error", &[("message", t("record_not_found"))]), "danger")]
    };
    Ok(admin::outcome(messages, Map::new(), Map::new(), false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_e_chave_de_preferencias() {
        assert_eq!(slug("Matriz São Paulo"), "matriz-sao-paulo");
        assert_eq!(slug("  !!! "), "");
        // Fora de uma requisicao o modulo esta desligado: a chave e a de sempre.
        assert_eq!(preferences_key("orders", Some(2)), "crud.orders");
        assert_eq!(preferences_key("orders", None), "crud.orders");
        let open = crate::screens::Screen::new("sales-open", "sales").config_route("vendas/abertas");
        assert_eq!(screen_preferences_key(&open, None), "crud.sales", "a tabela, como o `crud.{{Model}}` do PHP");
        assert_eq!(screen_preferences_key(&crate::screens::Screen::new("sales..3.0", "sale_lines"), None), "crud.sale_lines");
    }

    #[test]
    fn estado_da_listagem() {
        let q = |v: Value| v.as_object().unwrap().clone();
        assert!(list_state(&q(json!({"sort": "email"}))).is_err(), "so por nome");
        assert!(list_state(&q(json!({"direction": "up"}))).is_err());
        let (search, sort, direction, page) = list_state(&q(json!({"search": "acme", "page": "3"}))).ok().unwrap();
        assert_eq!((search.as_str(), sort.as_str(), direction.as_str(), page), ("acme", "name", "asc", 3));
    }
}
