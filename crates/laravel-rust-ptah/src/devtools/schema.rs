//! O JSON Schema da CrudConfig (o `JsonSchemaBuilder` do ptah PHP, com as mesmas descricoes): o que
//! um editor usa para completar e validar um `crud-config.json` ou um arquivo do
//! `ptah:config:export-all`. As listas vem das mesmas constantes que o validador e a CLI do Rust
//! usam (`crud_store`, `config_cli::parsers`), entao o schema nao deriva do runtime.
//!
//! AUTHORITY NOTE (como no PHP): o schema e aberto (`additionalProperties: true`); quem decide o
//! que e valido e o `ptah:config:doctor` / o validador ao gravar. O schema so ajuda o editor.

use serde_json::{Map, Value, json};

use crate::config_cli::parsers;
use crate::crud_store;
use crate::{listing_charts, listing_tabs};

/// As listas do `CrudConfigEnums` que o validador do Rust nao guarda como constante publica.
const FILTER_TYPES: [&str; 4] = ["text", "number", "date", "select"];
const OPERATORS: [&str; 7] = ["=", "!=", ">", "<", ">=", "<=", "LIKE"];
const AGGREGATES: [&str; 5] = ["SUM", "COUNT", "AVG", "MAX", "MIN"];
const ACTION_COLORS: [&str; 6] = ["primary", "success", "danger", "warning", "info", "secondary"];
/// `CrudConfigEnums::JOIN_TYPES` do PHP (o editor oferece estes dois; o validador aceita `right`).
const JOIN_TYPES: [&str; 2] = ["left", "inner"];
const ORIENTATIONS: [&str; 2] = ["landscape", "portrait"];

fn props(items: Vec<(&str, Value)>) -> Value {
    Value::Object(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// `buildCrudConfigSchema`.
pub fn crud_config_schema() -> Value {
    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "CRUD Configuration",
        "description": "Schema for BaseCrud configuration",
        "type": "object",
        "properties": props(vec![
            ("cols", columns()),
            ("customFilters", custom_filters()),
            ("contitionStyles", styles()),
            ("joins", joins()),
            ("compare", json!({ "type": "object", "description": "Compare the selected records side by side (without it: PTAH_CRUD_COMPARE)", "properties": { "enabled": { "type": "boolean", "default": false } } })),
            ("conflictCheck", json!({ "type": "object", "description": "Check whether another person changed the record while its form was open (without it: PTAH_CRUD_CONFLICT_CHECK)", "properties": { "enabled": { "type": "boolean", "default": true } } })),
            ("tabs", tabs()),
            ("charts", charts()),
            ("permissions", permissions()),
            ("uiPreferences", ui_preferences()),
            ("exportConfig", export_config()),
            ("bulkActions", bulk_actions()),
            ("displayName", json!({"type": "string", "description": "Screen title"})),
            ("actions", actions()),
            ("filters", filters()),
            ("general", general()),
        ]),
        "additionalProperties": true,
    })
}

/// `buildExportFileSchema`: o arquivo do `ptah:config:export-all` (o envelope `{model, route,
/// config}`; o Rust acrescenta `table`).
pub fn export_file_schema() -> Value {
    let mut config = crud_config_schema();
    config.as_object_mut().expect("objeto").remove("$schema");
    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "title": "ptah crud_configs export",
        "type": "object",
        "required": ["model", "config"],
        "properties": {
            "model": {"type": "string", "description": "Runtime model key, e.g. \"Product\" or \"Catalog/Product\""},
            "route": {"type": "string", "description": "Route of a route-specific config; \"\" for the global one"},
            "config": config,
            "table": {"type": "string", "description": "The table of the screen (laravel-rust-ptah, Rust): the key of the config there"},
        },
    })
}

fn tabs() -> Value {
    json!({
        "type": "array",
        "description": "Tabs over the listing, each with its count",
        "items": {
            "type": "object",
            "required": ["key", "label", "filters"],
            "properties": {
                "key": {"type": "string", "pattern": "^[A-Za-z0-9_-]{1,40}$", "description": "Goes to the URL: ?tab=key"},
                "label": {"type": "string"},
                "icon": {"type": "string"},
                "color": {"type": "string", "enum": listing_tabs::COLORS},
                "filters": {
                    "type": "array",
                    "minItems": 1,
                    "items": {
                        "type": "object",
                        "required": ["field"],
                        "properties": {
                            "field": {"type": "string"},
                            "operator": {"type": "string", "enum": listing_tabs::OPERATORS},
                            "value": {"description": "A value, a list for IN and NOT IN, or {today}, {today-30}, {user}"},
                        },
                    },
                },
            },
        },
    })
}

fn charts() -> Value {
    json!({
        "type": "array",
        "description": "Charts over the listing: they count its records, and a click on a bar filters it",
        "items": {
            "type": "object",
            "required": ["key", "type", "label"],
            "properties": {
                "key": {"type": "string", "pattern": "^[A-Za-z0-9_-]{1,40}$"},
                "type": {"type": "string", "enum": listing_charts::TYPES},
                "style": {"type": "string", "enum": listing_charts::STYLES, "default": "bar", "description": "trend: bar, line or area; breakdown: bar or donut (count and sum)"},
                "label": {"type": "string"},
                "aggregate": {"type": "string", "enum": listing_charts::AGGREGATES, "default": "count"},
                "field": {"type": "string", "description": "The column of sum and avg"},
                "format": {"type": "string", "enum": listing_charts::FORMATS, "default": "number"},
                "color": {"type": "string", "enum": listing_charts::COLORS, "default": "primary"},
                "date_field": {"type": "string", "description": "trend: the date of the bars", "default": "created_at"},
                "group": {"type": "string", "enum": listing_charts::GROUPS, "default": "day", "description": "trend: one bar per day, week or month"},
                "days": {"type": "integer", "minimum": 1, "maximum": 366, "default": 30, "description": "trend: how far back it goes"},
                "group_by": {"type": "string", "description": "breakdown: a column, or relation.column of a belongsTo"},
                "limit": {"type": "integer", "minimum": 1, "maximum": 20, "default": 5, "description": "breakdown: how many bars before \"Others\""},
                "labels": {"type": "object", "description": "breakdown: value => name; without it, the options of the column"},
            },
        },
    })
}

fn columns() -> Value {
    let mut column_types: Vec<&str> = crud_store::COLUMN_TYPES.to_vec();
    column_types.push("action");
    let typed: Vec<(&str, Value)> = vec![
        ("colsNomeFisico", json!({"type": "string", "description": "Database column (or relation path) this column shows and saves"})),
        ("colsNomeLogico", json!({"type": "string", "description": "Label in the table header and the form"})),
        ("colsTipo", json!({"type": "string", "anyOf": [{"enum": column_types}, {"pattern": "^[a-z][a-z0-9_-]*\\.[a-z][a-z0-9_-]*$", "description": "A type of a plugin, e.g. br.cep"}], "description": "Form input type (\"action\" for a row-action column), or a type of a plugin, e.g. br.cep"})),
        ("colsFill", json!({"type": ["object", "string"], "description": "Which field receives each value a plugin type finds: {\"street\": \"address\"} or \"street=address; city=city\""})),
        ("colsRenderer", json!({"type": "string", "enum": crud_store::RENDERERS, "description": "How the cell is drawn in the listing"})),
        ("colsRendererBadges", json!({"type": "array", "description": "Badges: [{\"value\", \"color\", \"label\"}]"})),
        ("colsRequired", json!({"type": "boolean", "description": "Required in the form"})),
        ("colsGravar", json!({"type": "boolean", "description": "false: the field is not shown in the form nor saved"})),
        ("colsReadonly", json!({"type": "boolean", "description": "Shown in the form, not editable, not saved"})),
        ("colsVisibleList", json!({"type": "boolean", "description": "false: hidden in the listing"})),
        ("colsIsFilterable", json!({"type": "boolean", "description": "Offered in the filter panel"})),
        ("colsSearchable", json!({"type": "boolean", "description": "Included in the text search"})),
        ("colsValidations", json!({"type": ["array", "string"], "description": "Extra form rules, e.g. [\"email\", \"maxLength:255\"] (required is colsRequired)"})),
        ("colsSelect", json!({"type": "object", "description": "Select options as a label => value map"})),
        ("colsRelacaoBusca", json!({"type": ["string", "array"], "description": "Real column(s) of the relation to search/filter by text, when colsRelacaoExibe is an accessor. Dotted paths go deeper: \"user.name\""})),
        ("colsSDTipo", json!({"type": "string", "enum": ["model", "service"], "description": "Searchdropdown source"})),
        ("colsSDService", json!({"type": "string", "description": "Class implementing Ptah\\Contracts\\SearchDropdownSource"})),
        ("colsPermission", json!({"type": "string", "description": "Page-object key that gates this column"})),
        ("actionType", json!({"type": "string", "enum": crud_store::ACTION_TYPES, "description": "Row action: what it does (colsTipo \"action\")"})),
        ("actionValue", json!({"type": "string", "description": "Livewire call, URL or JS; %field% is replaced by the row value"})),
        ("actionIcon", json!({"type": "string", "description": "Boxicons name, e.g. bx-check"})),
        ("actionColor", json!({"type": "string", "enum": ACTION_COLORS})),
        ("actionConfirm", json!({"type": "boolean"})),
        ("actionVisibleWhen", json!({"type": ["array", "string"], "description": "Show the action only when the row matches: a list of {field, condition, value} rules (all must match; conditions ==, !=, >, <, >=, <=, *, in, not in) or \"@Function\" registered with PtahServiceProvider::action_visibility. Fails closed"})),
        ("actionWhenHidden", json!({"type": "string", "enum": ["hide", "disable"], "description": "When the rule says no: hide the action (default) or keep it disabled"})),
        ("actionDisabledReason", json!({"type": "string", "description": "The title of the disabled button"})),
    ];
    let mut properties: Map<String, Value> = typed.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    for key in parsers::KNOWN_COLUMN_KEYS {
        properties.entry((*key).to_owned()).or_insert_with(|| json!({"description": "Read by the runtime — see docs/Configuration.md"}));
    }
    let names: Vec<String> = properties.keys().cloned().collect();
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "required": ["colsNomeFisico"],
            "properties": properties,
            "propertyNames": {"anyOf": [{"enum": names}, {"not": {"pattern": "^cols"}}]},
        },
    })
}

fn custom_filters() -> Value {
    json!({
        "type": "array",
        "description": "Custom filters of the filter panel",
        "items": {
            "type": "object",
            "required": ["field"],
            "properties": {
                "field": {"type": "string", "description": "Column to filter"},
                "label": {"type": "string"},
                "colsFilterType": {"type": "string", "enum": FILTER_TYPES},
                "operator": {"type": "string", "enum": OPERATORS},
                "colsSelect": {"type": "object", "description": "Select options as a label => value map"},
                "whereHas": {"type": "string", "description": "Relation to filter through"},
                "field_relation": {"type": "string"},
                "aggregate": {"type": "string", "enum": AGGREGATES},
            },
        },
    })
}

fn actions() -> Value {
    json!({
        "type": "array",
        "deprecationMessage": "Never read: a row action is a column in \"cols\" with colsTipo \"action\" (actionType, actionValue, actionIcon…). `laravel ptah:config:doctor --fix` moves these.",
        "items": {
            "type": "object",
            "required": ["colsNomeLogico", "colsTipo"],
            "properties": {
                "colsNomeLogico": {"type": "string", "description": "Action name/identifier"},
                "colsTipo": {"type": "string", "enum": crud_store::ACTION_TYPES, "description": "Action type"},
            },
        },
    })
}

fn filters() -> Value {
    json!({"type": "array", "deprecationMessage": "Never read: custom filters live in \"customFilters\". `laravel ptah:config:doctor --fix` migrates them."})
}

fn styles() -> Value {
    json!({
        "type": "array",
        "description": "Conditional row styles, stored under the `contitionStyles` key",
        "items": {
            "type": "object",
            "anyOf": [
                {
                    "title": "Canonical row style",
                    "required": ["field", "style"],
                    "properties": {
                        "field": {"type": "string", "description": "Column to compare"},
                        "condition": {"type": "string", "enum": crud_store::STYLE_CONDITIONS, "description": "Comparison operator; defaults to == when absent"},
                        "value": {"description": "Value to compare against"},
                        "style": {"type": "string", "description": "Inline CSS declarations or CSS classes to apply to the row"},
                    },
                },
                {
                    "title": "Legacy row style",
                    "required": ["colsNomeFisico", "colsCss"],
                    "properties": {
                        "colsNomeFisico": {"type": "string", "description": "Column to apply conditional style"},
                        "colsOperator": {"type": "string", "enum": ["eq", "ne", "lt", "gt", "lte", "gte"], "description": "Comparison operator alias"},
                        "colsValue": {"description": "Value to compare against"},
                        "colsCss": {"type": "string", "description": "CSS classes to apply"},
                    },
                },
            ],
        },
    })
}

fn joins() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "required": ["table", "first", "second"],
            "properties": {
                "type": {"type": "string", "enum": JOIN_TYPES, "description": "JOIN type (default left)"},
                "table": {"type": "string", "description": "Table to join"},
                "first": {"type": "string", "description": "Left side of ON, e.g. products.supplier_id"},
                "second": {"type": "string", "description": "Right side of ON, e.g. suppliers.id"},
                "distinct": {"type": "boolean"},
                "select": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "required": ["column"],
                        "properties": {
                            "column": {"type": "string", "description": "e.g. suppliers.name"},
                            "alias": {"type": "string", "description": "e.g. supplier_name"},
                        },
                    },
                },
            },
        },
    })
}

fn general() -> Value {
    let unread: Vec<&str> = parsers::UNREAD.iter().take(4).copied().collect();
    json!({
        "type": "object",
        "deprecationMessage": format!("Never read. itemsPerPage → uiPreferences.perPage, exportEnabled → exportConfig.enabled; {}… do not exist.", unread.join(", ")),
    })
}

fn ui_preferences() -> Value {
    json!({
        "type": "object",
        "properties": {
            "perPage": {"type": "integer", "minimum": 1, "description": "Rows per page"},
            "compactMode": {"type": "boolean"},
            "stickyHeader": {"type": "boolean"},
            "highlightOnHover": {"type": "boolean"},
        },
    })
}

fn export_config() -> Value {
    json!({
        "type": "object",
        "properties": {
            "enabled": {"type": "boolean"},
            "asyncThreshold": {"type": "integer", "minimum": 0, "description": "Above this many rows the export is queued"},
            "maxRows": {"type": "integer", "minimum": 1},
            "orientation": {"type": "string", "enum": ORIENTATIONS},
            "formats": {"type": "array", "items": {"type": "string", "enum": crud_store::EXPORT_FORMATS}},
            "chunkSize": {"type": "integer", "minimum": 1},
        },
    })
}

fn bulk_actions() -> Value {
    json!({
        "type": "array",
        "items": {
            "type": "object",
            "required": ["label", "action"],
            "properties": {
                "label": {"type": "string"},
                "action": {"type": "string"},
                "method": {"type": "string", "description": "\"Class@key\": the class implements Ptah\\Contracts\\BulkActionHandler; the key is handed to it"},
            },
        },
    })
}

fn permissions() -> Value {
    let gate = |what: &str| json!({"type": ["string", "null"], "description": format!("Gate name checked with can() to {what}")});
    json!({
        "type": "object",
        "properties": {
            "create": gate("create"),
            "edit": gate("edit"),
            "delete": gate("delete"),
            "restore": gate("restore"),
            "export": gate("export"),
            "import": gate("import"),
            "history": gate("see the history"),
            "attachments": gate("manage attachments"),
            "showCreateButton": {"type": "boolean"},
            "showEditButton": {"type": "boolean"},
            "showDeleteButton": {"type": "boolean"},
            "showTrashButton": {"type": "boolean"},
            "permissionIdentifier": {"type": "string", "description": "The screen's permission: an ACL key of the ptah Permissions module (enforced while it is on), or — with ptah.permissions.driver = gate — checked as the Gate abilities <key>.read/create/update/delete"},
            "identifier": {"deprecationMessage": "Never read: the runtime reads \"permissionIdentifier\" — this screen is NOT gated. `laravel ptah:config:doctor --fix` migrates it."},
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_das_colunas_e_do_envelope() {
        let s = crud_config_schema();
        assert_eq!(s["$schema"], "http://json-schema.org/draft-07/schema#");
        let cols = &s["properties"]["cols"]["items"];
        assert!(cols["properties"]["colsTipo"]["anyOf"][0]["enum"].as_array().unwrap().contains(&json!("action")));
        assert_eq!(cols["properties"]["colsAlign"]["description"], "Read by the runtime — see docs/Configuration.md");
        assert!(cols["propertyNames"]["anyOf"][0]["enum"].as_array().unwrap().contains(&json!("colsSelectOrder")));
        assert!(s["properties"].get("styles").is_none(), "nem o legado `styles` (o PHP tambem nao anuncia)");
        let e = export_file_schema();
        assert!(e["properties"]["config"].get("$schema").is_none());
        assert_eq!(e["required"], json!(["model", "config"]));
        assert!(general()["deprecationMessage"].as_str().unwrap().contains("cacheEnabled, cacheTime, cacheTtl, paginationEnabled…"));
    }
}
