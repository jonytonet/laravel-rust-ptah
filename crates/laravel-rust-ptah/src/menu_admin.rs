//! O admin do menu (`/ptah-menu`, o `PtahMenuAdmin` do @ptah-ui/kit): o `MenuApiController` do ptah
//! PHP com o componente `MenuList` que ele roda — a lista paginada (busca, tipo, ordem), criar,
//! editar, ativar/desativar e excluir (lixeira, desvinculando os filhos de um grupo), com as regras
//! do PHP: URL segura, pai que existe e que nao fecha um ciclo, quem administra a estrutura
//! (`ptah::can_manage_structure`). Cada gravacao esquece a arvore guardada da sidebar.
//!
//! E os comandos `ptah:menu-sync` (o registro do app — os itens declarados no provider e as telas
//! com pagina — na tabela `menus`: `--prune`, `--dry-run`, `--fresh`) e `ptah:menu-cache-clear`.

use std::collections::HashMap;

use laravel::console::{Console, command};
use laravel::db::{self, Values, col};
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::admin;
use crate::config::scalar_text;
use crate::lang::{t, tr};
use crate::row::JsonRow;

const TABLE: &str = "menus";
const PER_PAGE: u64 = 20;
const SORTABLE: [&str; 2] = ["text", "link_order"];
const TYPES: [&str; 2] = ["menuLink", "menuGroup"];

fn denied() -> Response {
    (StatusCode::FORBIDDEN, Json(json!({ "message": t("permission_denied") }))).into_response()
}

/// O `boot()` da tela: quem administra a estrutura.
async fn gate(request: &Request) -> laravel::Result<bool> {
    crate::permission::can_manage_structure(request).await
}

fn id_of(row: &Map<String, Value>, key: &str) -> Option<i64> {
    match row.get(key) {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.parse().ok(),
        _ => None,
    }
}

fn s(row: &Map<String, Value>, key: &str) -> String {
    row.get(key).filter(|v| !v.is_null()).map(scalar_text).unwrap_or_default()
}

fn active(row: &Map<String, Value>) -> bool {
    match row.get("is_active") {
        Some(Value::Bool(b)) => *b,
        Some(v) => crate::render::php_truthy(v),
        None => false,
    }
}

/// A 422 do validador do Laravel (com o "(e mais N erros)" da mensagem).
fn invalid(errors: &[(String, String)]) -> Response {
    let first = errors.first().map(|(_, m)| m.clone()).unwrap_or_default();
    let message = match errors.len() {
        0 | 1 => first,
        2 => format!("{first} {}", t("v_more_one")),
        n => format!("{first} {}", tr("v_more_many", &[("n", &(n - 1).to_string())])),
    };
    let mut map = Map::new();
    for (field, text) in errors {
        let entry = map.entry(field.clone()).or_insert_with(|| json!([]));
        if let Some(list) = entry.as_array_mut() {
            list.push(json!(text));
        }
    }
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "message": message, "errors": map }))).into_response()
}

/// Os itens vivos (sem a lixeira).
async fn live() -> laravel::Result<Vec<Map<String, Value>>> {
    Ok(db::table(TABLE).filter(col("deleted_at").is_null()).get::<JsonRow>().await?.into_iter().map(|JsonRow(r)| r).collect())
}

async fn find(id: i64) -> laravel::Result<Option<Map<String, Value>>> {
    Ok(db::table(TABLE).filter(col("id").eq(id) & col("deleted_at").is_null()).first::<JsonRow>().await?.map(|JsonRow(r)| r))
}

/// `selfAndDescendants`: o item e todos abaixo dele (o `seen` corta um ciclo que ja exista).
pub(crate) fn self_and_descendants(rows: &[Map<String, Value>], id: i64) -> Vec<i64> {
    let mut children: HashMap<i64, Vec<i64>> = HashMap::new();
    for r in rows {
        if let (Some(rid), Some(parent)) = (id_of(r, "id"), id_of(r, "parent_id")) {
            children.entry(parent).or_default().push(rid);
        }
    }
    let mut out: Vec<i64> = Vec::new();
    let mut queue = vec![id];
    while !queue.is_empty() {
        let current = queue.remove(0);
        if out.contains(&current) {
            continue;
        }
        out.push(current);
        queue.extend(children.get(&current).cloned().unwrap_or_default());
    }
    out
}

/// A comparacao natural sem caixa (`SORT_NATURAL | SORT_FLAG_CASE`).
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    fn chunks(s: &str) -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        for c in s.to_lowercase().chars() {
            let digit = c.is_ascii_digit();
            match out.last_mut() {
                Some((d, text)) if *d == digit => text.push(c),
                _ => out.push((digit, c.to_string())),
            }
        }
        out
    }
    let (ca, cb) = (chunks(a), chunks(b));
    for (x, y) in ca.iter().zip(cb.iter()) {
        let ord = if x.0 && y.0 {
            let (nx, ny) = (x.1.trim_start_matches('0'), y.1.trim_start_matches('0'));
            nx.len().cmp(&ny.len()).then_with(|| nx.cmp(ny))
        } else {
            x.1.cmp(&y.1)
        };
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    ca.len().cmp(&cb.len())
}

/// `groups()`: os grupos que podem ser pai, com o caminho no rotulo ("Fiscal > Cadastro"); editando,
/// sem o proprio item e os descendentes.
pub(crate) fn groups(rows: &[Map<String, Value>], editing: Option<i64>) -> Vec<Value> {
    let blocked = editing.map(|id| self_and_descendants(rows, id)).unwrap_or_default();
    let by_id: HashMap<i64, &Map<String, Value>> = rows.iter().filter(|r| s(r, "type") == "menuGroup").filter_map(|r| id_of(r, "id").map(|id| (id, r))).collect();
    let mut all: Vec<&Map<String, Value>> = by_id.values().copied().collect();
    all.sort_by(|a, b| id_of(a, "link_order").unwrap_or(0).cmp(&id_of(b, "link_order").unwrap_or(0)).then_with(|| s(a, "text").cmp(&s(b, "text"))));
    let mut out: Vec<(i64, String)> = Vec::new();
    for g in all {
        let Some(id) = id_of(g, "id") else { continue };
        if blocked.contains(&id) {
            continue;
        }
        let mut names = vec![s(g, "text")];
        let mut seen = vec![id];
        let mut parent = id_of(g, "parent_id");
        while let Some(p) = parent {
            let Some(node) = by_id.get(&p).filter(|_| !seen.contains(&p)) else { break };
            seen.push(p);
            names.insert(0, s(node, "text"));
            parent = id_of(node, "parent_id");
        }
        out.push((id, names.join(" > ")));
    }
    out.sort_by(|a, b| natural(&a.1, &b.1));
    out.into_iter().map(|(id, text)| json!({ "id": id, "text": text })).collect()
}

fn row_json(row: &Map<String, Value>, parents: &HashMap<i64, String>) -> Value {
    let icon = s(row, "icon");
    let parent_id = id_of(row, "parent_id");
    json!({
        "id": id_of(row, "id"),
        "text": s(row, "text"),
        "url": row.get("url").filter(|v| !v.is_null()).map(scalar_text),
        "icon": if icon.is_empty() { "bx bx-circle".to_owned() } else { icon },
        "type": s(row, "type"),
        "target": s(row, "target"),
        "parent_id": parent_id,
        "parent": parent_id.and_then(|p| parents.get(&p).cloned()),
        "link_order": id_of(row, "link_order").unwrap_or(0),
        "is_active": active(row),
    })
}

// ── A tela ───────────────────────────────────────────────────────────────────

/// `GET /ptah-menu`: a pagina Inertia `Ptah/Admin/Menu` (o `PtahMenuAdmin`).
pub async fn page(request: Request) -> laravel::Result<Page> {
    if !gate(&request).await? {
        laravel::abort!(403);
    }
    let ptah = crate::shell::layout_props(&request).await?;
    Ok(inertia::render("Ptah/Admin/Menu", props! { title => t("navbar_admin_menu"), ptah => ptah, locale => crate::lang::current().code() }))
}

/// O WHERE da lista: fora da lixeira, a busca no `text` sem diferenciar maiusculas (o `like` do
/// builder e `ilike` no PostgreSQL; o PHP 1.67.3 passou a usar `LOWER(text) like`) e o tipo.
fn list_filter(search: &str, kind: &str) -> laravel::db::Condition {
    let mut filter = col("deleted_at").is_null();
    if !search.is_empty() {
        filter = filter & col("text").like(format!("%{search}%"));
    }
    if !kind.is_empty() {
        filter = filter & col("type").eq(kind.to_owned());
    }
    filter
}

/// `GET /ptah/api/admin/menu?search=&type=&sort=&direction=&page=`.
pub async fn index(request: Request) -> laravel::Result<Response> {
    if !gate(&request).await? {
        return Ok(denied());
    }
    let query = admin::query(&request);
    let sort = Some(admin::text(&query, "sort")).filter(|_| query.contains_key("sort")).unwrap_or_else(|| "link_order".into());
    let direction = Some(admin::text(&query, "direction")).filter(|_| query.contains_key("direction")).unwrap_or_else(|| "asc".into()).to_lowercase();
    let kind = admin::text(&query, "type");
    let mut errors = Vec::new();
    if !SORTABLE.contains(&sort.as_str()) {
        errors.push(("sort".to_owned(), tr("menu_sort_invalid", &[("columns", &SORTABLE.join(", "))])));
    }
    if direction != "asc" && direction != "desc" {
        errors.push(("direction".to_owned(), t("menu_direction_invalid").to_owned()));
    }
    if !kind.is_empty() && !TYPES.contains(&kind.as_str()) {
        errors.push(("type".to_owned(), t("menu_type_invalid").to_owned()));
    }
    if !errors.is_empty() {
        return Ok(invalid(&errors));
    }
    let search: String = admin::text(&query, "search").chars().take(255).collect();
    let page = admin::page_of(&query);

    let filter = list_filter(&search, &kind);
    let total = db::table(TABLE).filter(filter.clone()).count().await?;
    let ordered = if direction == "desc" { col(sort.as_str()).desc() } else { col(sort.as_str()).asc() };
    let rows: Vec<Map<String, Value>> = db::table(TABLE)
        .filter(filter)
        .order_by(ordered)
        .order_by(col("id").asc())
        .limit(PER_PAGE)
        .offset((page - 1) * PER_PAGE)
        .get::<JsonRow>()
        .await?
        .into_iter()
        .map(|JsonRow(r)| r)
        .collect();
    // O pai (`parent:id,text`), mesmo na lixeira (o eager load do PHP nao a exclui... o model a exclui).
    let all = live().await?;
    let parents: HashMap<i64, String> = all.iter().filter_map(|r| id_of(r, "id").map(|id| (id, s(r, "text")))).collect();
    let last = total.div_ceil(PER_PAGE).max(1);
    Ok(Json(json!({
        "data": rows.iter().map(|r| row_json(r, &parents)).collect::<Vec<_>>(),
        "meta": { "current_page": page, "last_page": last, "per_page": PER_PAGE, "total": total },
        "state": { "search": search, "type": kind, "sort": sort, "direction": direction },
        "groups": groups(&all, None),
    }))
    .into_response())
}

/// `GET /ptah/api/admin/menu/{id}`: o item como o modal de editar abre, e os grupos possiveis.
pub async fn show(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    if !gate(&request).await? {
        return Ok(denied());
    }
    let Some(row) = find(id).await? else { laravel::abort!(404) };
    let all = live().await?;
    let icon = row.get("icon").filter(|v| !v.is_null()).map_or_else(|| "bx bx-circle".to_owned(), scalar_text);
    Ok(Json(json!({
        "data": {
            "id": id, "text": s(&row, "text"), "url": s(&row, "url"), "icon": icon, "type": s(&row, "type"),
            "target": s(&row, "target"), "parent_id": id_of(&row, "parent_id"), "link_order": id_of(&row, "link_order").unwrap_or(0),
            "is_active": active(&row),
        },
        "groups": groups(&all, Some(id)),
    }))
    .into_response())
}

/// O formulario do componente (`create()`/`edit()` + o `fill` do controller).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Form {
    pub text: String,
    pub url: String,
    pub icon: String,
    pub kind: String,
    pub target: String,
    pub parent_id: Option<i64>,
    pub link_order: i64,
    pub is_active: bool,
}

impl Form {
    fn blank() -> Self {
        Self { text: String::new(), url: String::new(), icon: "bx bx-circle".into(), kind: "menuLink".into(), target: "_self".into(), parent_id: None, link_order: 0, is_active: true }
    }

    fn of(row: &Map<String, Value>) -> Self {
        Self {
            text: s(row, "text"),
            url: s(row, "url"),
            icon: row.get("icon").filter(|v| !v.is_null()).map_or_else(|| "bx bx-circle".to_owned(), scalar_text),
            kind: s(row, "type"),
            target: s(row, "target"),
            parent_id: id_of(row, "parent_id"),
            link_order: id_of(row, "link_order").unwrap_or(0),
            is_active: active(row),
        }
    }

    /// `fill`: so os campos que o pedido traz; o resto fica.
    fn fill(&mut self, body: &Map<String, Value>) {
        let text = |k: &str| match body.get(k) {
            None | Some(Value::Null) => String::new(),
            Some(Value::Bool(true)) => "1".into(),
            Some(Value::Bool(false)) => String::new(),
            Some(v) if v.is_array() || v.is_object() => "Array".into(),
            Some(v) => scalar_text(v),
        };
        if body.contains_key("text") {
            self.text = text("text");
        }
        if body.contains_key("url") {
            self.url = text("url");
        }
        if body.contains_key("icon") {
            self.icon = text("icon");
        }
        if body.contains_key("type") {
            self.kind = text("type");
        }
        if body.contains_key("target") {
            self.target = text("target");
        }
        if let Some(parent) = body.get("parent_id") {
            self.parent_id = match parent {
                Value::Null => None,
                Value::String(s) if s.is_empty() => None,
                v if crate::php::value_is_numeric(v) => Some(crate::php::float_of(v) as i64),
                _ => Some(-1),
            };
        }
        if body.contains_key("link_order") {
            self.link_order = admin::integer(body, "link_order");
        }
        if body.contains_key("is_active") {
            self.is_active = admin::boolean(body, "is_active", false);
        }
    }

    /// As regras do `MenuList::rules()` (+ as mensagens proprias do PHP).
    pub(crate) fn validate(&self, editing: Option<i64>, rows_all: &[Map<String, Value>], live_rows: &[Map<String, Value>]) -> Vec<(String, String)> {
        let mut errors = Vec::new();
        if self.text.is_empty() {
            errors.push(("text".into(), t("menu_text_required").to_owned()));
        } else if self.text.chars().count() > 255 {
            errors.push(("text".into(), admin::rule("v_max", "text", Some(255))));
        }
        if self.url.chars().count() > 2048 {
            errors.push(("url".into(), admin::rule("v_max", "url", Some(2048))));
        }
        if !self.url.is_empty() && !crate::menu::safe_url(&self.url) {
            errors.push(("url".into(), t("menu_url_unsafe").to_owned()));
        }
        if self.icon.chars().count() > 100 {
            errors.push(("icon".into(), admin::rule("v_max", "icon", Some(100))));
        }
        if self.kind.is_empty() {
            errors.push(("type".into(), admin::rule("v_required", "type", None)));
        } else if !TYPES.contains(&self.kind.as_str()) {
            errors.push(("type".into(), admin::rule("v_selected", "type", None)));
        }
        if self.target.is_empty() {
            errors.push(("target".into(), admin::rule("v_required", "target", None)));
        } else if !["_self", "_blank"].contains(&self.target.as_str()) {
            errors.push(("target".into(), admin::rule("v_selected", "target", None)));
        }
        if let Some(parent) = self.parent_id {
            // `exists:menus,id`: a regra nao conhece a lixeira.
            if !rows_all.iter().any(|r| id_of(r, "id") == Some(parent)) {
                errors.push(("parent_id".into(), t("menu_parent_missing").to_owned()));
            } else if parent != 0
                && let Some(id) = editing
                && self_and_descendants(live_rows, id).contains(&parent)
            {
                errors.push(("parent_id".into(), t("menu_parent_cycle").to_owned()));
            }
        }
        if self.link_order < 0 {
            errors.push(("link_order".into(), admin::rule("v_min_number", "link order", Some(0))));
        }
        errors
    }
}

async fn all_ids() -> laravel::Result<Vec<Map<String, Value>>> {
    Ok(db::table(TABLE).select(["id"]).get::<JsonRow>().await?.into_iter().map(|JsonRow(r)| r).collect())
}

/// `save()`: valida e grava; a resposta do `menuAnswer` (um toast `danger` e a recusa).
async fn save(request: &Request, mut form: Form, editing: Option<i64>) -> laravel::Result<Response> {
    form.fill(&admin::body(request));
    let errors = form.validate(editing, &all_ids().await?, &live().await?);
    if !errors.is_empty() {
        return Ok(invalid(&errors));
    }
    let user = crate::permission::service::user_of(request).await?;
    let values = Values::new()
        .set("text", form.text.clone())
        .set("url", if form.kind == "menuGroup" || form.url.is_empty() { None } else { Some(form.url.clone()) })
        .set("icon", if form.icon.is_empty() { "bx bx-circle".to_owned() } else { form.icon.clone() })
        .set("type", form.kind.clone())
        .set("target", form.target.clone())
        .set("parent_id", form.parent_id.filter(|p| *p != 0))
        .set("link_order", form.link_order)
        .set("is_active", form.is_active)
        .set("updated_by", user)
        .set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
    let written = match editing {
        Some(id) => db::table(TABLE).filter(col("id").eq(id)).update(values).await.map(|_| tr("menu_item_updated", &[("text", &form.text)])),
        None => db::table(TABLE).insert(values.set("created_by", user).set("created_at", db::raw!("CURRENT_TIMESTAMP"))).await.map(|_| tr("menu_item_created", &[("text", &form.text)])),
    };
    let messages = match written {
        Ok(text) => {
            crate::menu::clear_cache().await?;
            vec![admin::toast(text, "success")]
        }
        // Um erro do banco (SQL, valores) so em debug; fora dele a frase generica e o log
        // (MenuList::save do PHP 1.67.4).
        Err(e) => {
            tracing::error!(error = %e, "ptah: the menu item was not saved");
            let text = if laravel::config().app.debug { tr("crud_save_error", &[("message", &e.to_string())]) } else { t("crud_save_error_generic").to_owned() };
            vec![admin::toast(text, "danger")]
        }
    };
    Ok(admin::outcome(messages, Map::new(), Map::new(), false))
}

/// `POST /ptah/api/admin/menu`.
pub async fn store(request: Request) -> laravel::Result<Response> {
    if !gate(&request).await? {
        return Ok(denied());
    }
    save(&request, Form::blank(), None).await
}

/// `PUT /ptah/api/admin/menu/{id}`.
pub async fn update(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    if !gate(&request).await? {
        return Ok(denied());
    }
    let Some(row) = find(id).await? else { laravel::abort!(404) };
    save(&request, Form::of(&row), Some(id)).await
}

/// `POST /ptah/api/admin/menu/{id}/toggle`.
pub async fn toggle(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    if !gate(&request).await? {
        return Ok(denied());
    }
    let Some(row) = find(id).await? else { laravel::abort!(404) };
    let now = !active(&row);
    let user = crate::permission::service::user_of(&request).await?;
    db::table(TABLE)
        .filter(col("id").eq(id))
        .update(Values::new().set("is_active", now).set("updated_by", user).set("updated_at", db::raw!("CURRENT_TIMESTAMP")))
        .await?;
    crate::menu::clear_cache().await?;
    let mut extra = Map::new();
    extra.insert("is_active".into(), json!(now));
    Ok(admin::outcome(vec![admin::toast(t(if now { "menu_item_activated" } else { "menu_item_deactivated" }), "success")], Map::new(), extra, false))
}

/// `DELETE /ptah/api/admin/menu/{id}`: para a lixeira; os filhos de um grupo ficam na raiz.
pub async fn destroy(Params(id): Params<i64>, request: Request) -> laravel::Result<Response> {
    if !gate(&request).await? {
        return Ok(denied());
    }
    // Um id que nao existe (ou ja na lixeira) e 404, como show/update/toggle — sem o "No query
    // results for model [...]" do Eloquent (PHP 1.67.3).
    let messages = match find(id).await? {
        None => return Ok((StatusCode::NOT_FOUND, Json(json!({ "message": t("menu_not_found") }))).into_response()),
        Some(row) => {
            if s(&row, "type") == "menuGroup" {
                db::table(TABLE).filter(col("parent_id").eq(id)).update(Values::new().set("parent_id", Option::<i64>::None).set("updated_at", db::raw!("CURRENT_TIMESTAMP"))).await?;
            }
            let user = crate::permission::service::user_of(&request).await?;
            let gone = db::table(TABLE)
                .filter(col("id").eq(id))
                .update(Values::new().set("deleted_at", db::raw!("CURRENT_TIMESTAMP")).set("deleted_by", user))
                .await;
            match gone {
                Ok(_) => {
                    crate::menu::clear_cache().await?;
                    vec![admin::toast(t("menu_item_deleted"), "success")]
                }
                // O erro de banco: o log e, sem debug, a frase generica (MenuList::delete 1.67.4).
                Err(e) => {
                    tracing::error!(error = %e, "ptah: the menu item was not deleted");
                    let text = if laravel::config().app.debug { tr("menu_delete_error", &[("message", &e.to_string())]) } else { t("crud_delete_error_generic").to_owned() };
                    vec![admin::toast(text, "danger")]
                }
            }
        }
    };
    Ok(admin::outcome(messages, Map::new(), Map::new(), false))
}

// ── Os comandos ──────────────────────────────────────────────────────────────

async fn has_menus_table() -> bool {
    crate::catalog::Catalog::default().has_table(TABLE).await.unwrap_or(false)
}

/// `ptah:menu-cache-clear`: forgets the cached tree of the sidebar (after changing `menus` from outside).
#[command("ptah:menu-cache-clear")]
pub async fn cache_clear(console: &mut Console) -> laravel::Result<u8> {
    crate::menu::clear_cache().await?;
    console.info("Menu cache cleared.");
    Ok(0)
}

/// Um item do registro do app (o MenuRegistry do PHP): os itens declarados no provider e, depois
/// deles, as telas com pagina que nenhum aponta (`ptah_menu.rs` do `ptah:blueprint` declara grupos).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Entry {
    pub text: String,
    pub url: Option<String>,
    pub icon: String,
    pub order: i64,
    pub children: Vec<Entry>,
}

pub(crate) fn registry(nodes: &[Value]) -> Vec<Entry> {
    nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            let map = node.as_object().cloned().unwrap_or_default();
            let group = s(&map, "type") == "menuGroup";
            Entry {
                text: crate::menu::label_of(node),
                url: if group { None } else { Some(s(&map, "url")).filter(|u| !u.is_empty()) },
                icon: Some(s(&map, "icon")).filter(|i| !i.is_empty()).unwrap_or_else(|| "bx bx-circle".into()),
                order: i as i64 + 1,
                children: if group { registry(crate::menu::children_of(node)) } else { Vec::new() },
            }
        })
        .collect()
}

async fn app_registry() -> laravel::Result<Vec<Entry>> {
    let visible: Vec<crate::screens::Screen> = crate::screens::all().into_iter().filter(|s| s.page.is_some() && s.in_menu).collect();
    let titles = crate::menu::titles(&visible).await?;
    Ok(registry(&crate::menu::config_tree(crate::menu::declared(), &visible, &titles)))
}

async fn find_id(kind: &str, parent: Option<i64>, by: &str, value: &str) -> laravel::Result<Option<i64>> {
    let mut filter = col("type").eq(kind.to_owned()) & col(by).eq(value.to_owned());
    filter = match parent {
        Some(p) => filter & col("parent_id").eq(p),
        None => filter & col("parent_id").is_null(),
    };
    Ok(db::table(TABLE).filter(filter).first::<JsonRow>().await?.and_then(|JsonRow(r)| id_of(&r, "id")))
}

/// Um link (pela URL dentro do pai) ou um grupo (pelo texto dentro do pai): atualiza ou cria.
async fn sync_entry(entry: &Entry, parent: Option<i64>, synced: &mut Vec<i64>, counts: &mut [u64; 3]) -> laravel::Result<()> {
    let group = entry.url.is_none();
    let (kind, by, key) = if group { ("menuGroup", "text", entry.text.clone()) } else { ("menuLink", "url", entry.url.clone().unwrap_or_default()) };
    let existing = find_id(kind, parent, by, &key).await?;
    let id = match existing {
        Some(id) => {
            let mut values = Values::new().set("icon", entry.icon.clone()).set("link_order", entry.order).set("is_active", true).set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
            if !group {
                values = values.set("text", entry.text.clone());
            }
            db::table(TABLE).filter(col("id").eq(id)).update(values).await?;
            id
        }
        None => db::table(TABLE)
            .insert_get_id(
                Values::new()
                    .set("parent_id", parent)
                    .set("text", entry.text.clone())
                    .set("url", entry.url.clone())
                    .set("icon", entry.icon.clone())
                    .set("type", kind)
                    .set("target", "_self")
                    .set("link_order", entry.order)
                    .set("is_active", true)
                    .set("created_at", db::raw!("CURRENT_TIMESTAMP"))
                    .set("updated_at", db::raw!("CURRENT_TIMESTAMP")),
                "id",
            )
            .await?,
    };
    synced.push(id);
    match (group, parent) {
        (true, _) => counts[0] += 1,
        (false, Some(_)) => counts[1] += 1,
        (false, None) => counts[2] += 1,
    }
    for child in &entry.children {
        Box::pin(sync_entry(child, Some(id), synced, counts)).await?;
    }
    Ok(())
}

/// Os ativos que nao estao no registro (`stale`).
async fn stale(synced: &[i64]) -> laravel::Result<Vec<Map<String, Value>>> {
    let keep: Vec<i64> = if synced.is_empty() { vec![0] } else { synced.to_vec() };
    Ok(db::table(TABLE)
        .select(["id", "type", "text", "url"])
        .filter(col("is_active").eq(true) & col("deleted_at").is_null() & col("id").is_not_in(keep))
        .order_by("type")
        .order_by("text")
        .get::<JsonRow>()
        .await?
        .into_iter()
        .map(|JsonRow(r)| r)
        .collect())
}

fn list_stale(console: &mut Console, items: &[Map<String, Value>], title: &str) {
    if items.is_empty() {
        console.line("  Nothing to deactivate: every active item is in the registry.");
        return;
    }
    console.warn(format!("{title}: {} item(s) not in the menu registry", items.len()));
    console.line("  (Includes items created in the menu editor that are not in the registry.)");
    for item in items {
        let url = s(item, "url");
        console.line(format!("  - #{} [{}] {}{}", id_of(item, "id").unwrap_or(0), s(item, "type"), s(item, "text"), if url.is_empty() { String::new() } else { format!("  {url}") }));
    }
}

/// O que o `--prune --dry-run` manteria: o mesmo casamento do sync, sem gravar.
async fn keep_ids(entries: &[Entry], parent: Option<i64>, out: &mut Vec<i64>) -> laravel::Result<()> {
    for entry in entries {
        let group = entry.url.is_none();
        let found = if group { find_id("menuGroup", parent, "text", &entry.text).await? } else { find_id("menuLink", parent, "url", entry.url.as_deref().unwrap_or_default()).await? };
        if let Some(id) = found {
            out.push(id);
            Box::pin(keep_ids(&entry.children, Some(id), out)).await?;
        }
    }
    Ok(())
}

/// `ptah:menu-sync`: the registry of the app (the items of the provider and the screens with a page) into the `menus` table.
#[command("ptah:menu-sync")]
pub async fn sync(
    /// DELETES every row of `menus` first (destructive; asks before).
    #[arg(long)]
    fresh: bool,
    /// With --fresh, does not ask (scripts).
    #[arg(long)]
    force: bool,
    /// Deactivates (is_active = false, never deletes) the active items that left the registry.
    #[arg(long)]
    prune: bool,
    /// With --prune, only lists what would be deactivated.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    if !has_menus_table().await {
        console.error("The menus table does not exist: turn on the menu module (PTAH_MODULE_MENU=true) and run `laravel migrate`.");
        return Ok(1);
    }
    let registry = app_registry().await?;
    if fresh {
        if !force && !console.confirm("--fresh DELETES every menu item, including the ones created in the menu editor. Prefer --prune. Continue?").default(false).await? {
            console.warn("Aborted — nothing deleted.");
            return Ok(1);
        }
        console.warn("Clearing menus table...");
        db::table(TABLE).filter(col("id").is_not_null()).delete().await?;
    }
    if prune && dry_run {
        let mut keep = Vec::new();
        keep_ids(&registry, None, &mut keep).await?;
        let items = stale(&keep).await?;
        list_stale(console, &items, "Would deactivate (dry run, nothing written)");
        return Ok(0);
    }
    console.info("Syncing menu structure...");
    let mut synced = Vec::new();
    let mut counts = [0u64; 3];
    for entry in &registry {
        sync_entry(entry, None, &mut synced, &mut counts).await?;
    }
    let mut pruned = 0;
    if prune {
        let items = stale(&synced).await?;
        list_stale(console, &items, "Deactivating");
        if !items.is_empty() {
            let ids: Vec<i64> = items.iter().filter_map(|r| id_of(r, "id")).collect();
            db::table(TABLE).filter(col("id").is_in(ids)).update(Values::new().set("is_active", false).set("updated_at", db::raw!("CURRENT_TIMESTAMP"))).await?;
            console.line("  Reversible: set is_active = true on an item (or use the menu editor) to bring it back.");
        }
        pruned = items.len();
    }
    // Sempre: a sidebar seguia com o menu antigo ate o cache vencer.
    crate::menu::clear_cache().await?;
    console.success("Menu synced successfully!");
    if prune {
        console.line(format!("  Deactivated (no longer in the registry): {pruned}"));
    }
    console.line(format!("  Groups: {} | Links: {} | Flat links: {}", counts[0], counts[1], counts[2]));
    console.line("  -> Refresh your browser to see the updated menu.");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busca_da_lista_sem_diferenciar_maiusculas() {
        use laravel::config::database::{ConnectionConfig, Database};
        use laravel::db::DatabaseManager;
        let conn = DatabaseManager::new(&Database::default(), std::env::temp_dir()).connect(ConnectionConfig::new("postgres://ptah:ptah@127.0.0.1:1/ptah")).expect("conexao preguicosa");
        let sql = conn.table(TABLE).filter(list_filter("Cadastro", "menuGroup")).to_sql().expect("compila").text().to_owned();
        assert!(sql.contains(r#""text"::text ilike"#), "{sql}");
        assert!(sql.contains(r#""type" = "#) && sql.contains("deleted_at"), "{sql}");
        let sql = conn.table(TABLE).filter(list_filter("", "")).to_sql().expect("compila").text().to_owned();
        assert!(!sql.contains("ilike"), "{sql}");
    }

    fn rows() -> Vec<Map<String, Value>> {
        [
            json!({"id": 1, "type": "menuGroup", "text": "Fiscal", "parent_id": null, "link_order": 2}),
            json!({"id": 2, "type": "menuGroup", "text": "Cadastro", "parent_id": 1, "link_order": 1}),
            json!({"id": 3, "type": "menuGroup", "text": "Compras", "parent_id": null, "link_order": 1}),
            json!({"id": 4, "type": "menuGroup", "text": "Cadastro", "parent_id": 3, "link_order": 1}),
            json!({"id": 5, "type": "menuLink", "text": "Notas", "parent_id": 2, "link_order": 0}),
            json!({"id": 6, "type": "menuGroup", "text": "Item 10", "parent_id": null, "link_order": 0}),
            json!({"id": 7, "type": "menuGroup", "text": "item 9", "parent_id": null, "link_order": 0}),
        ]
        .into_iter()
        .map(|v| v.as_object().cloned().unwrap())
        .collect()
    }

    #[test]
    fn grupos_com_caminho_e_sem_ciclo() {
        let g = groups(&rows(), None);
        let texts: Vec<&str> = g.iter().map(|v| v["text"].as_str().unwrap()).collect();
        assert_eq!(texts, ["Compras", "Compras > Cadastro", "Fiscal", "Fiscal > Cadastro", "item 9", "Item 10"]);
        // Editando o Fiscal: nem ele nem o Cadastro de baixo.
        let g = groups(&rows(), Some(1));
        assert!(!g.iter().any(|v| v["id"] == 1 || v["id"] == 2));
        assert_eq!(self_and_descendants(&rows(), 1), [1, 2, 5]);
    }

    #[test]
    fn validacao_do_formulario() {
        let all = rows();
        let mut f = Form::blank();
        let errors = f.validate(None, &all, &all);
        assert_eq!(errors[0], ("text".to_owned(), "O texto do menu é obrigatório.".to_owned()));
        f.text = "Relatorios".into();
        f.url = "javascript:alert(1)".into();
        f.kind = "menuX".into();
        f.parent_id = Some(99);
        f.link_order = -1;
        let fields: Vec<String> = f.validate(None, &all, &all).into_iter().map(|(k, _)| k).collect();
        assert_eq!(fields, ["url", "type", "parent_id", "link_order"]);
        // O pai igual a um descendente fecha um ciclo.
        let mut f = Form::of(&all[0]);
        f.target = "_self".into();
        f.parent_id = Some(2);
        assert_eq!(f.validate(Some(1), &all, &all)[0].1, t("menu_parent_cycle"));
        // Um texto que nao e numero vira -1 (falha no exists).
        let mut f = Form::blank();
        f.fill(json!({"parent_id": "abc", "text": "X", "link_order": "3", "is_active": "0"}).as_object().unwrap());
        assert_eq!((f.parent_id, f.link_order, f.is_active, f.text.as_str()), (Some(-1), 3, false, "X"));
        f.fill(json!({"parent_id": ""}).as_object().unwrap());
        assert_eq!(f.parent_id, None);
    }

    #[test]
    fn registro_do_app() {
        let tree = vec![
            json!({"label": "Painel", "url": "/dashboard", "icon": "bx bx-home", "type": "menuLink", "children": []}),
            json!({"label": "Cadastros", "type": "menuGroup", "icon": "", "children": [{"label": "Clientes", "url": "/customers", "type": "menuLink", "children": []}]}),
        ];
        let r = registry(&tree);
        assert_eq!(r[0], Entry { text: "Painel".into(), url: Some("/dashboard".into()), icon: "bx bx-home".into(), order: 1, children: Vec::new() });
        assert_eq!(r[1].url, None);
        assert_eq!(r[1].icon, "bx bx-circle");
        assert_eq!(r[1].children[0].url.as_deref(), Some("/customers"));
        assert_eq!(natural("Item 9", "item 10"), std::cmp::Ordering::Less);
    }
}
