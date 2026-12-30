//! `--list` do `ptah:config` (o `TableFormatter` do ptah PHP): as secoes da config em tabelas.

use laravel::console::Console;
use serde_json::{Map, Value};

use crate::config::scalar_text;
use crate::{listing_charts, listing_tabs};

fn yes(value: Option<&Value>, default: bool) -> bool {
    match value {
        None | Some(Value::Null) => default,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::String(s)) => matches!(s.as_str(), "1" | "S" | "s" | "true" | "yes" | "Y"),
        _ => false,
    }
}

fn text(map: &Map<String, Value>, keys: &[&str], default: &str) -> String {
    keys.iter().find_map(|k| map.get(*k).filter(|v| !v.is_null())).map_or_else(|| default.to_owned(), cell)
}

fn cell(value: &Value) -> String {
    match value {
        Value::Array(_) | Value::Object(_) => value.to_string(),
        Value::Bool(true) => "1".into(),
        Value::Bool(false) => String::new(),
        other => scalar_text(other),
    }
}

fn list(value: Option<&Value>) -> Vec<Map<String, Value>> {
    match value {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_object().cloned()).collect(),
        Some(Value::Object(o)) => o.values().filter_map(|v| v.as_object().cloned()).collect(),
        _ => Vec::new(),
    }
}

fn yn(b: bool) -> String {
    if b { "Yes".into() } else { "No".into() }
}

/// Mostra a config inteira.
pub(crate) fn format(console: &mut Console, config: &Value, model: &str) {
    console.new_line();
    console.markup(format!("<fg=cyan;options=bold>Configuration for: {}</>", laravel::console::escape_markup(model)));
    let empty = Map::new();
    let root = config.as_object().unwrap_or(&empty);
    let cols = list(root.get("cols").or_else(|| root.get("formEditFields")));
    let (actions, fields): (Vec<_>, Vec<_>) = cols.into_iter().partition(|c| c.get("colsTipo").and_then(Value::as_str) == Some("action"));

    // GENERAL
    heading(console, "=== GENERAL SETTINGS ===");
    let cache = root.get("cacheStrategy").and_then(Value::as_object).cloned().unwrap_or_default();
    let export = root.get("exportConfig").and_then(Value::as_object).cloned().unwrap_or_default();
    let cache_on = cache.get("enabled").or_else(|| root.get("cacheEnabled"));
    let ttl = cache.get("ttl").or_else(|| root.get("cacheTtl")).filter(|v| !crate::crud_store::php_empty(Some(v)));
    let perms = root.get("permissions").and_then(Value::as_object).cloned().unwrap_or_default();
    let rows: Vec<[String; 2]> = vec![
        ["Display Name".into(), text(root, &["displayName"], "N/A")],
        ["Permission Identifier".into(), perms.get("permissionIdentifier").or_else(|| root.get("permissionIdentifier")).filter(|v| !v.is_null()).map_or("-".into(), cell)],
        ["Cache Enabled".into(), yn(yes(cache_on, false))],
        ["Cache TTL".into(), ttl.map_or("N/A".into(), |t| format!("{}s", cell(t)))],
        ["Export Max Rows".into(), export.get("maxRows").or_else(|| root.get("exportMaxRows")).filter(|v| !v.is_null()).map_or("N/A".into(), cell)],
        ["Orientation".into(), export.get("orientation").or_else(|| root.get("pdfOrientation")).filter(|v| !v.is_null()).map_or("N/A".into(), cell)],
        ["Paper Size".into(), export.get("paperSize").or_else(|| root.get("pdfPaperSize")).filter(|v| !v.is_null()).map_or("N/A".into(), cell)],
    ];
    console.table(["Setting", "Value"], rows);

    // COLUMNS
    if !fields.is_empty() {
        heading(console, &format!("=== COLUMNS ({}) ===", fields.len()));
        let rows: Vec<[String; 9]> = fields
            .iter()
            .map(|f| {
                [
                    text(f, &["colsNomeFisico"], ""),
                    text(f, &["colsTipo"], "text"),
                    text(f, &["colsNomeLogico"], ""),
                    yn(yes(f.get("colsVisibleList").or_else(|| f.get("colsVisivel")), true)),
                    yn(yes(f.get("colsGravar"), false)),
                    yn(yes(f.get("colsRequired").or_else(|| f.get("colsRequerido")), false)),
                    yn(yes(f.get("colsIsFilterable").or_else(|| f.get("colsFilterable")), false)),
                    text(f, &["colsRenderer"], "-"),
                    text(f, &["colsMask"], "-"),
                ]
            })
            .collect();
        console.table(["Field", "Type", "Label", "In list", "Form", "Required", "Filterable", "Renderer", "Mask"], rows);
    }

    // ACTIONS
    let actions = if actions.is_empty() { list(root.get("crudActions")) } else { actions };
    if !actions.is_empty() {
        heading(console, &format!("=== CUSTOM ACTIONS ({}) ===", actions.len()));
        let rows: Vec<[String; 6]> = actions
            .iter()
            .map(|a| {
                [
                    text(a, &["colsNomeLogico"], ""),
                    text(a, &["actionType"], ""),
                    text(a, &["actionValue"], ""),
                    text(a, &["actionIcon"], "-"),
                    text(a, &["actionColor"], "-"),
                    text(a, &["actionPermission"], "-"),
                ]
            })
            .collect();
        console.table(["Name", "Type", "Value", "Icon", "Color", "Permission"], rows);
    }

    // FILTERS
    let filterable: Vec<_> = fields.iter().filter(|f| yes(f.get("colsIsFilterable").or_else(|| f.get("colsFilterable")), false)).collect();
    let custom = list(root.get("customFilters"));
    if !filterable.is_empty() || !custom.is_empty() {
        heading(console, &format!("=== FILTERS ({}) ===", filterable.len() + custom.len()));
        let mut rows: Vec<[String; 5]> = filterable
            .iter()
            .map(|f| {
                [text(f, &["colsNomeFisico"], ""), text(f, &["colsFilterType", "colsTipo"], "text"), text(f, &["colsNomeLogico"], ""), "column".into(), text(f, &["colsRelacao", "whereHas"], "-")]
            })
            .collect();
        rows.extend(custom.iter().map(|c| [text(c, &["field"], ""), text(c, &["colsFilterType", "type"], "text"), text(c, &["label"], ""), "custom".into(), text(c, &["whereHas"], "-")]));
        console.table(["Field", "Type", "Label", "Kind", "Relation"], rows);
    }

    // STYLES
    let styles = list(root.get("contitionStyles").or_else(|| root.get("conditionStyles")).or_else(|| root.get("customRowStyles")));
    if !styles.is_empty() {
        heading(console, &format!("=== CONDITIONAL STYLES ({}) ===", styles.len()));
        let rows: Vec<[String; 4]> = styles
            .iter()
            .map(|raw| {
                let s = crate::crud_store::style_rule(raw).unwrap_or_else(|| raw.clone());
                let style = text(&s, &["style"], "");
                let mut preview: String = style.chars().take(50).collect();
                if style.chars().count() > 50 {
                    preview.push_str("...");
                }
                [text(&s, &["field"], ""), text(&s, &["condition"], ""), s.get("value").map_or(String::new(), cell), preview]
            })
            .collect();
        console.table(["Field", "Condition", "Value", "Style"], rows);
    }

    // JOINS
    let joins = list(root.get("joins").or_else(|| root.get("leftJoins")));
    if !joins.is_empty() {
        heading(console, &format!("=== JOINS ({}) ===", joins.len()));
        let rows: Vec<[String; 5]> = joins
            .iter()
            .map(|j| {
                let select = match j.get("select") {
                    Some(Value::Array(items)) if !items.is_empty() => {
                        items.iter().map(|s| format!("{} AS {}", text(s.as_object().unwrap_or(&Map::new()), &["column"], ""), text(s.as_object().unwrap_or(&Map::new()), &["alias"], ""))).collect::<Vec<_>>().join(", ")
                    }
                    Some(v) if !v.is_null() && !v.is_array() => cell(v),
                    _ => "-".into(),
                };
                [
                    text(j, &["type"], "left").to_uppercase(),
                    text(j, &["table"], ""),
                    format!("{} = {}", text(j, &["first"], ""), text(j, &["second"], "")),
                    select,
                    yn(yes(j.get("distinct"), false)),
                ]
            })
            .collect();
        console.table(["Type", "Table", "ON Clause", "Select", "Distinct"], rows);
    }

    // TABS
    let tabs: Vec<[String; 1]> = listing_tabs::to_text(root.get("tabs")).lines().map(|l| [l.to_owned()]).collect();
    if !tabs.is_empty() {
        heading(console, &format!("=== TABS ({}) ===", tabs.len()));
        console.table(["Tab"], tabs);
    }

    // CHARTS
    let charts: Vec<[String; 1]> = listing_charts::to_text(root.get("charts")).lines().map(|l| [l.to_owned()]).collect();
    if !charts.is_empty() {
        heading(console, &format!("=== CHARTS ({}) ===", charts.len()));
        console.table(["Chart"], charts);
    }

    // PERMISSIONS
    heading(console, "=== PERMISSIONS ===");
    let gate = |now: &str, legacy: &str| {
        let v = perms.get(now).or_else(|| root.get(legacy)).filter(|v| !v.is_null()).map(cell).unwrap_or_default();
        if v.is_empty() { "-".to_owned() } else { v }
    };
    let visible = |now: &str, legacy: &str| yn(yes(perms.get(now).or_else(|| root.get(legacy)), true));
    let rows: Vec<[String; 3]> = vec![
        ["Create".into(), gate("create", "gateCreate"), visible("showCreateButton", "btnNewVisible")],
        ["Edit".into(), gate("edit", "gateEdit"), visible("showEditButton", "btnEditVisible")],
        ["Delete".into(), gate("delete", "gateDelete"), visible("showDeleteButton", "btnDeleteVisible")],
        ["Export".into(), gate("export", ""), "-".into()],
        ["Restore".into(), gate("restore", ""), visible("showTrashButton", "btnTrashVisible")],
    ];
    console.table(["Action", "Gate", "Button Visible"], rows);
    console.line("");
}

fn heading(console: &mut Console, title: &str) {
    console.new_line();
    console.markup(format!("<fg=green;options=bold>{title}</>"));
}
