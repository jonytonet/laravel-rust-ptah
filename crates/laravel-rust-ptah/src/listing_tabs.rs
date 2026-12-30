//! As abas da listagem, cada uma com o seu numero de registros (`ListingTabs` do PHP):
//!
//! ```json
//! "tabs": [{"key": "late", "label": "Late", "color": "danger",
//!           "filters": [{"field": "due", "operator": "<", "value": "{today}"}]}]
//! ```
//!
//! A aba ativa e um filtro a mais da listagem: totais, quadros e exportacoes a seguem. Os
//! numeros saem da mesma consulta, sem a aba.

use std::sync::LazyLock;

use laravel::db::{self, col};
use laravel::time::civil::Date;
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::config::scalar_text;
use crate::filters;
use crate::catalog::is_plain;

pub(crate) const OPERATORS: [&str; 10] = ["=", "!=", ">", ">=", "<", "<=", "IN", "NOT IN", "IS NULL", "IS NOT NULL"];
pub(crate) const COLORS: [&str; 4] = ["primary", "success", "danger", "warning"];
const OPTIONS: [&str; 4] = ["label", "icon", "color", "where"];

static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{1,40}$").expect("regex"));
static CONDITION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)^(\w+)(?:\s+(IS NOT NULL|IS NULL|NOT IN|IN)\b|\s*(!=|>=|<=|=|>|<))\s*(.*)$").expect("regex"));
static DAY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\{today(?:([+-])([0-9]{1,4}))?\}$").expect("regex"));

/// Uma aba que esta pessoa pode ver.
#[derive(Debug, Clone)]
pub struct ListingTab {
    pub key: String,
    pub label: String,
    pub icon: Option<String>,
    pub color: Option<String>,
    pub filters: Vec<TabFilter>,
}

#[derive(Debug, Clone)]
pub struct TabFilter {
    pub op: String,
    pub values: Vec<String>,
    /// A coluna no banco (nome qualificado) e o tipo dela.
    pub name: String,
    pub kind: String,
}

fn is_scalar(value: &Value) -> bool {
    matches!(value, Value::String(_) | Value::Number(_) | Value::Bool(_))
}

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::Bool(on)) => on.to_string(),
        Some(v) if is_scalar(v) => scalar_text(v),
        _ => String::new(),
    }
}

pub(crate) fn items(value: Option<&Value>) -> Vec<&Value> {
    match value {
        Some(Value::Array(list)) => list.iter().collect(),
        Some(Value::Object(map)) => map.values().collect(),
        _ => Vec::new(),
    }
}

pub(crate) fn operator(filter: &Value) -> String {
    match filter.get("operator") {
        None | Some(Value::Null) => "=".into(),
        Some(Value::String(op)) => op.trim().to_uppercase(),
        Some(_) => String::new(),
    }
}

/// Um valor, ou a lista de IN e NOT IN (tambem escrita `a,b`).
pub(crate) fn values(filter: &Value) -> Vec<String> {
    let op = operator(filter);
    let value = filter.get("value");
    if op.starts_with("IS ") {
        return Vec::new();
    }
    if op != "IN" && op != "NOT IN" {
        return Some(text(value)).filter(|t| !t.is_empty()).into_iter().collect();
    }
    let all: Vec<String> = match value {
        Some(Value::Array(list)) => list.iter().map(|v| text(Some(v))).collect(),
        other => text(other).split(',').map(str::to_owned).collect(),
    };
    all.iter().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect()
}

/// Por que uma aba nao aparece, ou `None`. Com qualquer coisa errada ela sai inteira: com um
/// filtro a menos listaria mais do que o nome diz.
pub(crate) fn problem(tab: &Value) -> Option<String> {
    if !tab.is_object() {
        return Some("it is not an object".into());
    }
    let named = |key: &str| tab.get(key).and_then(Value::as_str).unwrap_or_default();
    if !KEY.is_match(named("key")) {
        return Some(r#"the key takes letters, digits, "-" and "_""#.into());
    }
    if named("label").trim().is_empty() {
        return Some("it has no label".into());
    }
    let filters = items(tab.get("filters"));
    if filters.is_empty() {
        return Some("it has no filters".into());
    }
    for filter in filters {
        let field = filter.get("field").and_then(Value::as_str).unwrap_or_default();
        if !is_plain(field) {
            return Some("a filter has no valid field".into());
        }
        let op = operator(filter);
        if !OPERATORS.contains(&op.as_str()) {
            return Some(format!("the operator of \"{field}\" is not one of {}", OPERATORS.join(", ")));
        }
        if !op.starts_with("IS ") && values(filter).is_empty() {
            return Some(format!("the filter of \"{field}\" has no value"));
        }
    }
    None
}

impl ListingTab {
    pub fn schema(&self) -> Value {
        json!({ "key": self.key, "label": self.label, "icon": self.icon.as_deref().map(crate::render::icon_class), "color": self.color })
    }

    /// Compara com agora: `{today}`, `{today-30}` e `{user}` sao lidos aqui.
    pub fn condition(&self, user: &str) -> db::Condition {
        let today = laravel::time::today();
        db::all(self.filters.iter().map(|f| {
            let name = col(f.name.as_str());
            let list: Vec<Value> = f.values.iter().map(|t| resolve(t, user, today)).filter(|t| !t.is_empty()).map(Value::String).collect();
            match f.op.as_str() {
                "IS NULL" => name.is_null(),
                "IS NOT NULL" => name.is_not_null(),
                "IN" | "NOT IN" => filters::list(name, &f.kind, &list, f.op == "NOT IN"),
                // `{user}` sem ninguem conectado: nenhuma linha, nunca todas.
                _ => match list.first().and_then(|v| filters::bind(&f.kind, &scalar_text(v))) {
                    Some(value) => filters::compare(name, &f.op, value),
                    None => filters::never(),
                },
            }
        }))
    }
}

/// Corta `chave:opcao=valor:opcao=valor` onde uma opcao comeca: um valor pode ter um `:` seu.
pub(crate) fn split_options(line: &str, options: &[&str]) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    for piece in line.trim().split(':') {
        let option = piece.split_once('=').is_some_and(|(name, _)| options.contains(&name));
        match parts.last_mut() {
            Some(last) if !option => {
                last.push(':');
                last.push_str(piece);
            }
            _ => parts.push(piece.to_owned()),
        }
    }
    parts
}

fn resolve(value: &str, user: &str, today: Date) -> String {
    if value == "{user}" {
        return user.to_owned();
    }
    let Some(day) = DAY.captures(value) else { return value.to_owned() };
    let days = day.get(2).and_then(|d| d.as_str().parse::<i64>().ok()).unwrap_or(0);
    let days = if day.get(1).is_some_and(|sign| sign.as_str() == "-") { -days } else { days };
    today.checked_add(laravel::time::Span::new().days(days)).map_or_else(|_| String::new(), |d| d.to_string())
}

/// Uma aba como `ptah:config --tab=` e uma linha do editor a escrevem:
///
/// `late:label=Late:color=danger:where=due < {today};status IN open,partial`
///
/// O que nao se le fica como um filtro sem campo, para `problem` recusar: nunca uma aba com uma
/// condicao a menos.
pub(crate) fn parse(line: &str) -> Value {
    let mut parts = split_options(line, &OPTIONS);
    let key = parts.remove(0).trim().to_owned();
    let mut filters = Vec::new();
    let mut tab = Map::new();
    tab.insert("label".into(), json!(crate::config_cli::parsers::title(&key.replace(['_', '-'], " "))));
    tab.insert("key".into(), json!(key));
    for part in parts {
        let (name, value) = part.split_once('=').unwrap_or_default();
        if name != "where" {
            if value.trim().is_empty() {
                tab.remove(name);
            } else {
                tab.insert(name.into(), json!(value.trim()));
            }
            continue;
        }
        for condition in value.split(';').map(str::trim).filter(|c| !c.is_empty()) {
            filters.push(match CONDITION.captures(condition) {
                Some(m) => {
                    let op = m.get(2).or_else(|| m.get(3)).map_or_else(String::new, |o| o.as_str().to_uppercase());
                    let mut filter = json!({ "field": &m[1], "operator": op });
                    if !op.starts_with("IS ") {
                        filter["value"] = json!(m[4].trim());
                    }
                    filter
                }
                None => json!({ "field": "" }),
            });
        }
    }
    tab.insert("filters".into(), Value::Array(filters));
    Value::Object(tab)
}

pub(crate) fn line(tab: &Value) -> String {
    let mut line = text(tab.get("key"));
    for name in &OPTIONS[..3] {
        let value = text(tab.get(*name));
        if !value.is_empty() {
            line.push_str(&format!(":{name}={value}"));
        }
    }
    let conditions: Vec<String> = items(tab.get("filters"))
        .into_iter()
        .filter(|f| f.is_object())
        .map(|f| {
            let value = match f.get("value") {
                Some(Value::Array(list)) => list.iter().map(|v| text(Some(v))).collect::<Vec<_>>().join(","),
                other => text(other),
            };
            format!("{} {} {value}", text(f.get("field")), operator(f)).trim().to_owned()
        })
        .collect();
    format!("{line}:where={}", conditions.join(";"))
}

/// O que o editor mostra: uma aba por linha.
pub(crate) fn to_text(tabs: Option<&Value>) -> String {
    items(tabs).into_iter().filter(|t| t.is_object()).map(line).collect::<Vec<_>>().join("\n")
}

pub(crate) fn from_text(text: &str) -> Vec<Value> {
    text.split(['\r', '\n']).filter(|l| !l.trim().is_empty()).map(parse).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uma_linha_vai_e_volta() {
        let written = "late:label=Late: now:icon=bx bx-time:color=danger:where=due < {today};status NOT IN open,draft;paid = true;note IS NULL";
        let tab = parse(written);
        assert_eq!(problem(&tab), None);
        assert_eq!(tab["label"], "Late: now");
        assert_eq!(tab["filters"][1], json!({"field": "status", "operator": "NOT IN", "value": "open,draft"}));
        assert_eq!(tab["filters"][3], json!({"field": "note", "operator": "IS NULL"}));
        assert_eq!(line(&tab), written);
        assert_eq!(parse("in_progress:where=a=1")["label"], "In Progress");
        assert_eq!(from_text("a:where=x=1\r\n\r\n b:where=x=2 ").len(), 2);
        assert_eq!(to_text(Some(&json!([{"key": "a", "label": "A", "filters": [{"field": "s", "operator": "in", "value": ["x", true]}]}, 3]))), "a:label=A:where=s IN x,true");
    }

    #[test]
    fn o_que_nao_se_le_e_recusado() {
        for wrong in ["", "x", "x:where=", "x:where=status", "x:where=a=1;nonsense", "a b:where=a=1", "x:where=a LIKE b", "x:label=:where=a=1", "x:where=a IN ,"] {
            assert!(problem(&parse(wrong)).is_some(), "{wrong}");
        }
        assert_eq!(problem(&json!(1)).as_deref(), Some("it is not an object"));
        let tab = |filter: Value| json!({"key": "a", "label": "A", "filters": [filter]});
        assert_eq!(problem(&tab(json!({"field": "t.a", "value": 1}))).as_deref(), Some("a filter has no valid field"));
        assert_eq!(problem(&tab(json!({"field": "a", "value": false}))), None, "falso e um valor");
        assert_eq!(problem(&tab(json!({"field": "a"}))).as_deref(), Some("the filter of \"a\" has no value"));
        assert!(problem(&tab(json!({"field": "a", "operator": "LIKE", "value": 1}))).unwrap().starts_with("the operator of \"a\" is not one of =, !="));
    }

    #[test]
    fn valores_de_agora() {
        let on = |value: &str| resolve(value, "9", Date::constant(2026, 12, 28));
        assert_eq!(on("{today}"), "2026-12-28");
        assert_eq!(on("{today-30}"), "2026-11-28");
        assert_eq!(on("{today+7}"), "2027-01-04");
        assert_eq!(on("{user}"), "9");
        assert_eq!(on("{today-x}"), "{today-x}");
    }
}
