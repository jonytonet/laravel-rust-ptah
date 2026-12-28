//! O assistente interativo do `ptah:config` (Commands/Config/Wizards do ptah PHP): coluna, acao,
//! filtro, estilo, JOIN, configuracoes gerais e permissoes, com as mesmas perguntas.

use laravel::console::Console;
use serde_json::{Map, Value, json};

use super::command::Editing;
use super::parsers;
use crate::crud_store::{self, COLUMN_TYPES, RENDERERS};

const ALIGNMENTS: [&str; 3] = ["text-start", "text-center", "text-end"];
const BADGE_COLORS: [&str; 8] = ["green", "yellow", "red", "blue", "indigo", "purple", "pink", "gray"];
const CURRENCIES: [&str; 3] = ["BRL", "USD", "EUR"];
const MASKS: [&str; 19] = [
    "money_brl", "money_usd", "percent", "cpf", "cnpj", "rg", "pis", "ncm", "ean13", "phone", "cep", "plate", "credit_card", "date", "datetime", "time", "integer", "uppercase",
    "custom_regex",
];
const MASK_TRANSFORMS: [&str; 8] = ["money_to_float", "digits_only", "plate_clean", "date_br_to_iso", "date_iso_to_br", "uppercase", "lowercase", "trim"];
const COMMON_VALIDATIONS: [(&str, &str); 9] = [
    ("email", "Valid email"),
    ("url", "Valid URL"),
    ("integer", "Integer number"),
    ("numeric", "Numeric"),
    ("cpf", "Valid CPF"),
    ("cnpj", "Valid CNPJ"),
    ("phone", "Valid phone"),
    ("alpha", "Letters only"),
    ("alphanum", "Letters and numbers"),
];
const TOTALIZER_TYPES: [&str; 5] = ["sum", "avg", "count", "min", "max"];
const ACTION_COLORS: [&str; 6] = ["primary", "success", "danger", "warning", "info", "secondary"];
const FILTER_TYPES: [&str; 4] = ["text", "number", "date", "select"];
const OPERATORS: [&str; 7] = ["=", "!=", ">", "<", ">=", "<=", "LIKE"];
const AGGREGATES: [&str; 5] = ["SUM", "COUNT", "AVG", "MAX", "MIN"];
const JOIN_TYPES: [&str; 2] = ["left", "inner"];
const ORIENTATIONS: [&str; 2] = ["landscape", "portrait"];

/// Uma pergunta. Sem terminal (ou com `-n`) e sem padrao, a resposta e vazia (o `ask()` do
/// Symfony devolve null sem interacao), em vez de abortar o comando.
async fn ask(console: &mut Console, question: &str, default: Option<&str>) -> laravel::Result<String> {
    let prompt = console.ask(question);
    let answer = match default {
        Some(d) => prompt.default(d).await,
        None => prompt.await,
    };
    match answer {
        Ok(text) => Ok(text),
        Err(laravel::console::PromptError::NonInteractive(_)) => Ok(String::new()),
        Err(e) => Err(e.into()),
    }
}

/// O laco "Configure a column?" continua? Sem interacao o `confirm` devolve o padrao (sim) e o
/// assistente devolve None (nome vazio): sem esta saida o laco nunca acabava (PHP 1.67.3).
fn keep_asking(got_column: bool, interactive: bool) -> bool {
    got_column || interactive
}

async fn confirm(console: &mut Console, question: &str, default: bool) -> laravel::Result<bool> {
    Ok(console.confirm(question).default(default).await?)
}

async fn choice(console: &mut Console, question: &str, options: &[&str], default: &str) -> laravel::Result<String> {
    let default = if options.contains(&default) { default } else { options[0] };
    Ok(console.choice(question, options.iter().copied()).default(default).await?)
}

fn text(map: Option<&Map<String, Value>>, key: &str) -> Option<String> {
    map.and_then(|m| m.get(key)).filter(|v| !v.is_null()).map(crate::config::scalar_text)
}

fn flag(map: Option<&Map<String, Value>>, key: &str, default: bool) -> bool {
    map.and_then(|m| m.get(key)).and_then(Value::as_bool).unwrap_or(default)
}

fn preview(console: &mut Console, title: &str, map: &Map<String, Value>) {
    console.new_line();
    console.info(title);
    let rows: Vec<[String; 2]> = map
        .iter()
        .map(|(k, v)| {
            let shown = match v {
                Value::Bool(b) => if *b { "true".into() } else { "false".into() },
                Value::Array(_) | Value::Object(_) => v.to_string(),
                other => crate::config::scalar_text(other),
            };
            [k.clone(), shown]
        })
        .collect();
    console.table(["Property", "Value"], rows);
    console.new_line();
}

/// O assistente inteiro, secao por secao (o `processInteractiveMode` do PHP).
pub(crate) async fn run(console: &mut Console, editing: &mut Editing, table: &str, sections: &[&str]) -> laravel::Result<()> {
    console.info(format!("Starting configuration wizard for {table}"));
    console.new_line();

    if sections.contains(&"columns") {
        console.info("📋 Column Configuration");
        while confirm(console, "Configure a column?", true).await? {
            let column = column_wizard(console, None).await?;
            if !keep_asking(column.is_some(), console.is_interactive()) {
                break;
            }
            if let Some(column) = column {
                let field = crate::config::scalar_text(&column["colsNomeFisico"]);
                let outcome = editing.upsert_column(column, None, &[]);
                for w in std::mem::take(&mut editing.warnings) {
                    console.warn(w);
                }
                console.info(format!("✓ Column '{field}' {outcome}."));
            }
        }
    }
    if sections.contains(&"actions") && confirm(console, "Configure custom actions?", false).await? {
        console.new_line();
        console.info("⚡ Action Configuration");
        while confirm(console, "Add an action?", true).await? {
            if let Some(action) = action_wizard(console, None).await? {
                let name = crate::config::scalar_text(&action["actionName"]);
                editing.upsert_action(&action);
                console.info(format!("✓ Action '{name}' added."));
            }
        }
    }
    if sections.contains(&"filters") && confirm(console, "Configure custom filters?", false).await? {
        console.new_line();
        console.info("🔍 Filter Configuration");
        while confirm(console, "Add a filter?", true).await? {
            if let Some(filter) = filter_wizard(console, None).await? {
                let Some(normalized) = crud_store::filter_rule(&filter) else {
                    console.warn("Filter skipped: no field name given.");
                    continue;
                };
                let field = crate::config::scalar_text(&normalized["field"]);
                editing.push("customFilters", Value::Object(normalized));
                console.info(format!("✓ Filter '{field}' added."));
            }
        }
    }
    if sections.contains(&"styles") && confirm(console, "Configure conditional styles?", false).await? {
        console.new_line();
        console.info("🎨 Style Configuration");
        while confirm(console, "Add a style rule?", true).await? {
            if let Some(style) = style_wizard(console, None).await? {
                editing.push("contitionStyles", Value::Object(style));
                console.info("✓ Style rule added.");
            }
        }
    }
    if sections.contains(&"joins") && confirm(console, "Configure table JOINs?", false).await? {
        console.new_line();
        console.info("🔗 JOIN Configuration");
        while confirm(console, "Add a JOIN?", true).await? {
            if let Some(join) = join_wizard(console, None).await? {
                let t = crate::config::scalar_text(&join["table"]);
                editing.push("joins", Value::Object(join));
                console.info(format!("✓ JOIN with '{t}' added."));
            }
        }
    }
    if sections.contains(&"general") && confirm(console, "Configure general settings?", true).await? {
        console.new_line();
        let settings = general_wizard(console, &editing.config).await?;
        for (path, value) in settings {
            parsers::data_set(&mut editing.config, &path, value);
        }
        console.info("✓ General settings configured.");
    }
    if sections.contains(&"permissions") && confirm(console, "Configure permissions?", false).await? {
        console.new_line();
        let existing = editing.config.get("permissions").and_then(Value::as_object).cloned().unwrap_or_default();
        let answered = permissions_wizard(console, &existing).await?;
        // Mescla (no PHP a resposta SUBSTITUI `permissions` e leva junto o permissionIdentifier
        // e os show*Button que o assistente nao pergunta).
        let mut permissions = existing;
        permissions.extend(answered);
        editing.config.as_object_mut().expect("objeto").insert("permissions".into(), Value::Object(permissions));
        console.info("✓ Permissions configured.");
    }
    Ok(())
}

/// As opcoes de um select: `{rotulo: valor}`. Um valor vazio encerra.
async fn ask_options(console: &mut Console) -> laravel::Result<Map<String, Value>> {
    let mut options = Map::new();
    while confirm(console, "Add option?", true).await? {
        let value = ask(console, "Value", None).await?;
        if value.is_empty() {
            break;
        }
        let label = ask(console, "Label", Some(&crate::php::ucfirst(&value))).await?;
        options.insert(label, json!(value));
    }
    Ok(options)
}

/// `ColumnWizard::run`.
async fn column_wizard(console: &mut Console, existing: Option<Map<String, Value>>) -> laravel::Result<Option<Map<String, Value>>> {
    let mut existing = existing;
    loop {
        console.info("=== Column Configuration Wizard ===");
        console.new_line();
        let e = existing.as_ref();
        let field = ask(console, "Field name (physical column)", text(e, "colsNomeFisico").as_deref()).await?;
        if field.is_empty() {
            console.warn("Field name is required.");
            return Ok(None);
        }
        let default_label = text(e, "colsNomeLogico").unwrap_or_else(|| parsers::title(&field.replace('_', " ")));
        let label = ask(console, "Label (display name)", Some(&default_label)).await?;
        let kind = choice(console, "Column type", &COLUMN_TYPES, &text(e, "colsTipo").unwrap_or_else(|| COLUMN_TYPES[0].into())).await?;
        let align = choice(console, "Text alignment", &ALIGNMENTS, &text(e, "colsAlign").unwrap_or_else(|| "text-start".into())).await?;
        let width = ask(console, "Column min-width (e.g., 120px, 20%, blank for none)", Some(&text(e, "colsMinWidth").or_else(|| text(e, "colsWidth")).unwrap_or_default())).await?;
        let placeholder = ask(console, "Placeholder text", Some(&text(e, "colsPlaceholder").unwrap_or_default())).await?;
        let help = ask(console, "Help text", Some(&text(e, "colsHelpText").unwrap_or_default())).await?;
        let default_value = ask(console, "Default value", Some(&text(e, "colsDefaultValue").unwrap_or_default())).await?;
        let mut column = Map::new();
        column.insert("colsNomeFisico".into(), json!(field));
        column.insert("colsNomeLogico".into(), json!(label));
        column.insert("colsTipo".into(), json!(kind));
        column.insert("colsAlign".into(), json!(align));
        column.insert("colsMinWidth".into(), json!(if matches!(width.trim().to_lowercase().as_str(), "" | "auto") { String::new() } else { width }));
        column.insert("colsPlaceholder".into(), json!(placeholder));
        column.insert("colsHelpText".into(), json!(help));
        column.insert("colsDefaultValue".into(), json!(default_value));
        column.insert("colsGravar".into(), json!(confirm(console, "Save to database?", flag(e, "colsGravar", true)).await?));
        column.insert("colsRequired".into(), json!(confirm(console, "Required field?", flag(e, "colsRequired", false)).await?));
        column.insert("colsIsFilterable".into(), json!(confirm(console, "Filterable?", flag(e, "colsIsFilterable", true)).await?));
        column.insert("colsVisibleList".into(), json!(confirm(console, "Visible in list?", flag(e, "colsVisibleList", true)).await?));
        column.insert("colsEditableForm".into(), json!(confirm(console, "Editable in form?", flag(e, "colsEditableForm", true)).await?));

        // Um select sem opcoes e recusado ao gravar, e nada perguntava por elas.
        if kind == "select" {
            console.info("Enter the options:");
            column.insert("colsSelect".into(), Value::Object(ask_options(console).await?));
        }
        if confirm(console, "Configure renderer options?", true).await? {
            let renderer = choice(console, "Renderer type", &RENDERERS, &text(Some(&column), "colsRenderer").unwrap_or_else(|| "text".into())).await?;
            column.insert("colsRenderer".into(), json!(renderer));
            match renderer.as_str() {
                "badge" | "pill" => {
                    console.info("Configure badge colors for each value:");
                    // Uma lista de {value, color, label}, o que o renderer le: o mapa
                    // valor => cor de antes nunca era desenhado.
                    let mut badges = Vec::new();
                    while confirm(console, "Add badge color mapping?", true).await? {
                        let value = ask(console, "Value", None).await?;
                        if value.is_empty() {
                            break;
                        }
                        let color = choice(console, "Color", &BADGE_COLORS, BADGE_COLORS[0]).await?;
                        let label = ask(console, "Label", Some(&parsers::title(&value))).await?;
                        badges.push(json!({"value": value, "color": color, "label": label}));
                    }
                    column.insert("colsRendererBadges".into(), Value::Array(badges));
                }
                "money" => {
                    column.insert("colsRendererCurrency".into(), json!(choice(console, "Currency", &CURRENCIES, "BRL").await?));
                    column.insert("colsRendererDecimals".into(), json!(int(&ask(console, "Decimal places", Some("2")).await?)));
                }
                "number" => {
                    column.insert("colsRendererDecimals".into(), json!(int(&ask(console, "Decimal places", Some("0")).await?)));
                }
                "link" => {
                    column.insert("colsRendererLinkTemplate".into(), json!(ask(console, "Link URL pattern (use %value% or %field% for field values)", None).await?));
                    column.insert("colsRendererLinkNewTab".into(), json!(confirm(console, "Open in a new tab?", false).await?));
                }
                "image" => {
                    column.insert("colsRendererImageWidth".into(), json!(ask(console, "Image width", Some("50px")).await?));
                    column.insert("colsRendererImageHeight".into(), json!(ask(console, "Image height", Some("auto")).await?));
                }
                "truncate" => {
                    column.insert("colsRendererMaxChars".into(), json!(int(&ask(console, "Max characters", Some("50")).await?)));
                }
                "date" => {
                    column.insert("colsRendererFormat".into(), json!(ask(console, "Date format", Some("d/m/Y")).await?));
                }
                "datetime" => {
                    column.insert("colsRendererFormat".into(), json!(ask(console, "Datetime format", Some("d/m/Y H:i:s")).await?));
                }
                _ => {}
            }
        }
        if matches!(kind.as_str(), "text" | "number") && confirm(console, "Configure input mask?", false).await? {
            let mut options = vec!["none"];
            options.extend(MASKS);
            let mask = choice(console, "Input mask", &options, "none").await?;
            if mask != "none" {
                if mask.contains("money") {
                    column.insert("colsMaskTransform".into(), json!(choice(console, "Transform on save", &MASK_TRANSFORMS, "money_to_float").await?));
                }
                column.insert("colsMask".into(), json!(mask));
            }
        }
        if confirm(console, "Add validation rules?", true).await? {
            let mut rules: Vec<String> = Vec::new();
            console.info("Select validation rules:");
            for (key, description) in COMMON_VALIDATIONS {
                if confirm(console, &format!("  {description}?"), false).await? {
                    rules.push(key.into());
                }
            }
            if confirm(console, "Add custom validation rules?", false).await? {
                let custom = ask(console, "Rules separated by | (e.g. minLength:3|unique:products,sku)", Some("")).await?;
                rules.extend(custom.split('|').map(str::to_owned));
            }
            let mut unique: Vec<String> = Vec::new();
            for r in rules.iter().map(|r| r.trim()).filter(|r| !r.is_empty()) {
                if !unique.iter().any(|u| u == r) {
                    unique.push(r.to_owned());
                }
            }
            column.insert("colsValidations".into(), json!(unique));
        }
        if (kind == "searchdropdown" || field.ends_with("_id")) && confirm(console, "Configure relation?", true).await? {
            let suggested = camel(&field.replace("_id", ""));
            column.insert("colsRelacao".into(), json!(ask(console, "Relation name", Some(&suggested)).await?));
            column.insert("colsRelacaoExibe".into(), json!(ask(console, "Display column of the related model", Some("name")).await?));
        }
        if kind == "searchdropdown" {
            column.insert("colsSDModel".into(), json!(ask(console, "Search table/model", None).await?));
            column.insert("colsSDLabel".into(), json!(ask(console, "Display column", Some("name")).await?));
            column.insert("colsSDValor".into(), json!(ask(console, "Value column", Some("id")).await?));
            column.insert("colsSDFilters".into(), json!(ask(console, "Static filters as JSON (optional, e.g. [{\"field\":\"active\",\"value\":\"S\"}])", Some("")).await?));
            column.insert("colsSDOrder".into(), json!(ask(console, "ORDER BY", Some("name ASC")).await?));
            column.insert("colsSDLimit".into(), json!(int(&ask(console, "Search result limit", Some("20")).await?)));
            column.insert("colsSDInitWithData".into(), json!(confirm(console, "Load the list before typing (start with the list loaded)?", true).await?));
        }
        if kind == "number" && confirm(console, "Add to totalizer?", false).await? {
            column.insert("totalizadorType".into(), json!(choice(console, "Totalizer function", &TOTALIZER_TYPES, "sum").await?));
        }
        console.new_line();
        preview(console, "=== Column Preview ===", &column);
        if confirm(console, "Save this column configuration?", true).await? {
            return Ok(Some(column));
        }
        existing = Some(column);
    }
}

fn int(text: &str) -> i64 {
    crate::php::float(text.trim()) as i64
}

/// `Str::camel`.
fn camel(text: &str) -> String {
    let studly = parsers::studly(text);
    let mut chars = studly.chars();
    chars.next().map_or_else(String::new, |c| c.to_lowercase().collect::<String>() + chars.as_str())
}

/// `ActionWizard::run`.
async fn action_wizard(console: &mut Console, existing: Option<Map<String, Value>>) -> laravel::Result<Option<Map<String, Value>>> {
    let mut existing = existing;
    loop {
        console.info("=== Action Configuration Wizard ===");
        console.new_line();
        let e = existing.as_ref();
        let name = ask(console, "Action name (e.g., approve, reject)", text(e, "actionName").as_deref()).await?;
        if name.is_empty() {
            console.warn("Action name is required.");
            return Ok(None);
        }
        let label = ask(console, "Action label", Some(&text(e, "actionLabel").unwrap_or_else(|| crate::php::ucfirst(&name)))).await?;
        let kind = choice(console, "Action type", &crud_store::ACTION_TYPES, &text(e, "actionType").unwrap_or_else(|| "livewire".into())).await?;
        let value = ask(console, "Action value (method name, URL, or JavaScript)", Some(&text(e, "actionValue").unwrap_or_else(|| name.clone()))).await?;
        let icon = ask(console, "Icon class (e.g., bx-check, fa-check)", Some(&text(e, "actionIcon").unwrap_or_default())).await?;
        let color = choice(console, "Button color", &ACTION_COLORS, &text(e, "actionColor").unwrap_or_else(|| "primary".into())).await?;
        let needs_confirm = confirm(console, "Require confirmation?", flag(e, "actionConfirm", false)).await?;
        let message = if needs_confirm {
            ask(console, "Confirmation message", Some(&text(e, "actionConfirmMessage").unwrap_or_else(|| format!("Are you sure you want to {name}?")))).await?
        } else {
            String::new()
        };
        let permission = ask(console, "Required permission (optional)", Some(&text(e, "actionPermission").unwrap_or_default())).await?;
        let mut action = Map::new();
        action.insert("actionName".into(), json!(name));
        action.insert("actionLabel".into(), json!(label));
        action.insert("actionType".into(), json!(kind));
        action.insert("actionValue".into(), json!(value));
        action.insert("actionIcon".into(), json!(icon));
        action.insert("actionColor".into(), json!(color));
        action.insert("actionConfirm".into(), json!(needs_confirm));
        action.insert("actionConfirmMessage".into(), json!(message));
        action.insert("actionPermission".into(), json!(permission));
        preview(console, "=== Action Preview ===", &action);
        if confirm(console, "Save this action?", true).await? {
            return Ok(Some(action));
        }
        existing = Some(action);
    }
}

/// `FilterWizard::run`.
async fn filter_wizard(console: &mut Console, existing: Option<Map<String, Value>>) -> laravel::Result<Option<Map<String, Value>>> {
    let mut existing = existing;
    loop {
        console.info("=== Filter Configuration Wizard ===");
        console.new_line();
        let e = existing.as_ref();
        let field = ask(console, "Filter field name", text(e, "field").as_deref()).await?;
        if field.is_empty() {
            console.warn("Field name is required.");
            return Ok(None);
        }
        let label = ask(console, "Filter label", Some(&text(e, "label").unwrap_or_else(|| crate::php::ucfirst(&field)))).await?;
        let kind = choice(console, "Filter type", &FILTER_TYPES, &text(e, "colsFilterType").unwrap_or_else(|| "text".into())).await?;
        let operator = choice(console, "Comparison operator", &OPERATORS, &text(e, "operator").unwrap_or_else(|| "=".into())).await?;
        let mut filter = Map::new();
        filter.insert("field".into(), json!(field));
        filter.insert("label".into(), json!(label));
        filter.insert("colsFilterType".into(), json!(kind));
        filter.insert("operator".into(), json!(operator));
        if kind == "select" {
            console.info("Enter filter options:");
            filter.insert("colsSelect".into(), Value::Object(ask_options(console).await?));
        }
        if confirm(console, "Filter through relation (whereHas)?", false).await? {
            filter.insert("whereHas".into(), json!(ask(console, "Relation name", None).await?));
            filter.insert("field_relation".into(), json!(ask(console, "Field in related table", Some(&field)).await?));
            let mut options = vec!["none"];
            options.extend(AGGREGATES);
            let aggregate = choice(console, "Aggregate function (optional)", &options, "none").await?;
            if aggregate != "none" {
                filter.insert("aggregate".into(), json!(aggregate));
            }
        }
        preview(console, "=== Filter Preview ===", &filter);
        if confirm(console, "Save this filter?", true).await? {
            return Ok(Some(filter));
        }
        existing = Some(filter);
    }
}

/// `StyleWizard::run`.
async fn style_wizard(console: &mut Console, existing: Option<Map<String, Value>>) -> laravel::Result<Option<Map<String, Value>>> {
    let mut existing = existing;
    loop {
        console.info("=== Style Rule Configuration Wizard ===");
        console.new_line();
        let e = existing.as_ref();
        let field = ask(console, "Field to check", text(e, "field").as_deref()).await?;
        if field.is_empty() {
            console.warn("Field name is required.");
            return Ok(None);
        }
        let condition = choice(console, "Comparison operator", &crud_store::STYLE_CONDITIONS, &text(e, "condition").unwrap_or_else(|| "==".into())).await?;
        let value = ask(console, "Comparison value", Some(&text(e, "value").unwrap_or_default())).await?;
        console.info("Enter CSS styles to apply when condition is met:");
        let background = ask(console, "Background color (e.g., #FFE, red)", Some("")).await?;
        let color = ask(console, "Text color", Some("")).await?;
        let weight = choice(console, "Font weight", &["normal", "bold", "lighter", "bolder"], "normal").await?;
        let custom = ask(console, "Custom CSS properties (e.g., border:2px solid red)", Some(&text(e, "style").unwrap_or_default())).await?;
        let mut css = String::new();
        if !background.is_empty() {
            css.push_str(&format!("background:{background};"));
        }
        if !color.is_empty() {
            css.push_str(&format!("color:{color};"));
        }
        if !weight.is_empty() {
            css.push_str(&format!("font-weight:{weight};"));
        }
        if !custom.is_empty() {
            css.push_str(&format!("{};", custom.trim_end_matches(';')));
        }
        let mut style = Map::new();
        style.insert("field".into(), json!(field));
        style.insert("condition".into(), json!(condition));
        style.insert("value".into(), json!(value));
        style.insert("style".into(), json!(css));
        console.new_line();
        console.info("=== Style Rule Preview ===");
        console.line(format!("When {field} {condition} {value}:"));
        console.table(["Property", "Value"], [["style".to_owned(), if css.is_empty() { "(not set)".to_owned() } else { css.clone() }]]);
        console.new_line();
        if confirm(console, "Save this style rule?", true).await? {
            return Ok(Some(style));
        }
        existing = Some(style);
    }
}

/// `JoinWizard::run`.
async fn join_wizard(console: &mut Console, existing: Option<Map<String, Value>>) -> laravel::Result<Option<Map<String, Value>>> {
    let mut existing = existing;
    loop {
        console.info("=== JOIN Configuration Wizard ===");
        console.new_line();
        let e = existing.as_ref();
        let table = ask(console, "Table to join", text(e, "table").as_deref()).await?;
        if table.is_empty() {
            console.warn("Table name is required.");
            return Ok(None);
        }
        let kind = choice(console, "JOIN type", &JOIN_TYPES, &text(e, "type").unwrap_or_else(|| "left".into())).await?;
        console.info("Configure JOIN condition:");
        let first = ask(console, "Left table column", Some(&text(e, "first").unwrap_or_default())).await?;
        let second = ask(console, "Right table column (joined table)", Some(&text(e, "second").unwrap_or_else(|| format!("{table}.id")))).await?;
        let distinct = confirm(console, "Use DISTINCT?", flag(e, "distinct", false)).await?;
        console.info("Columns to select from the joined table, comma-separated, as column:alias (e.g. suppliers.name:supplier_name):");
        let columns = ask(console, "Columns", Some("")).await?;
        let mut join = Map::new();
        join.insert("type".into(), json!(kind));
        join.insert("table".into(), json!(table));
        join.insert("first".into(), json!(first));
        join.insert("second".into(), json!(second));
        join.insert("distinct".into(), json!(distinct));
        join.insert("select".into(), parsers::parse_select(&columns));
        console.new_line();
        console.info("=== JOIN Preview ===");
        console.line(format!("SQL: {} JOIN {table} ON {first} = {second}", kind.to_uppercase()));
        preview(console, "", &join);
        if confirm(console, "Save this JOIN configuration?", true).await? {
            return Ok(Some(join));
        }
        existing = Some(join);
    }
}

/// `GeneralWizard::runGeneralSettings`: os caminhos (`uiPreferences.perPage`...) e os valores.
async fn general_wizard(console: &mut Console, existing: &Value) -> laravel::Result<Vec<(String, Value)>> {
    console.info("=== General Settings Configuration ===");
    console.new_line();
    let mut out: Vec<(String, Value)> = Vec::new();
    let name_default = existing.get("displayName").and_then(Value::as_str).map(str::to_owned);
    let name = ask(console, "Screen title (displayName)", name_default.as_deref()).await?;
    if !name.is_empty() {
        out.push(("displayName".into(), json!(name)));
    }
    let per_page = parsers::data_get(existing, "uiPreferences.perPage").map_or_else(|| "25".to_owned(), crate::config::scalar_text);
    out.push(("uiPreferences.perPage".into(), json!(int(&ask(console, "Default rows per page", Some(&per_page)).await?))));
    let compact = parsers::data_get(existing, "uiPreferences.compactMode").and_then(Value::as_bool).unwrap_or(false);
    out.push(("uiPreferences.compactMode".into(), json!(confirm(console, "Compact rows by default?", compact).await?)));
    let enabled_now = parsers::data_get(existing, "exportConfig.enabled").and_then(Value::as_bool).unwrap_or(false);
    let enabled = confirm(console, "Enable export?", enabled_now).await?;
    out.push(("exportConfig.enabled".into(), json!(enabled)));
    if enabled {
        let formats = console.multiselect("Export formats (comma-separated)", ["excel", "pdf"]).default(["excel"]).await?;
        out.push(("exportConfig.formats".into(), json!(formats)));
        let orientation = parsers::data_get(existing, "exportConfig.orientation").and_then(Value::as_str).unwrap_or("landscape").to_owned();
        out.push(("exportConfig.orientation".into(), json!(choice(console, "PDF orientation", &ORIENTATIONS, &orientation).await?)));
        let max = parsers::data_get(existing, "exportConfig.maxRows").map_or_else(|| "10000".to_owned(), crate::config::scalar_text);
        out.push(("exportConfig.maxRows".into(), json!(int(&ask(console, "Maximum exportable rows", Some(&max)).await?))));
    }
    console.new_line();
    console.info("=== General Settings Preview ===");
    let rows: Vec<[String; 2]> = out
        .iter()
        .map(|(k, v)| {
            let shown = match v {
                Value::Array(a) => a.iter().map(crate::config::scalar_text).collect::<Vec<_>>().join(", "),
                Value::Bool(b) => if *b { "enabled".into() } else { "disabled".into() },
                other => crate::config::scalar_text(other),
            };
            [k.clone(), shown]
        })
        .collect();
    console.table(["Setting", "Value"], rows);
    console.new_line();
    Ok(out)
}

/// `GeneralWizard::runPermissions`.
async fn permissions_wizard(console: &mut Console, existing: &Map<String, Value>) -> laravel::Result<Map<String, Value>> {
    console.info("=== Permissions Configuration ===");
    console.new_line();
    let mut permissions = Map::new();
    for action in ["create", "edit", "delete", "export", "restore"] {
        if confirm(console, &format!("Set permission for '{action}' action?"), false).await? {
            let default = existing.get(action).filter(|v| !v.is_null()).map_or_else(|| format!("{action}.resource"), crate::config::scalar_text);
            permissions.insert(action.into(), json!(ask(console, "Permission string", Some(&default)).await?));
        }
    }
    if confirm(console, "Add custom permission?", false).await? {
        loop {
            let key = ask(console, "Permission key (or empty to finish)", Some("")).await?;
            if key.is_empty() {
                break;
            }
            let value = ask(console, "Permission string", Some("")).await?;
            permissions.insert(key, json!(value));
        }
    }
    console.new_line();
    console.info("=== Permissions Preview ===");
    if permissions.is_empty() {
        console.warn("No permissions configured.");
    } else {
        let rows: Vec<[String; 2]> = permissions.iter().map(|(k, v)| [k.clone(), crate::config::scalar_text(v)]).collect();
        console.table(["Action", "Permission"], rows);
    }
    console.new_line();
    Ok(permissions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use laravel::console::clap;
    use laravel::testing::MakesConsoleRequests;

    /// Only the column wizard: prints the column that was answered.
    #[derive(clap::Parser)]
    #[command(name = "column-wizard")]
    struct ColumnWizard;

    #[laravel::console::command]
    impl ColumnWizard {
        async fn handle(self, console: &mut Console) -> laravel::Result<()> {
            let column = column_wizard(console, None).await?.unwrap_or_default();
            console.line(json!({"options": column["colsSelect"], "badges": column["colsRendererBadges"]}).to_string());
            Ok(())
        }
    }

    #[tokio::test]
    async fn select_pergunta_as_opcoes_e_os_badges_sao_uma_lista() {
        let app = laravel::Application::configure()
            .replace_env(laravel::config::Env::default())
            .with_commands(|commands, _| {
                commands.add::<ColumnWizard>();
            })
            .create();
        app.command("column-wizard")
            .expects_question("Field name (physical column)", "status")
            .expects_question("Label (display name)", "Status")
            .expects_choice("Column type", "select".to_owned())
            .expects_choice("Text alignment", "text-start".to_owned())
            .expects_question("Column min-width (e.g., 120px, 20%, blank for none)", "")
            .expects_question("Placeholder text", "")
            .expects_question("Help text", "")
            .expects_question("Default value", "")
            .expects_confirmation("Save to database?", true)
            .expects_confirmation("Required field?", false)
            .expects_confirmation("Filterable?", true)
            .expects_confirmation("Visible in list?", true)
            .expects_confirmation("Editable in form?", true)
            .expects_confirmation("Add option?", true)
            .expects_question("Value", "open")
            .expects_question("Label", "Aberto")
            .expects_confirmation("Add option?", false)
            .expects_confirmation("Configure renderer options?", true)
            .expects_choice("Renderer type", "badge".to_owned())
            .expects_confirmation("Add badge color mapping?", true)
            .expects_question("Value", "open")
            .expects_choice("Color", "green".to_owned())
            .expects_question("Label", "")
            .expects_confirmation("Add badge color mapping?", false)
            .expects_confirmation("Add validation rules?", false)
            .expects_confirmation("Save this column configuration?", true)
            .await
            .assert_successful()
            .assert_output_contains(r#"{"options":{"Aberto":"open"},"badges":[{"value":"open","color":"green","label":"Open"}]}"#);
    }

    #[test]
    fn sem_interacao_o_laco_de_colunas_termina() {
        assert!(!keep_asking(false, false), "-n / sem TTY: nome vazio encerra");
        assert!(keep_asking(false, true), "no terminal, nome vazio pergunta de novo");
        assert!(keep_asking(true, false));
    }
}
