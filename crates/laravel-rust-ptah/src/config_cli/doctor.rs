//! `ptah:config:doctor` (o ConfigDoctorCommand do ptah PHP): audita cada linha de `crud_configs`
//! (ou uma config que ainda nao foi gravada, com `--file`/`--config`) atras das falhas silenciosas:
//! chave orfa, config invalida, tela sem colunas, chaves que ninguem le, selects que nao desenham,
//! secoes legadas, searchdropdown, regras de notificacao, colisoes de permissao e MASTER por empresa.
//! Os rotulos e os textos sao os do PHP; o que so existe no PHP (namespaces de classes, o trait do
//! model) virou o equivalente do Rust (o que o app registrou no provider). Sai com 1 se houver erro.

use std::collections::{BTreeMap, HashSet};

use laravel::console::{Console, command};
use laravel::db::{self, col};
use serde_json::{Map, Value, json};

use super::{parsers, resolve_table, table_from_model};
use crate::catalog::Catalog;
use crate::config::scalar_text;
use crate::crud_store::{self, StoredConfig, php_empty};
use crate::row::JsonRow;
use crate::{listing_charts, listing_tabs};

/// O que a auditoria de uma config precisa saber do banco e do app (buscado antes, uma vez).
#[derive(Default)]
pub(crate) struct Facts {
    /// As tabelas que existem (para `unique:`).
    pub tables: HashSet<String>,
    /// Os handlers das acoes em massa registrados (o basename antes do `@`).
    pub bulk: Option<HashSet<String>>,
    /// As fontes de searchdropdown registradas (None: nao conferir).
    pub sources: Option<Vec<String>>,
    /// `ptah_page_objects` (obj_key, secao, slug da pagina), se a tabela existe.
    pub objects: Option<Vec<(String, String, String)>>,
    /// Os nomes dos roles, se a tabela existe.
    pub roles: Option<Vec<String>>,
    /// Os ids de usuario que existem (dos que as regras citam); None: nao da para saber.
    pub users: Option<HashSet<i64>>,
}

/// Uma constatacao: nivel (error/warning/fixed/info) e o texto.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Finding {
    pub level: &'static str,
    pub text: String,
}

fn err(text: String) -> Finding {
    Finding { level: "error", text: format!("🔴 {text}") }
}

fn warn(text: String) -> Finding {
    Finding { level: "warning", text: format!("🟡 {text}") }
}

fn fixed(text: String) -> Finding {
    Finding { level: "fixed", text: format!("🔧 {text}") }
}

fn list_of(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Object(o)) => o.values().cloned().collect(),
        _ => Vec::new(),
    }
}

const SD_BUILTINS: [&str; 5] = ["cnpj", "cpf", "money", "phone", "date"];

/// A tabela de um alvo `unique:` (tabela ou model do PHP).
fn unique_target_exists(target: &str, facts: &Facts) -> bool {
    facts.tables.contains(target) || facts.tables.contains(&table_from_model(target))
}

/// `sdFiltersLookValid`.
pub(crate) fn sd_filters_look_valid(raw: &Value) -> bool {
    match raw {
        Value::Null | Value::Array(_) | Value::Object(_) => true,
        Value::String(s) if s.is_empty() => true,
        Value::String(s) => serde_json::from_str::<Value>(s).is_ok(),
        _ => false,
    }
}

/// A forma de `colsSelect` que o PHP le (o mapa `rotulo => valor`) — e a ordem, para o Rust.
fn normalized_select(raw: &Value) -> (Map<String, Value>, Vec<Value>) {
    let items = crate::config::select_options(Some(raw), None).unwrap_or_default();
    let mut map = Map::new();
    let mut order = Vec::new();
    for (label, value) in items {
        order.push(json!(value));
        map.insert(label, json!(value));
    }
    (map, order)
}

/// As checagens de uma config que nao dependem de consulta (do 4 ao 9 do PHP). Devolve as
/// constatacoes; com `fix`, a config corrigida fica em `config` e `changed` diz se mudou.
pub(crate) fn audit_config(label: &str, config: &mut Value, fix: bool, facts: &Facts, changed: &mut bool) -> Vec<Finding> {
    let mut out = Vec::new();
    if !config.is_object() {
        *config = json!({});
    }

    // 4. Empty screen.
    if php_empty(config.get("cols")) {
        out.push(warn(format!("no columns [{label}]: the listing would render empty")));
    }

    // 4b. Column keys nothing reads; unique rule not enforced; colsHelper.
    for col in list_of(config.get("cols")) {
        let Some(c) = col.as_object() else { continue };
        let field = c.get("colsNomeFisico").map(scalar_text).unwrap_or_else(|| "?".into());
        let kind = c.get("colsTipo").map(scalar_text).unwrap_or_default();
        if crate::plugin::is_kind(&kind) && !crate::plugin::has_type(&kind) {
            let plugin = kind.split('.').next().unwrap_or_default();
            out.push(err(format!("field type of a plugin [{label}] {field}: the type '{kind}' is of the plugin '{plugin}', which is not installed: the field is read-only")));
        }
        for key in c.keys() {
            if key.starts_with("cols") && !parsers::KNOWN_COLUMN_KEYS.contains(&key.as_str()) {
                let hint = parsers::closest_column_key(key).map_or(String::new(), |h| format!(" — did you mean {h}?"));
                out.push(warn(format!("unknown column key [{label}] {field}.{key}: not read by ptah{hint}")));
            }
        }
        for rule in c.get("colsValidations").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if let Some(param) = rule.strip_prefix("unique:") {
                let target = param.split(',').next().unwrap_or_default().trim();
                if !unique_target_exists(target, facts) {
                    out.push(warn(format!("unique rule not enforced [{label}] {field}: '{rule}' — no model or table '{target}'; duplicates are accepted")));
                }
            }
        }
        if let Some(helper) = c.get("colsHelper").and_then(Value::as_str).filter(|h| !h.is_empty())
            && !parsers::HELPERS.contains(&helper)
        {
            out.push(warn(format!(
                "unknown colsHelper [{label}] {field}: '{helper}' is not a formatting helper ({}) — help text below the field is colsHelpText",
                parsers::HELPERS.join(", ")
            )));
        }
    }

    // 4d. Hooks da config: no Rust nao ha `@Classe` (nao ha reflexao) — nunca rodam.
    if let Some(hooks) = config.get("lifecycleHooks").and_then(Value::as_object) {
        for (name, declaration) in hooks {
            let code = match declaration {
                Value::Object(o) => o.get("handler").or_else(|| o.get("code")).map(scalar_text).unwrap_or_default(),
                Value::String(s) => s.clone(),
                _ => String::new(),
            };
            if !code.trim().is_empty() {
                out.push(err(format!(
                    "hook not run [{label}] {name}: '{}' — Rust does not run hooks declared in the config; register a ptah::CrudHooks with Screen::hooks",
                    code.trim()
                )));
            }
        }
    }

    // 4c. Acao em massa sem handler registrado.
    if let Some(registered) = &facts.bulk {
        for ba in list_of(config.get("bulkActions")) {
            let method = ba.get("method").map(scalar_text).unwrap_or_default();
            let Some((handler, _)) = method.split_once('@') else { continue };
            let base = handler.rsplit(['\\', '/']).next().unwrap_or(handler);
            if !registered.contains(handler) && !registered.contains(base) {
                out.push(err(format!(
                    "bulk action without BulkActionHandler [{label}] '{}': '{handler}' was not registered with PtahServiceProvider::bulk_handler — the action does not run",
                    ba.get("action").map(scalar_text).unwrap_or_else(|| "?".into())
                )));
            }
        }
    }

    // 4e. Uma aba com algo errado fica fora da tela inteira.
    for tab in listing_tabs::items(config.get("tabs")) {
        if let Some(problem) = listing_tabs::problem(tab) {
            let key = tab.get("key").and_then(Value::as_str).unwrap_or("?");
            out.push(err(format!("tab not shown [{label}] '{key}': {problem}")));
        }
    }
    for chart in listing_tabs::items(config.get("charts")) {
        if let Some(problem) = listing_charts::problem(chart) {
            let key = chart.get("key").and_then(Value::as_str).unwrap_or("?");
            out.push(err(format!("chart not shown [{label}] '{key}': {problem}")));
        }
    }

    // 5. Legacy RBAC key.
    let perms = config.get("permissions").cloned().unwrap_or(Value::Null);
    if !php_empty(perms.get("identifier")) && php_empty(perms.get("permissionIdentifier")) {
        if fix {
            let value = perms["identifier"].clone();
            if let Some(p) = config.get_mut("permissions").and_then(Value::as_object_mut) {
                p.insert("permissionIdentifier".into(), value);
                p.remove("identifier");
            }
            *changed = true;
            out.push(fixed(format!("fixed RBAC key [{label}]: 'identifier' → 'permissionIdentifier'")));
        } else {
            out.push(err(format!(
                "legacy RBAC key [{label}]: the RBAC key is saved in 'identifier' (legacy); the runtime reads 'permissionIdentifier' — this screen is NOT gated. Run --fix"
            )));
        }
    }

    // 5b. Select options: vazias para o runtime = erro; fora do mapa do PHP = aviso.
    let mut select_fixes: Vec<(&'static str, usize, String, bool)> = Vec::new();
    for (i, col) in list_of(config.get("cols")).iter().enumerate() {
        if col.get("colsTipo").and_then(Value::as_str) != Some("select") {
            continue;
        }
        let raw = col.get("colsSelect").cloned().unwrap_or(Value::Null);
        if php_empty(Some(&raw)) {
            continue;
        }
        let field = col.get("colsNomeFisico").map(scalar_text).unwrap_or_else(|| "?".into());
        let (map, _) = normalized_select(&raw);
        if map.is_empty() {
            // Nada a normalizar: o --fix gravava um mapa vazio por cima do que havia.
            out.push(err(format!(
                "unreadable select [{label}] cols.{field}: the options are in no format ptah reads (label => value) — the select renders empty. Write them again"
            )));
        } else if raw != Value::Object(map) {
            select_fixes.push(("cols", i, field, false));
        }
    }
    for (i, cf) in list_of(config.get("customFilters")).iter().enumerate() {
        let field = cf.get("field").map(scalar_text).unwrap_or_else(|| "?".into());
        let current = cf.get("colsSelect").cloned().unwrap_or(Value::Null);
        let legacy = cf.get("options").cloned();
        let raw = if php_empty(Some(&current)) { legacy.clone().unwrap_or(Value::Null) } else { current.clone() };
        if php_empty(Some(&raw)) {
            continue;
        }
        let (map, _) = normalized_select(&raw);
        if !map.is_empty() && (Value::Object(map) != current || legacy.is_some()) {
            // A chave `options` o Rust tambem nao le: o select do painel fica vazio.
            select_fixes.push(("customFilters", i, field, php_empty(Some(&current))));
        }
    }
    if !select_fixes.is_empty() {
        if fix {
            for (section, i, field, _) in &select_fixes {
                let Some(entry) = config.get_mut(*section).and_then(Value::as_array_mut).and_then(|a| a.get_mut(*i)).and_then(Value::as_object_mut) else { continue };
                let current = entry.get("colsSelect").cloned().unwrap_or(Value::Null);
                let raw = if php_empty(Some(&current)) { entry.get("options").cloned().unwrap_or(Value::Null) } else { current };
                let (map, order) = normalized_select(&raw);
                let n = map.len();
                entry.insert("colsSelect".into(), Value::Object(map));
                // O jsonb reordena as chaves: a ordem de antes vai em colsSelectOrder.
                if n > 1 {
                    entry.insert("colsSelectOrder".into(), Value::Array(order));
                }
                entry.remove("options");
                out.push(fixed(format!("fixed select options [{label}] {section}.{field}: {n} option(s) normalized")));
            }
            *changed = true;
        } else {
            for (section, _, field, fatal) in &select_fixes {
                if *fatal {
                    out.push(err(format!(
                        "unrenderable select [{label}] {section}.{field}: the options are not in the label => value map the view reads — the select renders empty or with an option '0'. Run --fix"
                    )));
                } else {
                    out.push(warn(format!(
                        "select outside the label => value map [{label}] {section}.{field}: Rust draws it, but the PHP ptah does not (an export would carry the defect). Run --fix"
                    )));
                }
            }
        }
    }

    // 5b. Legacy 'styles' key.
    let legacy_styles = list_of(config.get("styles"));
    if !legacy_styles.is_empty() {
        if fix {
            let migrated: Vec<Value> = legacy_styles.iter().filter_map(|s| s.as_object().and_then(crud_store::style_rule)).map(Value::Object).collect();
            let n = migrated.len();
            let root = config.as_object_mut().expect("objeto");
            let mut current = list_of(root.get("contitionStyles"));
            current.extend(migrated);
            root.insert("contitionStyles".into(), Value::Array(current));
            root.remove("styles");
            *changed = true;
            out.push(fixed(format!("fixed legacy styles key [{label}]: 'styles' → 'contitionStyles' ({n} rule(s) migrated)")));
        } else {
            out.push(err(format!(
                "legacy styles key [{label}]: the key 'styles' is saved (legacy); the runtime reads 'contitionStyles' — these style rules are NOT applied. Run --fix"
            )));
        }
    }

    // 5b'. Dead 'actions' section.
    if config.get("actions").is_some() {
        let dead: Vec<Map<String, Value>> = list_of(config.get("actions")).into_iter().filter_map(|a| a.as_object().cloned()).collect();
        if dead.is_empty() {
            if fix {
                config.as_object_mut().expect("objeto").remove("actions");
                *changed = true;
            }
        } else if fix {
            let labels: Vec<Value> = list_of(config.get("cols"))
                .iter()
                .filter(|c| c.get("colsTipo").and_then(Value::as_str) == Some("action"))
                .filter_map(|c| c.get("colsNomeLogico").cloned())
                .collect();
            let root = config.as_object_mut().expect("objeto");
            let mut cols = list_of(root.get("cols"));
            for action in &dead {
                let column = parsers::action_as_column(action);
                if !labels.contains(&column["colsNomeLogico"]) {
                    cols.push(Value::Object(column));
                }
            }
            root.insert("cols".into(), Value::Array(cols));
            root.remove("actions");
            *changed = true;
            out.push(fixed(format!("fixed dead actions section [{label}]: {} action(s) moved into 'cols'", dead.len())));
        } else {
            out.push(err(format!(
                "dead actions section [{label}]: {} action(s) in 'actions' (saved by an old ptah:config --action); the table reads actions as 'action' columns in 'cols' — the buttons do NOT show. Run --fix",
                dead.len()
            )));
        }
    }

    // 5b''. Top-level --set keys the runtime never read.
    let legacy_set: Vec<&str> = parsers::ALIASES.iter().map(|(k, _)| *k).chain(parsers::UNREAD).filter(|k| config.get(*k).is_some()).collect();
    if !legacy_set.is_empty() {
        if fix {
            for key in &legacy_set {
                let value = config.get(*key).cloned().unwrap_or(Value::Null);
                if let Some(target) = parsers::target_key(key)
                    && parsers::data_get(config, &target).is_none()
                {
                    parsers::data_set(config, &target, value);
                }
                config.as_object_mut().expect("objeto").remove(*key);
            }
            *changed = true;
            out.push(fixed(format!("fixed legacy settings [{label}]: {}", legacy_set.join(", "))));
        } else {
            out.push(warn(format!(
                "legacy settings [{label}]: {} at the top of the config — the runtime does not read it (itemsPerPage → uiPreferences.perPage, exportEnabled → exportConfig.enabled; cache/pagination do not exist). Run --fix",
                legacy_set.join(", ")
            )));
        }
    }

    // 5c. Unusable row style.
    for (i, style) in list_of(config.get("contitionStyles")).iter().enumerate() {
        if style.as_object().and_then(crud_store::style_rule).is_none() {
            out.push(warn(format!(
                "unusable row style [{label}] index {i}: the rule in 'contitionStyles' does not normalize (empty field/style or unknown condition) — it will never apply"
            )));
        }
    }

    // 5d. Unknown column permission key.
    if let Some(objects) = &facts.objects {
        for (i, col) in list_of(config.get("cols")).iter().enumerate() {
            let key = col.get("colsPermission").map(scalar_text).unwrap_or_default().trim().to_owned();
            if key.is_empty() || permission_key_exists(&key, objects) {
                continue;
            }
            let field = col.get("colsNomeFisico").map(scalar_text).unwrap_or_else(|| i.to_string());
            out.push(warn(format!(
                "unknown column permission key [{label}] column '{field}': '{key}' matches no registered ptah_page_objects — the column is invisible to everyone but MASTER until the key is registered"
            )));
        }
    }

    // 5e. SearchDropdown surface.
    let cols_snapshot = list_of(config.get("cols"));
    for (i, col) in cols_snapshot.iter().enumerate() {
        let Some(c) = col.as_object() else { continue };
        if c.get("colsTipo").and_then(Value::as_str) != Some("searchdropdown") {
            continue;
        }
        let field = c.get("colsNomeFisico").map(scalar_text).unwrap_or_else(|| i.to_string());
        // (a)
        if let Some(limit) = c.get("colsSDLimit")
            && !(crate::php::value_is_numeric(limit) && crate::php::float_of(limit) as i64 >= 1)
        {
            out.push(warn(format!(
                "searchdropdown: invalid colsSDLimit [{label}] column '{field}': '{}' is not an integer >= 1 — sdSettings() will use the result of the (int) cast",
                scalar_text(limit)
            )));
        }
        // (b)
        for key in ["colsSDMaskOne", "colsSDMaskTwo", "colsSDMaskThree"] {
            if let Some(mask) = c.get(key).filter(|m| !m.is_null()).map(scalar_text)
                && mask != "defaultMask"
                && !SD_BUILTINS.contains(&mask.as_str())
            {
                out.push(warn(format!(
                    "searchdropdown: unknown mask [{label}] column '{field}': {key}='{mask}' is not a native mask ({}) — the value will show raw",
                    SD_BUILTINS.join(", ")
                )));
            }
        }
        // (c)
        for (legacy, canonical) in [("colsSDMode", "colsSDTipo"), ("colsSDValueField", "colsSDValor"), ("colsSDLabelField", "colsSDLabel"), ("colsSDOrderBy", "colsSDOrder")] {
            let Some(value) = c.get(legacy) else { continue };
            if c.contains_key(canonical) || (legacy == "colsSDMode" && !matches!(value.as_str(), Some("model" | "service"))) {
                continue;
            }
            if fix {
                if let Some(target) = config.get_mut("cols").and_then(Value::as_array_mut).and_then(|a| a.get_mut(i)).and_then(Value::as_object_mut) {
                    target.insert(canonical.into(), value.clone());
                }
                *changed = true;
                out.push(fixed(format!("fixed searchdropdown legacy key [{label}] column '{field}': '{legacy}' → '{canonical}'")));
            } else {
                out.push(warn(format!(
                    "searchdropdown: legacy dialect key [{label}] column '{field}': '{legacy}' saved without the canonical key '{canonical}' — sdSettings() already reads the legacy one as a fallback, but run --fix to normalize it"
                )));
            }
        }
        // (d)
        if let Some(filters) = c.get("colsSDFilters")
            && !sd_filters_look_valid(filters)
        {
            out.push(warn(format!(
                "searchdropdown: malformed colsSDFilters [{label}] column '{field}': neither valid JSON nor an array of filters — it will be ignored at runtime"
            )));
        }
        // (e)
        if let Some(raw) = c.get("colsSDArraySearch").filter(|v| !v.is_null()) {
            let columns: Vec<String> = match raw {
                Value::Array(a) => a.iter().map(scalar_text).collect(),
                other => scalar_text(other).split(',').map(str::to_owned).collect(),
            };
            for column in columns.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                if !crate::catalog::is_safe(column) {
                    out.push(warn(format!(
                        "searchdropdown: unsafe arraySearch column [{label}] column '{field}': '{column}' rejected by SqlIdentifier — it will never be searched"
                    )));
                }
            }
        }
        // (f)
        if let Some(mode) = c.get("colsSDMode")
            && !matches!(mode.as_str(), Some("model" | "service"))
        {
            out.push(warn(format!(
                "searchdropdown: invalid colsSDMode [{label}] column '{field}': '{}' is neither 'model' nor 'service' — it is not used as an alias of colsSDTipo (default 'model' applied)",
                scalar_text(mode)
            )));
        }
        // (h) No Rust a fonte `service` e a registrada no provider (lookup_source).
        let tipo = c
            .get("colsSDTipo")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| c.get("colsSDMode").and_then(Value::as_str).filter(|m| matches!(*m, "model" | "service")).map(str::to_owned))
            .unwrap_or_else(|| "model".into());
        if tipo == "service"
            && let Some(sources) = &facts.sources
        {
            let mut target = c.get("colsSDModel").or_else(|| c.get("colsSdTable")).map(scalar_text).unwrap_or_default();
            if target.is_empty() && !php_empty(c.get("colsSDService")) && !php_empty(c.get("colsSDServiceMethod")) {
                target = format!("{}\\{}", scalar_text(&c["colsSDService"]).trim_end_matches(['\\', '/']), scalar_text(&c["colsSDServiceMethod"]));
            }
            if !target.is_empty() && !source_registered(&target, sources) {
                out.push(err(format!(
                    "searchdropdown: service without SearchDropdownSource [{label}] column '{field}': '{target}' was not registered with PtahServiceProvider::lookup_source — the dropdown returns nothing"
                )));
            }
        }
    }

    // 8b. Legacy `filters` section.
    let legacy_filters = list_of(config.get("filters"));
    if !legacy_filters.is_empty() {
        if fix {
            let migrated: Vec<Value> = legacy_filters.iter().filter_map(|f| f.as_object().and_then(crud_store::filter_rule)).map(Value::Object).collect();
            let n = migrated.len();
            let root = config.as_object_mut().expect("objeto");
            let mut current = list_of(root.get("customFilters"));
            current.extend(migrated);
            root.insert("customFilters".into(), Value::Array(current));
            root.remove("filters");
            *changed = true;
            out.push(fixed(format!("fixed legacy filters key [{label}]: 'filters' → 'customFilters' ({n} filter(s) migrated)")));
        } else {
            out.push(err(format!(
                "legacy filters key [{label}]: the key 'filters' is saved (legacy); the runtime reads 'customFilters' — these filters are NOT applied. Run --fix"
            )));
        }
    }

    // 9. Notification delivery (o trait do model nao existe no Rust: as regras valem sempre).
    for (i, rule) in list_of(config.get("notifications").and_then(|n| n.get("rules"))).iter().enumerate() {
        let Some(r) = rule.as_object() else {
            out.push(warn(format!("notifications: malformed rule [{label}] #{i}: not an object — the runtime skips it")));
            continue;
        };
        let audience = r.get("audience").map(scalar_text).unwrap_or_default();
        let value = r.get("audienceValue").map(scalar_text).unwrap_or_default().trim().to_owned();
        if matches!(audience.as_str(), "user" | "role") && value.is_empty() {
            out.push(warn(format!(
                "notifications: audience without a value [{label}] #{i}: audience '{audience}' needs a {} — the rule delivers to nobody",
                if audience == "user" { "user id" } else { "role name" }
            )));
            continue;
        }
        if audience == "role"
            && let Some(roles) = &facts.roles
            && !roles.iter().any(|name| name.trim().to_lowercase() == value.to_lowercase())
        {
            out.push(warn(format!("notifications: unknown role [{label}] #{i}: no role named '{value}' — the rule delivers to nobody")));
        }
        if audience == "user" {
            let exists = match value.parse::<i64>() {
                Ok(id) if value.chars().all(|c| c.is_ascii_digit()) => facts.users.as_ref().is_none_or(|u| u.contains(&id)),
                _ => false,
            };
            if !exists {
                out.push(warn(format!("notifications: unknown user [{label}] #{i}: no user with id '{value}' — the rule delivers to nobody")));
            }
        }
        if r.get("title").map(scalar_text).unwrap_or_default().trim().is_empty() {
            out.push(warn(format!("notifications: empty title [{label}] #{i}: the runtime drops a rule whose resolved title is empty")));
        }
    }
    out
}

fn source_registered(target: &str, sources: &[String]) -> bool {
    let target = target.trim();
    let (path, _) = target.rsplit_once(['\\', '/', '@']).unwrap_or((target, ""));
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    sources.iter().any(|s| s == name || s == path || s == target)
}

/// `permissionKeyExists`: a chave nua, ou `pagina::obj_key` / `pagina::secao::obj_key`.
pub(crate) fn permission_key_exists(key: &str, objects: &[(String, String, String)]) -> bool {
    if objects.iter().any(|(k, _, _)| k == key) {
        return true;
    }
    if !key.contains("::") {
        return false;
    }
    let parts: Vec<&str> = key.split("::").collect();
    let (page, section, bare) = if parts.len() >= 3 { (parts[0], Some(parts[1]), parts[2..].join("::")) } else { (parts[0], None, parts[1].to_owned()) };
    objects.iter().any(|(k, s, p)| *k == bare && p == page && section.is_none_or(|sec| s == sec))
}

async fn table_exists(catalog: &mut Catalog, table: &str) -> bool {
    catalog.has_table(table).await.unwrap_or(false)
}

/// O que o doctor sabe do banco e do app.
async fn facts(rows: &[StoredConfig], candidate: bool) -> laravel::Result<Facts> {
    let mut catalog = Catalog::default();
    let tables: Vec<String> = db::table("information_schema.tables").select(["table_name"]).filter(if crate::dialect::mysql() { col("table_schema").eq(db::raw!("DATABASE()")) } else { col("table_schema").eq("public") }).get::<String>().await?;
    let mut facts = Facts { tables: tables.into_iter().collect(), ..Facts::default() };
    facts.bulk = Some(crate::bulk::names().into_iter().collect());
    facts.sources = Some(crate::sd::names());
    if table_exists(&mut catalog, "ptah_page_objects").await && table_exists(&mut catalog, "ptah_pages").await {
        let rows = db::query!("SELECT o.obj_key, o.section, p.slug FROM ptah_page_objects o LEFT JOIN ptah_pages p ON p.id = o.page_id").select_as::<JsonRow>().await?;
        facts.objects = Some(
            rows.into_iter()
                .map(|JsonRow(r)| (r.get("obj_key").map(scalar_text).unwrap_or_default(), r.get("section").map(scalar_text).unwrap_or_default(), r.get("slug").map(scalar_text).unwrap_or_default()))
                .collect(),
        );
    }
    if table_exists(&mut catalog, "ptah_roles").await {
        facts.roles = Some(db::table("ptah_roles").select(["name"]).get::<String>().await.unwrap_or_default());
    }
    let ids: Vec<i64> = rows
        .iter()
        .flat_map(|r| list_of(r.config.get("notifications").and_then(|n| n.get("rules"))))
        .filter(|r| r.get("audience").and_then(Value::as_str) == Some("user"))
        .filter_map(|r| r.get("audienceValue").map(scalar_text).and_then(|v| v.trim().parse::<i64>().ok()))
        .collect();
    let (users, key) = crate::auth::store::users_table();
    if !ids.is_empty() && table_exists(&mut catalog, users).await {
        let found: Vec<i64> = db::table(users).select([key]).filter(col(key).is_in(&ids)).get::<i64>().await.unwrap_or_default();
        facts.users = Some(found.into_iter().collect());
    }
    let _ = candidate;
    Ok(facts)
}

/// A tabela de verdade de uma chave gravada: ela mesma, se e uma tabela; senao a que ela resolve.
async fn canonical(model: &str) -> laravel::Result<Option<String>> {
    let mut catalog = Catalog::default();
    if catalog.has_table(model).await? {
        return Ok(Some(model.to_owned()));
    }
    resolve_table(model).await
}

/// Audits crud_configs for orphan keys, invalid configs and ambiguous routes.
#[command("ptah:config:doctor")]
pub async fn doctor(
    /// Rewrites the keys that are not canonical and migrates the legacy forms.
    #[arg(long)]
    fix: bool,
    /// Audits this JSON file instead of the database (nothing is saved).
    #[arg(long)]
    file: Option<String>,
    /// Audits this inline JSON instead of the database (nothing is saved).
    #[arg(long)]
    config: Option<String>,
    /// The screen of the config in --file/--config (taken from the export envelope when omitted).
    #[arg(long)]
    model: Option<String>,
    /// The route of the config in --file/--config.
    #[arg(long)]
    route: Option<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    // --file / --config: uma config ainda nao gravada, pelas mesmas checagens.
    let candidate = match candidate_row(console, file, config, model, route).await? {
        Err(()) => return Ok(1),
        Ok(c) => c,
    };
    let auditing = candidate.is_some();
    if auditing && fix {
        console.error("--fix rewrites stored configs; it does not apply to --file/--config.");
        return Ok(1);
    }
    let rows: Vec<StoredConfig> = match candidate {
        Some(row) => vec![row],
        None => crud_store::all().await?,
    };
    if rows.is_empty() {
        console.info("No crud_configs found — nothing to check.");
        return Ok(0);
    }
    let facts = facts(&rows, auditing).await?;
    let (mut errors, mut warnings, mut fixed_count) = (0usize, 0usize, 0usize);
    let mut routes_by_model: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut models_by_identifier: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut any_rule = false;
    let emit = |console: &mut Console, f: &Finding, errors: &mut usize, warnings: &mut usize, fixed_count: &mut usize| {
        match f.level {
            "error" => *errors += 1,
            "warning" => *warnings += 1,
            "fixed" => *fixed_count += 1,
            _ => {}
        }
        console.line(f.text.clone());
    };

    for row in rows {
        let mut model = row.model.clone();
        let route = row.route.clone();
        let resolved = canonical(&model).await?;
        let key = resolved.clone().unwrap_or_else(|| model.clone());
        let label = if route.is_empty() { key.clone() } else { format!("{key} @{route}") };
        routes_by_model.entry(key.clone()).or_default().push(route.clone());

        // 1. Orphan key: a linha nao e de uma tabela; o runtime le pela tabela.
        if let Some(table) = resolved.as_ref().filter(|t| **t != model) {
            if fix {
                let conflict = crud_store::find_exact(table, &route).await?.is_some_and(|other| other.id != row.id);
                if conflict {
                    emit(console, &err(format!("conflict [{label}]: canonical key already exists — not rewritten")), &mut errors, &mut warnings, &mut fixed_count);
                } else {
                    crud_store::rename(row.id, table).await?;
                    emit(console, &fixed(format!("fixed key: '{model}' → '{table}'")), &mut errors, &mut warnings, &mut fixed_count);
                    model = table.clone();
                }
            } else {
                emit(
                    console,
                    &err(format!("orphan key [{label}]: stored as '{model}' but the runtime reads '{table}' — run with --fix")),
                    &mut errors,
                    &mut warnings,
                    &mut fixed_count,
                );
            }
        }
        // 2. Unresolved model.
        if resolved.is_none() {
            emit(console, &warn(format!("unresolved model [{label}]: no table resolves from '{model}'")), &mut errors, &mut warnings, &mut fixed_count);
        }
        // 3. Malformed config.
        if let Err(e) = crud_store::validate(&row.config, &key).await? {
            emit(console, &err(format!("malformed [{label}]: {}", e.message)), &mut errors, &mut warnings, &mut fixed_count);
        }
        // 4..9.
        let mut config = row.config.clone();
        let mut changed = false;
        if config.get("notifications").and_then(|n| n.get("rules")).is_some_and(|r| !php_empty(Some(r))) {
            any_rule = true;
        }
        for f in audit_config(&label, &mut config, fix, &facts, &mut changed) {
            emit(console, &f, &mut errors, &mut warnings, &mut fixed_count);
        }
        if changed && !auditing {
            crud_store::write_id(row.id, &config).await?;
        }
        if let Some(identifier) = config.get("permissions").and_then(|p| p.get("permissionIdentifier")).map(scalar_text).filter(|s| !s.is_empty()) {
            let models = models_by_identifier.entry(identifier).or_default();
            if !models.contains(&key) {
                models.push(key.clone());
            }
        }
    }

    // 6. Route ambiguity.
    for (model, routes) in &routes_by_model {
        let specific: Vec<&String> = routes.iter().filter(|r| !r.is_empty()).collect();
        if routes.iter().any(String::is_empty) && !specific.is_empty() {
            console.line(format!(
                "ℹ️  route fallback [{model}]: the global config applies to routes without a config of their own; {} route-specific ({}) override(s) the global one only on its own route(s)",
                specific.len(),
                specific.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    // 7. permissionIdentifier collision.
    for (identifier, models) in &models_by_identifier {
        if models.len() > 1 {
            console.line(format!(
                "🟡 permissionIdentifier collision '{identifier}': shared by the models {} — permissions resolve globally by this identifier (cross-grant between screens)",
                models.join(", ")
            ));
            warnings += 1;
        }
    }
    // 8. obj_key collision.
    if !auditing && let Some(objects) = &facts.objects {
        let mut by_key: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (k, _, slug) in objects {
            let pages = by_key.entry(k.as_str()).or_default();
            if !slug.is_empty() && !pages.contains(&slug.as_str()) {
                pages.push(slug.as_str());
            }
        }
        for (k, pages) in by_key {
            if pages.len() > 1 {
                let qualified = pages.iter().map(|p| format!("{p}::{k}")).collect::<Vec<_>>().join(", ");
                console.line(format!(
                    "🟡 obj_key collision '{k}': shared by the pages {} — the bare map resolves globally by obj_key (cross-grant between pages); use the qualified key to disambiguate: {qualified}",
                    pages.join(", ")
                ));
                warnings += 1;
            }
        }
    }
    // 10. MASTER scoped by company_id.
    if !auditing && crate::modules::current().multi_company && facts.roles.is_some() {
        let mut catalog = Catalog::default();
        if table_exists(&mut catalog, "ptah_user_roles").await {
            let bindings = db::query!(
                "SELECT ur.user_id, r.name, ur.company_id FROM ptah_user_roles ur JOIN ptah_roles r ON r.id = ur.role_id \
                 WHERE ur.company_id IS NOT NULL AND r.is_master = true AND ur.deleted_at IS NULL"
            )
            .select_as::<JsonRow>()
            .await
            .unwrap_or_default();
            for JsonRow(b) in bindings {
                console.line(format!(
                    "🔴 SECURITY ALERT — MASTER scoped by company_id user_id={} role='{}' company_id={}: MASTER is global (PermissionService::queryIsMaster() ignores company_id) — this binding does NOT restrict access to that company, although it looks like it does",
                    b.get("user_id").map(scalar_text).unwrap_or_default(),
                    b.get("name").map(scalar_text).unwrap_or_default(),
                    b.get("company_id").map(scalar_text).unwrap_or_default()
                ));
                warnings += 1;
            }
        }
    }
    // 9b. A nota da fila.
    if any_rule {
        let connection = crate::notification::current()
            .queue_connection
            .filter(|c| !c.trim().is_empty())
            .or_else(|| std::env::var("QUEUE_CONNECTION").ok().filter(|c| !c.trim().is_empty()))
            .unwrap_or_else(|| "database".into());
        if connection != "sync" {
            console.line(format!(
                "ℹ️  notifications: queue connection '{connection}' — CRUD notifications are queued jobs, so they are only delivered while a worker is running (`queue:work`). Nothing is lost meanwhile: the job waits in the queue."
            ));
        }
    }

    console.new_line();
    let total = routes_by_model.values().map(Vec::len).sum::<usize>();
    let mut summary = format!("Checked {total} config(s): {errors} error(s), {warnings} warning(s)");
    if fix {
        summary.push_str(&format!(", {fixed_count} fixed"));
    }
    if errors > 0 {
        console.error(summary);
    } else {
        console.info(summary);
    }
    if auditing && errors + warnings > 0 {
        console.line("Where a finding says \"--fix\": that rewrites SAVED configs only — fix this JSON by hand, or import it and run ptah:config:doctor --fix.");
    }
    Ok(u8::from(errors > 0))
}

/// `candidateRow`: a config de --file/--config como uma linha nao gravada; Ok(None) sem os dois.
async fn candidate_row(console: &mut Console, file: Option<String>, inline: Option<String>, model: Option<String>, route: Option<String>) -> laravel::Result<Result<Option<StoredConfig>, ()>> {
    let file = file.filter(|f| !f.is_empty());
    let mut inline = inline.filter(|i| !i.is_empty());
    if file.is_none() && inline.is_none() {
        return Ok(Ok(None));
    }
    if let Some(path) = &file {
        match std::fs::read_to_string(path) {
            Ok(text) => inline = Some(text),
            Err(_) => {
                console.error(format!("File not found: {path}"));
                return Ok(Err(()));
            }
        }
    }
    let text = inline.unwrap_or_default();
    let decoded: Value = match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) {
        Ok(v) if v.is_object() => v,
        Ok(_) => {
            console.error("Invalid JSON: not a configuration object");
            return Ok(Err(()));
        }
        Err(e) => {
            console.error(format!("Invalid JSON: {e}"));
            return Ok(Err(()));
        }
    };
    let mut model = model.unwrap_or_default();
    let mut route = route.unwrap_or_default();
    let mut config = decoded.clone();
    if decoded.get("config").is_some_and(Value::is_object) && decoded.get("cols").is_none() {
        if model.is_empty() {
            model = decoded.get("table").or_else(|| decoded.get("model")).map(scalar_text).unwrap_or_default();
        }
        if route.is_empty() {
            route = decoded.get("route").map(scalar_text).unwrap_or_default();
        }
        config = decoded["config"].clone();
    }
    if model.is_empty() {
        console.error("Which model is this config for? Pass --model (an export envelope carries it).");
        return Ok(Err(()));
    }
    let table = resolve_table(&model).await?.unwrap_or(model);
    Ok(Ok(Some(StoredConfig { id: 0, model: table, route, config })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            tables: ["products".to_owned(), "users".to_owned()].into_iter().collect(),
            bulk: Some(["PedidosEmMassa".to_owned()].into_iter().collect()),
            sources: Some(vec!["Racas".into()]),
            objects: Some(vec![("valor".into(), "main".into(), "contratos".into())]),
            roles: Some(vec!["Financeiro".into()]),
            users: Some([1].into_iter().collect()),
        }
    }

    fn run(mut config: Value, fix: bool) -> (Vec<Finding>, Value, bool) {
        let mut changed = false;
        let f = audit_config("x", &mut config, fix, &facts(), &mut changed);
        (f, config, changed)
    }

    fn has(findings: &[Finding], level: &str, needle: &str) -> bool {
        findings.iter().any(|f| f.level == level && f.text.contains(needle))
    }

    #[test]
    fn encontra_as_falhas_silenciosas() {
        let config = json!({
            "cols": [
                {"colsNomeFisico": "a", "colsNomeFisco": 1, "colsValidations": ["unique:nope,a", "unique:Product,sku"], "colsHelper": "bogus"},
                {"colsNomeFisico": "s", "colsTipo": "select", "colsSelect": "a:A,b:B"},
                {"colsNomeFisico": "v", "colsPermission": "contratos::valor"},
                {"colsNomeFisico": "w", "colsPermission": "nada"},
                {"colsNomeFisico": "sd", "colsTipo": "searchdropdown", "colsSDLimit": "0", "colsSDMaskOne": "weird", "colsSDValueField": "id", "colsSDFilters": "{x", "colsSDArraySearch": "a;b", "colsSDTipo": "service", "colsSDModel": "Ninguem\\x"},
            ],
            "lifecycleHooks": {"beforeCreate": "@App\\Hooks\\X", "afterCreate": null},
            "bulkActions": [{"action": "faturar", "method": "PedidosEmMassa@faturar"}, {"action": "x", "method": "Outro@y"}],
            "permissions": {"identifier": "pageX"},
            "styles": [{"field": "a", "condition": "==", "value": 1, "style": "color:red"}],
            "actions": [{"actionName": "Ver", "actionType": "link"}],
            "itemsPerPage": 50,
            "contitionStyles": [{"nada": 1}],
            "filters": [{"colsFilterField": "a"}],
            "notifications": {"rules": [{"audience": "role", "audienceValue": "Vendas", "title": "x"}, {"audience": "user", "audienceValue": "9", "title": ""}, {"audience": "user", "audienceValue": ""}]},
        });
        let (f, _, _) = run(config.clone(), false);
        assert!(has(&f, "warning", "unknown column key [x] a.colsNomeFisco: not read by ptah — did you mean colsNomeFisico?"));
        assert!(has(&f, "warning", "unique rule not enforced [x] a: 'unique:nope,a'"));
        assert!(!has(&f, "warning", "unique:Product"), "Product → products existe");
        assert!(has(&f, "warning", "unknown colsHelper"));
        assert!(has(&f, "error", "hook not run [x] beforeCreate"));
        assert!(has(&f, "error", "'Outro' was not registered"));
        assert!(!has(&f, "error", "'PedidosEmMassa'"));
        assert!(has(&f, "error", "legacy RBAC key"));
        assert!(has(&f, "warning", "select outside the label => value map [x] cols.s"));
        assert!(has(&f, "error", "legacy styles key"));
        assert!(has(&f, "error", "dead actions section [x]: 1"));
        assert!(has(&f, "warning", "legacy settings [x]: itemsPerPage"));
        assert!(has(&f, "warning", "unusable row style [x] index 0"));
        assert!(has(&f, "warning", "column 'w': 'nada'") && !has(&f, "warning", "column 'v'"));
        for needle in ["invalid colsSDLimit", "unknown mask", "legacy dialect key", "malformed colsSDFilters", "unsafe arraySearch column"] {
            assert!(has(&f, "warning", needle), "{needle}");
        }
        assert!(has(&f, "error", "service without SearchDropdownSource"));
        assert!(has(&f, "error", "legacy filters key"));
        assert!(has(&f, "warning", "unknown role [x] #0"));
        assert!(has(&f, "warning", "unknown user [x] #1") && has(&f, "warning", "empty title [x] #1"));
        assert!(has(&f, "warning", "audience without a value [x] #2"));

        let (f, fixed_config, changed) = run(config, true);
        assert!(changed);
        assert!(f.iter().any(|x| x.level == "fixed"));
        assert_eq!(fixed_config["permissions"], json!({"permissionIdentifier": "pageX"}));
        assert_eq!(fixed_config["cols"][1]["colsSelect"], json!({"A": "a", "B": "b"}));
        assert_eq!(fixed_config["cols"][1]["colsSelectOrder"], json!(["a", "b"]));
        assert!(fixed_config.get("styles").is_none() && fixed_config["contitionStyles"].as_array().unwrap().len() == 2);
        assert!(fixed_config.get("actions").is_none() && fixed_config["cols"].as_array().unwrap().iter().any(|c| c["colsTipo"] == "action"));
        assert!(fixed_config.get("itemsPerPage").is_none() && fixed_config["uiPreferences"]["perPage"] == 50);
        assert_eq!(fixed_config["cols"][4]["colsSDValor"], "id");
        assert_eq!(fixed_config["customFilters"][0]["field"], "a");
        // Rodar o --fix de novo nao acha mais nada a corrigir.
        let (_, _, again) = run(fixed_config, true);
        assert!(!again);
    }

    #[test]
    fn fix_nao_esvazia_opcoes_ilegiveis() {
        let config = json!({"cols": [{"colsNomeFisico": "s", "colsTipo": "select", "colsSelect": {"Aberto": {"id": 1}}}]});
        for fix in [false, true] {
            let (f, after, changed) = run(config.clone(), fix);
            assert!(has(&f, "error", "unreadable select [x] cols.s"));
            assert!(!changed);
            assert_eq!(after, config);
        }
    }

    #[test]
    fn chaves_de_permissao_e_filtros_do_sd() {
        let objects = vec![("valor".to_owned(), "main".to_owned(), "contratos".to_owned()), ("a::b".to_owned(), "main".to_owned(), "p".to_owned())];
        assert!(permission_key_exists("valor", &objects));
        assert!(permission_key_exists("contratos::valor", &objects));
        assert!(permission_key_exists("contratos::main::valor", &objects));
        assert!(!permission_key_exists("contratos::outra::valor", &objects));
        assert!(permission_key_exists("a::b", &objects), "a chave literal com :: vem primeiro");
        assert!(sd_filters_look_valid(&json!("[{\"field\":\"a\"}]")) && !sd_filters_look_valid(&json!("{x")) && !sd_filters_look_valid(&json!(3)));
        assert!(source_registered("Racas\\todas", &["Racas".into()]));
        assert!(!source_registered("Outra\\x", &["Racas".into()]));
    }
}
