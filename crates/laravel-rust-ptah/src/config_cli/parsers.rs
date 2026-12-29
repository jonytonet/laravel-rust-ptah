//! Os parsers das opcoes do `ptah:config` (Commands/Config/Parsers do ptah PHP): `--column`,
//! `--action`, `--filter`, `--style`, `--join` e `--set`, com o mesmo DSL e as mesmas saidas;
//! e o `ColumnKeys` (as chaves de coluna que o ptah le), usado tambem pelo doctor.

use serde_json::{Map, Value, json};

use crate::crud_store;

/// As chaves que o DSL de coluna conhece: atalho `key=` → a chave da config (`KEY_MAP`).
pub const KEY_MAP: &[(&str, &str)] = &[
    ("label", "colsNomeLogico"),
    ("placeholder", "colsPlaceholder"),
    ("default", "colsDefaultValue"),
    ("align", "colsAlign"),
    ("renderer", "colsRenderer"),
    ("mask", "colsMask"),
    ("relation", "colsRelacao"),
    ("relation_display", "colsRelacaoExibe"),
    ("relation_nested", "colsRelacaoNested"),
    ("relation_link", "colsRelacaoLink"),
    ("repeater", "colsRepeater"),
    ("repeater_min", "colsRepeaterMin"),
    ("repeater_max", "colsRepeaterMax"),
    ("fill", "colsFill"),
    ("pivot", "colsPivotTable"),
    ("pivot_foreign", "colsPivotForeign"),
    ("pivot_related", "colsPivotRelated"),
    ("min_width", "colsMinWidth"),
    ("cell_style", "colsCellStyle"),
    ("cell_class", "colsCellClass"),
    ("cell_icon", "colsCellIcon"),
    ("source", "colsSource"),
    ("method", "colsMetodoCustom"),
    ("method_raw", "colsMetodoRaw"),
    ("order_by", "colsOrderBy"),
    ("permission", "colsPermission"),
    ("sd_mode", "colsSDMode"),
    ("sd_model", "colsSDModel"),
    ("sd_service", "colsSDService"),
    ("sd_service_method", "colsSDServiceMethod"),
    ("sd_value", "colsSDValor"),
    ("sd_label", "colsSDLabel"),
    ("sd_label_two", "colsSDLabelTwo"),
    ("sd_order_by", "colsSDOrder"),
    ("sd_limit", "colsSDLimit"),
    ("sd_placeholder", "colsSDPlaceholder"),
    ("sd_filters", "colsSDFilters"),
    ("sd_init_with_data", "colsSDInitWithData"),
    ("sd_label_three", "colsSDLabelThree"),
    ("sd_mask_one", "colsSDMaskOne"),
    ("sd_mask_two", "colsSDMaskTwo"),
    ("sd_mask_three", "colsSDMaskThree"),
    ("sd_start_list", "colsSDStartList"),
    ("sd_depends_on", "colsSDDependsOn"),
    ("sd_filter_column", "colsSDFilterColumn"),
    ("currency", "colsRendererCurrency"),
    ("cents", "colsRendererCents"),
    ("decimals", "colsRendererDecimals"),
    ("bool_true", "colsRendererBoolTrue"),
    ("bool_false", "colsRendererBoolFalse"),
    ("link_template", "colsRendererLinkTemplate"),
    ("link_label", "colsRendererLinkLabel"),
    ("link_new_tab", "colsRendererLinkNewTab"),
    ("image_width", "colsRendererImageWidth"),
    ("image_height", "colsRendererImageHeight"),
    ("upload_path", "colsUploadPath"),
    ("upload_disk", "colsUploadDisk"),
    ("upload_max_size", "colsUploadMaxSize"),
    ("upload_allowed_types", "colsUploadAllowedTypes"),
    ("max_chars", "colsRendererMaxChars"),
    ("locale", "colsRendererLocale"),
    ("progress_max", "colsRendererMax"),
    ("progress_color", "colsRendererColor"),
    ("rating_max", "colsRendererMax"),
    ("duration_unit", "colsRendererDurationUnit"),
    ("qr_size", "colsRendererQrSize"),
    ("mask_transform", "colsMaskTransform"),
    ("mask_empty", "colsMaskEmpty"),
    ("totalizer", "totalizadorType"),
    ("totalizer_format", "totalizadorFormat"),
    ("totalizer_label", "totalizadorLabel"),
    ("totalizer_enabled", "totalizadorEnabled"),
];

/// Os atalhos do `KEY_MAP`.
pub fn key_map() -> impl Iterator<Item = (&'static str, &'static str)> {
    KEY_MAP.iter().copied()
}

fn mapped(key: &str) -> Option<&'static str> {
    key_map().find(|(k, _)| *k == key).map(|(_, v)| v)
}

pub const SPECIAL_KEYS: [&str; 4] = ["validation", "options", "badges", "sd_array_search"];
pub const MODIFIERS: [&str; 8] = ["required", "nullable", "readonly", "hidden", "sortable", "filterable", "not_filterable", "filter_multiple"];

/// `Str::title`: maiuscula depois de todo caractere que nao e letra nem digito.
pub fn title(text: &str) -> String {
    let mut out = String::new();
    let mut boundary = true;
    for ch in text.chars() {
        if boundary {
            out.extend(ch.to_uppercase());
        } else {
            out.extend(ch.to_lowercase());
        }
        boundary = !ch.is_alphanumeric();
    }
    out
}

/// `castValue` do ColumnParser/GeneralParser: true/false, numero (int ou float) ou texto.
pub fn cast(value: &str) -> Value {
    match value {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        v if crate::php::is_numeric(v) => number(v),
        v => json!(v),
    }
}

/// `castValue` do ConfigCommand (`--set`, `--permission`): tambem `null`.
pub fn cast_with_null(value: &str) -> Value {
    if value == "null" { Value::Null } else { cast(value) }
}

fn number(text: &str) -> Value {
    let t = text.trim();
    if !t.contains(['.', 'e', 'E'])
        && let Ok(i) = t.parse::<i64>()
    {
        return json!(i);
    }
    serde_json::Number::from_f64(crate::php::float(t)).map_or(Value::Null, Value::Number)
}

/// Uma coluna analisada, com as chaves explicitas e as desconhecidas (o que o PHP guarda em
/// `__explicit`/`__unknown`).
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedColumn {
    pub column: Map<String, Value>,
    pub explicit: Vec<String>,
    pub unknown: Vec<String>,
}

/// `ColumnParser::parse`: `campo:tipo:modificador:chave=valor...`.
pub fn parse_column(definition: &str) -> ParsedColumn {
    let mut parts = tokenize_column(definition);
    let field = if parts.is_empty() { String::new() } else { parts.remove(0) };
    let kind = if parts.is_empty() { "text".to_owned() } else { parts.remove(0) };
    let mut config = Map::new();
    config.insert("colsNomeFisico".into(), json!(field));
    config.insert("colsNomeLogico".into(), json!(crate::forge::humanize(&field)));
    config.insert("colsTipo".into(), json!(kind));
    config.insert("colsAlign".into(), json!("text-start"));
    config.insert("colsGravar".into(), json!(true));
    config.insert("colsRequired".into(), json!(false));
    config.insert("colsIsFilterable".into(), json!(true));
    config.insert("colsVisibleList".into(), json!(true));
    config.insert("colsEditableForm".into(), json!(true));

    // O que a definicao DISSE, a parte dos padroes acima: comparar com eles perdia o modificador
    // que diz um padrao (`:nullable`, `:filterable`) numa coluna que ja existe.
    let mut said = Map::new();
    said.insert("colsNomeFisico".into(), json!(field));
    said.insert("colsTipo".into(), json!(kind));
    for part in &parts {
        match part.split_once('=') {
            Some((key, value)) => apply_key_value(&mut said, key, value),
            None => apply_modifier(&mut said, part),
        }
    }

    if said.get("colsTipo").and_then(Value::as_str) == Some("select")
        && crud_store::php_empty(said.get("colsSelect"))
        && !crud_store::php_empty(said.get("colsRendererBadges"))
    {
        let options = select_from_badges(said.get("colsRendererBadges").unwrap_or(&Value::Null));
        said.insert("colsSelect".into(), Value::Object(options));
    }

    let mut unknown = Vec::new();
    for part in &parts {
        if let Some((key, _)) = part.split_once('=')
            && !knows_key(key)
            && !unknown.iter().any(|u| u == key)
        {
            unknown.push(key.to_owned());
        }
    }

    let explicit = said.keys().cloned().collect();
    config.extend(said);
    ParsedColumn { column: config, explicit, unknown }
}

/// `selectFromBadges`: `{rotulo: valor}` a partir da lista de badges.
pub fn select_from_badges(badges: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    for badge in badges.as_array().into_iter().flatten() {
        let Some(b) = badge.as_object() else { continue };
        let value = b.get("value").map(crate::config::scalar_text).unwrap_or_default();
        if value.is_empty() {
            continue;
        }
        let label = b.get("label").map(crate::config::scalar_text).unwrap_or_default().trim().to_owned();
        out.insert(if label.is_empty() { crate::forge::humanize(&value) } else { label }, json!(value));
    }
    out
}

/// `knowsKey`.
pub fn knows_key(key: &str) -> bool {
    mapped(key).is_some() || SPECIAL_KEYS.contains(&key) || key.starts_with("cols") || key.starts_with("totalizador")
}

/// `levenshtein` do PHP (bytes).
pub fn levenshtein(a: &str, b: &str) -> usize {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + usize::from(ca != cb));
        }
        prev = cur;
    }
    prev[b.len()]
}

fn shared_prefix(a: &str, b: &str) -> usize {
    a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count()
}

/// `suggestionFor`: o que quem escreveu provavelmente quis dizer.
pub fn suggestion_for(key: &str) -> Option<String> {
    if MODIFIERS.contains(&key) {
        return Some(format!(":{key}"));
    }
    let mut snake = String::new();
    for (i, ch) in key.chars().enumerate() {
        if i > 0 && ch.is_ascii_uppercase() {
            snake.push('_');
        }
        snake.push(ch);
    }
    let mut needles = vec![key.to_lowercase()];
    let s = snake.to_lowercase();
    if !needles.contains(&s) {
        needles.push(s);
    }
    let mut best: Option<String> = None;
    let mut best_score = 3usize;
    let mut best_gap = usize::MAX;
    let candidates: Vec<&str> = key_map().map(|(k, _)| k).chain(SPECIAL_KEYS).chain(MODIFIERS).collect();
    for candidate in candidates {
        let lower = candidate.to_lowercase();
        for needle in &needles {
            let score = if needle.len() >= 4 && (lower.contains(needle.as_str()) || needle.contains(lower.as_str())) {
                0
            } else if shared_prefix(needle, &lower) >= 4 {
                1
            } else {
                levenshtein(needle, &lower)
            };
            let gap = lower.len().abs_diff(needle.len());
            if score < best_score || (score == best_score && gap < best_gap) {
                best = Some(if MODIFIERS.contains(&candidate) { format!(":{candidate}") } else { format!("{candidate}=") });
                best_score = score;
                best_gap = gap;
            }
        }
    }
    best
}

fn apply_modifier(config: &mut Map<String, Value>, modifier: &str) {
    let field = config.get("colsNomeFisico").cloned().unwrap_or(Value::Null);
    let (key, value) = match modifier {
        "required" => ("colsRequired", json!(true)),
        "nullable" => ("colsRequired", json!(false)),
        "readonly" => ("colsGravar", json!(false)),
        "hidden" => ("colsVisibleList", json!(false)),
        "sortable" => ("colsOrderBy", field),
        "filterable" => ("colsIsFilterable", json!(true)),
        "not_filterable" => ("colsIsFilterable", json!(false)),
        "filter_multiple" => ("colsFilterMultiple", json!(true)),
        _ => return,
    };
    config.insert(key.into(), value);
}

fn apply_key_value(config: &mut Map<String, Value>, key: &str, value: &str) {
    let target = mapped(key).unwrap_or(key);
    match key {
        "validation" => {
            config.insert("colsValidations".into(), json!(value.split('|').map(str::trim).collect::<Vec<_>>()));
        }
        "options" => {
            config.insert("colsSelect".into(), Value::Object(crud_store::select_options(&json!(value))));
        }
        "badges" => {
            config.insert("colsRendererBadges".into(), parse_badges(value));
        }
        "upload_allowed_types" => {
            config.insert("colsUploadAllowedTypes".into(), json!(value.split(',').map(str::trim).collect::<Vec<_>>()));
        }
        "sd_array_search" => {
            config.insert("colsSDArraySearch".into(), json!(value.split(',').map(str::trim).collect::<Vec<_>>()));
        }
        _ if target == "totalizadorType" => {
            config.insert("totalizadorEnabled".into(), json!(true));
            config.insert("totalizadorType".into(), json!(value));
        }
        _ => {
            config.insert(target.into(), cast(value));
        }
    }
}

/// `parseBadges`: `valor|cor|Rotulo,...`.
pub fn parse_badges(value: &str) -> Value {
    let mut out = Vec::new();
    for badge in value.split(',') {
        let parts: Vec<&str> = badge.splitn(3, '|').collect();
        if parts.len() >= 2 {
            out.push(json!({"value": parts[0], "color": parts[1], "label": parts.get(2).map_or_else(|| title(parts[0]), |l| (*l).to_owned())}));
        }
    }
    Value::Array(out)
}

/// O tokenizador do ColumnParser: `:` dentro do valor de um `chave=valor` fica nele, mas um
/// modificador conhecido fecha o valor aberto.
fn tokenize_column(definition: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut buffer: Option<String> = None;
    for (i, part) in definition.split(':').enumerate() {
        if i < 2 {
            result.push(part.to_owned());
            continue;
        }
        if part.contains('=') {
            if let Some(b) = buffer.take() {
                result.push(b);
            }
            buffer = Some(part.to_owned());
        } else if let Some(b) = buffer.as_mut().filter(|_| !MODIFIERS.contains(&part)) {
            b.push(':');
            b.push_str(part);
        } else if let Some(b) = buffer.take() {
            result.push(b);
            result.push(part.to_owned());
        } else {
            result.push(part.to_owned());
        }
    }
    if let Some(b) = buffer {
        result.push(b);
    }
    result
}

// ── --action ─────────────────────────────────────────────────────────────────

/// `ActionParser::parse`: `nome:tipo:valor[:chave=valor]`.
pub fn parse_action(definition: &str) -> Result<Map<String, Value>, String> {
    let mut parts: Vec<&str> = definition.split(':').collect();
    if parts.len() < 3 {
        return Err("Action syntax requires at least: name:type:value".into());
    }
    let name = parts.remove(0);
    let kind = parts.remove(0);
    let is_option = |p: &str| {
        let mut chars = p.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && {
            let head: String = p.chars().take_while(|c| *c != '=').collect();
            p.contains('=') && head.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
    };
    let mut value_parts = Vec::new();
    while !parts.is_empty() && !is_option(parts[0]) {
        value_parts.push(parts.remove(0));
    }
    let mut config = Map::new();
    config.insert("colsNomeLogico".into(), json!(name));
    config.insert("colsTipo".into(), json!("action"));
    config.insert("actionType".into(), json!(kind));
    config.insert("actionValue".into(), json!(value_parts.join(":")));
    config.insert("actionIcon".into(), json!(""));
    config.insert("actionColor".into(), json!("primary"));
    config.insert("actionPermission".into(), json!(""));
    for opt in parts {
        if let Some((k, v)) = opt.split_once('=') {
            config.insert(format!("action{}", studly(k)), json!(v));
        }
    }
    Ok(config)
}

/// `Str::studly`: `confirm_message` → `ConfirmMessage`.
pub fn studly(text: &str) -> String {
    text.split(['_', '-', ' ']).filter(|w| !w.is_empty()).map(crate::php::ucfirst).collect()
}

/// `ActionParser::asColumn`: a acao como coluna `action` (a forma do editor).
pub fn action_as_column(action: &Map<String, Value>) -> Map<String, Value> {
    let label = ["colsNomeLogico", "actionLabel", "actionName"]
        .iter()
        .find_map(|k| action.get(*k).filter(|v| !v.is_null()))
        .map(crate::config::scalar_text)
        .unwrap_or_default();
    let mut out = Map::new();
    out.insert("actionType".into(), json!("link"));
    out.insert("actionValue".into(), json!(""));
    out.insert("actionIcon".into(), json!("bx bx-link"));
    out.insert("actionColor".into(), json!("primary"));
    out.insert("actionPermission".into(), json!(""));
    for (k, v) in action {
        if k == "actionName" || k == "actionLabel" || v.is_null() || v.as_str() == Some("") {
            continue;
        }
        out.insert(k.clone(), v.clone());
    }
    out.insert("colsNomeLogico".into(), json!(label));
    out.insert("colsNomeFisico".into(), json!("id"));
    out.insert("colsTipo".into(), json!("action"));
    out.insert("colsGravar".into(), json!(false));
    out.insert("colsRequired".into(), json!(false));
    out.insert("colsIsFilterable".into(), json!(false));
    out
}

// ── --filter ─────────────────────────────────────────────────────────────────

/// `FilterParser::parse`: `campo:tipo[:chave=valor]`, normalizado pelo `FilterRule`.
pub fn parse_filter(definition: &str) -> Map<String, Value> {
    let mut result = Vec::new();
    let mut buffer: Option<String> = None;
    for (i, part) in definition.split(':').enumerate() {
        if i < 2 {
            result.push(part.to_owned());
        } else if part.contains('=') {
            if let Some(b) = buffer.take() {
                result.push(b);
            }
            buffer = Some(part.to_owned());
        } else if let Some(b) = buffer.as_mut() {
            b.push(':');
            b.push_str(part);
        } else {
            result.push(part.to_owned());
        }
    }
    if let Some(b) = buffer {
        result.push(b);
    }
    let field = if result.is_empty() { String::new() } else { result.remove(0) };
    let kind = if result.is_empty() { "text".to_owned() } else { result.remove(0) };
    let mut config = Map::new();
    config.insert("field".into(), json!(field));
    config.insert("label".into(), json!(title(&field.replace('_', " "))));
    config.insert("colsFilterType".into(), json!(kind));
    config.insert("defaultOperator".into(), json!("="));
    config.insert("whereHas".into(), json!(""));
    config.insert("field_relation".into(), json!(""));
    config.insert("aggregate".into(), json!(""));
    for part in &result {
        if let Some((k, v)) = part.split_once('=') {
            if k == "options" {
                config.insert("colsSelect".into(), Value::Object(crud_store::select_options(&json!(v))));
            } else {
                config.insert(k.into(), json!(v));
            }
        }
    }
    crud_store::filter_rule(&config).unwrap_or(config)
}

/// `FilterParser::discardedTokens`: os pedacos depois de `campo:tipo` que nao sao `chave=valor`.
pub fn discarded_filter_tokens(definition: &str) -> Vec<String> {
    let mut discarded = Vec::new();
    let mut open = false;
    for part in definition.split(':').skip(2) {
        if let Some((key, _)) = part.split_once('=') {
            let mut chars = key.chars();
            open = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !open {
                discarded.push(part.to_owned());
            }
            continue;
        }
        if !open {
            discarded.push(part.to_owned());
        }
    }
    discarded
}

// ── --style ──────────────────────────────────────────────────────────────────

/// `StyleParser::parse`: `campo:condicao:valor:css` (ou `...:valor:style=css`).
pub fn parse_style(definition: &str) -> Result<Map<String, Value>, String> {
    let (field, condition, value, style) = if let Some(at) = definition.find(":style=") {
        let head = &definition[..at];
        let style = &definition[at + ":style=".len()..];
        let parts: Vec<&str> = head.splitn(3, ':').collect();
        if parts.len() < 3 {
            return Err("Style syntax requires: field:condition:value:style=<css>".into());
        }
        (parts[0], parts[1], parts[2], style)
    } else {
        let parts: Vec<&str> = definition.splitn(4, ':').collect();
        if parts.len() < 4 {
            return Err("Style syntax requires: field:condition:value:style".into());
        }
        (parts[0], parts[1], parts[2], parts[3])
    };
    let raw = json!({"field": field, "condition": condition, "value": value, "style": style});
    crud_store::style_rule(raw.as_object().unwrap_or(&Map::new()))
        .ok_or_else(|| format!("Invalid style condition: {condition}. Valid conditions: {}", crud_store::STYLE_CONDITIONS.join(", ")))
}

// ── --join ───────────────────────────────────────────────────────────────────

/// `JoinParser::parse`: `tipo:tabela:primeira=segunda[:distinct][:select=...]`.
pub fn parse_join(definition: &str) -> Result<Map<String, Value>, String> {
    let mut parts = Vec::new();
    let mut buffer: Option<String> = None;
    for (i, part) in definition.split(':').enumerate() {
        if i < 2 {
            parts.push(part.to_owned());
        } else if part == "distinct" {
            if let Some(b) = buffer.take() {
                parts.push(b);
            }
            parts.push(part.to_owned());
        } else if part.contains('=') {
            if let Some(b) = buffer.take() {
                parts.push(b);
            }
            buffer = Some(part.to_owned());
        } else if let Some(b) = buffer.as_mut() {
            b.push(':');
            b.push_str(part);
        } else {
            parts.push(part.to_owned());
        }
    }
    if let Some(b) = buffer {
        parts.push(b);
    }
    if parts.len() < 3 {
        return Err("JOIN syntax requires at least: type:table:first=second".into());
    }
    let mut config = Map::new();
    config.insert("type".into(), json!(parts.remove(0)));
    config.insert("table".into(), json!(parts.remove(0)));
    config.insert("first".into(), json!(""));
    config.insert("second".into(), json!(""));
    config.insert("distinct".into(), json!(false));
    config.insert("select".into(), json!([]));
    for part in parts {
        if part == "distinct" {
            config.insert("distinct".into(), json!(true));
        } else if let Some(v) = part.strip_prefix("distinct=") {
            config.insert("distinct".into(), json!(matches!(v.to_lowercase().as_str(), "1" | "true" | "yes")));
        } else if let Some(v) = part.strip_prefix("select=") {
            config.insert("select".into(), parse_select(v));
        } else if is_option_key(&part) {
            let name = part.split('=').next().unwrap_or_default();
            return Err(format!(
                "JOIN option \"{name}\" is not supported (only the ON pair, distinct and select=). A JOIN has no WHERE of its own — filter the screen instead."
            ));
        } else if let Some((first, second)) = part.split_once('=')
            && config.get("first").and_then(Value::as_str) == Some("")
        {
            config.insert("first".into(), json!(first));
            config.insert("second".into(), json!(second));
        }
    }
    Ok(config)
}

fn is_option_key(part: &str) -> bool {
    let Some((key, _)) = part.split_once('=') else { return false };
    let mut chars = key.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `JoinParser::parseSelect`: `col:alias,col2 as alias2,col3`.
pub fn parse_select(value: &str) -> Value {
    let mut out = Vec::new();
    for item in value.split(',').map(str::trim).filter(|i| !i.is_empty()) {
        let lower = item.to_lowercase();
        let (column, alias) = if let Some(at) = lower.find(" as ") {
            (item[..at].trim().to_owned(), item[at + 4..].trim().to_owned())
        } else if let Some((c, a)) = item.split_once(':') {
            (c.trim().to_owned(), a.trim().to_owned())
        } else {
            (item.to_owned(), String::new())
        };
        let alias = if alias.is_empty() { column.rsplit('.').next().unwrap_or(&column).to_owned() } else { alias };
        out.push(json!({"column": column, "alias": alias}));
    }
    Value::Array(out)
}

// ── --set (GeneralParser) ────────────────────────────────────────────────────

pub const ALIASES: [(&str, &str); 11] = [
    ("itemsPerPage", "uiPreferences.perPage"),
    ("perPage", "uiPreferences.perPage"),
    ("compactMode", "uiPreferences.compactMode"),
    ("exportEnabled", "exportConfig.enabled"),
    ("exportMaxRows", "exportConfig.maxRows"),
    ("exportFormats", "exportConfig.formats"),
    ("exportOrientation", "exportConfig.orientation"),
    ("pdfOrientation", "exportConfig.orientation"),
    ("broadcastEnabled", "broadcast.enabled"),
    ("broadcastChannel", "broadcast.channel"),
    ("broadcastEvent", "broadcast.event"),
];

pub const UNREAD: [&str; 14] = [
    "cacheEnabled", "cacheTime", "cacheTtl", "paginationEnabled", "paginationOptions", "searchEnabled", "searchPlaceholder", "striped", "hover", "showRowNumbers", "softDeletes",
    "showTrashed", "pdfPaperSize", "theme",
];

/// `GeneralParser::targetKey`: o caminho real de uma chave do `--set` (None: nada a le).
pub fn target_key(key: &str) -> Option<String> {
    if UNREAD.contains(&key) {
        return None;
    }
    Some(ALIASES.iter().find(|(k, _)| *k == key).map_or(key, |(_, v)| v).to_owned())
}

pub fn is_list_key(target: &str) -> bool {
    target == "exportConfig.formats"
}

pub fn split_list(value: &str) -> Value {
    json!(value.split(',').map(str::trim).filter(|v| !v.is_empty()).collect::<Vec<_>>())
}

/// `data_set` com caminho pontuado (um valor que nao e objeto vira objeto).
pub fn data_set(config: &mut Value, path: &str, value: Value) {
    if !config.is_object() {
        *config = Value::Object(Map::new());
    }
    let mut node = config;
    let keys: Vec<&str> = path.split('.').collect();
    for (i, key) in keys.iter().enumerate() {
        let map = node.as_object_mut().expect("objeto");
        if i == keys.len() - 1 {
            map.insert((*key).to_owned(), value);
            return;
        }
        let entry = map.entry((*key).to_owned()).or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        node = entry;
    }
}

/// `data_get` com caminho pontuado.
pub fn data_get<'a>(config: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(config, |node, key| node.get(key)).filter(|v| !v.is_null())
}

// ── ColumnKeys ───────────────────────────────────────────────────────────────

pub const KNOWN_COLUMN_KEYS: &[&str] = &[
    "colsAlign", "colsCellClass", "colsCellIcon", "colsCellStyle", "colsCss", "colsDefaultValue", "colsEditableForm", "colsFill", "colsFilterMultiple", "colsFilterType", "colsFormBlock",
    "colsGravar", "colsHelpText", "colsHelper", "colsIsFilterable", "colsMask", "colsMaskEmpty", "colsMaskTransform", "colsMetodoCustom", "colsMetodoRaw", "colsMinWidth",
    "colsNomeFisico", "colsNomeLogico", "colsOnChange", "colsOperator", "colsOrderBy", "colsPermission", "colsPivotForeign", "colsPivotRelated", "colsPivotTable", "colsPlaceholder", "colsReadonly", "colsRelacao", "colsRelacaoBusca",
    "colsRelacaoExibe", "colsRelacaoLink", "colsRelacaoNested", "colsRenderer", "colsRendererBadges", "colsRendererBoolFalse", "colsRendererBoolTrue", "colsRendererColor", "colsRendererCents",
    "colsRendererCurrency", "colsRendererDecimals", "colsRendererDurationUnit", "colsRendererFormat", "colsRendererImageHeight", "colsRendererImageWidth", "colsRendererLinkLabel",
    "colsRendererLinkNewTab", "colsRendererLinkTemplate", "colsRendererLocale", "colsRendererMax", "colsRendererMaxChars", "colsRendererQrSize", "colsRepeater", "colsRepeaterMax", "colsRepeaterMin", "colsRequired", "colsReverse",
    "colsSDArraySearch", "colsSDDependsOn", "colsSDFilterColumn", "colsSDFilters", "colsSDInitWithData", "colsSDLabel", "colsSDLabelField", "colsSDLabelThree", "colsSDLabelTwo",
    "colsSDLimit", "colsSDMaskOne", "colsSDMaskThree", "colsSDMaskTwo", "colsSDMode", "colsSDModel", "colsSDOrder", "colsSDOrderBy", "colsSDPlaceholder", "colsSDService",
    "colsSDServiceMethod", "colsSDStartList", "colsSDTipo", "colsSDValor", "colsSDValueField", "colsSdLimit", "colsSdOrderBy", "colsSdSelectColumn", "colsSdTable",
    "colsSdValueColumn", "colsSearchable", "colsSelect", "colsSource", "colsTipo", "colsUploadAllowedTypes", "colsUploadDisk", "colsUploadMaxSize", "colsUploadPath",
    "colsValidations", "colsValue", "colsVisibleList",
    // Extensao do Rust: a ordem das opcoes de um select (o jsonb reordena as chaves do mapa).
    "colsSelectOrder",
];

pub const HELPERS: [&str; 5] = ["dateFormat", "dateTimeFormat", "currencyFormat", "yesOrNot", "flagChannel"];

/// `ColumnKeys::closest`: a chave conhecida mais proxima (ate 3 edicoes).
pub fn closest_column_key(key: &str) -> Option<&'static str> {
    let mut best = None;
    let mut best_distance = usize::MAX;
    for known in KNOWN_COLUMN_KEYS.iter().copied() {
        let d = levenshtein(&key.to_lowercase(), &known.to_lowercase());
        if d < best_distance {
            best = Some(known);
            best_distance = d;
        }
    }
    if best_distance <= 3 { best } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coluna_com_modificadores_opcoes_e_badges() {
        let p = parse_column("price:number:renderer=money:sortable");
        assert_eq!(p.column["colsRenderer"], "money");
        assert_eq!(p.column["colsOrderBy"], "price");
        assert!(p.explicit.contains(&"colsOrderBy".to_owned()) && !p.explicit.contains(&"colsNomeLogico".to_owned()));
        let p = parse_column("status:select:options=active:Ativo,inactive:Inativo:renderer=badge");
        assert_eq!(Value::Object(p.column["colsSelect"].as_object().unwrap().clone()), json!({"Ativo": "active", "Inativo": "inactive"}));
        assert_eq!(p.column["colsRenderer"], "badge");
        // select + badges sem options: as opcoes vem dos badges.
        let p = parse_column("status:select:badges=active|green|Ativo,inactive|red");
        assert_eq!(p.column["colsSelect"], json!({"Ativo": "active", "Inactive": "inactive"}));
        assert_eq!(p.column["colsRendererBadges"][1]["label"], "Inactive");
        let p = parse_column("qty:number:sortable=true:min_widht=10px:decimals=2:cents=true");
        assert_eq!(p.unknown, vec!["sortable".to_owned(), "min_widht".to_owned()]);
        assert_eq!(p.column["colsRendererDecimals"], 2);
        assert_eq!(p.column["colsRendererCents"], true);
        assert_eq!(suggestion_for("sortable").as_deref(), Some(":sortable"));
        assert_eq!(suggestion_for("min_widht").as_deref(), Some("min_width="));
        assert_eq!(suggestion_for("uploadPath").as_deref(), Some("upload_path="));
        assert_eq!(suggestion_for("searchable"), None);
        let p = parse_column("total:number:totalizer=sum:validation=required|min:0");
        assert_eq!(p.column["totalizadorEnabled"], true);
        assert_eq!(p.column["colsValidations"], json!(["required", "min:0"]));
    }

    #[test]
    fn acao_filtro_estilo_join_set() {
        let a = parse_action("approve:livewire:approve(%id%):icon=bx-check:color=success").unwrap();
        assert_eq!(a["actionValue"], "approve(%id%)");
        assert_eq!(a["actionIcon"], "bx-check");
        assert_eq!(a["actionColor"], "success");
        let a = parse_action("site:link:https://x.com/%id%:confirm_message=Ok?").unwrap();
        assert_eq!(a["actionValue"], "https://x.com/%id%");
        assert_eq!(a["actionConfirmMessage"], "Ok?");
        assert!(parse_action("x:link").is_err());
        let a = parse_action("pay:livewire:pay(%id%):visible_when=@App\\CrudActions\\CanPay:when_hidden=disable:disabled_reason=Ja pago").unwrap();
        assert_eq!(a["actionVisibleWhen"], "@App\\CrudActions\\CanPay");
        assert_eq!(a["actionWhenHidden"], "disable");
        let c = action_as_column(&a);
        assert_eq!((c["actionVisibleWhen"].as_str(), c["actionDisabledReason"].as_str()), (Some("@App\\CrudActions\\CanPay"), Some("Ja pago")));
        let c = action_as_column(&a);
        assert_eq!(c["colsTipo"], "action");
        assert_eq!(c["colsNomeFisico"], "id");
        let f = parse_filter("status:select:label=Status:operator==:options=active:Ativo,inactive:Inativo");
        assert_eq!(f["operator"], "=");
        assert_eq!(f["colsSelect"], json!({"Ativo": "active", "Inativo": "inactive"}));
        assert_eq!(discarded_filter_tokens("price:number:>=:label=Preço"), vec![">=".to_owned()]);
        let s = parse_style("is_active:==:0:background:#FEF2F2;color:#B91C1C;").unwrap();
        assert_eq!(s["style"], "background:#FEF2F2;color:#B91C1C;");
        let s = parse_style("status:eq:x:style=color:red").unwrap();
        assert_eq!(s["condition"], "==");
        assert!(parse_style("a:~:1:color:red").is_err());
        let j = parse_join("left:suppliers:products.supplier_id=suppliers.id:select=suppliers.name:supplier_name,suppliers.city").unwrap();
        assert_eq!(j["first"], "products.supplier_id");
        assert_eq!(j["select"], json!([{"column": "suppliers.name", "alias": "supplier_name"}, {"column": "suppliers.city", "alias": "city"}]));
        assert!(parse_join("left:x:p.a=x.b:where=1").unwrap_err().contains("\"where\" is not supported"));
        assert_eq!(parse_join("inner:x:p.a=x.b:distinct").unwrap()["distinct"], true);
        assert_eq!(target_key("itemsPerPage").as_deref(), Some("uiPreferences.perPage"));
        assert_eq!(target_key("cacheTtl"), None);
        let mut cfg = json!({"permissions": []});
        data_set(&mut cfg, "permissions.create", json!("x"));
        data_set(&mut cfg, "uiPreferences.perPage", cast("50"));
        assert_eq!(cfg, json!({"permissions": {"create": "x"}, "uiPreferences": {"perPage": 50}}));
        assert_eq!(cast_with_null("null"), Value::Null);
        assert_eq!(cast("1.5"), json!(1.5));
        assert_eq!(closest_column_key("colsNomeFisco"), Some("colsNomeFisico"));
        assert_eq!(title("in progress"), "In Progress");
    }
}
