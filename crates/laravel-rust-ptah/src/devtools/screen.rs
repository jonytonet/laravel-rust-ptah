//! `ptah:screen` (o ScreenCommand + ScreenSummary do ptah PHP): uma tela em ~20 linhas — colunas
//! (tipo, rotulo, form/required/filter/hidden, renderer, mascara, relacao, searchdropdown, regras,
//! permissao da coluna), filtros, acoes da linha, estilos, joins, hooks, permissao e ajustes.
//! Para ler antes de editar uma tela, em vez do JSON da config.

use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

use super::json_line;
use crate::config::scalar_text;
use crate::crud_store::{self, StoredConfig, php_empty};

fn is_on(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true))) || matches!(v, Some(Value::String(s)) if s == "S" || s == "1") || v.and_then(Value::as_i64) == Some(1)
}

fn is_off(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(false))) || matches!(v, Some(Value::String(s)) if s == "N" || s == "0") || v.and_then(Value::as_i64) == Some(0)
}

fn text(v: Option<&Value>) -> String {
    v.filter(|v| !v.is_null()).map(scalar_text).unwrap_or_default()
}

fn list(v: Option<&Value>) -> Vec<Map<String, Value>> {
    let items: Vec<Value> = match v {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Object(o)) => o.values().cloned().collect(),
        _ => Vec::new(),
    };
    items.into_iter().filter_map(|i| i.as_object().cloned()).collect()
}

/// `class_basename`.
fn basename(class: &str) -> String {
    class.rsplit(['\\', '/']).next().unwrap_or(class).to_owned()
}

/// `ScreenSummary::column`.
fn column(c: &Map<String, Value>) -> String {
    let flags: Vec<&str> = [
        ("hidden", is_off(c.get("colsVisibleList"))),
        // No Rust `colsGravar` ausente grava (o motor so tira do formulario o `false`).
        ("form", !is_off(c.get("colsGravar")) && !is_off(c.get("colsEditableForm"))),
        ("required", is_on(c.get("colsRequired"))),
        ("filter", is_on(c.get("colsIsFilterable"))),
    ]
    .into_iter()
    .filter_map(|(k, on)| on.then_some(k))
    .collect();
    let g = |k: &str| text(c.get(k));
    let has = |k: &str| !php_empty(c.get(k));
    let mut extra: Vec<String> = Vec::new();
    if has("colsRenderer") {
        extra.push(format!("renderer={}", g("colsRenderer")));
    }
    if has("colsMask") {
        extra.push(format!("mask={}", g("colsMask")));
    }
    if has("colsRelacao") {
        extra.push(format!("rel={}{}", g("colsRelacao"), if has("colsRelacaoExibe") { format!(".{}", g("colsRelacaoExibe")) } else { String::new() }));
    }
    if has("colsRelacaoNested") {
        extra.push(format!("rel={}", g("colsRelacaoNested")));
    }
    if has("colsSDModel") {
        extra.push(format!("sd={}{}", basename(&g("colsSDModel")), if has("colsSDLabel") { format!(".{}", g("colsSDLabel")) } else { String::new() }));
    }
    if has("colsSDService") {
        extra.push(format!("sd-service={}", g("colsSDService")));
    }
    if let Some(Value::Array(options)) = c.get("colsSelect").filter(|_| has("colsSelect")) {
        extra.push(format!("options={}", options.len()));
    } else if let Some(Value::Object(options)) = c.get("colsSelect").filter(|_| has("colsSelect")) {
        extra.push(format!("options={}", options.len()));
    }
    if has("colsOrderBy") {
        extra.push(format!("sort={}", g("colsOrderBy")));
    }
    if has("colsMetodoCustom") {
        extra.push(format!("computed={}", g("colsMetodoCustom")));
    }
    if has("colsValidations") {
        let rules = match c.get("colsValidations") {
            Some(Value::Array(a)) => a.iter().map(scalar_text).collect::<Vec<_>>().join("|"),
            other => text(other),
        };
        extra.push(format!("rules={rules}"));
    }
    if has("colsPermission") {
        extra.push(format!("perm={}", g("colsPermission")));
    }
    let kind = g("colsTipo");
    format!(
        "{}  {}  \"{}\"{}{}",
        c.get("colsNomeFisico").map_or_else(|| "?".to_owned(), scalar_text),
        if kind.is_empty() { "text" } else { &kind },
        g("colsNomeLogico"),
        if flags.is_empty() { String::new() } else { format!("  [{}]", flags.join(",")) },
        if extra.is_empty() { String::new() } else { format!("  {}", extra.join(" ")) },
    )
    .trim()
    .to_owned()
}

/// `ScreenSummary::build`.
pub(crate) fn build(model: &str, route: &str, config: &Value) -> Value {
    let cols = list(config.get("cols"));
    let (data, actions): (Vec<_>, Vec<_>) = cols.into_iter().partition(|c| text(c.get("colsTipo")) != "action");
    let permissions = config.get("permissions").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut gates = Map::new();
    for k in ["create", "edit", "delete", "export", "restore"] {
        if let Some(Value::String(v)) = permissions.get(k)
            && !v.is_empty()
        {
            gates.insert(k.into(), json!(v));
        }
    }
    let hidden: Vec<&str> = ["showCreateButton", "showEditButton", "showDeleteButton", "showTrashButton"]
        .into_iter()
        .filter(|k| matches!(permissions.get(*k), Some(v) if is_off(Some(v)) || v.as_str() == Some("false")))
        .collect();
    let filters: Vec<String> = list(config.get("customFilters"))
        .iter()
        .map(|f| {
            let op = text(f.get("defaultOperator"));
            let parts = [
                Some(f.get("field").map_or_else(|| "?".into(), scalar_text)),
                Some(crate::listing::custom_filter_type(&Value::Object(f.clone()))),
                (!op.is_empty() && op != "=").then_some(op),
                // `whereHas` e a relacao e `colRelation ?? field_relation` a coluna dela:
                // `via items.qty` (o ScreenSummary::filterVia do PHP 1.67.4).
                {
                    let column = f.get("colRelation").filter(|v| !v.is_null()).or_else(|| f.get("field_relation"));
                    match (php_empty(f.get("whereHas")), php_empty(column)) {
                        (false, false) => Some(format!("via {}.{}", text(f.get("whereHas")), text(column))),
                        (false, true) => Some(format!("via {}", text(f.get("whereHas")))),
                        (true, false) => Some(format!("via {}", text(column))),
                        (true, true) => None,
                    }
                },
                (!php_empty(f.get("label"))).then(|| format!("\"{}\"", text(f.get("label")))),
            ];
            parts.into_iter().flatten().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ").trim().to_owned()
        })
        .collect();
    let actions: Vec<String> = actions
        .iter()
        .map(|a| {
            format!(
                "\"{}\" {} {}{}",
                a.get("colsNomeLogico").map_or_else(|| "?".into(), scalar_text),
                a.get("actionType").map_or_else(|| "link".into(), scalar_text),
                text(a.get("actionValue")),
                if php_empty(a.get("actionPermission")) { String::new() } else { format!(" perm={}", text(a.get("actionPermission"))) }
            )
        })
        .collect();
    let styles: Vec<String> = list(config.get("contitionStyles").or_else(|| config.get("conditionStyles")))
        .iter()
        .map(|s| {
            let cond = s.get("condition").or_else(|| s.get("op")).map_or_else(|| "?".into(), scalar_text);
            format!("{} {cond} {}", s.get("field").map_or_else(|| "?".into(), scalar_text), s.get("value").cloned().unwrap_or(Value::Null)).trim().to_owned()
        })
        .collect();
    let joins: Vec<String> = list(config.get("joins"))
        .iter()
        .map(|j| {
            let pick = |a: &str, b: &str| j.get(a).or_else(|| j.get(b)).map_or_else(|| "?".into(), scalar_text);
            format!("{} {} on {}={}", j.get("type").map_or_else(|| "left".into(), scalar_text), j.get("table").map_or_else(|| "?".into(), scalar_text), pick("first", "joinLeftColumn"), pick("second", "joinRightColumn"))
                .trim()
                .to_owned()
        })
        .collect();
    let mut hooks = Map::new();
    for (k, h) in config.get("lifecycleHooks").and_then(Value::as_object).into_iter().flatten() {
        let handler = match h {
            Value::Object(o) => o.get("handler").or_else(|| o.get("code")).filter(|v| v.is_string()).map(scalar_text),
            Value::String(s) => Some(s.clone()),
            _ => None,
        };
        if let Some(handler) = handler.filter(|s| !s.is_empty()) {
            hooks.insert(k.clone(), json!(handler));
        }
    }
    let ui = config.get("uiPreferences");
    let mut settings = Map::new();
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v.filter(|v| !v.is_null() && v.as_str() != Some("")) {
            settings.insert(k.into(), v);
        }
    };
    put("perPage", ui.and_then(|u| u.get("perPage")).cloned());
    put("export", config.get("exportConfig").and_then(|e| e.get("enabled")).map(|v| json!(crate::render::php_truthy(v))));
    let import = config.get("importConfig");
    put("import", (!php_empty(import.and_then(|i| i.get("enabled")))).then(|| import.and_then(|i| i.get("mode")).cloned().unwrap_or(json!("create"))));
    put("kanban", config.get("kanbanConfig").and_then(|k| k.get("field")).cloned());
    put("calendar", config.get("calendarConfig").and_then(|k| k.get("start")).cloned());
    put("compare", (!php_empty(config.get("compare").and_then(|c| c.get("enabled")))).then(|| json!(true)));
    put("groupBy", config.get("groupBy").cloned());
    put("companyField", config.get("companyField").cloned());
    put("rowLink", config.get("configLinkLinha").cloned());
    let count = |k: &str| {
        let n = match config.get(k) {
            Some(Value::Array(a)) => a.len(),
            Some(Value::Object(o)) => o.len(),
            _ => 0,
        };
        (!php_empty(config.get(k))).then(|| json!(n))
    };
    put("masterDetail", count("masterDetail"));
    put("bulkActions", count("bulkActions"));
    put("tabs", count("tabs"));
    put("charts", count("charts"));
    put("notifications", (!php_empty(config.get("notifications").and_then(|n| n.get("rules")))).then(|| json!(config["notifications"]["rules"].as_array().map_or(0, Vec::len))));
    // Os colsMetodoCustom sem funcao registrada: so aparecem quando ha algum.
    let warnings: Vec<String> = data
        .iter()
        .filter_map(|c| {
            let method = super::check::unregistered_method(c)?;
            Some(format!("col \"{}\": colsMetodoCustom \"{method}\" is not registered — the cell shows the raw value", text(c.get("colsNomeFisico"))))
        })
        .collect();
    let mut out = json!({
        "model": model,
        "route": route,
        "class": config.get("crud").cloned().unwrap_or_else(|| json!(model)),
        "title": config.get("displayName").cloned().unwrap_or(Value::Null),
        "permission": permissions.get("permissionIdentifier").cloned().unwrap_or(Value::Null),
        "gates": gates,
        "hidden_buttons": hidden,
        "columns": data.iter().map(column).collect::<Vec<_>>(),
        "filters": filters,
        "actions": actions,
        "styles": styles,
        "joins": joins,
        "hooks": hooks,
        "settings": settings,
    });
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    out
}

/// Como a permissao da tela e conferida de verdade (`permissionNote`, 1.56.0 do PHP).
fn permission_note(key: &str) -> String {
    let settings = crate::modules::current();
    if settings.gate_driver() {
        return format!("  (Gate: {}, {}…)", settings.ability(key, "read"), settings.ability(key, "update"));
    }
    if settings.enforced() { "  (ptah ACL)".into() } else { "  (NOT enforced: permissions module off, driver ptah)".into() }
}

/// `ScreenSummary::toText`.
pub(crate) fn to_text(s: &Value) -> String {
    let t = |k: &str| s.get(k).filter(|v| !v.is_null()).map(scalar_text).unwrap_or_default();
    let strings = |k: &str| s.get(k).and_then(Value::as_array).map(|a| a.iter().map(scalar_text).collect::<Vec<_>>()).unwrap_or_default();
    let mut lines = Vec::new();
    let route = t("route");
    let title = t("title");
    lines.push(format!(
        "{}{}{}",
        t("model"),
        if route.is_empty() { "  [global]".to_owned() } else { format!("  [route {route}]") },
        if title.is_empty() { String::new() } else { format!("  \"{title}\"") }
    ));
    let permission = t("permission");
    let gates: Vec<String> = s.get("gates").and_then(Value::as_object).into_iter().flatten().map(|(k, v)| format!("{k}={}", scalar_text(v))).collect();
    let hidden = strings("hidden_buttons");
    lines.push(format!(
        "permission: {}{}{}{}",
        if permission.is_empty() { "(none)" } else { &permission },
        if gates.is_empty() { String::new() } else { format!("  gates: {}", gates.join(" ")) },
        if hidden.is_empty() { String::new() } else { format!("  off: {}", hidden.join(",")) },
        if permission.is_empty() { String::new() } else { permission_note(&permission) },
    ));
    let columns = strings("columns");
    lines.push(format!("columns ({}):", columns.len()));
    lines.extend(columns.iter().map(|c| format!("  {c}")));
    for section in ["filters", "actions", "styles", "joins"] {
        let items = strings(section);
        if !items.is_empty() {
            lines.push(format!("{section} ({}):", items.len()));
            lines.extend(items.iter().map(|i| format!("  {i}")));
        }
    }
    let hooks: Vec<String> = s
        .get("hooks")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(k, v)| {
            let v = scalar_text(v);
            format!("{k}={}", if v.len() > 60 { format!("(inline, {} chars)", v.len()) } else { v })
        })
        .collect();
    if !hooks.is_empty() {
        lines.push(format!("hooks: {}", hooks.join("  ")));
    }
    let settings: Vec<String> = s
        .get("settings")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(k, v)| format!("{k}={}", match v {
            Value::Bool(b) => if *b { "on".to_owned() } else { "off".to_owned() },
            other => scalar_text(other),
        }))
        .collect();
    if !settings.is_empty() {
        lines.push(format!("settings: {}", settings.join("  ")));
    }
    lines.extend(strings("warnings").iter().map(|w| format!("warning: {w}")));
    format!("{}\n", lines.join("\n"))
}

/// Todas as configs da tela: a chave exata, depois a tabela que o argumento nomeia (uma tela
/// registrada, um model do PHP), depois um nome curto que case com uma so.
pub(crate) async fn find(input: &str) -> laravel::Result<Vec<StoredConfig>> {
    let rows = crud_store::all().await?;
    let normalized = input.trim().replace('\\', "/");
    for key in [input.trim().to_owned(), normalized.clone()] {
        let found: Vec<StoredConfig> = rows.iter().filter(|r| r.model == key).cloned().collect();
        if !found.is_empty() {
            return Ok(found);
        }
    }
    if let Some(table) = crate::config_cli::resolve_table(input).await? {
        let found: Vec<StoredConfig> = rows.iter().filter(|r| r.model == table).cloned().collect();
        if !found.is_empty() {
            return Ok(found);
        }
    }
    let short = normalized.rsplit('/').next().unwrap_or(&normalized).to_lowercase();
    let matches: Vec<StoredConfig> = rows
        .iter()
        .filter(|r| {
            let crud = r.config.get("crud").map(scalar_text).unwrap_or_default().replace('\\', "/");
            let keys = super::screens_for(&r.model);
            r.model.to_lowercase() == short
                || crud.rsplit('/').next().is_some_and(|c| c.to_lowercase() == short)
                // `Product` → a tela `products` (o nome do model do PHP para a chave registrada).
                || keys.iter().any(|k| k.key.to_lowercase() == short || k.key.to_lowercase() == crate::relations::plural(&crate::relations::to_snake(&short)))
        })
        .cloned()
        .collect();
    let models: std::collections::HashSet<&str> = matches.iter().map(|r| r.model.as_str()).collect();
    Ok(if models.len() == 1 { matches } else { Vec::new() })
}

/// Summarizes a screen: columns, filters, actions, styles, joins, hooks, permission.
#[command("ptah:screen")]
pub async fn screen(
    /// The screen: the table (the config key in Rust), the registered key, or the PHP model.
    model: String,
    /// Only the config of this route (default: every config of the screen).
    #[arg(long)]
    route: Option<String>,
    /// JSON output.
    #[arg(long)]
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let mut rows = find(&model).await?;
    if let Some(route) = route {
        let route = route.trim_matches('/').to_owned();
        rows.retain(|r| r.route.trim_matches('/') == route);
    }
    if rows.is_empty() {
        console.error(format!("No screen configured for \"{model}\". See: laravel ptah:map"));
        return Ok(1);
    }
    let summaries: Vec<Value> = rows.iter().map(|r| build(&r.model, &r.route, &r.config)).collect();
    if json {
        let out = if summaries.len() == 1 { summaries[0].clone() } else { Value::Array(summaries.clone()) };
        console.line(json_line(&out));
        return Ok(0);
    }
    let text = summaries.iter().map(to_text).collect::<Vec<_>>().join("\n");
    console.line(text.trim_end_matches('\n'));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resumo_da_tela() {
        let config = json!({
            "displayName": "Produtos",
            "permissions": {"permissionIdentifier": "pageProduct", "create": "products.create", "showDeleteButton": false},
            "cols": [
                {"colsNomeFisico": "name", "colsTipo": "text", "colsNomeLogico": "Nome", "colsGravar": true, "colsRequired": true, "colsIsFilterable": true, "colsValidations": ["min:3", "max:80"]},
                {"colsNomeFisico": "category_id", "colsTipo": "searchdropdown", "colsNomeLogico": "Categoria", "colsSDModel": "App\\Models\\Category", "colsSDLabel": "name", "colsVisibleList": "N"},
                {"colsNomeFisico": "status", "colsNomeLogico": "Situação", "colsSelect": {"Ativo": "a", "Inativo": "i"}, "colsRenderer": "badge", "colsPermission": "products::status"},
                {"colsNomeFisico": "id", "colsTipo": "action", "colsNomeLogico": "Ver", "actionType": "link", "actionValue": "/p/%id%", "actionPermission": "x:read"}
            ],
            "customFilters": [{"field": "price", "colsFilterType": "number", "defaultOperator": ">=", "label": "Preço"}],
            "contitionStyles": [{"field": "status", "condition": "==", "value": "i", "style": "color:red"}],
            "joins": [{"type": "left", "table": "categories", "first": "products.category_id", "second": "categories.id"}],
            "uiPreferences": {"perPage": 50},
            "exportConfig": {"enabled": true},
            "bulkActions": [{"label": "X", "action": "y"}],
        });
        let s = build("products", "", &config);
        let text = to_text(&s);
        assert!(text.starts_with("products  [global]  \"Produtos\"\npermission: pageProduct  gates: create=products.create  off: showDeleteButton"), "{text}");
        assert!(text.contains("columns (3):\n  name  text  \"Nome\"  [form,required,filter]  rules=min:3|max:80\n"), "{text}");
        assert!(text.contains("  category_id  searchdropdown  \"Categoria\"  [hidden,form]  sd=Category.name\n"));
        assert!(text.contains("  status  text  \"Situação\"  [form]  renderer=badge options=2 perm=products::status\n"));
        assert!(text.contains("filters (1):\n  price number >= \"Preço\"\n"));
        assert!(text.contains("actions (1):\n  \"Ver\" link /p/%id% perm=x:read\n"));
        assert!(text.contains("styles (1):\n  status == \"i\"\n"));
        assert!(text.contains("joins (1):\n  left categories on products.category_id=categories.id\n"));
        assert!(text.ends_with("settings: perPage=50  export=on  bulkActions=1\n"), "{text}");
    }

    #[test]
    fn filtro_por_relacao_mostra_relacao_ponto_coluna() {
        // ScreenSummary::filterVia do PHP 1.67.4: colRelation antes de field_relation.
        let via = |filter: Value| {
            let s = build("orders", "", &json!({ "customFilters": [filter] }));
            to_text(&s).lines().find(|l| l.starts_with("  qty")).map(str::to_owned).unwrap_or_default()
        };
        assert_eq!(via(json!({ "field": "qty", "whereHas": "items", "colRelation": "amount", "field_relation": "qty" })), "  qty text via items.amount");
        assert_eq!(via(json!({ "field": "qty", "whereHas": "items", "field_relation": "qty" })), "  qty text via items.qty");
        assert_eq!(via(json!({ "field": "qty", "whereHas": "items" })), "  qty text via items");
        assert_eq!(via(json!({ "field": "qty", "field_relation": "qty" })), "  qty text via qty");
        assert_eq!(via(json!({ "field": "qty" })), "  qty text");
    }
}
