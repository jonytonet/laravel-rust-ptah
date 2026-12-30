//! A tabela `crud_configs` e a validacao de uma config antes de gravar: o `CrudConfigService` e o
//! `ConfigSchemaValidator` do ptah PHP (com `FilterRule`, `StyleRule`, `SelectOptions` e as listas
//! do `CrudConfigEnums`). Quem grava uma config — o editor visual, o `ptah:config`, o
//! `ptah:config:import-all`, o `relabel`, o `ptah:field` — passa por aqui: a mesma regra nos dois
//! lados, a mesma mensagem.
//!
//! No Rust a chave da config (`crud_configs.model`) e a TABELA da tela (`Screen::new(chave,
//! tabela)`); a rota vazia e a config global.

use std::sync::Arc;

use laravel::db::{self, Value as Db, col};
use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::config::scalar_text;
use crate::request_memo;
use crate::{listing_charts, listing_tabs};

// ── As listas do CrudConfigEnums ─────────────────────────────────────────────

pub const COLUMN_TYPES: [&str; 21] = [
    "text", "textarea", "richtext", "repeater", "number", "date", "datetime", "select", "searchdropdown", "manytomany", "boolean", "file", "image", "color", "time", "datetime-local", "range", "email",
    "url", "tel", "password",
];
pub const RENDERERS: [&str; 18] = [
    "text", "badge", "pill", "boolean", "money", "date", "datetime", "link", "image", "truncate", "number", "filesize", "duration", "code", "color", "progress", "rating",
    "qrcode",
];
pub const ACTION_TYPES: [&str; 3] = ["link", "livewire", "javascript"];
pub const STYLE_CONDITIONS: [&str; 7] = ["==", "!=", ">", "<", ">=", "<=", "*"];
pub const JOIN_TYPES: [&str; 3] = ["inner", "left", "right"];
pub const EXPORT_FORMATS: [&str; 2] = ["excel", "pdf"];

// ── O erro de validacao (ConfigValidationException) ─────────────────────────

/// Uma config recusada: a mensagem do PHP, o caminho JSON e o contexto que a CLI mostra.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigError {
    pub message: String,
    pub path: Option<String>,
    pub field: Option<String>,
    pub section: Option<String>,
    pub model: Option<String>,
    pub actual: Option<String>,
    pub expected_type: Option<String>,
    pub options: Vec<String>,
    pub suggestion: Option<String>,
}

impl ConfigError {
    fn new(message: String) -> Self {
        Self { message, path: None, field: None, section: None, model: None, actual: None, expected_type: None, options: Vec::new(), suggestion: None }
    }

    fn path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    fn model(mut self, model: &str) -> Self {
        self.model = Some(model.to_owned());
        self
    }

    fn suggestion(mut self, text: impl Into<String>) -> Self {
        self.suggestion = Some(text.into());
        self
    }

    /// `invalidColumnType`: `Invalid column type "x" for field "y". Valid types: a, b`.
    pub fn invalid_column_type(field: &str, actual: &Value, valid: &[&str], section: &str, label: &str) -> Self {
        let mut e = Self::new(format!("Invalid {label} \"{}\" for field \"{field}\". Valid types: {}", php_string(actual), valid.join(", ")));
        e.field = Some(field.to_owned());
        e.actual = Some(php_string(actual));
        e.options = valid.iter().map(|s| (*s).to_owned()).collect();
        e.section = Some(section.to_owned());
        e
    }

    /// `missingRequiredField`.
    pub fn missing_required_field(field: &str, section: &str) -> Self {
        let mut e = Self::new(format!("Required field \"{field}\" is missing in section \"{section}\""));
        e.field = Some(field.to_owned());
        e.section = Some(section.to_owned());
        e
    }

    /// `invalidType`: `Field "x" has invalid type array, expected string`.
    pub fn invalid_type(field: &str, actual: &Value, expected: &str, section: &str) -> Self {
        let mut e = Self::new(format!("Field \"{field}\" has invalid type {}, expected {expected}", gettype(actual)));
        e.field = Some(field.to_owned());
        e.actual = Some(php_string(actual));
        e.expected_type = Some(expected.to_owned());
        e.section = Some(section.to_owned());
        e
    }

    /// `missingDependency`.
    pub fn missing_dependency(field: &str, dependency: &str, section: &str) -> Self {
        let mut e = Self::new(format!("Field \"{field}\" requires \"{dependency}\" to be configured"));
        e.field = Some(field.to_owned());
        e.section = Some(section.to_owned());
        e.suggestion(format!("Configure '{dependency}' before using '{field}'"))
    }

    /// `invalidRendererConfig`.
    pub fn invalid_renderer_config(renderer: &str, missing: &str) -> Self {
        let mut e = Self::new(format!("Renderer \"{renderer}\" requires configuration field \"{missing}\""));
        e.field = Some("renderer".into());
        e.actual = Some(renderer.to_owned());
        e.section = Some("cols".into());
        e.suggestion(format!("Add '{missing}' to column configuration"))
    }

    /// `invalidJoin`.
    pub fn invalid_join(table: &str, error: &str) -> Self {
        let mut e = Self::new(format!("Invalid JOIN configuration for table \"{table}\": {error}"));
        e.field = Some("joins".into());
        e.actual = Some(table.to_owned());
        e.section = Some("joins".into());
        e
    }

    /// `invalidRepeater`.
    pub fn invalid_repeater(field: &str, problem: &str) -> Self {
        let mut e = Self::new(format!("The list \"{field}\" has a mistake: {problem}"));
        e.field = Some(field.to_owned());
        e.section = Some("cols".into());
        e
    }

    /// `invalidTab` e `invalidChart`: `what` e `Tab` ou `Chart`.
    pub fn invalid_keyed(what: &str, index: usize, key: &str, problem: &str) -> Self {
        let named = if key.is_empty() { String::new() } else { format!(" \"{key}\"") };
        let section = format!("{}s", what.to_lowercase());
        let mut e = Self::new(format!("{what} {}{named}: {problem}", index + 1));
        e.field = Some(section.clone());
        e.actual = Some(key.to_owned());
        e.section = Some(section.clone());
        e.path(format!("$.{section}[{index}]"))
    }

    /// `duplicateConfiguration`.
    pub fn duplicate(field: &str, value: &str, section: &str) -> Self {
        let mut e = Self::new(format!("Duplicate configuration for \"{field}\" with value \"{value}\""));
        e.field = Some(field.to_owned());
        e.actual = Some(value.to_owned());
        e.section = Some(section.to_owned());
        e
    }

    /// O quadro do `CliErrorFormatter` do PHP (titulo, mensagem, contexto em portugues).
    pub fn cli(&self) -> String {
        let width = 70usize;
        let inner = width - 4;
        let mut lines = vec![format!("╔{}╗", "═".repeat(width - 2)), format!("║ {} ║", pad("Config Validation Exception", inner))];
        lines.push(format!("╠{}╣", "═".repeat(width - 2)));
        for line in wrap(&self.message, inner) {
            lines.push(format!("║ {} ║", pad(&line, inner)));
        }
        let mut context: Vec<(&str, String)> = Vec::new();
        if let Some(v) = &self.field {
            context.push(("Field", v.clone()));
        }
        if let Some(v) = &self.actual {
            context.push(("Current value", v.clone()));
        }
        if let Some(v) = &self.expected_type {
            context.push(("Expected type", v.clone()));
        }
        if let Some(v) = &self.path {
            context.push(("JSON path", v.clone()));
        }
        if let Some(v) = &self.section {
            context.push(("Section", v.clone()));
        }
        if let Some(v) = &self.model {
            context.push(("Model", v.clone()));
        }
        if !self.options.is_empty() {
            context.push(("Valid options", self.options.join(", ")));
        }
        if let Some(v) = &self.suggestion {
            context.push(("Suggestion", v.clone()));
        }
        if !context.is_empty() {
            lines.push(format!("╠{}╣", "═".repeat(width - 2)));
            for (label, value) in context {
                for line in wrap(&format!("{label}: {value}"), inner) {
                    lines.push(format!("║ {} ║", pad(&line, inner)));
                }
            }
        }
        lines.push(format!("╚{}╝", "═".repeat(width - 2)));
        format!("\n{}\n", lines.join("\n"))
    }
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn pad(text: &str, width: usize) -> String {
    let n = text.chars().count();
    if n >= width { text.to_owned() } else { format!("{text}{}", " ".repeat(width - n)) }
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    if text.chars().count() <= width {
        return vec![text.to_owned()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split(' ') {
        let test = if current.is_empty() { word.to_owned() } else { format!("{current} {word}") };
        if test.chars().count() <= width {
            current = test;
        } else {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            current = word.to_owned();
            while current.chars().count() > width {
                lines.push(current.chars().take(width).collect());
                current = current.chars().skip(width).collect();
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() { vec![String::new()] } else { lines }
}

// ── Utilitarios PHP ──────────────────────────────────────────────────────────

/// `empty()` do PHP: null, false, 0, 0.0, "", "0", [] e {}.
pub fn php_empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::Bool(b)) => !b,
        Some(Value::Number(n)) => n.as_f64() == Some(0.0),
        Some(Value::String(s)) => s.is_empty() || s == "0",
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(o)) => o.is_empty(),
    }
}

/// `gettype()` do PHP (um objeto JSON e um array no PHP).
pub fn gettype(value: &Value) -> &'static str {
    match value {
        Value::Null => "NULL",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_f64() => "double",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) | Value::Object(_) => "array",
    }
}

/// `(string) $value` para mensagens (um array vira "Array", como o PHP).
fn php_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(true) => "1".into(),
        Value::Bool(false) => String::new(),
        Value::Array(_) | Value::Object(_) => "Array".into(),
        other => scalar_text(other),
    }
}

/// Os itens de uma secao que o PHP percorre com `foreach` (lista, ou os valores de um objeto).
fn items(value: Option<&Value>) -> Vec<&Value> {
    match value {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(Value::Object(o)) => o.values().collect(),
        _ => Vec::new(),
    }
}

fn is_array(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Array(_) | Value::Object(_)))
}

fn text_of(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).filter(|v| !php_empty(Some(v)) && !v.is_array() && !v.is_object()).map(scalar_text)
}

// ── FilterRule, StyleRule, SelectOptions ─────────────────────────────────────

/// `FilterRule::normalize`: a forma canonica de um filtro de `customFilters` (None sem campo).
pub fn filter_rule(filter: &Map<String, Value>) -> Option<Map<String, Value>> {
    let first = |keys: &[&str]| keys.iter().find_map(|k| text_of(filter, k));
    let field = first(&["field", "colsFilterField", "colsNomeFisico"])?;
    let label = first(&["label", "colsFilterLabel", "colsNomeLogico"]).unwrap_or_else(|| crate::php::ucfirst(&field.replace('_', " ")));
    let kind = first(&["type", "colsFilterType"]).unwrap_or_else(|| "text".into());
    let operator = first(&["operator", "defaultOperator", "colsFilterOperator", "colsOperator"]).unwrap_or_else(|| "=".into());
    let relation = first(&["colRelation", "field_relation"]).unwrap_or_default();
    let mut out = Map::new();
    out.insert("field".into(), json!(field));
    out.insert("label".into(), json!(label));
    out.insert("type".into(), json!(kind));
    out.insert("colsFilterType".into(), json!(kind));
    out.insert("operator".into(), json!(operator));
    out.insert("defaultOperator".into(), json!(operator));
    out.insert("whereHas".into(), json!(first(&["whereHas"]).unwrap_or_default()));
    out.insert("colRelation".into(), json!(relation));
    out.insert("field_relation".into(), json!(relation));
    out.insert("aggregate".into(), json!(first(&["aggregate"]).unwrap_or_default()));
    out.insert("logic".into(), json!(first(&["logic"]).unwrap_or_else(|| "AND".into())));
    for key in ["colsSelect", "options"] {
        if let Some(v) = filter.get(key).filter(|v| !v.is_null() && v.as_str() != Some("")) {
            out.insert(key.into(), v.clone());
        }
    }
    Some(out)
}

/// `StyleRule::normalize` como objeto `{field, condition, value, style}`.
pub fn style_rule(rule: &Map<String, Value>) -> Option<Map<String, Value>> {
    let (field, condition, value, style) = crate::render::style_rule(rule)?;
    let mut out = Map::new();
    out.insert("field".into(), json!(field));
    out.insert("condition".into(), json!(condition));
    out.insert("value".into(), value.unwrap_or(Value::Null));
    out.insert("style".into(), json!(style));
    Some(out)
}

/// `SelectOptions::normalize`: `{rotulo: valor}` (na ordem) a partir do texto
/// `"valor:Rotulo,valor2"`, de uma lista ou de um mapa.
pub fn select_options(raw: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    match raw {
        Value::String(s) => {
            for entry in s.split(',').map(str::trim).filter(|e| !e.is_empty()) {
                if let Some((value, label)) = entry.split_once(':') {
                    let (value, label) = (value.trim(), label.trim());
                    if !value.is_empty() && !label.is_empty() {
                        out.insert(label.to_owned(), json!(value));
                        continue;
                    }
                }
                out.insert(crate::forge::humanize(entry), json!(entry));
            }
        }
        Value::Array(list) => {
            for item in list {
                match item {
                    Value::Object(o) => {
                        if let Some(v) = o.get("value").filter(|v| !v.is_null()) {
                            let v = scalar_text(v);
                            let label = o.get("label").filter(|l| !l.is_null()).map(scalar_text).unwrap_or_else(|| crate::forge::humanize(&v));
                            out.insert(label, json!(v));
                        }
                    }
                    Value::Array(_) | Value::Null => {}
                    other => {
                        let v = scalar_text(other);
                        out.insert(crate::forge::humanize(&v), json!(v));
                    }
                }
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                if !v.is_array() && !v.is_object() && !v.is_null() {
                    out.insert(k.clone(), json!(scalar_text(v)));
                } else if matches!(v, Value::Null) {
                    // `is_scalar(null)` e falso no PHP: fica de fora.
                }
            }
        }
        _ => {}
    }
    out
}

// ── ConfigSchemaValidator ────────────────────────────────────────────────────

/// Valida uma config inteira (o `ConfigSchemaValidator::validate` do PHP). As tabelas dos `joins`
/// sao conferidas no banco.
pub async fn validate(config: &Value, model: &str) -> laravel::Result<Result<(), ConfigError>> {
    let mut catalog = Catalog::default();
    let mut existing = Vec::new();
    for join in items(config.get("joins")) {
        if let Some(table) = join.as_object().and_then(|j| j.get("table").or_else(|| j.get("colsTable"))).map(scalar_text).filter(|t| !t.is_empty())
            && catalog.has_table(&table).await?
        {
            existing.push(table);
        }
    }
    Ok(validate_with(config, model, &|t| existing.iter().any(|e| e == t)))
}

/// Cada aba, ou grafico, sem problema e com uma chave so dela.
fn validate_keyed(items: Option<&Value>, what: &str, problem_of: fn(&Value) -> Option<String>) -> Result<(), ConfigError> {
    let mut keys: Vec<&str> = Vec::new();
    for (index, item) in listing_tabs::items(items).into_iter().enumerate() {
        let key = item.get("key").and_then(Value::as_str).unwrap_or_default();
        let twice = || keys.contains(&key).then(|| format!("another {} has the same key", what.to_lowercase()));
        if let Some(problem) = problem_of(item).or_else(twice) {
            return Err(ConfigError::invalid_keyed(what, index, key, &problem));
        }
        keys.push(key);
    }
    Ok(())
}

/// A validacao sem banco: `has_table` responde se a tabela de um JOIN existe.
pub fn validate_with(config: &Value, model: &str, has_table: &dyn Fn(&str) -> bool) -> Result<(), ConfigError> {
    if is_array(config.get("cols")) {
        for (index, column) in items(config.get("cols")).into_iter().enumerate() {
            let Some(c) = column.as_object() else { continue };
            if c.get("colsTipo").and_then(Value::as_str) == Some("action") {
                validate_action(c, index).map_err(|e| e.path(format!("$.cols[{index}]")).model(model))?;
                continue;
            }
            validate_column(c, index, model)?;
        }
    }
    if is_array(config.get("actions")) {
        for (index, action) in items(config.get("actions")).into_iter().enumerate() {
            if let Some(a) = action.as_object() {
                validate_action(a, index)?;
            }
        }
    }
    if is_array(config.get("customFilters")) {
        for (index, filter) in items(config.get("customFilters")).into_iter().enumerate() {
            if filter.as_object().and_then(filter_rule).is_none() {
                return Err(ConfigError::missing_required_field("field", "customFilters").path(format!("$.customFilters[{index}].field")));
            }
        }
    }
    if is_array(config.get("styles")) {
        for (index, style) in items(config.get("styles")).into_iter().enumerate() {
            let map = style.as_object().cloned().unwrap_or_default();
            if style_rule(&map).is_none() {
                let field = map.get("field").or_else(|| map.get("colsNomeFisico")).map(scalar_text).unwrap_or_default();
                let condition = map.get("condition").or_else(|| map.get("colsOperator")).cloned().unwrap_or(Value::Null);
                return Err(ConfigError::invalid_column_type(&field, &condition, &STYLE_CONDITIONS, "styles", "style condition").path(format!("$.styles[{index}]")));
            }
        }
    }
    if is_array(config.get("joins")) {
        let mut used: Vec<String> = Vec::new();
        for (index, join) in items(config.get("joins")).into_iter().enumerate() {
            let j = join.as_object().cloned().unwrap_or_default();
            let legacy = !j.contains_key("table") && j.contains_key("colsTable");
            let table = j.get("table").or_else(|| j.get("colsTable")).filter(|v| !v.is_null());
            let kind = j.get("type").or_else(|| j.get("colsTipo")).filter(|v| !v.is_null());
            if php_empty(table) {
                return Err(ConfigError::missing_required_field("table", "joins").path(format!("$.joins[{index}].table")));
            }
            let table = scalar_text(table.unwrap_or(&Value::Null));
            if !legacy {
                if php_empty(j.get("first")) {
                    return Err(ConfigError::missing_required_field("first", "joins").path(format!("$.joins[{index}].first")));
                }
                if php_empty(j.get("second")) {
                    return Err(ConfigError::missing_required_field("second", "joins").path(format!("$.joins[{index}].second")));
                }
            }
            if let Some(kind) = kind
                && !JOIN_TYPES.contains(&php_string(kind).to_lowercase().as_str())
            {
                return Err(ConfigError::invalid_column_type("JOIN", kind, &JOIN_TYPES, "joins", "column type").path(format!("$.joins[{index}].type")));
            }
            if used.contains(&table) {
                return Err(ConfigError::duplicate("table", &table, "joins")
                    .path(format!("$.joins[{index}].table"))
                    .suggestion(format!("Table '{table}' is already used in another JOIN")));
            }
            used.push(table.clone());
            if !has_table(&table) {
                return Err(ConfigError::invalid_join(&table, "Table does not exist in database").path(format!("$.joins[{index}].table")));
            }
        }
    }
    validate_keyed(config.get("tabs"), "Tab", listing_tabs::problem)?;
    validate_keyed(config.get("charts"), "Chart", listing_charts::problem)?;
    if let Some(Value::Object(general)) = config.get("general") {
        validate_general(general)?;
    }
    if let Some(Value::Object(export)) = config.get("exportConfig") {
        validate_export(export, model)?;
    }
    Ok(())
}

fn validate_action(action: &Map<String, Value>, index: usize) -> Result<(), ConfigError> {
    if php_empty(action.get("colsNomeLogico")) {
        return Err(ConfigError::missing_required_field("colsNomeLogico", "actions").path(format!("$.actions[{index}].colsNomeLogico")));
    }
    if let Some(kind) = action.get("actionType").filter(|v| !v.is_null())
        && !kind.as_str().is_some_and(|k| ACTION_TYPES.contains(&k))
    {
        let label = scalar_text(action.get("colsNomeLogico").unwrap_or(&Value::Null));
        return Err(ConfigError::invalid_column_type(&label, kind, &ACTION_TYPES, "actions", "column type").path(format!("$.actions[{index}].actionType")));
    }
    Ok(())
}

fn validate_column(column: &Map<String, Value>, index: usize, model: &str) -> Result<(), ConfigError> {
    if php_empty(column.get("colsNomeFisico")) {
        return Err(ConfigError::missing_required_field("colsNomeFisico", "cols").path(format!("$.cols[{index}].colsNomeFisico")).model(model));
    }
    let field = scalar_text(column.get("colsNomeFisico").unwrap_or(&Value::Null));
    let kind = column.get("colsTipo").filter(|v| !v.is_null());
    if let Some(kind) = kind.filter(|k| k.as_str() != Some("")) {
        if !kind.as_str().is_some_and(|k| COLUMN_TYPES.contains(&k) || crate::plugin::is_kind(k)) {
            return Err(ConfigError::invalid_column_type(&field, kind, &COLUMN_TYPES, "cols", "column type").path(format!("$.cols[{index}].colsTipo")).model(model));
        }
        match kind.as_str() {
            Some("select") if php_empty(column.get("colsSelect")) => {
                return Err(ConfigError::missing_dependency(&field, "colsSelect", "cols").path(format!("$.cols[{index}].colsSelect")).model(model));
            }
            Some("repeater") => {
                let (fields, problem) = crate::repeater::parse(column.get("colsRepeater"));
                let error = match problem {
                    Some(problem) => Some(ConfigError::invalid_repeater(&field, &problem)),
                    None => fields.is_empty().then(|| ConfigError::missing_dependency(&field, "colsRepeater", "cols")),
                };
                if let Some(error) = error {
                    return Err(error.path(format!("$.cols[{index}].colsRepeater")).model(model));
                }
            }
            Some("manytomany") => {
                if let Some(key) = crate::links::missing(&Value::Object(column.clone())) {
                    return Err(ConfigError::missing_dependency(&field, key, "cols").path(format!("$.cols[{index}].{key}")).model(model));
                }
            }
            Some("searchdropdown") if php_empty(column.get("colsSDModel")) && php_empty(column.get("colsSDService")) => {
                return Err(ConfigError::missing_dependency(&field, "colsSDModel or colsSDService", "cols").path(format!("$.cols[{index}]")).model(model));
            }
            _ => {}
        }
    }
    if let Some(renderer) = column.get("colsRenderer").filter(|v| !v.is_null() && v.as_str() != Some("")) {
        if !renderer.as_str().is_some_and(|r| RENDERERS.contains(&r)) {
            return Err(ConfigError::invalid_column_type(&field, renderer, &RENDERERS, "cols", "renderer").path(format!("$.cols[{index}].colsRenderer")).model(model));
        }
        let r = renderer.as_str().unwrap_or_default();
        if matches!(r, "badge" | "pill") && php_empty(column.get("colsRendererBadges")) {
            return Err(ConfigError::invalid_renderer_config(r, "colsRendererBadges").path(format!("$.cols[{index}].colsRendererBadges")).model(model));
        }
    }
    if let Some(mask) = column.get("colsMask").filter(|v| !v.is_null())
        && !mask.is_string()
    {
        return Err(ConfigError::invalid_type("colsMask", mask, "string", "cols")
            .path(format!("$.cols[{index}].colsMask"))
            .model(model)
            .suggestion("Use a single mask value like \"money\" or \"cpf\", not an array"));
    }
    Ok(())
}

fn is_int(value: &Value) -> bool {
    value.is_i64() || value.is_u64()
}

fn validate_general(settings: &Map<String, Value>) -> Result<(), ConfigError> {
    if let Some(v) = settings.get("itemsPerPage").filter(|v| !v.is_null())
        && !(is_int(v) && v.as_i64().unwrap_or(0) >= 1)
    {
        return Err(ConfigError::invalid_type("itemsPerPage", v, "positive integer", "general").suggestion("Use a value between 5 and 100"));
    }
    if let Some(v) = settings.get("cacheTime").filter(|v| !v.is_null())
        && !(is_int(v) && v.as_i64().unwrap_or(-1) >= 0)
    {
        return Err(ConfigError::invalid_type("cacheTime", v, "non-negative integer", "general").suggestion("Use seconds (e.g., 300 for 5 minutes)"));
    }
    for key in ["cacheEnabled", "paginationEnabled", "exportEnabled", "broadcastEnabled"] {
        if let Some(v) = settings.get(key).filter(|v| !v.is_null())
            && !v.is_boolean()
        {
            return Err(ConfigError::invalid_type(key, v, "boolean", "general"));
        }
    }
    Ok(())
}

fn validate_export(export: &Map<String, Value>, model: &str) -> Result<(), ConfigError> {
    if let Some(v) = export.get("enabled").filter(|v| !v.is_null())
        && !v.is_boolean()
    {
        return Err(ConfigError::invalid_type("enabled", v, "boolean", "exportConfig").model(model));
    }
    if let Some(v) = export.get("maxRows").filter(|v| !v.is_null())
        && !(is_int(v) && v.as_i64().unwrap_or(0) > 0)
    {
        return Err(ConfigError::invalid_type("maxRows", v, "positive integer", "exportConfig").model(model).suggestion("Use a positive integer, e.g. 5000"));
    }
    if let Some(v) = export.get("formats").filter(|v| !v.is_null()) {
        if !is_array(Some(v)) {
            return Err(ConfigError::invalid_type("formats", v, "array", "exportConfig").model(model));
        }
        for format in items(Some(v)) {
            if !format.as_str().is_some_and(|f| EXPORT_FORMATS.contains(&f)) {
                return Err(ConfigError::invalid_column_type("formats", format, &EXPORT_FORMATS, "exportConfig", "column type").model(model));
            }
        }
    }
    if let Some(v) = export.get("asyncExport").filter(|v| !v.is_null()) {
        if !is_array(Some(v)) {
            return Err(ConfigError::invalid_type("asyncExport", v, "array", "exportConfig").model(model));
        }
        for flag in ["enabled", "excel", "pdf"] {
            if let Some(f) = v.get(flag).filter(|f| !f.is_null())
                && !f.is_boolean()
            {
                return Err(ConfigError::invalid_type(&format!("asyncExport.{flag}"), f, "boolean", "exportConfig").model(model));
            }
        }
    }
    Ok(())
}

// ── A tabela crud_configs (CrudConfigService) ────────────────────────────────

/// Uma linha de `crud_configs`.
#[derive(Debug, Clone)]
pub struct StoredConfig {
    pub id: i64,
    pub model: String,
    pub route: String,
    pub config: Value,
}

fn decode(raw: Option<&Value>) -> Value {
    match raw {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
        Some(other) => other.clone(),
        None => Value::Null,
    }
}

fn row_of(row: Map<String, Value>) -> StoredConfig {
    StoredConfig {
        id: row.get("id").and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0),
        model: row.get("model").map(scalar_text).unwrap_or_default(),
        route: row.get("route").map(scalar_text).unwrap_or_default(),
        config: decode(row.get("config")),
    }
}

/// A linha de `(model, route)` exatamente.
pub async fn find_exact(model: &str, route: &str) -> laravel::Result<Option<StoredConfig>> {
    let row = db::table("crud_configs")
        .select(["id", "model", "route", "config"])
        .filter(col("model").eq(model.to_owned()) & col("route").eq(route.to_owned()))
        .first::<crate::row::JsonRow>()
        .await?;
    Ok(row.map(|crate::row::JsonRow(r)| row_of(r)))
}

/// `find`: a config da rota e, sem ela, a global (`route = ''`).
pub async fn find(model: &str, route: &str) -> laravel::Result<Option<StoredConfig>> {
    let row = db::table("crud_configs")
        .select(["id", "model", "route", "config"])
        .filter(col("model").eq(model.to_owned()) & col("route").is_in(&[route.to_owned(), String::new()]))
        // A rota vazia vem por ultimo.
        .order_by(col("route").desc())
        .first::<crate::row::JsonRow>()
        .await?;
    Ok(row.map(|crate::row::JsonRow(r)| row_of(r)))
}

/// O prefixo das configs em `request_memo`.
const MEMO: &str = "config:";

fn memo_key(model: &str, route: &str) -> String {
    format!("{MEMO}{model}|{route}")
}

/// A config que uma tela usa (`Null` sem nenhuma), lida uma vez por pedido. Quem edita ou audita
/// a config usa `find`, que sempre le do banco.
pub(crate) async fn current(model: &str, route: &str) -> laravel::Result<Arc<Value>> {
    let key = memo_key(model, route);
    if let Some(known) = request_memo::get::<Arc<Value>>(&key).await {
        return Ok(known);
    }
    let config = Arc::new(find(model, route).await?.map_or(Value::Null, |row| row.config));
    request_memo::put(&key, Arc::clone(&config)).await;
    Ok(config)
}

/// Le de uma vez as configs que `current` vai pedir, por `(model, route)`.
pub(crate) async fn preload(wanted: &[(String, String)]) -> laravel::Result<()> {
    let mut missing = Vec::new();
    for (model, route) in wanted {
        if request_memo::get::<Arc<Value>>(&memo_key(model, route)).await.is_none() {
            missing.push((model, route));
        }
    }
    if missing.len() < 2 {
        return Ok(());
    }
    let models: Vec<String> = missing.iter().map(|(model, _)| (*model).clone()).collect();
    let mut routes: Vec<String> = missing.iter().map(|(_, route)| (*route).clone()).collect();
    routes.push(String::new());
    let rows = db::table("crud_configs")
        .select(["id", "model", "route", "config"])
        .filter(col("model").is_in(&models) & col("route").is_in(&routes))
        .get::<crate::row::JsonRow>()
        .await?;
    let rows: Vec<StoredConfig> = rows.into_iter().map(|crate::row::JsonRow(r)| row_of(r)).collect();
    for (model, route) in missing {
        let of = |route: &str| rows.iter().find(|row| row.model == *model && row.route == route);
        let config = of(route).or_else(|| of("")).map_or(Value::Null, |row| row.config.clone());
        request_memo::put(&memo_key(model, route), Arc::new(config)).await;
    }
    Ok(())
}

/// Todas as linhas, por model e rota.
pub async fn all() -> laravel::Result<Vec<StoredConfig>> {
    let rows = db::table("crud_configs").select(["id", "model", "route", "config"]).order_by("model").order_by("route").get::<crate::row::JsonRow>().await?;
    Ok(rows.into_iter().map(|crate::row::JsonRow(r)| row_of(r)).collect())
}

/// A ordem das opcoes de cada `colsSelect` em mapa, gravada em `colsSelectOrder` antes do jsonb
/// reordenar as chaves (paridade 1.67.6: uma config do PHP importada pelo
/// `ptah:config:import-all`, ou escrita a mao, abria o select em outra ordem). Quem ja manda
/// `colsSelectOrder` decide; mapa de uma opcao so nao precisa.
pub(crate) fn keep_select_order(config: &Value) -> Value {
    let mut config = config.clone();
    for section in ["cols", "customFilters"] {
        let Some(list) = config.get_mut(section).and_then(Value::as_array_mut) else { continue };
        for entry in list.iter_mut().filter_map(Value::as_object_mut) {
            if entry.get("colsSelectOrder").is_some_and(|o| !o.is_null()) {
                continue;
            }
            let Some(Value::Object(map)) = entry.get("colsSelect") else { continue };
            if map.len() < 2 {
                continue;
            }
            let order: Vec<Value> = map.values().filter(|v| matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_))).map(|v| Value::String(crate::config::scalar_text(v))).collect();
            entry.insert("colsSelectOrder".into(), Value::Array(order));
        }
    }
    config
}

/// Grava sem validar (o `--fix` do doctor e quem ja validou): atualiza ou cria a linha.
pub async fn write(model: &str, config: &Value, route: &str) -> laravel::Result<()> {
    let config = &keep_select_order(config);
    let filter = col("model").eq(model.to_owned()) & col("route").eq(route.to_owned());
    if db::table("crud_configs").filter(filter.clone()).exists().await? {
        db::table("crud_configs")
            .filter(filter)
            .update(db::Values::new().set("config", Db::json(config.clone())).set("updated_at", crate::dialect::now()))
            .await?;
    } else {
        db::table("crud_configs")
            .insert(
                db::Values::new()
                    .set("model", model.to_owned())
                    .set("route", route.to_owned())
                    .set("config", Db::json(config.clone()))
                    .set("created_at", crate::dialect::now())
                    .set("updated_at", crate::dialect::now()),
            )
            .await?;
    }
    request_memo::forget(MEMO).await;
    Ok(())
}

/// `CrudConfigService::save`: valida e grava. `Err` de dentro: a config foi recusada (nada gravado).
pub async fn save(model: &str, config: &Value, route: &str) -> laravel::Result<Result<(), ConfigError>> {
    if let Err(e) = validate(config, model).await? {
        return Ok(Err(e));
    }
    write(model, config, route).await?;
    Ok(Ok(()))
}

/// Muda a chave (`model`) de uma linha (o `--fix` do doctor).
pub async fn rename(id: i64, model: &str) -> laravel::Result<()> {
    db::table("crud_configs").filter(col("id").eq(id)).update(db::Values::new().set("model", model.to_owned()).set("updated_at", crate::dialect::now())).await?;
    request_memo::forget(MEMO).await;
    Ok(())
}

/// Grava a config de uma linha pelo id, sem validar (o `--fix` do doctor).
pub async fn write_id(id: i64, config: &Value) -> laravel::Result<()> {
    let config = &keep_select_order(config);
    db::table("crud_configs").filter(col("id").eq(id)).update(db::Values::new().set("config", Db::json(config.clone())).set("updated_at", crate::dialect::now())).await?;
    request_memo::forget(MEMO).await;
    Ok(())
}

/// Apaga a config de `(model, route)` (o `--reset` do `ptah:config`, depois da confirmacao).
pub async fn delete(model: &str, route: &str) -> laravel::Result<bool> {
    let filter = col("model").eq(model.to_owned()) & col("route").eq(route.to_owned());
    if !db::table("crud_configs").filter(filter.clone()).exists().await? {
        return Ok(false);
    }
    db::table("crud_configs").filter(filter).delete().await?;
    request_memo::forget(MEMO).await;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ordem_do_select_sobrevive_ao_jsonb() {
        let cfg = json!({"cols": [
            {"colsNomeFisico": "status", "colsSelect": {"Aberto": "open", "Pago": "paid", "Cancelado": "canceled"}},
            {"colsNomeFisico": "kind", "colsSelect": {"B": "b", "A": "a"}, "colsSelectOrder": ["a", "b"]},
            {"colsNomeFisico": "one", "colsSelect": {"So": "x"}}
        ]});
        let kept = keep_select_order(&cfg);
        assert_eq!(kept["cols"][0]["colsSelectOrder"], json!(["open", "paid", "canceled"]));
        assert_eq!(kept["cols"][1]["colsSelectOrder"], json!(["a", "b"]), "quem ja manda a ordem decide");
        assert!(kept["cols"][2].get("colsSelectOrder").is_none());
    }

    fn ok(config: Value) -> Result<(), ConfigError> {
        validate_with(&config, "products", &|t| t == "categories")
    }

    #[test]
    fn colunas_e_acoes() {
        assert!(ok(json!({"cols": [{"colsNomeFisico": "name", "colsTipo": "text"}]})).is_ok());
        // colsTipo '' e colsRenderer '' sao "nenhum" (o addField do editor).
        assert!(ok(json!({"cols": [{"colsNomeFisico": "name", "colsTipo": "", "colsRenderer": ""}]})).is_ok());
        let e = ok(json!({"cols": [{"colsTipo": "text"}]})).unwrap_err();
        assert_eq!(e.message, "Required field \"colsNomeFisico\" is missing in section \"cols\"");
        assert_eq!(e.path.as_deref(), Some("$.cols[0].colsNomeFisico"));
        let e = ok(json!({"cols": [{"colsNomeFisico": "a"}, {"colsNomeFisico": "x", "colsTipo": "bogus"}]})).unwrap_err();
        assert!(e.message.starts_with("Invalid column type \"bogus\" for field \"x\". Valid types: text, textarea"), "{}", e.message);
        assert_eq!(e.path.as_deref(), Some("$.cols[1].colsTipo"));
        let e = ok(json!({"cols": [{"colsNomeFisico": "s", "colsTipo": "select"}]})).unwrap_err();
        assert_eq!(e.message, "Field \"s\" requires \"colsSelect\" to be configured");
        assert!(ok(json!({"cols": [{"colsNomeFisico": "s", "colsTipo": "searchdropdown", "colsSDService": "X"}]})).is_ok());
        let e = ok(json!({"cols": [{"colsNomeFisico": "s", "colsRenderer": "badge"}]})).unwrap_err();
        assert_eq!(e.message, "Renderer \"badge\" requires configuration field \"colsRendererBadges\"");
        let e = ok(json!({"cols": [{"colsNomeFisico": "s", "colsMask": ["cpf"]}]})).unwrap_err();
        assert_eq!(e.message, "Field \"colsMask\" has invalid type array, expected string");
        // Uma acao de linha e uma coluna `action` em cols.
        assert!(ok(json!({"cols": [{"colsNomeFisico": "id", "colsTipo": "action", "colsNomeLogico": "Ver", "actionType": "link"}]})).is_ok());
        let e = ok(json!({"cols": [{"colsNomeFisico": "id", "colsTipo": "action", "colsNomeLogico": "Ver", "actionType": "rocket"}]})).unwrap_err();
        assert_eq!(e.path.as_deref(), Some("$.cols[0]"));
        assert_eq!(e.model.as_deref(), Some("products"));
    }

    #[test]
    fn joins_filtros_estilos_e_exportacao() {
        assert!(ok(json!({"joins": [{"type": "left", "table": "categories", "first": "a", "second": "b"}]})).is_ok());
        let e = ok(json!({"joins": [{"type": "left", "table": "nope", "first": "a", "second": "b"}]})).unwrap_err();
        assert_eq!(e.message, "Invalid JOIN configuration for table \"nope\": Table does not exist in database");
        let e = ok(json!({"joins": [{"table": "categories", "first": "a"}]})).unwrap_err();
        assert_eq!(e.message, "Required field \"second\" is missing in section \"joins\"");
        let e = ok(json!({"joins": [{"table": "categories", "first": "a", "second": "b"}, {"table": "categories", "first": "a", "second": "b"}]})).unwrap_err();
        assert_eq!(e.message, "Duplicate configuration for \"table\" with value \"categories\"");
        let e = ok(json!({"joins": [{"table": "categories", "first": "a", "second": "b", "type": "cross"}]})).unwrap_err();
        assert!(e.message.contains("Valid types: inner, left, right"));
        // A forma legada e aceita sem first/second.
        assert!(ok(json!({"joins": [{"colsTable": "categories"}]})).is_ok());
        let e = ok(json!({"customFilters": [{"label": "x"}]})).unwrap_err();
        assert_eq!(e.path.as_deref(), Some("$.customFilters[0].field"));
        assert!(ok(json!({"customFilters": [{"colsFilterField": "x"}]})).is_ok());
        let e = ok(json!({"styles": [{"field": "a", "condition": "~", "style": "x"}]})).unwrap_err();
        assert!(e.message.starts_with("Invalid style condition \"~\" for field \"a\""));
        // contitionStyles nao e validado (o editor grava as duas formas).
        assert!(ok(json!({"contitionStyles": [{"nada": 1}]})).is_ok());
        assert!(ok(json!({"exportConfig": {"maxRows": 10, "formats": ["excel"], "asyncExport": {"enabled": false}}})).is_ok());
        let e = ok(json!({"exportConfig": {"maxRows": 0}})).unwrap_err();
        assert_eq!(e.message, "Field \"maxRows\" has invalid type integer, expected positive integer");
        let e = ok(json!({"exportConfig": {"formats": ["csv"]}})).unwrap_err();
        assert!(e.message.starts_with("Invalid column type \"csv\" for field \"formats\""));
        let e = ok(json!({"exportConfig": {"asyncExport": {"pdf": "yes"}}})).unwrap_err();
        assert_eq!(e.message, "Field \"asyncExport.pdf\" has invalid type string, expected boolean");
        let e = ok(json!({"general": {"itemsPerPage": 0}})).unwrap_err();
        assert_eq!(e.section.as_deref(), Some("general"));
        assert!(e.cli().contains("Config Validation Exception"));
    }

    #[test]
    fn normalizadores() {
        let f = filter_rule(json!({"colsFilterField": "status", "colsOperator": "LIKE"}).as_object().unwrap()).unwrap();
        assert_eq!(f["field"], "status");
        assert_eq!(f["label"], "Status");
        assert_eq!(f["operator"], "LIKE");
        assert_eq!(f["logic"], "AND");
        assert!(filter_rule(json!({"field": ""}).as_object().unwrap()).is_none());
        let s = style_rule(json!({"colsNomeFisico": "x", "colsOperator": "gt", "colsValue": 3, "colsCss": "color:red"}).as_object().unwrap()).unwrap();
        assert_eq!(Value::Object(s), json!({"field": "x", "condition": ">", "value": 3, "style": "color:red"}));
        let o = select_options(&json!("active:Ativo,inactive"));
        assert_eq!(Value::Object(o), json!({"Ativo": "active", "Inactive": "inactive"}));
        let o = select_options(&json!([{"value": "a", "label": "A"}, "b"]));
        assert_eq!(Value::Object(o), json!({"A": "a", "B": "b"}));
        assert!(php_empty(Some(&json!("0"))) && php_empty(Some(&json!({}))) && !php_empty(Some(&json!(" "))));
    }
}
