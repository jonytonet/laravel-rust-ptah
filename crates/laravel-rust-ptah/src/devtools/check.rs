//! `ptah:check` (o CheckCommand + CrudScreenInspector do ptah PHP): o teste de fumaca de toda tela
//! configurada — abre a tela pelo motor (a consulta da listagem, como a pagina faria) e confere a
//! config contra a tabela (colunas que nao existem, relacoes e colunas de ordem/filtro invalidas,
//! NOT NULL que o formulario nunca preenche, mascara que ninguem registrou). Com `--write`, cria,
//! edita e exclui um registro numa transacao que SEMPRE volta.
//!
//! Adaptado ao Rust: o "model que nao resolve para uma classe Eloquent" e a tabela que nenhuma
//! tela registrada le; nao ha `$fillable` (o motor grava toda coluna real) nem accessors; os
//! hooks sao codigo (`ptah::CrudHooks`), entao contam como o "hook de classe" do PHP; uma config
//! de rota nao e lida pelo motor do Rust (ele le a global) e vira aviso.

use std::collections::{BTreeMap, HashSet};

use laravel::console::{Console, command};
use laravel::db::{self, col};
use serde_json::{Value, json};

use super::{ColumnInfo, json_line, one_line};
use crate::catalog::Catalog;
use crate::config::scalar_text;
use crate::crud_store::{StoredConfig, php_empty};
use crate::row::JsonRow;

/// Preenchidas pelo framework, nunca esperadas num formulario.
const MANAGED: [&str; 8] = ["id", "created_at", "updated_at", "deleted_at", "created_by", "updated_by", "deleted_by", "remember_token"];

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Finding {
    pub level: &'static str,
    pub message: String,
}

fn f(level: &'static str, message: impl Into<String>) -> Finding {
    Finding { level, message: message.into() }
}

/// Ligado/desligado como o motor do Rust le: `colsGravar` ausente grava (o `writable` do
/// `config::build`; o PHP le ausente como desligado).
fn flag(v: Option<&Value>, default: bool) -> bool {
    match v {
        None | Some(Value::Null) => default,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "S" || s == "1",
        Some(v) => v.as_i64() == Some(1),
    }
}

fn can_create(config: &Value) -> bool {
    !matches!(config.get("permissions").and_then(|p| p.get("showCreateButton")), Some(v) if matches!(v, Value::Bool(false)) || ["0", "false", "N"].contains(&scalar_text(v).as_str()) || v.as_i64() == Some(0))
}

/// O nome do "model" nas mensagens: o `crud` do PHP, senao o StudlySingular da tabela.
fn model_name(table: &str, config: &Value) -> String {
    let crud = config.get("crud").map(scalar_text).unwrap_or_default().replace('\\', "/");
    crud.rsplit('/').next().filter(|c| !c.is_empty()).map_or_else(|| crate::config_cli::model_from_table(table), str::to_owned)
}

/// O `colsMetodoCustom` da coluna quando nenhuma funcao registrada o atende.
pub(crate) fn unregistered_method(c: &serde_json::Map<String, Value>) -> Option<String> {
    let method = c.get("colsMetodoCustom").filter(|v| !php_empty(Some(v))).map(scalar_text)?;
    crate::cell_method::unregistered(&method).then_some(method)
}

/// `CrudScreenInspector::inspect`: a config contra a tabela.
pub(crate) async fn inspect(table: &str, config: &Value, columns: &[ColumnInfo], history: bool, hooks: bool) -> laravel::Result<Vec<Finding>> {
    let mut findings = Vec::new();
    if columns.is_empty() {
        return Ok(vec![f("error", format!("table \"{table}\" does not exist — run the migration"))]);
    }
    let by_name: BTreeMap<&str, &ColumnInfo> = columns.iter().map(|c| (c.name.as_str(), c)).collect();
    let mut catalog = Catalog::default();
    let model = model_name(table, config);
    if history && !catalog.has_table("ptah_record_history").await? {
        findings.push(f("warning", format!("{model} records history (Screen::history) but table ptah_record_history does not exist — nothing is recorded; run ptah:history:install and migrate")));
    }
    if let Some(b) = config.get("broadcast").and_then(Value::as_object)
        && b.get("enabled").is_some_and(crate::render::php_truthy)
        && crate::realtime::kind(b) == "public"
    {
        findings.push(f("warning", "broadcast on a PUBLIC channel — anyone with the websocket key (it is in the page) can subscribe; set broadcast.type to private, or send no record data on it"));
    }
    let relations = config.get("relations");
    let aliases = aliases(config);
    let masks: Vec<String> = crate::mask::names();
    let mut form_fields: Vec<String> = Vec::new();
    for c in config.get("cols").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
        let field = c.get("colsNomeFisico").map(scalar_text).unwrap_or_default();
        let kind = c.get("colsTipo").map(scalar_text).unwrap_or_default();
        if field.is_empty() || kind == "action" {
            continue;
        }
        for (key, what) in [("colsRelacao", "relation"), ("colsRelacaoNested", "nested relation")] {
            let mut path = c.get(key).map(scalar_text).unwrap_or_default();
            if key == "colsRelacaoNested" {
                let parts: Vec<&str> = path.split('.').collect();
                path = parts[..parts.len().saturating_sub(1)].join(".");
            }
            if !path.is_empty() && crate::relations::resolve(&mut catalog, table, &path, relations).await?.is_none() {
                findings.push(f("error", format!("col \"{field}\": {what} \"{path}\" is not a relationship on {model}")));
            }
        }
        // Um colsMetodoCustom sem a funcao registrada (`PtahServiceProvider::cell_method`).
        if let Some(method) = unregistered_method(c) {
            findings.push(f("warning", format!("col \"{field}\": colsMetodoCustom \"{method}\" is not registered — the cell shows the raw value (register it with PtahServiceProvider::cell_method)")));
        }
        // Uma coluna que o motor deriva (relacao exibida, JOIN, agregado) nao e campo da tabela.
        let computed = !php_empty(c.get("colsMetodoCustom"))
            || field.contains('.')
            || !php_empty(c.get("colsSource"))
            || !php_empty(c.get("colsRelacaoNested"))
            || (!php_empty(c.get("colsRelacao")) && !php_empty(c.get("colsRelacaoExibe")))
            || aliases.contains(&field);
        if !computed && !by_name.contains_key(field.as_str()) {
            findings.push(f("warning", format!("col \"{field}\" is not a column of {table} nor an accessor — the cell renders empty")));
        }
        for (key, what) in [("colsOrderBy", "sort"), ("colsSource", "filter source")] {
            let r = match c.get(key) {
                Some(Value::String(s)) => s.clone(),
                _ => String::new(),
            };
            if !r.is_empty() && !r.contains('.') && !by_name.contains_key(r.as_str()) {
                findings.push(f("error", format!("col \"{field}\": {what} column \"{r}\" is not in {table} — using it throws")));
            }
        }
        if crate::plugin::has_fill(&kind) {
            for (value, target) in crate::plugin::fill_targets(c.get("colsFill")) {
                if !by_name.contains_key(target.as_str()) {
                    findings.push(f("warning", format!("col \"{field}\": colsFill sends \"{value}\" to \"{target}\", which is not a column of {table}")));
                }
            }
        }
        let mask = c.get("colsMask").map(scalar_text).unwrap_or_default();
        if !mask.is_empty() && !masks.contains(&mask) {
            findings.push(f("warning", format!("col \"{field}\": mask \"{mask}\" is not registered — the field renders without a mask (register it with PtahServiceProvider::mask or enable a preset)")));
        }
        if flag(c.get("colsGravar"), true) && flag(c.get("colsEditableForm"), true) && !MANAGED.contains(&field.as_str()) {
            form_fields.push(field);
        }
    }
    for a in config.get("cols").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object).filter(|c| c.get("colsTipo").map(scalar_text).as_deref() == Some("action")) {
        let label = a.get("colsNomeLogico").map(scalar_text).unwrap_or_default();
        match a.get("actionVisibleWhen") {
            Some(Value::String(name)) if name.trim().starts_with('@') && crate::action_visibility::unregistered(name) => {
                findings.push(f("warning", format!("action \"{label}\": actionVisibleWhen \"{}\" is not registered — the action stays hidden (register it with PtahServiceProvider::action_visibility)", name.trim())));
            }
            Some(Value::Array(rules)) => {
                for rule in rules {
                    if !crate::render::visibility_rule_valid(rule) {
                        findings.push(f("warning", format!("action \"{label}\": actionVisibleWhen has an invalid rule {rule} — it never matches and the action stays hidden")));
                    }
                }
            }
            Some(rule @ Value::Object(_)) if !crate::render::visibility_rule_valid(rule) => {
                findings.push(f("warning", format!("action \"{label}\": actionVisibleWhen has an invalid rule {rule} — it never matches and the action stays hidden")));
            }
            Some(Value::String(name)) if !name.trim().is_empty() && !name.trim().starts_with('@') => {
                findings.push(f("warning", format!("action \"{label}\": actionVisibleWhen \"{name}\" is not a rule list nor an \"@Function\" — the action stays hidden")));
            }
            _ => {}
        }
    }
    for filter in config.get("customFilters").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
        let field = filter.get("field").map(scalar_text).unwrap_or_default();
        if field.is_empty() {
            continue;
        }
        // `whereHas` e a relacao; `field_relation`/`colRelation` e a COLUNA do model relacionado
        // (o FilterService do PHP). Sem whereHas, o filtro e uma coluna do proprio model (o
        // CrudScreenInspector do PHP 1.67.4 passou a fazer o mesmo).
        let through = filter.get("whereHas").map(scalar_text).unwrap_or_default();
        let column = filter.get("colRelation").or_else(|| filter.get("field_relation")).map(scalar_text).unwrap_or_default();
        if !through.is_empty() {
            match crate::relations::resolve(&mut catalog, table, &through, relations).await? {
                None => findings.push(f("error", format!("filter \"{field}\": relation \"{through}\" is not a relationship on {model}"))),
                Some(hops) => {
                    let related = hops.last().map(|h| h.table.clone()).unwrap_or_default();
                    if !column.is_empty() && !column.contains('.') && !catalog.has_column(&related, &column).await? {
                        findings.push(f("error", format!("filter \"{field}\": column \"{column}\" is not in {related} (the table of \"{through}\") — filtering by it throws")));
                    }
                }
            }
            continue;
        }
        if !field.contains('.') && !by_name.contains_key(field.as_str()) {
            findings.push(f("error", format!("filter \"{field}\" is not a column of {table} — filtering by it throws")));
        }
    }
    // Uma coluna NOT NULL sem default que o formulario nao preenche faz todo "Novo" falhar no
    // banco. Sem "Novo" nao ha o que falhar; com hooks, eles podem preenche-la.
    if !form_fields.is_empty() && can_create(config) {
        for c in columns {
            if MANAGED.contains(&c.name.as_str()) || form_fields.contains(&c.name) || c.nullable || c.default.is_some() || c.auto_increment {
                continue;
            }
            if hooks {
                findings.push(f("info", format!("column \"{}\" is NOT NULL without a default and not in the form — confirm the screen's CrudHooks::before_create fills it", c.name)));
            } else {
                findings.push(f("warning", format!("column \"{}\" is NOT NULL without a default and not in the form — create fails unless a hook fills it", c.name)));
            }
        }
    }
    Ok(findings)
}

/// Os alias de `joins[].select` e de `groupByAggregates` (existem so no resultado da consulta).
fn aliases(config: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for join in config.get("joins").and_then(Value::as_array).into_iter().flatten() {
        for sel in join.get("select").and_then(Value::as_array).into_iter().flatten() {
            out.extend(sel.get("alias").map(scalar_text).filter(|a| !a.is_empty()));
        }
    }
    for agg in config.get("groupByAggregates").and_then(Value::as_array).into_iter().flatten() {
        let field = agg.get("field").map(scalar_text).unwrap_or_default();
        out.push(agg.get("alias").map(scalar_text).filter(|a| !a.is_empty()).unwrap_or_else(|| if field == "*" { "count".into() } else { field }));
    }
    out
}

/// Um valor de exemplo para a coluna (o `sampleValue` do PHP). Err: precisa de uma linha
/// referenciada que nao existe (o nome do model).
async fn sample(table: &str, c: &ColumnInfo, fks: &[(String, String, String)]) -> laravel::Result<Result<Value, String>> {
    if let Some((_, ref_table, ref_column)) = fks.iter().find(|(column, _, _)| *column == c.name)
        && crate::catalog::is_plain(ref_table)
        && crate::catalog::is_plain(ref_column)
    {
        let found = db::table(ref_table.as_str()).select([ref_column.as_str()]).first::<JsonRow>().await?.and_then(|JsonRow(r)| r.get(ref_column).cloned());
        return Ok(match found {
            Some(v) => Ok(v),
            None if c.nullable => Ok(Value::Null),
            None => Err(crate::config_cli::model_from_table(ref_table)),
        });
    }
    // Uma enumeracao (CHECK ... IN ('a', 'b') do forge, ou um tipo enum): o primeiro valor.
    if let Some(first) = first_allowed(table, c).await? {
        return Ok(Ok(json!(first)));
    }
    let t = c.data_type.to_lowercase();
    let today = laravel::time::today();
    Ok(Ok(match t.as_str() {
        "boolean" => json!(true),
        "smallint" | "integer" | "bigint" => json!(1),
        "numeric" | "real" | "double precision" => json!(1.5),
        "date" => json!(today.to_string()),
        t if t.starts_with("timestamp") => json!(format!("{today} 12:00:00")),
        t if t.starts_with("time") => json!("12:00:00"),
        "json" | "jsonb" => json!("[]"),
        "uuid" => json!("00000000-0000-4000-8000-000000000000"),
        _ => json!(sample_text(c.length)),
    }))
}

/// Um texto unico que cabe na coluna: a parte que varia vem primeiro, e o que sobra numa curta.
fn sample_text(length: Option<i32>) -> String {
    let mut text = format!("{:06x}ptck", laravel::time::Timestamp::now().subsec_nanosecond().unsigned_abs() % 0xFF_FFFF);
    if let Some(length) = length.and_then(|l| usize::try_from(l).ok()) {
        text.truncate(length);
    }
    text
}

async fn first_allowed(table: &str, c: &ColumnInfo) -> laravel::Result<Option<String>> {
    if c.data_type == "USER-DEFINED" && crate::dialect::mysql() {
        // `enum('a','b')`
        return Ok(c.udt.split('\'').nth(1).map(str::to_owned));
    }
    if c.data_type == "USER-DEFINED" {
        let udt = c.udt.clone();
        let rows = db::query!("SELECT e.enumlabel AS label FROM pg_enum e JOIN pg_type t ON t.oid = e.enumtypid WHERE t.typname = {udt} ORDER BY e.enumsortorder LIMIT 1").select_as::<JsonRow>().await?;
        return Ok(rows.first().and_then(|JsonRow(r)| r.get("label")).map(scalar_text));
    }
    let (table, column) = (table.to_owned(), c.name.clone());
    if crate::dialect::mysql() {
        let quoted = format!("%`{column}`%");
        let rows = db::query!(
            "SELECT c.check_clause FROM information_schema.check_constraints c JOIN information_schema.table_constraints t \
             ON t.constraint_schema = c.constraint_schema AND t.constraint_name = c.constraint_name \
             WHERE t.table_schema = DATABASE() AND t.table_name = {table} AND c.check_clause LIKE {quoted} ORDER BY c.constraint_name"
        )
        .select_as::<(String,)>()
        .await?;
        // `(`status` in (_utf8mb4\'open\',...))`
        return Ok(rows.first().and_then(|(def,)| def.replace("\\'", "'").split('\'').nth(1).map(str::to_owned)));
    }
    let rows = db::query!(
        "SELECT pg_get_constraintdef(c.oid) AS def FROM pg_constraint c JOIN pg_class t ON t.oid = c.conrelid JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY(c.conkey) WHERE c.contype = 'c' AND t.relname = {table} AND a.attname = {column}"
    )
    .select_as::<JsonRow>()
    .await?;
    for JsonRow(r) in rows {
        let def = r.get("def").map(scalar_text).unwrap_or_default();
        if let Some(start) = def.find('\'')
            && let Some(len) = def[start + 1..].find('\'')
        {
            return Ok(Some(def[start + 1..start + 1 + len].to_owned()));
        }
    }
    Ok(None)
}

/// `CrudScreenInspector::roundTrip`: criar → editar → excluir um registro numa transacao que
/// SEMPRE volta. Responde o que a passada estatica nao consegue: o banco aceita o que o
/// formulario manda (NOT NULL, FK, enum, tamanho)?
pub(crate) async fn round_trip(table: &str, config: &Value, columns: &[ColumnInfo], hooks: bool) -> laravel::Result<Vec<Finding>> {
    if !can_create(config) {
        return Ok(vec![f("info", "write skipped: creating is off on this screen (showCreateButton=false)")]);
    }
    if hooks {
        return Ok(vec![f("info", "write skipped: records are created through the screen's CrudHooks (before_create), which the check does not run")]);
    }
    let fks = super::foreign_keys(table).await?;
    let mut data: Vec<(String, db::Value<'static>)> = Vec::new();
    let mut seen = HashSet::new();
    for c in config.get("cols").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
        let field = c.get("colsNomeFisico").map(scalar_text).unwrap_or_default();
        let Some(info) = columns.iter().find(|i| i.name == field) else { continue };
        if MANAGED.contains(&field.as_str()) || !flag(c.get("colsGravar"), true) || !flag(c.get("colsEditableForm"), true) || !seen.insert(field.clone()) {
            continue;
        }
        let value = match sample(table, info, &fks).await? {
            Ok(v) => v,
            Err(missing) => return Ok(vec![f("warning", format!("write skipped: \"{field}\" needs a {missing} row to reference and there is none"))]),
        };
        match crate::coerce::to_db(&value, &info.data_type, info.nullable, &field) {
            Ok(v) => data.push((field, v)),
            Err(message) => return Ok(vec![f("warning", format!("write skipped: \"{field}\": {message}"))]),
        }
    }
    if data.is_empty() {
        return Ok(vec![f("warning", "write skipped: the form has no savable field that exists in the table")]);
    }
    let has = |n: &str| columns.iter().any(|c| c.name == n);
    let stage = std::sync::Mutex::new("create");
    let rolled = db::transaction(async |_| -> laravel::Result<()> {
        let mut values = db::Values::new();
        for (k, v) in &data {
            values = values.set(k.as_str(), v.clone());
        }
        if has("created_at") {
            values = values.set("created_at", crate::dialect::now());
        }
        if has("updated_at") {
            values = values.set("updated_at", crate::dialect::now());
        }
        let id = db::table(table).insert_get_id(values, "id").await?;
        if let Ok(mut s) = stage.lock() {
            *s = "update";
        }
        let mut again = db::Values::new();
        for (k, v) in &data {
            again = again.set(k.as_str(), v.clone());
        }
        if has("updated_at") {
            again = again.set("updated_at", crate::dialect::now());
        }
        db::table(table).filter(col("id").eq(id)).update(again).await?;
        if let Ok(mut s) = stage.lock() {
            *s = "delete";
        }
        db::table(table).filter(col("id").eq(id)).delete().await?;
        Err(laravel::Error::msg(ROLLBACK))
    })
    .await;
    Ok(match rolled {
        Err(e) if e.to_string() == ROLLBACK => Vec::new(),
        Err(e) => vec![f("error", format!("write failed on {}: {}", stage.into_inner().unwrap_or("create"), one_line(&e.to_string(), 300)))],
        Ok(()) => Vec::new(),
    })
}

const ROLLBACK: &str = "ptah:check rollback";

/// Abre a tela pelo motor como a pagina abriria (a consulta da listagem, a primeira pagina).
async fn render(key: &str, table: &str, user: Option<&Value>, company: Option<i64>) -> Option<Finding> {
    match super::can_read(table, user, company).await {
        Ok(Some(false)) => {
            let hint = if user.is_none() { " — run with --as=<user id>" } else { "" };
            return Some(f("warning", format!("render: HTTP 403{hint}")));
        }
        Err(e) => return Some(f("error", format!("render: {}", one_line(&e.to_string(), 240)))),
        _ => {}
    }
    let outcome: laravel::Result<()> = async {
        let Some(mut crud) = crate::runtime::Runtime::for_inspection(key, user.cloned(), company).await? else {
            return Err(laravel::Error::msg("HTTP 404 (no table or config)"));
        };
        // Antes da listagem, que responde a um erro com uma lista vazia e apagando as
        // preferencias do usuario.
        if let Err(error) = crud.page_rows().await {
            return Err(laravel::Error::msg(format!("the listing failed: {error}")));
        }
        crud.listing().await.map(|_| ())
    }
    .await;
    outcome.err().map(|e| f("error", format!("render: {}", one_line(&e.to_string(), 240))))
}

async fn check_row(row: &StoredConfig, write: bool, user: Option<&Value>, company: Option<i64>) -> laravel::Result<Value> {
    let mut findings = Vec::new();
    let screens = super::screens_for(&row.model);
    if screens.is_empty() {
        findings.push(f("error", format!("no registered screen reads table \"{}\" — register it in src/ptah_screens.rs (Screen::new)", row.model)));
    } else {
        // A route config is read by the screen whose route (`Screen::config_route`, else its key)
        // is that route; with none, it is dead weight (0.2.0: it used to warn even when read).
        let route = row.route.trim_matches('/');
        let reader = screens.iter().find(|s| s.route() == route);
        if !route.is_empty() && reader.is_none() {
            findings.push(f("warning", format!("route-specific config \"{}\": no registered screen of table \"{}\" reads it — use Screen::config_route(\"{}\") (or a screen key equal to the route)", row.route, row.model, route)));
        }
        let screen_key = reader.map_or(&screens[0].key, |s| &s.key);
        let columns = super::table_columns(&row.model).await?;
        let history = screens.iter().any(|s| s.history);
        let hooks = screens.iter().any(|s| s.hooks.is_some());
        findings.extend(inspect(&row.model, &row.config, &columns, history, hooks).await?);
        if !columns.is_empty() {
            if let Some(found) = render(screen_key, &row.model, user, company).await {
                findings.push(found);
            }
            if write {
                findings.extend(round_trip(&row.model, &row.config, &columns, hooks).await?);
            }
        }
    }
    let status = if findings.iter().any(|x| x.level == "error") {
        "error"
    } else if findings.iter().any(|x| x.level == "warning") {
        "warning"
    } else {
        "ok"
    };
    Ok(json!({
        "model": row.model,
        "route": row.route,
        "status": status,
        "findings": findings.iter().map(|x| json!({"level": x.level, "message": x.message})).collect::<Vec<_>>(),
    }))
}

/// O argumento casa com a config: a tabela, a chave de uma tela dela ou o model do PHP.
fn matches(row: &StoredConfig, filter: &str) -> bool {
    let filter = filter.trim().replace('/', "\\");
    let short = filter.rsplit('\\').next().unwrap_or(&filter).to_lowercase();
    let crud = row.config.get("crud").map(scalar_text).unwrap_or_default().replace('/', "\\");
    row.model.eq_ignore_ascii_case(&filter)
        || crud.eq_ignore_ascii_case(&filter)
        || crud.rsplit('\\').next().is_some_and(|c| c.to_lowercase() == short)
        || super::screens_for(&row.model).iter().any(|s| s.key.eq_ignore_ascii_case(&filter))
        || crate::config_cli::table_from_model(&filter) == row.model
}

/// As chaves que o codigo e as telas perguntam e que nenhum objeto de pagina tem (so o ACL do
/// ptah tem uma lista para comparar; as habilidades do driver `gate` nao se enumeram).
async fn unknown_permission_keys(rows: &[StoredConfig]) -> Vec<Value> {
    let settings = crate::modules::current();
    if !settings.permissions || settings.gate_driver() {
        return Vec::new();
    }
    let base = super::base_path();
    let mut used: Vec<(String, String)> = scan_permission_keys(&base.join("src"), &base);
    for row in rows {
        if let Some(Value::String(key)) = row.config.get("permissions").and_then(|p| p.get("permissionIdentifier"))
            && !key.is_empty()
        {
            used.push((key.clone(), format!("crud_config {}", row.model)));
        }
    }
    let mut unknown: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, place) in used {
        match crate::permission::service::is_known_key(&key).await {
            Ok(false) => unknown.entry(key).or_default().push(place),
            Ok(true) => {}
            Err(_) => return Vec::new(),
        }
    }
    unknown
        .into_iter()
        .map(|(key, mut places)| {
            places.dedup();
            let more = if places.len() > 3 { " …" } else { "" };
            json!({"key": key, "where": format!("{}{more}", places.iter().take(3).cloned().collect::<Vec<_>>().join(", "))})
        })
        .collect()
}

/// `PermissionKeyScanner` para o Rust: `ptah::can(&request, "chave", ...)`, `can_in(..., "chave"`,
/// `require_permission("chave"` e `"ptah.can:chave"`, fora dos comentarios.
pub(crate) fn scan_permission_keys(dir: &std::path::Path, base: &std::path::Path) -> Vec<(String, String)> {
    let patterns = [
        regex::Regex::new(r#"\bcan(?:_in)?\(\s*[^,()]+,\s*"([^"]+)""#).expect("regex"),
        regex::Regex::new(r#"\brequire_permission\(\s*"([^"]+)""#).expect("regex"),
        regex::Regex::new(r#"["']ptah\.can:([^,"']+)"#).expect("regex"),
    ];
    let mut out = Vec::new();
    for file in super::files_under(dir, "rs") {
        let rel = super::relative(&file, base);
        for (i, line) in std::fs::read_to_string(&file).unwrap_or_default().lines().enumerate() {
            let code = line.split("//").next().unwrap_or_default();
            for p in &patterns {
                for m in p.captures_iter(code) {
                    out.push((m[1].trim().to_owned(), format!("{rel}:{}", i + 1)));
                }
            }
        }
    }
    out
}

/// Tests every configured screen: opens each one and checks its config against the table.
#[command("ptah:check")]
pub async fn check(
    /// Only the screens that match (the table, the key of the screen, or the PHP model).
    model: Option<String>,
    /// Opens as this user (screens with a permission answer 403 to nobody).
    #[arg(long = "as")]
    as_user: Option<String>,
    /// No effect in Rust (the app has one user model; kept as in PHP).
    #[arg(long)]
    guard: Option<String>,
    /// The active company (with the company module; default: the default one of the user).
    #[arg(long)]
    company: Option<i64>,
    /// Also creates/edits/deletes one record per screen, in a transaction that is rolled back.
    #[arg(long)]
    write: bool,
    /// Allows --write in production.
    #[arg(long)]
    force: bool,
    /// JSON output.
    #[arg(long)]
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let _ = guard;
    if write && laravel::config().app.env.to_string() == "production" && !force {
        console.error("--write is refused in production (it writes, then rolls back). Pass --force if that is intended.");
        return Ok(1);
    }
    let user = match as_user {
        Some(id) => {
            let value = super::user_value(&id);
            if !super::user_exists(&value).await? {
                console.error(format!("No user with id {id} on guard \"web\"."));
                return Ok(1);
            }
            Some(value)
        }
        None => None,
    };
    let company = match company {
        Some(c) => Some(c),
        None => super::default_company(user.as_ref()).await?,
    };
    let filter = model.unwrap_or_default();
    let rows: Vec<StoredConfig> = if Catalog::default().has_table("crud_configs").await? { crate::crud_store::all().await? } else { Vec::new() };
    let rows: Vec<StoredConfig> = rows.into_iter().filter(|r| filter.is_empty() || matches(r, &filter)).collect();
    if rows.is_empty() {
        console.info(if filter.is_empty() { "No BaseCrud screen is configured (crud_configs is empty).".to_owned() } else { format!("No configured screen matches \"{filter}\".") });
        return Ok(0);
    }
    let mut results = Vec::new();
    for row in &rows {
        results.push(check_row(row, write, user.as_ref(), company).await?);
    }
    let unknown = if filter.is_empty() { unknown_permission_keys(&rows).await } else { Vec::new() };
    let count = |s: &str| results.iter().filter(|r| r["status"] == s).count();
    let (ok, warnings, errors) = (count("ok"), count("warning"), count("error"));
    let exit = u8::from(errors > 0);
    if json {
        console.line(json_line(&json!({
            "screens": results,
            "unknown_permission_keys": unknown,
            // O Rust nao tem o modulo de IA: nenhuma ferramenta a conferir.
            "ungated_ai_tools": [],
            "summary": {"ok": ok, "warning": warnings, "error": errors},
        })));
        return Ok(exit);
    }
    for r in &results {
        let mark = match r["status"].as_str() {
            Some("ok") => "✔",
            Some("warning") => "⚠",
            _ => "✖",
        };
        let route = scalar_text(&r["route"]);
        console.line(format!("{mark} {}{}", scalar_text(&r["model"]), if route.is_empty() { String::new() } else { format!("  [{route}]") }));
        for x in r["findings"].as_array().into_iter().flatten() {
            let level = match x["level"].as_str() {
                Some("error") => "error",
                Some("warning") => "warn ",
                _ => "info ",
            };
            console.line(format!("    {level}  {}", scalar_text(&x["message"])));
        }
    }
    if !unknown.is_empty() {
        console.new_line();
        console.line("⚠ Permission keys that are not registered page objects — denied to every user but master:");
        for k in &unknown {
            console.line(format!("    {}  {}", scalar_text(&k["key"]), scalar_text(&k["where"])));
        }
        console.line("    register them (ptah:permission:sync, /ptah-pages) or fix the key");
    }
    console.new_line();
    console.line(format!(
        "{} screens: {ok} ok, {warnings} with warnings, {errors} failing{}",
        results.len(),
        if write { " (write round-trip rolled back)" } else { "" }
    ));
    Ok(exit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col_info(name: &str, nullable: bool, default: Option<&str>) -> ColumnInfo {
        ColumnInfo { name: name.into(), data_type: "character varying".into(), udt: "varchar".into(), nullable, default: default.map(str::to_owned), auto_increment: name == "id", length: None }
    }

    #[test]
    fn chaves_de_permissao_no_codigo() {
        let dir = std::env::temp_dir().join(format!("ptah-scan-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src").join("a.rs"),
            "if ptah::can(&request, \"reports\", \"read\").await? {}\n// ptah::can(&r, \"comentado\", \"read\")\nroute.middleware(ptah::require_permission(\"invoices\", \"update\"));\nlet x = \"ptah.can:orders,read\";\nptah::can_in(&request, \"fiscal\", \"read\", 3)\n",
        )
        .unwrap();
        let keys: Vec<String> = scan_permission_keys(&dir.join("src"), &dir).into_iter().map(|(k, w)| format!("{k}@{w}")).collect();
        assert_eq!(keys, ["reports@src/a.rs:1", "invoices@src/a.rs:3", "orders@src/a.rs:4", "fiscal@src/a.rs:5"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn criacao_e_nomes() {
        assert!(can_create(&json!({})));
        assert!(!can_create(&json!({"permissions": {"showCreateButton": "N"}})));
        assert!(!can_create(&json!({"permissions": {"showCreateButton": false}})));
        assert_eq!(model_name("order_items", &json!({})), "OrderItem");
        assert_eq!(model_name("x", &json!({"crud": "App\\Models\\Catalog\\Product"})), "Product");
        assert_eq!(aliases(&json!({"joins": [{"select": [{"column": "c.name", "alias": "cname"}]}], "groupByAggregates": [{"field": "*"}]})), ["cname", "count"]);
        let _ = col_info("id", false, None);
    }

    #[test]
    fn amostra_cabe_na_coluna() {
        for (length, expected) in [(Some(4), 4), (Some(8), 8), (Some(255), 10), (None, 10)] {
            assert_eq!(sample_text(length).len(), expected, "{length:?}");
        }
    }
}
