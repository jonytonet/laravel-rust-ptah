//! Escrita no contrato da API headless do ptah PHP: `{id}`, `create`,
//! `{id}/duplicate`, `store`, `update`, `destroy` (types.ts: FormPayload,
//! SaveResult, ActionResult).
//!
//! So os campos do formulario da config sao gravados: o resto do corpo e
//! ignorado (nada de atribuicao em massa). `id` e as colunas de auditoria
//! ficam com o motor.
//!
//! O corpo e `{"data": {...}}` (JSON) ou, com arquivos, multipart: `data` (o JSON em
//! texto) e `files[campo]` — o update com arquivo chega por POST (o PHP aceita PUT e POST).
//!
//! A gravacao segue o `save()` do HasCrudForm: valida (regras, opcoes do select, valor do
//! searchdropdown, arquivos, unique), monta so os campos do formulario, aplica as mascaras
//! (`colsMask`, `colsMaskTransform`, dinheiro em centavos), guarda os arquivos, chama os
//! hooks da tela (`ptah::CrudHooks`), grava e responde o SaveResult.

use std::collections::HashMap;

use laravel::db::{self, Values, col};
use laravel::http::UploadedFile;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::catalog::{Catalog, is_plain};
use crate::coerce;
use crate::config::{Col, ScreenConfig, scalar_text};
use crate::gate::{self, Action};
use crate::hooks::{self, CrudHooks, HookContext, HookError, Record};
use crate::lang::{t, tr};
use crate::listing::screen_config;
use crate::row::JsonRow;
use crate::screens::Screen;
use crate::{mask, relations, render, sd, upload, validate};

// ── O schema do formulario ──────────────────────────────────────────────────

/// O tipo do campo no formulario: um booleano NOT NULL e um switch (isBooleanToggle).
fn field_type(c: &Col) -> String {
    if c.kind == "boolean" && !c.nullable && !c.data_type.is_empty() { "switch".to_owned() } else { c.kind.clone() }
}

/// A mascara do campo: `colsMask`. Uma coluna em centavos (`colsRendererCents`) sem mascara
/// edita o inteiro gravado, como no PHP ("The form still edits the stored integer", 1.57.0;
/// paridade 1.67.6: o Rust convertia para reais so aqui, e o mesmo registro abria 12345 no
/// PHP e 123.45 no Rust).
fn mask_name(c: &Col) -> Option<String> {
    let own = c.text("colsMask");
    (!own.trim().is_empty()).then(|| own.trim().to_owned())
}

/// `maskEmptyIsNull`: `colsMaskEmpty` (null|zero) decide; senao, a coluna aceitar nulo.
fn mask_empty_is_null(c: &Col) -> bool {
    match c.text("colsMaskEmpty").trim().to_ascii_lowercase().as_str() {
        "null" => true,
        "zero" => false,
        _ => c.nullable && !c.data_type.is_empty(),
    }
}

fn masked(c: &Col) -> bool {
    mask_name(c).is_some() || !c.text("colsMaskTransform").trim().is_empty()
}

/// A definicao dos campos do formulario, para o `schema`.
pub fn fields(cfg: &ScreenConfig) -> Vec<Value> {
    cfg.form()
        .map(|c| {
            let name = mask_name(c);
            let registered = name.as_deref().and_then(mask::get);
            let mut field = json!({
                "field": c.field, "label": c.label, "type": field_type(c), "required": cfg.field_is_required(c),
                "readonly": !c.editable,
                "options": c.options.as_ref().map(|o| o.iter().map(|(label, value)| json!({ "label": label, "value": value })).collect::<Vec<_>>()),
                "mask": name,
                "maskPatterns": registered.as_ref().filter(|m| !m.patterns.is_empty()).map(|m| m.patterns.clone()),
                "placeholder": c.placeholder, "help": c.help,
                "block": c.block, "accept": upload::accept(c), "lookup": lookup(cfg, c),
                "maskPlaceholder": registered.as_ref().and_then(mask::Mask::placeholder),
                "inputMode": registered.as_ref().map(|m| m.input_mode()),
                "maxLength": registered.as_ref().and_then(mask::Mask::max_length),
                "emptyNull": masked(c) && mask_empty_is_null(c),
            });
            if crate::repeater::is(c) {
                field["repeater"] = crate::repeater::schema(c);
            }
            field
        })
        .collect()
}

/// As opcoes do searchdropdown (`colsSD*`) que o cliente nao deduz; null nos outros tipos.
fn lookup(cfg: &ScreenConfig, c: &Col) -> Value {
    if c.kind != "searchdropdown" && !crate::links::is(c) {
        return Value::Null;
    }
    let parent = Some(c.text("colsSDDependsOn")).filter(|p| !p.is_empty());
    let parent_label = parent.as_ref().map(|p| cfg.find(p).map_or_else(|| p.clone(), |pc| pc.label.clone()));
    json!({
        "placeholder": Some(c.text("colsSDPlaceholder")).filter(|s| !s.is_empty()),
        "startList": if c.text("colsSDStartList") == "top" { "top" } else { "bottom" },
        "dependsOn": parent,
        "dependsOnLabel": parent_label,
    })
}

// ── O payload do formulario ─────────────────────────────────────────────────

fn title(cfg: &ScreenConfig, editing: bool) -> String {
    let prefix = t(if editing { "modal_edit_prefix" } else if cfg.feminine { "modal_new_prefix_f" } else { "modal_new_prefix" });
    format!("{prefix} {}", cfg.title_singular)
}

fn subtitle(cfg: &ScreenConfig, editing: bool) -> &'static str {
    t(if cfg.form().any(|c| cfg.field_is_required(c)) {
        "form_required_hint"
    } else if editing {
        "modal_edit_subtitle"
    } else {
        "modal_create_subtitle"
    })
}

/// O escopo da empresa ativa e as travas (master/detail) numa consulta de um registro
/// (`scopedQuery`): um id forjado nao alcanca outra empresa nem outro pai.
fn scoped(query: db::Builder, screen: &Screen, cfg: &ScreenConfig, scope: Option<&(String, i64)>) -> db::Builder {
    let query = match scope {
        Some((field, company)) => query.filter(col(field.as_str()).eq(*company)),
        None => query,
    };
    match crate::details::locked_condition(screen, cfg, false) {
        Some(locked) => query.filter(locked),
        None => query,
    }
}

/// A linha `id` da tela, ainda nao excluida, da empresa ativa e dentro das travas. `id` vai no
/// tipo da coluna. Os atributos das colunas negadas a esta pessoa nao saem daqui.
async fn find(screen: &Screen, cfg: &ScreenConfig, id: &str, scope: Option<&(String, i64)>) -> laravel::Result<Option<Map<String, Value>>> {
    let Ok(key) = coerce::to_db(&Value::String(id.to_owned()), cfg.column_type("id").unwrap_or("bigint"), false, "id") else {
        return Ok(None);
    };
    let mut query = scoped(db::table(screen.table.as_str()).filter(col("id").eq(key)), screen, cfg, scope);
    if cfg.soft_deletes() {
        query = query.filter(col("deleted_at").is_null());
    }
    let Some(JsonRow(mut row)) = query.first::<JsonRow>().await? else { return Ok(None) };
    crate::permission::strip_denied(&mut row, &cfg.denied);
    crate::links::fill(cfg, &mut row).await?;
    Ok(Some(row))
}

/// A linha inteira pelo id (as regras de notificacao: os placeholders sao filtrados por elas).
/// Uma falha aqui nunca derruba a gravacao.
async fn raw_row(table: &str, cfg: &ScreenConfig, id: &Value) -> Option<Map<String, Value>> {
    let key = coerce::to_db(id, cfg.column_type("id").unwrap_or("bigint"), false, "id").ok()?;
    db::table(table).filter(col("id").eq(key)).first::<JsonRow>().await.ok().flatten().map(|JsonRow(row)| row)
}

/// As regras `notifications.rules` da tela para um evento (`created`, `updated`, `deleted`): o
/// `SendsCrudNotifications` do PHP, depois de gravar. `before`: a linha antes de uma edicao (o
/// `updated` so sai quando algo mudou).
async fn notify(table: &str, cfg: &ScreenConfig, event: &str, id: &Value, before: Option<&Map<String, Value>>, request: &Request) {
    let Some(rules) = crate::notification::crud::Rules::load(table).await else { return };
    if !rules.wants(event) {
        return;
    }
    let Some(row) = raw_row(table, cfg, id).await else { return };
    if before.is_some_and(|b| !crate::notification::crud::changed(b, &row)) {
        return;
    }
    rules.fire(event, &row, request).await;
}

/// O formulario aberto: os valores, o rotulo de cada searchdropdown preenchido e a URL de
/// cada imagem salva (`labels`/`previews` do FormPayload).
pub(crate) async fn payload(cfg: &ScreenConfig, data: Map<String, Value>, row: Option<&Map<String, Value>>, editing: bool) -> laravel::Result<Value> {
    let mut catalog = Catalog::with(&cfg.table, cfg.columns.clone());
    let mut labels = Map::new();
    let mut previews = Map::new();
    for c in cfg.form() {
        let Some(value) = data.get(&c.field).filter(|v| !crate::filters::empty_value(v)) else { continue };
        if c.kind == "searchdropdown" {
            let mut source = row.cloned().unwrap_or_default();
            source.insert(c.field.clone(), value.clone());
            if let Some(label) = sd_label(&mut catalog, cfg, c, value, &source).await? {
                labels.insert(c.field.clone(), Value::String(label));
            }
        }
        if c.kind == "image" {
            if let Value::String(path) = value {
                previews.insert(c.field.clone(), Value::String(upload::url(c, path).await));
            }
        }
    }
    Ok(json!({ "data": data, "labels": labels, "title": title(cfg, editing), "subtitle": subtitle(cfg, editing), "previews": previews }))
}

/// Os valores do registro como o formulario os quer (o dinheiro em centavos fica o inteiro
/// gravado, como no PHP).
pub(crate) fn form_data(cfg: &ScreenConfig, row: &Map<String, Value>) -> Map<String, Value> {
    let mut data: Map<String, Value> = cfg
        .form()
        .map(|c| {
            // Uma senha (ou coluna escondida) abre VAZIA: o valor guardado nunca vai ao navegador,
            // e vazio ao gravar mantem o atual (o openEdit do PHP, 1.48.0).
            let value = if cfg.write_only(c) { Value::String(String::new()) } else { temporal_form_value(c, row.get(&c.field).cloned().unwrap_or(Value::Null)) };
            (c.field.clone(), value)
        })
        .collect();
    // A chave vai junto, como no PHP (o openEdit poe `getKeyName()` no formData; paridade 1.67.6).
    if let Some(id) = row.get("id") {
        data.insert("id".into(), id.clone());
    }
    crate::rich_text::clean_fields(cfg, &mut data);
    crate::repeater::tidy(cfg, &mut data, true);
    crate::links::tidy(cfg, &mut data, true);
    data
}

/// O valor de um campo no formulario novo (o `prepareCreate` do PHP): o `colsDefaultValue` (num
/// booleano, ligado/desligado); sem ele, uma switch (booleano NOT NULL) segue o DEFAULT da coluna
/// (paridade 1.67.6: `active boolean DEFAULT true` abria desligado no Rust e ligado no PHP).
pub(crate) fn blank_value(cfg: &ScreenConfig, c: &Col) -> Value {
    let on = |text: &str| {
        let t = text.trim().to_lowercase();
        let t = t.split("::").next().unwrap_or_default().trim_matches(|ch: char| ch == ' ' || ch == '(' || ch == ')' || ch == '\'' || ch == '"');
        matches!(t, "1" | "true" | "t" | "y" | "yes" | "on" | "s" | "sim")
    };
    match c.default.as_ref().filter(|d| !d.is_null() && d.as_str() != Some("")) {
        Some(d) if c.kind == "boolean" => Value::Bool(match d {
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_i64() == Some(1),
            other => on(&scalar_text(other)),
        }),
        Some(d) => d.clone(),
        None if field_type(c) == "switch" => cfg.default_values.iter().find(|(n, _)| *n == c.field).map_or(Value::Null, |(_, d)| Value::Bool(on(d))),
        None => Value::Null,
    }
}

/// O valor de data/hora como o input do formulario o quer (o `temporalFormValues` do PHP):
/// `date` → `Y-m-d`, `datetime`/`datetime-local` → `Y-m-d\TH:i`, `time` → `H:i`. Um campo com mascara
/// e texto e fica como veio (paridade 1.67.6: o Rust mandava `2026-11-25T10:00:00`).
fn temporal_form_value(c: &Col, value: Value) -> Value {
    let Value::String(text) = &value else { return value };
    if !c.text("colsMask").trim().is_empty() || text.trim().is_empty() {
        return value;
    }
    let out = match c.kind.as_str() {
        "date" => crate::php::parse_date(text).map(|d| d.to_string()),
        "datetime" | "datetime-local" => crate::php::parse_datetime(text).map(|dt| format!("{}T{:02}:{:02}", dt.date(), dt.hour(), dt.minute())),
        "time" => {
            let t = text.trim();
            (t.len() >= 5 && t.as_bytes()[2] == b':').then(|| t[..5].to_owned())
        }
        _ => None,
    };
    out.map_or(value, Value::String)
}

// ── O rotulo e o escopo de um searchdropdown ────────────────────────────────

/// A tabela de `colsSdTable`, ou a de `colsSDModel` (`Customer` → `customers`).
pub(crate) async fn sd_table(catalog: &mut Catalog, c: &Col) -> laravel::Result<Option<String>> {
    let explicit = c.text("colsSdTable");
    if !explicit.is_empty() {
        return Ok(catalog.has_table(&explicit).await?.then_some(explicit));
    }
    let model = c.text("colsSDModel");
    let base = model.rsplit(['\\', '/']).next().unwrap_or_default();
    if base.is_empty() {
        return Ok(None);
    }
    let snake = relations::to_snake(base);
    for table in [relations::plural(&snake), snake] {
        if catalog.has_table(&table).await? {
            return Ok(Some(table));
        }
    }
    Ok(None)
}

/// `sdSettings`: o modo e as colunas (os nomes antigos tambem valem).
pub(crate) struct SdSettings {
    pub service: bool,
    pub target: String,
    pub label: String,
    pub value: String,
}

pub(crate) fn sd_settings(c: &Col) -> SdSettings {
    let first = |keys: &[&str], default: &str| keys.iter().map(|k| c.text(k)).find(|s| !s.is_empty()).unwrap_or_else(|| default.to_owned());
    let mode = c.text("colsSDMode");
    let tipo = first(&["colsSDTipo"], if ["model", "service"].contains(&mode.as_str()) { &mode } else { "model" });
    let mut target = first(&["colsSDModel", "colsSdTable"], "");
    if target.is_empty() && tipo == "service" && !c.text("colsSDService").is_empty() && !c.text("colsSDServiceMethod").is_empty() {
        target = format!("{}\\{}", c.text("colsSDService").trim_end_matches(['\\', '/']), c.text("colsSDServiceMethod"));
    }
    SdSettings {
        service: tipo == "service" && !crate::links::is(c),
        target,
        label: first(&["colsSDLabel", "colsSDLabelField", "colsSdSelectColumn"], "name"),
        value: first(&["colsSDValor", "colsSDValueField", "colsSdValueColumn"], "id"),
    }
}

/// Uma coluna mostrada de um searchdropdown (`colsSDLabel`, `colsSDLabelTwo|Three`): uma coluna
/// da tabela do dropdown, ou `relacao.coluna` (o `data_get` do PHP com o `with()` da relacao).
pub(crate) enum SdColumn {
    Plain(String),
    Related { hops: Vec<relations::Hop>, column: String },
}

/// A coluna `name` a partir de `table`: so colunas reais; um caminho resolvido pelo banco.
pub(crate) async fn sd_column(catalog: &mut Catalog, table: &str, name: &str) -> laravel::Result<Option<SdColumn>> {
    match name.rsplit_once('.') {
        None => Ok((is_plain(name) && catalog.has_column(table, name).await?).then(|| SdColumn::Plain(name.to_owned()))),
        Some((path, column)) => {
            if !is_plain(column) {
                return Ok(None);
            }
            let Some(hops) = relations::resolve(catalog, table, path, None).await? else { return Ok(None) };
            let last = hops.last().map(|h| h.table.clone()).unwrap_or_default();
            Ok(catalog.has_column(&last, column).await?.then(|| SdColumn::Related { hops, column: column.to_owned() }))
        }
    }
}

impl SdColumn {
    /// A coluna da tabela do dropdown que precisa vir na consulta.
    pub(crate) fn select_column(&self) -> String {
        match self {
            SdColumn::Plain(c) => c.clone(),
            SdColumn::Related { hops, .. } => hops[0].parent_key.clone(),
        }
    }

    /// O valor mostrado de cada linha (uma consulta por passo da relacao).
    pub(crate) async fn values(&self, rows: &[Map<String, Value>]) -> laravel::Result<Vec<Option<Value>>> {
        match self {
            SdColumn::Plain(c) => Ok(rows.iter().map(|r| r.get(c).cloned().filter(|v| !v.is_null())).collect()),
            SdColumn::Related { hops, column } => relations::load_values(hops, column, rows).await,
        }
    }

    /// A busca: `LIKE` na coluna, ou `whereHas` na relacao.
    pub(crate) fn contains(&self, table: &str, query: &str) -> laravel::db::Condition {
        match self {
            SdColumn::Plain(c) => col(format!("{table}.{c}")).contains(query),
            SdColumn::Related { hops, column } => relations::exists_through(hops, table, |alias| col(format!("{alias}.{column}")).contains(query)),
        }
    }
}

/// O rotulo do valor salvo (preloadSdLabels): pela relacao da coluna, pela tabela do
/// model ou pela fonte do modo service; com a mascara `colsSDMaskOne`.
pub(crate) async fn sd_label(catalog: &mut Catalog, cfg: &ScreenConfig, c: &Col, value: &Value, row: &Map<String, Value>) -> laravel::Result<Option<String>> {
    let settings = sd_settings(c);
    let one = c.text("colsSDMaskOne");
    let text = scalar_text(value);
    if text.is_empty() {
        return Ok(None);
    }
    if let Some((rel, shown)) = c.relation().filter(|(r, _)| !r.contains('.')) {
        if let Some(hops) = relations::resolve(catalog, &cfg.table, &rel, cfg.raw.get("relations")).await? {
            let last = hops.last().map(|h| h.table.clone()).unwrap_or_default();
            if is_plain(&shown) && catalog.has_column(&last, &shown).await? {
                let found = relations::load_values(&hops, &shown, std::slice::from_ref(row)).await?;
                return Ok(found.into_iter().next().flatten().map(|v| sd::apply(&render::php_string(&v), &one)).filter(|s| !s.is_empty()));
            }
        }
    }
    if settings.service {
        let Some((source, key)) = sd::find(&settings.target) else { return Ok(None) };
        if let Some(label) = source.label(value, &key).await? {
            return Ok(Some(sd::apply(&label, &one)));
        }
        let found = source.search(&text, &key).await?;
        return Ok(found.into_iter().find(|i| scalar_text(&i.value) == text).map(|i| sd::apply(&i.label, &one)));
    }
    let Some(table) = sd_table(catalog, c).await? else { return Ok(None) };
    if !is_plain(&settings.value) {
        return Ok(None);
    }
    let Some(shown) = sd_column(catalog, &table, &settings.label).await? else { return Ok(None) };
    let Some(kind) = catalog.column_type(&table, &settings.value).await? else { return Ok(None) };
    let Some(condition) = crate::filters::text_condition(col(&settings.value), &kind, "=", &Value::String(text)) else { return Ok(None) };
    let needed = shown.select_column();
    let found = db::table(table.as_str()).select([needed.as_str()]).filter(condition).first::<JsonRow>().await?;
    let Some(JsonRow(found)) = found else { return Ok(None) };
    let label = shown.values(std::slice::from_ref(&found)).await?.into_iter().next().flatten();
    Ok(label.map(|l| sd::apply(&render::php_string(&l), &one)))
}

/// `sdValueInScope`: o valor e um que o dropdown ofereceria (a tabela, os `colsSDFilters`).
/// O modo service e um alvo que nao resolve nao barram (como o PHP).
pub(crate) async fn sd_in_scope(catalog: &mut Catalog, cfg: &ScreenConfig, company: Option<i64>, c: &Col, value: &Value) -> laravel::Result<bool> {
    let settings = sd_settings(c);
    if settings.service {
        return Ok(true);
    }
    let Some(table) = sd_table(catalog, c).await? else { return Ok(true) };
    if !is_plain(&settings.value) {
        return Ok(true);
    }
    let Some(kind) = catalog.column_type(&table, &settings.value).await? else { return Ok(true) };
    let Some(condition) = crate::filters::text_condition(col(&settings.value), &kind, "=", &Value::String(scalar_text(value))) else { return Ok(false) };
    let mut query = db::table(table.as_str()).filter(condition);
    if let Some(same_company) = crate::runtime::sd_company_scope(catalog, cfg, company, &table).await? {
        query = query.filter(same_company);
    }
    for (column, op, v) in crate::runtime::sd_filters(c.get("colsSDFilters")) {
        let Some(kind) = catalog.column_type(&table, &column).await? else { continue };
        query = query.filter(crate::filters::text_condition(col(&column), &kind, &op, &v).unwrap_or_else(crate::filters::never));
    }
    Ok(query.exists().await?)
}

// ── Rotas de leitura ────────────────────────────────────────────────────────

pub async fn show(Params((key, id)): Params<(String, String)>, request: Request) -> laravel::Result<impl IntoResponse> {
    let (screen, cfg) = screen_config(&key, &request).await?;
    gate::authorize(&screen, &request, Action::Update).await?;
    let scope = crate::company::scope(&cfg, &request).await?;
    let Some(row) = find(&screen, &cfg, &id, scope.as_ref()).await? else { laravel::abort!(404) };
    let mut form = payload(&cfg, form_data(&cfg, &row), Some(&row), true).await?;
    let base = crate::conflict::base(&cfg, &row);
    if !base.is_empty() {
        form["base"] = Value::Object(base);
    }
    Ok(Json(form))
}

pub async fn blank(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let (screen, cfg) = screen_config(&key, &request).await?;
    gate::authorize(&screen, &request, Action::Create).await?;
    if !cfg.allows("create") {
        return Err(laravel::abort_with(403, crate::lang::t("crud_permission_denied")));
    }
    let data = cfg.form().map(|c| (c.field.clone(), blank_value(&cfg, c))).collect();
    Ok(Json(payload(&cfg, data, None, false).await?))
}

/// Uma copia do registro num formulario novo: nada e gravado. Um arquivo nao e copiado
/// (apagar a copia apagaria o do original).
pub async fn duplicate(Params((key, id)): Params<(String, String)>, request: Request) -> laravel::Result<impl IntoResponse> {
    let (screen, cfg) = screen_config(&key, &request).await?;
    gate::authorize(&screen, &request, Action::Create).await?;
    if !cfg.allows("create") {
        return Err(laravel::abort_with(403, crate::lang::t("crud_permission_denied")));
    }
    let scope = crate::company::scope(&cfg, &request).await?;
    let Some(row) = find(&screen, &cfg, &id, scope.as_ref()).await? else { laravel::abort!(404) };
    let mut data = form_data(&cfg, &row);
    // Uma copia e um registro novo: sem a chave (o duplicateRecord do PHP).
    data.remove("id");
    for c in cfg.form().filter(|c| matches!(c.kind.as_str(), "image" | "file")) {
        data.insert(c.field.clone(), Value::Null);
    }
    Ok(Json(payload(&cfg, data, Some(&row), false).await?))
}

// ── O corpo ─────────────────────────────────────────────────────────────────

/// O corpo multipart: `data` (JSON em texto) e `files[campo]`.
#[laravel::input]
#[validate(authenticated)]
pub struct MultipartSave {
    data: Option<String>,
    base: Option<String>,
    #[serde(default)]
    files: HashMap<String, UploadedFile>,
}

struct Submission {
    data: Map<String, Value>,
    /// O que o formulario abriu (`crate::conflict`); vazio para um cliente que nao manda.
    base: Map<String, Value>,
    files: HashMap<String, UploadedFile>,
}

async fn submission(request: &Request) -> laravel::Result<Submission> {
    let multipart = request.header("content-type").is_some_and(|t| t.to_ascii_lowercase().starts_with("multipart/form-data"));
    if multipart {
        let form: MultipartSave = request.validate().await?;
        let read = |text: Option<&str>| text.and_then(|d| serde_json::from_str::<Value>(d).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default();
        return Ok(Submission { data: read(form.data.as_deref()), base: read(form.base.as_deref()), files: form.files });
    }
    let body: Value = request.json().unwrap_or(Value::Null);
    let read = |key: &str| match body.get(key) {
        Some(Value::Object(map)) => map.clone(),
        // Em texto (um cliente que manda o JSON como no multipart).
        Some(Value::String(text)) => serde_json::from_str::<Value>(text).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default(),
        _ => Map::new(),
    };
    Ok(Submission { data: read("data"), base: read("base"), files: HashMap::new() })
}

fn refused(errors: Map<String, Value>) -> Response {
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "id": null, "errors": errors, "messages": [], "redirect": null }))).into_response()
}

fn general(message: String) -> Map<String, Value> {
    let mut errors = Map::new();
    errors.insert("_general".into(), Value::String(message));
    errors
}

/// Os erros de um hook: os campos do formulario no campo; o resto na faixa geral.
fn hook_errors(cfg: &ScreenConfig, ctx: &HookContext<'_>, hook: &str, error: HookError, after: bool) -> Map<String, Value> {
    let key = if after { "crud_hook_after_failed" } else { "crud_hook_aborted" };
    match error {
        HookError::Fields(list) if !after => {
            let mut errors = Map::new();
            for (field, message) in list {
                let field = if cfg.form().any(|c| c.field == field) { field } else { "_general".to_owned() };
                errors.entry(field).or_insert(Value::String(message));
            }
            errors
        }
        other => general(tr(key, &[("message", &hooks::logged(ctx, hook, other))])),
    }
}

// ── A gravacao ──────────────────────────────────────────────────────────────

/// O valor de um campo como vai ao banco: vazio vira nulo onde a mascara manda, a regra
/// de gravacao da mascara registrada, o `colsMaskTransform`, e o dinheiro em centavos.
pub(crate) fn stored_value(c: &Col, value: &Value) -> Value {
    let empty = value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty());
    if masked(c) && empty && mask_empty_is_null(c) {
        return Value::Null;
    }
    if let Some(text) = value.as_str().and_then(|text| crate::plugin::stored(c, text)) {
        return Value::String(text);
    }
    let transform = c.text("colsMaskTransform");
    let name = mask_name(c).unwrap_or_default();
    if transform.trim().is_empty() {
        if let (Some(registered), Value::String(text)) = (mask::get(&name), value) {
            return Value::String(mask::store(&registered, text));
        }
        // As mascaras do proprio formulario (LEGACY): dinheiro e maiusculas.
        return match name.as_str() {
            "money_brl" if !empty => mask::transform("money_to_float", value),
            "uppercase" => mask::transform("uppercase", value),
            _ => value.clone(),
        };
    }
    mask::transform(transform.trim(), value)
}

/// Os arquivos guardados por uma gravacao que nao aconteceu saem do disco.
async fn discard(stored: Vec<(&Col, String)>) {
    for (c, path) in stored {
        upload::forget(c, &path).await;
    }
}

/// Qual campo uma violacao de NOT NULL nomeia (`null value in column "x"`).
fn not_null_field<'a>(cfg: &'a ScreenConfig, error: &laravel::Error) -> Option<&'a Col> {
    let text = error.to_string();
    let at = text.find("null value in column \"")?;
    let rest = &text[at + 22..];
    let name = &rest[..rest.find('"')?];
    cfg.form().find(|c| c.field == name)
}

async fn save(screen: &Screen, cfg: &ScreenConfig, request: &Request, current: Option<Map<String, Value>>) -> laravel::Result<Response> {
    let editing = current.is_some();
    // `applyWriteScope`: a coluna da empresa e sempre a empresa ativa (o formulario e do cliente).
    let scope = crate::company::scope(cfg, request).await?;
    let Submission { data: mut sent, base, files } = submission(request).await?;
    crate::rich_text::clean_fields(cfg, &mut sent);
    crate::repeater::tidy(cfg, &mut sent, editing);
    crate::links::tidy(cfg, &mut sent, editing);
    let writable: Vec<&Col> = cfg.form().filter(|c| c.saved()).collect();
    let files: HashMap<String, UploadedFile> =
        files.into_iter().filter(|(f, _)| writable.iter().any(|c| c.field == *f && matches!(c.kind.as_str(), "image" | "file"))).collect();

    // O que outra pessoa mudou desde a abertura vem primeiro: o campo dela sai do que foi enviado e
    // nem e validado nem gravado.
    let watching = current.as_ref().filter(|_| !base.is_empty() && crate::conflict::enabled(cfg));
    let mut kept = crate::conflict::Found::default();
    let mut changed_row = None;
    if let Some(row) = watching {
        kept = crate::conflict::reconcile(cfg, &base, &sent, |f| files.contains_key(f), row);
        if !kept.conflicts.is_empty() {
            return crate::conflict::response(screen, cfg, request, &kept, row).await;
        }
        for m in &kept.merged {
            sent.remove(&m.field);
        }
    }

    // O que vale para validar: o registro como ficaria (o atual com o que mudou por cima).
    let mut merged = current.as_ref().map(|row| form_data(cfg, row)).unwrap_or_default();
    merged.extend(sent.iter().map(|(k, v)| (k.clone(), v.clone())));
    // Um switch que ninguem tocou e "nao", nao "vazio" (1.48.0).
    for c in writable.iter().filter(|c| field_type(c) == "switch") {
        if merged.get(&c.field).is_none_or(|v| v.is_null() || v.as_str() == Some("")) {
            merged.insert(c.field.clone(), Value::Bool(false));
        }
    }
    let mut check = merged.clone();
    for field in files.keys() {
        if check.get(field).is_none_or(|v| crate::filters::empty_value(v)) {
            check.insert(field.clone(), Value::String("__upload_pending__".into()));
        }
    }
    // No update, so os campos enviados; na criacao, todos. Uma senha (ou coluna escondida) vazia
    // numa edicao mantem o valor atual: fica fora, nem validada nem gravada (`hashPasswords`).
    let blank = |c: &Col| merged.get(&c.field).is_none_or(|v| v.is_null() || v.as_str().is_some_and(|s| s.is_empty()));
    let touched: Vec<&Col> = writable
        .iter()
        .copied()
        .filter(|c| !editing || sent.contains_key(&c.field) || files.contains_key(&c.field))
        .filter(|c| !(editing && cfg.write_only(c) && blank(c)))
        .collect();
    let mut errors = validate::form(touched.iter().copied().filter(|c| !crate::repeater::is(c) && !crate::links::is(c)), &check);
    for c in touched.iter().filter(|c| crate::repeater::is(c)) {
        if let Some(message) = crate::repeater::problem(c, &crate::repeater::rows(c, check.get(&c.field).unwrap_or(&Value::Null))) {
            errors.insert(c.field.clone(), Value::String(message));
        }
    }
    for c in &touched {
        if let Some(file) = files.get(&c.field) {
            if let Some(message) = upload::check(c, file) {
                errors.insert(c.field.clone(), Value::String(message));
            }
        }
    }
    let mut catalog = Catalog::with(&cfg.table, cfg.columns.clone());
    for c in touched.iter().filter(|c| crate::links::is(c)) {
        let value = check.get(&c.field).unwrap_or(&Value::Null);
        if let Some(message) = crate::links::problem(&mut catalog, cfg, scope.as_ref().map(|(_, c)| *c), c, value, current.as_ref()).await? {
            errors.insert(c.field.clone(), Value::String(message));
        }
    }
    let dropdowns: Vec<&Col> = touched.iter().copied().filter(|c| c.kind == "searchdropdown" && !errors.contains_key(&c.field)).collect();
    for c in dropdowns {
        let value = merged.get(&c.field).cloned().unwrap_or(Value::Null);
        let unchanged = current.as_ref().is_some_and(|row| row.get(&c.field).map(scalar_text) == Some(scalar_text(&value)));
        if !crate::filters::empty_value(&value) && !unchanged && !sd_in_scope(&mut catalog, cfg, scope.as_ref().map(|(_, c)| *c), c, &value).await? {
            errors.insert(c.field.clone(), Value::String(t("sd_value_not_allowed").to_owned()));
        }
    }
    let editing_id = current.as_ref().and_then(|row| row.get("id")).cloned();
    validate::unique_errors(touched.iter().copied(), &check, editing_id.as_ref(), &mut errors).await?;
    if !errors.is_empty() {
        return Ok(refused(errors));
    }

    // Os valores a gravar, ja como o banco os quer.
    let mut record: Record = Map::new();
    for c in &touched {
        let Some(value) = merged.get(&c.field) else { continue };
        // Na criacao, o campo que ninguem preencheu fica com o DEFAULT da coluna (1.60.1).
        if !editing && value.is_null() {
            continue;
        }
        if cfg.write_only(c) && blank(c) {
            continue;
        }
        if crate::links::is(c) {
            record.insert(c.field.clone(), value.clone());
            continue;
        }
        if crate::repeater::is(c) && c.nullable && value.as_array().is_some_and(Vec::is_empty) {
            record.insert(c.field.clone(), Value::Null);
            continue;
        }
        // `colsTipo: password` grava o hash (bcrypt), nunca o texto digitado — salvo
        // `Screen::password_without_hash`, em que um hook cifra o valor.
        if c.kind == "password" && !cfg.unhashed.contains(&c.field) {
            let typed = scalar_text(value);
            record.insert(c.field.clone(), Value::String(laravel::hash::make(&typed).await?.into_string()));
            continue;
        }
        record.insert(c.field.clone(), stored_value(c, value));
    }

    // Os arquivos: guardados agora; os antigos so saem depois de gravar.
    let mut stored: Vec<(&Col, String)> = Vec::new();
    for c in &touched {
        if let Some(file) = files.get(&c.field) {
            let path = upload::store(c, &cfg.table, file).await?;
            record.insert(c.field.clone(), Value::String(path.clone()));
            stored.push((c, path));
        }
    }

    let hooks: Option<&dyn CrudHooks> = screen.hooks.as_deref();
    let ctx = HookContext { screen: &screen.key, table: &cfg.table, request };
    if let Some(h) = hooks {
        let outcome = match &current {
            Some(row) => h.before_update(&ctx, &mut record, row).await,
            None => h.before_create(&ctx, &mut record).await,
        };
        if let Err(error) = outcome {
            discard(stored).await;
            return Ok(refused(hook_errors(cfg, &ctx, if editing { "before_update" } else { "before_create" }, error, false)));
        }
    }

    // No tipo da coluna. Um hook so acrescenta colunas reais da tabela (nunca `id`).
    let mut typed: Vec<(String, db::Value)> = Vec::new();
    let mut bad = Map::new();
    for (field, value) in &record {
        let (data_type, nullable, label) = match cfg.form().find(|c| c.field == *field) {
            Some(c) if crate::links::is(c) => continue,
            Some(c) => (c.data_type.clone(), c.nullable, c.label.clone()),
            None if field != "id" && cfg.has_column(field) => (cfg.column_type(field).unwrap_or_default().to_owned(), true, field.clone()),
            None => continue,
        };
        match coerce::to_db(value, &data_type, nullable, &label) {
            Ok(v) => typed.push((field.clone(), v)),
            Err(message) => {
                bad.insert(field.clone(), Value::String(message));
            }
        }
    }
    if !bad.is_empty() {
        discard(stored).await;
        return Ok(refused(bad));
    }
    // Os carimbos de auditoria (`created_by`/`updated_by` quando a tabela os tem).
    let user = crate::permission::service::user_of(request).await?;
    // `skip`: os campos que a outra pessoa mudou enquanto esta gravacao corria.
    let all = |skip: &[crate::conflict::Merged]| {
        let mut values = Values::new();
        for (field, value) in typed.iter().filter(|(f, _)| !skip.iter().any(|m| m.field == *f)) {
            values = values.set(field.as_str(), value.clone());
        }
        if let Some((field, company)) = &scope {
            values = values.set(field.as_str(), *company);
        }
        // As travas do master/detail tambem (`applyWriteScope`): um registro so visivel dentro delas
        // nao e gravado fora (a chave estrangeira do pai, mesmo que seja campo do formulario).
        for (field, value) in crate::details::locked_values(screen, cfg) {
            values = values.set(field.as_str(), value);
        }
        if let Some(user) = user {
            if !editing && cfg.has_column("created_by") {
                values = values.set("created_by", db::Value::BigInteger(Some(user)));
            }
            if cfg.has_column("updated_by") {
                values = values.set("updated_by", db::Value::BigInteger(Some(user)));
            }
        }
        if !editing && cfg.has_column("created_at") {
            values = values.set("created_at", crate::dialect::now());
        }
        if cfg.has_column("updated_at") {
            values = values.set("updated_at", crate::dialect::now());
        }
        values
    };

    // O historico (`RecordsHistory`): a linha inteira antes de editar.
    let before = match &current {
        Some(row) => crate::history::snapshot(&screen.table, cfg.column_type("id").unwrap_or("bigint"), row.get("id").unwrap_or(&Value::Null)).await,
        None => None,
    };
    // Os vinculos entram na transacao do registro: ou tudo e gravado, ou nada.
    let has_links = cfg.form().any(|c| crate::links::is(c));
    let linked = std::sync::Mutex::new(Vec::new());
    let link = async |id: &Value, skip: &[crate::conflict::Merged]| -> laravel::Result<()> {
        let changed = crate::links::save(cfg, id, &record, skip).await?;
        if let Ok(mut linked) = linked.lock() {
            *linked = changed;
        }
        Ok(())
    };
    // Os ouvintes dos plugins, na mesma transacao.
    let listening = crate::plugin::listening();
    let previous = match &current {
        Some(row) if listening => Some(crate::write::reread(cfg, row.get("id").unwrap_or(&Value::Null)).await),
        _ => None,
    };
    let tell = async |id: &Value| -> laravel::Result<()> {
        if !listening {
            return Ok(());
        }
        let after = crate::write::reread(cfg, id).await;
        let mut changes = match &previous {
            Some(before) => crate::plugin::changes(Some(before), &after),
            None => {
                let given = |k: &String| record.contains_key(k) || scope.as_ref().is_some_and(|(f, _)| f == k) || screen.locked.iter().any(|(f, _)| f == k);
                let written = after.iter().filter(|(k, _)| given(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
                crate::plugin::changes(None, &written)
            }
        };
        for (field, old, new) in linked.lock().map(|l| l.clone()).unwrap_or_default() {
            changes.insert(field, json!([old, new]));
        }
        if editing && changes.is_empty() {
            return Ok(());
        }
        crate::plugin::announce(&screen.key, &cfg.table, request, if editing { "updated" } else { "created" }, id, previous.as_ref(), Some(&after), changes).await
    };
    let written = match &current {
        Some(row) => {
            let key = coerce::to_db(row.get("id").unwrap_or(&Value::Null), cfg.column_type("id").unwrap_or("bigint"), false, "id").map_err(|_| laravel::abort(404))?;
            let id = row.get("id").cloned().unwrap_or(Value::Null);
            let query = || scoped(db::table(screen.table.as_str()).filter(col("id").eq(key.clone())), screen, cfg, scope.as_ref());
            if watching.is_none() && (has_links || listening) {
                db::transaction(async |_| -> laravel::Result<()> {
                    query().update(all(&[])).await?;
                    if has_links {
                        link(&id, &[]).await?;
                    }
                    tell(&id).await
                })
                .await
                .map(|()| id)
            } else if watching.is_none() {
                query().update(all(&[])).await.map(|_| id)
            } else {
                // Uma ultima olhada, com a linha travada: as regras, os arquivos e os hooks levaram tempo.
                let opened = crate::conflict::base(cfg, row);
                let late = std::sync::Mutex::new(None);
                let outcome = db::transaction(async |_| -> laravel::Result<()> {
                    let Some(now) = crate::conflict::locked_row(query(), cfg).await? else { return Err(laravel::Error::msg("ptah: the record is gone")) };
                    let found = crate::conflict::reconcile(cfg, &opened, &sent, |f| files.contains_key(f), &now);
                    let stop = !found.conflicts.is_empty();
                    let values = all(&found.merged);
                    if let Ok(mut late) = late.lock() {
                        *late = Some((found, now));
                    }
                    if stop {
                        return Err(laravel::Error::msg("ptah: two people changed the same field"));
                    }
                    query().update(values).await?;
                    if has_links {
                        let late = late.lock().ok().and_then(|l| l.as_ref().map(|(found, _)| found.merged.clone())).unwrap_or_default();
                        link(&id, &late).await?;
                    }
                    tell(&id).await
                })
                .await;
                match (outcome, late.into_inner().unwrap_or_default()) {
                    (Ok(()), Some((found, now))) => {
                        if !found.merged.is_empty() {
                            kept.merged.extend(found.merged);
                            changed_row = Some(now);
                        }
                        Ok(id)
                    }
                    (_, Some((found, now))) if !found.conflicts.is_empty() => {
                        discard(stored).await;
                        return crate::conflict::response(screen, cfg, request, &found, &now).await;
                    }
                    (Err(_), None) if query().first::<JsonRow>().await?.is_none() => {
                        discard(stored).await;
                        return Ok(crate::conflict::gone());
                    }
                    (Err(error), _) => Err(error),
                    (Ok(()), None) => Ok(id),
                }
            }
        }
        None if has_links || listening => {
            db::transaction(async |_| -> laravel::Result<Value> {
                let id = json!(db::table(screen.table.as_str()).insert_get_id(all(&[]), "id").await?);
                if has_links {
                    link(&id, &[]).await?;
                }
                tell(&id).await?;
                Ok(id)
            })
            .await
        }
        None => db::table(screen.table.as_str()).insert_get_id(all(&[]), "id").await.map(|id| json!(id)),
    };
    let id = match written {
        Ok(id) => id,
        Err(error) => {
            discard(stored).await;
            // Uma coluna NOT NULL que a tela nao marca como obrigatoria: um campo em branco,
            // nao uma queda (1.60.5).
            if let Some(c) = not_null_field(cfg, &error) {
                let mut errors = Map::new();
                errors.insert(c.field.clone(), Value::String(tr("validation_required", &[("label", &c.label)])));
                return Ok(refused(errors));
            }
            return Err(error);
        }
    };

    // Trocou o arquivo (ou limpou o campo): o anterior sai do disco.
    if let Some(row) = &current {
        for c in touched.iter().filter(|c| matches!(c.kind.as_str(), "image" | "file")) {
            let old = row.get(&c.field).map(scalar_text).unwrap_or_default();
            if record.contains_key(&c.field) && !old.is_empty() && record.get(&c.field).map(scalar_text).unwrap_or_default() != old {
                upload::forget(c, &old).await;
            }
        }
    }

    // O historico e as notificacoes da tela (antes dos hooks depois de gravar, como os eventos do
    // model no PHP).
    let linked = linked.into_inner().unwrap_or_default();
    if let Some(mut after) = crate::history::snapshot(&screen.table, cfg.column_type("id").unwrap_or("bigint"), &id).await {
        let mut before = before;
        for (field, old, new) in &linked {
            if let Some(before) = &mut before {
                before.insert(field.clone(), old.clone());
            }
            after.insert(field.clone(), new.clone());
        }
        match &before {
            Some(before) => crate::history::updated(&screen.table, &id, before, &after, Some(request)).await,
            None => {
                let mut keys: Vec<String> = record.keys().cloned().collect();
                keys.extend(scope.iter().map(|(f, _)| f.clone()));
                keys.extend(screen.locked.iter().map(|(f, _)| f.clone()));
                let written: Map<String, Value> = after.into_iter().filter(|(k, _)| keys.contains(k)).collect();
                crate::history::created(&screen.table, &id, &written, Some(request)).await;
            }
        }
    }
    notify(&screen.table, cfg, if editing { "updated" } else { "created" }, &id, current.as_ref().filter(|_| linked.is_empty()), request).await;

    let mut redirect = None;
    if let Some(h) = hooks {
        let fresh = find(screen, cfg, &scalar_text(&id), scope.as_ref()).await?.unwrap_or_default();
        let outcome = if editing { h.after_update(&ctx, &record, &fresh).await } else { h.after_create(&ctx, &record, &fresh).await };
        match outcome {
            Ok(target) => redirect = target.filter(|u| crate::render::safe_url(u)),
            Err(error) => {
                let errors = hook_errors(cfg, &ctx, if editing { "after_update" } else { "after_create" }, error, true);
                return Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "id": null, "errors": errors, "messages": [], "redirect": null }))).into_response());
            }
        }
    }

    let mut messages = vec![json!({ "text": t("toast_saved"), "level": "success" })];
    if let Some(row) = changed_row.as_ref().or(watching).filter(|_| !kept.merged.is_empty()) {
        messages.push(crate::conflict::merged_message(screen, cfg, request, &kept, row).await?);
    }
    let status = if editing { StatusCode::OK } else { StatusCode::CREATED };
    Ok((status, Json(json!({ "ok": true, "id": id, "errors": {}, "messages": messages, "redirect": redirect }))).into_response())
}

pub async fn store(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let (screen, cfg) = screen_config(&key, &request).await?;
    gate::authorize(&screen, &request, Action::Create).await?;
    if !cfg.allows("create") {
        return Err(laravel::abort_with(403, crate::lang::t("crud_permission_denied")));
    }
    save(&screen, &cfg, &request, None).await
}

pub async fn update(Params((key, id)): Params<(String, String)>, request: Request) -> laravel::Result<Response> {
    let (screen, cfg) = screen_config(&key, &request).await?;
    gate::authorize(&screen, &request, Action::Update).await?;
    if !cfg.allows("update") {
        return Err(laravel::abort_with(403, crate::lang::t("crud_permission_denied")));
    }
    let scope = crate::company::scope(&cfg, &request).await?;
    let Some(current) = find(&screen, &cfg, &id, scope.as_ref()).await? else {
        // O formulario estava aberto e o registro sumiu: a tela diz isso no formulario.
        if submission(&request).await.is_ok_and(|s| !s.base.is_empty()) {
            return Ok(crate::conflict::gone());
        }
        laravel::abort!(404)
    };
    save(&screen, &cfg, &request, Some(current)).await
}

pub async fn destroy(Params((key, id)): Params<(String, String)>, request: Request) -> laravel::Result<Response> {
    let (screen, cfg) = screen_config(&key, &request).await?;
    gate::authorize(&screen, &request, Action::Delete).await?;
    if !cfg.allows("delete") {
        return Err(laravel::abort_with(403, crate::lang::t("crud_permission_denied")));
    }
    let scope = crate::company::scope(&cfg, &request).await?;
    let Some(current) = find(&screen, &cfg, &id, scope.as_ref()).await? else { laravel::abort!(404) };
    // GuardsDeletion / beforeDelete: o motivo vai num toast e nada e excluido.
    let ctx = HookContext { screen: &screen.key, table: &cfg.table, request: &request };
    if let Some(reason) = hooks::delete_refusal(screen.hooks.as_deref(), &ctx, &current).await {
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "messages": [{ "text": reason, "level": "danger" }] }))).into_response());
    }
    let key_value = current.get("id").cloned().unwrap_or(Value::Null);
    let key_db = coerce::to_db(&key_value, cfg.column_type("id").unwrap_or("bigint"), false, "id").map_err(|_| laravel::abort(404))?;
    let query = scoped(db::table(screen.table.as_str()).filter(col("id").eq(key_db)), &screen, &cfg, scope.as_ref());

    let soft = cfg.soft_deletes();
    let leaving = if crate::plugin::listening() { Some(crate::write::reread(&cfg, &key_value).await) } else { None };
    let done = crate::plugin::together(async || {
        let gone = if soft { query.update(Values::new().set("deleted_at", crate::dialect::now())).await? } else { query.delete().await? };
        if gone > 0 && leaving.is_some() {
            crate::plugin::announce(&screen.key, &cfg.table, &request, "deleted", &key_value, leaving.as_ref(), None, Map::new()).await?;
        }
        Ok(())
    })
    .await;
    // O banco recusou (uma FK, por exemplo): 422 com o motivo, como o `destroy` do PHP; fora do
    // debug sem SQL nem valores (PHP 1.67.3). Antes saia um 500.
    if let Err(error) = done {
        tracing::warn!(screen = %screen.key, id = %scalar_text(&key_value), %error, "ptah: delete refused");
        let text = crate::write::delete_failed_message(&error, laravel::config().app.debug);
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "messages": [{ "text": text, "level": "danger" }] }))).into_response());
    }
    crate::history::event(&screen.table, &key_value, "deleted", Some(&request)).await;
    // O `deleted`: o texto sai da linha que acabou de sair (o `#42` ainda existe aqui).
    if let Some(rules) = crate::notification::crud::Rules::load(&screen.table).await {
        rules.fire("deleted", &current, &request).await;
    }

    Ok(Json(json!({
        "ok": true,
        "messages": [{ "text": t("toast_deleted"), "level": "success", "undo": if soft { key_value } else { Value::Null } }],
    }))
    .into_response())
}

/// O "Desfazer" de uma exclusao (tabela com `deleted_at`). Como o PHP (`canRestore`):
/// `showTrashButton` na config e a permissao de editar.
pub async fn restore(Params((key, id)): Params<(String, String)>, request: Request) -> laravel::Result<impl IntoResponse> {
    let (screen, cfg) = screen_config(&key, &request).await?;
    gate::authorize(&screen, &request, Action::Update).await?;
    if !cfg.allows("restore") {
        return Err(laravel::abort_with(403, crate::lang::t("crud_permission_denied")));
    }
    if !cfg.soft_deletes() {
        laravel::abort!(404);
    }
    let id_text = id.clone();
    let key_db = coerce::to_db(&Value::String(id), cfg.column_type("id").unwrap_or("bigint"), false, "id").map_err(|_| laravel::abort(404))?;
    let scope = crate::company::scope(&cfg, &request).await?;
    let trashed = scoped(db::table(screen.table.as_str()), &screen, &cfg, scope.as_ref()).filter(col("id").eq(key_db) & col("deleted_at").is_not_null());
    let restored = crate::plugin::together(async || {
        // NULL do tipo da coluna: um NULL de texto o PostgreSQL recusa num timestamptz.
        let restored = trashed.update(Values::new().set("deleted_at", laravel::db::Value::Timestamp(None))).await?;
        if restored > 0 && crate::plugin::listening() {
            let id = Value::String(id_text.clone());
            let row = crate::write::reread(&cfg, &id).await;
            crate::plugin::announce(&screen.key, &cfg.table, &request, "restored", &id, None, Some(&row), Map::new()).await?;
        }
        Ok(restored)
    })
    .await?;
    if restored == 0 {
        laravel::abort!(404);
    }
    crate::history::event(&screen.table, &Value::String(id_text.clone()), "restored", Some(&request)).await;
    // Restaurar e um `save()` no Eloquent: dispara o `updated`.
    notify(&screen.table, &cfg, "updated", &Value::String(id_text), None, &request).await;

    Ok(Json(json!({ "ok": true, "messages": [{ "text": t("toast_restored"), "level": "success" }] })))
}

// ── O que o servidor faz quando um campo muda (ExtrasApiController::change) ─

/// Os campos cuja mudanca o servidor precisa ouvir: os com formula `colsOnChange` e os pais de
/// um searchdropdown em cascata, na ordem do formulario.
pub fn triggers(cfg: &ScreenConfig) -> Vec<String> {
    let mut wanted: Vec<String> = Vec::new();
    for c in &cfg.cols {
        if c.get("colsOnChange").and_then(Value::as_str).is_some_and(|f| !f.trim().is_empty()) {
            wanted.push(c.field.clone());
        }
        if let Some(parent) = c.get("colsSDDependsOn").and_then(Value::as_str).filter(|p| !p.is_empty()) {
            wanted.push(parent.to_owned());
        }
        if crate::plugin::fills(c) {
            wanted.push(c.field.clone());
        }
    }
    cfg.form().map(|c| c.field.clone()).filter(|f| wanted.contains(f)).collect()
}

/// `resetSdDependents`: limpa (recursivamente) os searchdropdown que dependem de `parent`.
fn reset_dependents(cfg: &ScreenConfig, parent: &str, data: &mut Map<String, Value>, labels: &mut Map<String, Value>, depth: usize) {
    if depth > 16 {
        return;
    }
    for c in &cfg.cols {
        if c.get("colsSDDependsOn").and_then(Value::as_str) != Some(parent) {
            continue;
        }
        data.remove(&c.field);
        labels.remove(&c.field);
        reset_dependents(cfg, &c.field, data, labels, depth + 1);
    }
}

/// `applyFieldOnChange`: a formula do campo, com `data` e `value`. Um mapa como resultado vira
/// os dados do formulario; um erro fica no log e nao muda nada.
pub(crate) fn apply_formula(cfg: &ScreenConfig, field: &str, data: &mut Map<String, Value>) {
    let Some(formula) = cfg.find(field).and_then(|c| c.get("colsOnChange")).and_then(Value::as_str).filter(|f| !f.trim().is_empty()) else { return };
    let current = crate::expr::V::from_json(&Value::Object(data.clone()));
    let value = crate::expr::V::from_json(data.get(field).unwrap_or(&Value::Null));
    match crate::expr::evaluate(formula, &current, &value) {
        Ok(crate::expr::V::Arr(items)) => {
            if let Value::Object(map) = crate::expr::V::Arr(items).to_json() {
                *data = map;
            } else {
                // Uma lista (chaves 0..n): os dados viram so ela, como o `$this->formData = $result` do PHP.
                *data = Map::new();
            }
        }
        Ok(_) => {}
        Err(error) => tracing::warn!(field, expression = formula, %error, "ptah: the onChange formula failed"),
    }
}

fn change_refused(field: &str, key: &str) -> Response {
    let message = tr(key, &[("label", field), ("attribute", field), ("param", "")]);
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "message": message, "errors": { field: [message] } }))).into_response()
}

/// `POST {screen}/form/change {id?, data, field}`: limpa os searchdropdown que dependem do campo e
/// roda a formula dele. Responde o que mudou nos campos do formulario (null = limpo) e os rotulos.
pub async fn change(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let body: Value = request.json().unwrap_or(Value::Null);
    let id = match body.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(v @ (Value::String(_) | Value::Number(_))) if !scalar_text(v).is_empty() && scalar_text(v).bytes().all(|b| b.is_ascii_digit()) => Some(scalar_text(v)),
        Some(_) => return Ok(change_refused("id", "v_integer")),
    };
    let (screen, cfg) = screen_config(&key, &request).await?;
    let action = if id.is_none() { Action::Create } else { Action::Update };
    gate::authorize(&screen, &request, Action::Read).await?;
    gate::authorize(&screen, &request, action).await?;
    if !cfg.allows(if id.is_none() { "create" } else { "update" }) {
        return Err(laravel::abort_with(403, crate::lang::t("crud_permission_denied")));
    }
    let sent = match body.get("data") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(Value::Array(list)) => list.iter().enumerate().map(|(i, v)| (i.to_string(), v.clone())).collect(),
        Some(_) => return Ok(change_refused("data", "v_array")),
    };
    let fields: Vec<String> = cfg.form().map(|c| c.field.clone()).collect();
    let Some(field) = body.get("field").and_then(Value::as_str).filter(|f| fields.iter().any(|x| x == f)).map(str::to_owned) else {
        return Ok(change_refused("field", "v_selected"));
    };

    // O formulario como abriu (o registro ou o em branco), com o que o navegador tem agora por cima.
    let opened = match &id {
        Some(id) => {
            let scope = crate::company::scope(&cfg, &request).await?;
            let Some(row) = find(&screen, &cfg, id, scope.as_ref()).await? else { laravel::abort!(404) };
            payload(&cfg, form_data(&cfg, &row), Some(&row), true).await?
        }
        None => {
            let data = cfg.form().map(|c| (c.field.clone(), blank_value(&cfg, c))).collect();
            payload(&cfg, data, None, false).await?
        }
    };
    let mut data = opened["data"].as_object().cloned().unwrap_or_default();
    data.extend(sent);
    let labels_before = opened["labels"].as_object().cloned().unwrap_or_default();
    let before = data.clone();
    let mut labels = labels_before.clone();

    reset_dependents(&cfg, &field, &mut data, &mut labels, 0);
    apply_formula(&cfg, &field, &mut data);
    crate::plugin::fill(&cfg, &screen.key, &request, &field, id.as_deref().unwrap_or_default(), &mut data).await;

    let mut patch = Map::new();
    let mut changed_labels = Map::new();
    for name in &fields {
        let had = before.contains_key(name);
        let has = data.contains_key(name);
        let value = data.get(name).cloned().unwrap_or(Value::Null);
        let old = crate::expr::V::from_json(before.get(name).unwrap_or(&Value::Null));
        let new = crate::expr::V::from_json(&value);
        // So campos do formulario, e so escalares: a formula pode devolver qualquer coisa.
        if (had || has) && !old.identical(&new) && new.is_scalar_or_null() {
            patch.insert(name.clone(), value);
        }
        if labels_before.get(name) != labels.get(name) {
            changed_labels.insert(name.clone(), Value::String(labels.get(name).map(scalar_text).unwrap_or_default()));
        }
    }
    Ok(Json(json!({ "data": patch, "labels": changed_labels })).into_response())
}

/// `GET {screen}/form/triggers`.
pub async fn form_triggers(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let (screen, cfg) = screen_config(&key, &request).await?;
    gate::authorize(&screen, &request, Action::Read).await?;
    Ok(Json(json!({ "fields": triggers(&cfg) })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(raw: Value, data_type: &str, nullable: bool) -> Col {
        let columns = vec![("id".to_owned(), "bigint".to_owned(), "NO".to_owned()), (raw["colsNomeFisico"].as_str().unwrap().to_owned(), data_type.to_owned(), if nullable { "YES" } else { "NO" }.to_owned())];
        let cfg = crate::config::build(&crate::screens::Screen::new("t", "t"), &columns, json!({ "cols": [raw] }));
        cfg.cols.into_iter().next().unwrap()
    }

    #[test]
    fn formulario_novo_como_o_prepare_create() {
        let columns = vec![("id".to_owned(), "bigint".to_owned(), "NO".to_owned()), ("active".to_owned(), "boolean".to_owned(), "NO".to_owned()), ("kind".to_owned(), "character varying".to_owned(), "YES".to_owned())];
        let mut cfg = crate::config::build(&crate::screens::Screen::new("t", "t"), &columns, json!({"cols": [
            {"colsNomeFisico": "active", "colsTipo": "boolean", "colsGravar": true},
            {"colsNomeFisico": "kind", "colsTipo": "text", "colsGravar": true, "colsDefaultValue": "a"}
        ]}));
        cfg.default_values = vec![("active".into(), "true".into())];
        let active = cfg.cols.iter().find(|c| c.field == "active").unwrap();
        assert_eq!(blank_value(&cfg, active), Value::Bool(true));
        cfg.default_values = vec![("active".into(), "false".into())];
        assert_eq!(blank_value(&cfg, active), Value::Bool(false));
        let kind = cfg.cols.iter().find(|c| c.field == "kind").unwrap();
        assert_eq!(blank_value(&cfg, kind), json!("a"));
    }

    #[test]
    fn data_e_hora_no_formato_do_input() {
        let dt = col(json!({"colsNomeFisico": "delivered_at", "colsTipo": "datetime"}), "timestamp without time zone", true);
        assert_eq!(temporal_form_value(&dt, json!("2026-11-25T10:00:00")), json!("2026-11-25T10:00"));
        let d = col(json!({"colsNomeFisico": "ordered_at", "colsTipo": "date"}), "date", true);
        assert_eq!(temporal_form_value(&d, json!("2026-11-25")), json!("2026-11-25"));
        let masked = col(json!({"colsNomeFisico": "ordered_at", "colsTipo": "date", "colsMask": "date"}), "date", true);
        assert_eq!(temporal_form_value(&masked, json!("2026-11-25")), json!("2026-11-25"));
        assert_eq!(temporal_form_value(&dt, Value::Null), Value::Null);
    }

    #[test]
    fn o_valor_como_vai_ao_banco() {
        let cents = col(json!({"colsNomeFisico": "price_cents", "colsRenderer": "money", "colsRendererCents": true}), "bigint", false);
        assert_eq!(mask_name(&cents), None, "centavos editam o inteiro gravado, como no PHP");
        assert_eq!(stored_value(&cents, &json!(123456)), json!(123456), "o inteiro vai como veio");
        let money = col(json!({"colsNomeFisico": "price", "colsMask": "money_brl", "colsMaskTransform": "money_to_float"}), "numeric", true);
        assert_eq!(stored_value(&money, &json!("R$ 2.160,00")), json!(2160.0));
        assert_eq!(stored_value(&money, &json!("")), Value::Null, "vazio numa coluna que aceita nulo: nulo (1.59.2)");
        let zero = col(json!({"colsNomeFisico": "price", "colsMask": "money_brl", "colsMaskEmpty": "zero"}), "numeric", true);
        assert_eq!(stored_value(&zero, &json!("")), json!(""), "colsMaskEmpty zero: segue para a coluna");
        let cpf = col(json!({"colsNomeFisico": "cpf", "colsMaskTransform": "digits_only"}), "character varying", true);
        assert_eq!(stored_value(&cpf, &json!("529.982.247-25")), json!("52998224725"));
        let digits = col(json!({"colsNomeFisico": "doc", "colsMask": "digits"}), "character varying", false);
        assert_eq!(stored_value(&digits, &json!("12.3-4")), json!("1234"), "a regra da mascara registrada");
        let upper = col(json!({"colsNomeFisico": "sigla", "colsMask": "uppercase"}), "character varying", false);
        assert_eq!(stored_value(&upper, &json!("abc")), json!("ABC"));
    }

    fn quotes() -> ScreenConfig {
        let columns: Vec<(String, String, String)> = [("id", "bigint", "NO"), ("code", "character varying", "NO"), ("qty", "integer", "NO"), ("price", "numeric", "NO"), ("total", "numeric", "YES"), ("region_id", "bigint", "YES"), ("seller_id", "bigint", "YES"), ("shift_id", "bigint", "YES"), ("active", "boolean", "NO"), ("photo", "text", "NO")]
            .iter()
            .map(|(n, t, null)| ((*n).into(), (*t).into(), (*null).into()))
            .collect();
        let mut cfg = crate::config::build(&crate::screens::Screen::new("quotes", "quotes"), &columns, json!({ "cols": [
            {"colsNomeFisico": "code", "colsRequired": true},
            {"colsNomeFisico": "qty", "colsOnChange": "merge(data, {'total': data['qty'] * data['price']})"},
            {"colsNomeFisico": "price", "colsOnChange": "  "},
            {"colsNomeFisico": "total"},
            {"colsNomeFisico": "region_id", "colsTipo": "searchdropdown"},
            {"colsNomeFisico": "seller_id", "colsTipo": "searchdropdown", "colsSDDependsOn": "region_id"},
            {"colsNomeFisico": "shift_id", "colsTipo": "searchdropdown", "colsSDDependsOn": "seller_id"},
            {"colsNomeFisico": "active", "colsTipo": "boolean"},
            {"colsNomeFisico": "photo", "colsTipo": "image"}
        ] }));
        cfg.defaults = vec!["price".into()];
        cfg
    }

    #[test]
    fn formula_cascata_e_gatilhos() {
        let cfg = quotes();
        assert_eq!(triggers(&cfg), ["qty", "region_id", "seller_id"], "formulas e pais, na ordem do form; formula em branco nao conta");
        let mut data: Map<String, Value> = json!({"qty": "3", "price": "2.5", "total": null}).as_object().unwrap().clone();
        apply_formula(&cfg, "qty", &mut data);
        assert_eq!(data["total"], json!(7.5));
        let mut broken: Map<String, Value> = json!({"qty": "abc", "price": "2"}).as_object().unwrap().clone();
        apply_formula(&cfg, "qty", &mut broken);
        assert!(!broken.contains_key("total"), "a formula que falha nao muda nada");
        let mut form: Map<String, Value> = json!({"region_id": 1, "seller_id": 2, "shift_id": 3}).as_object().unwrap().clone();
        let mut labels: Map<String, Value> = json!({"seller_id": "Ana", "shift_id": "Manha"}).as_object().unwrap().clone();
        reset_dependents(&cfg, "region_id", &mut form, &mut labels, 0);
        assert_eq!(Value::Object(form), json!({"region_id": 1}), "filho e neto limpos");
        assert!(labels.is_empty());
    }

    #[test]
    fn asterisco_do_not_null_sem_default() {
        let cfg = quotes();
        let required: Vec<&str> = cfg.form().filter(|c| cfg.field_is_required(c)).map(|c| c.field.as_str()).collect();
        // code: colsRequired; qty: NOT NULL sem DEFAULT. price tem DEFAULT; total aceita nulo;
        // booleano e imagem nunca.
        assert_eq!(required, ["code", "qty"]);
        assert!(!cfg.find("qty").unwrap().required, "a validacao continua so no colsRequired");
        assert_eq!(subtitle(&cfg, false), t("form_required_hint"));
    }

    #[test]
    fn schema_do_campo() {
        let toggle = col(json!({"colsNomeFisico": "active", "colsTipo": "boolean"}), "boolean", false);
        assert_eq!(field_type(&toggle), "switch", "booleano NOT NULL e switch (isBooleanToggle)");
        let optional = col(json!({"colsNomeFisico": "active", "colsTipo": "boolean"}), "boolean", true);
        assert_eq!(field_type(&optional), "boolean");
        let screen = crate::screens::Screen::new("t", "t");
        let columns = vec![("id".to_owned(), "bigint".to_owned(), "NO".to_owned()), ("doc".to_owned(), "text".to_owned(), "YES".to_owned()), ("photo".to_owned(), "text".to_owned(), "YES".to_owned())];
        let cfg = crate::config::build(&screen, &columns, json!({ "cols": [
            {"colsNomeFisico": "doc", "colsMask": "digits"},
            {"colsNomeFisico": "photo", "colsTipo": "image", "colsUploadAllowedTypes": "png, .JPG"}
        ] }));
        let form = fields(&cfg);
        assert_eq!(form[0]["mask"], json!("digits"));
        assert_eq!(form[0]["inputMode"], json!("numeric"));
        assert_eq!(form[0]["maskPatterns"], Value::Null, "digits nao tem padrao");
        assert_eq!(form[0]["emptyNull"], json!(true));
        assert_eq!(form[1]["accept"], json!(".png,.jpg"));
        assert_eq!(form[1]["emptyNull"], json!(false));
    }
    fn hub() -> ScreenConfig {
        let screen = crate::screens::Screen::new("creds", "creds").hidden(&["token"]);
        let columns: Vec<(String, String, String)> = [("id", "bigint"), ("name", "text"), ("secret", "text"), ("token", "text"), ("log", "text"), ("note", "text"), ("calc", "text")]
            .iter()
            .map(|(n, t)| ((*n).to_owned(), (*t).to_owned(), "YES".to_owned()))
            .collect();
        crate::config::build(&screen, &columns, json!({ "cols": [
            {"colsNomeFisico": "name", "colsGravar": true},
            {"colsNomeFisico": "secret", "colsTipo": "password", "colsGravar": true},
            {"colsNomeFisico": "token", "colsGravar": true},
            {"colsNomeFisico": "log", "colsGravar": false, "colsReadonly": true},
            {"colsNomeFisico": "note", "colsGravar": true, "colsEditableForm": false},
            {"colsNomeFisico": "calc", "colsGravar": false}
        ] }))
    }

    #[test]
    fn readonly_aparece_no_formulario_sem_ser_gravado() {
        // getFormViewCols do PHP: as editaveis e as colsReadonly, mesmo com colsGravar: false.
        let cfg = hub();
        let shown: Vec<&str> = cfg.form().map(|c| c.field.as_str()).collect();
        assert_eq!(shown, ["name", "secret", "token", "log"], "colsEditableForm: false tira o campo; colsGravar: false sem readonly tambem");
        let log = cfg.find("log").unwrap();
        assert!(log.in_form() && !log.saved());
        let field = fields(&cfg).into_iter().find(|f| f["field"] == "log").unwrap();
        assert_eq!(field["readonly"], json!(true));
        assert!(cfg.find("name").unwrap().saved());
    }

    #[test]
    fn senha_e_coluna_escondida_abrem_vazias() {
        let cfg = hub();
        let row = json!({"id": 3, "name": "OpenAI", "secret": "cifrado", "token": "tk", "log": "linha"}).as_object().cloned().unwrap();
        let data = form_data(&cfg, &row);
        assert_eq!(data["secret"], json!(""), "o valor guardado nunca vai ao navegador");
        assert_eq!(data["token"], json!(""), "Screen::hidden e so escrita");
        assert_eq!(data["log"], json!("linha"), "o somente leitura mostra o valor");
        assert_eq!(data["name"], json!("OpenAI"));
        assert!(cfg.is_hidden("token") && cfg.is_hidden("password") && !cfg.is_hidden("secret"));
        assert!(cfg.write_only(cfg.find("secret").unwrap()) && !cfg.write_only(cfg.find("name").unwrap()));
    }
}
