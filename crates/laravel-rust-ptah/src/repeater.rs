//! A coluna `colsTipo: repeater` (o `Repeater` do PHP 1.73.0): uma lista de linhas, cada uma com
//! os mesmos poucos campos, guardada como JSON numa coluna so.
//!
//! `colsRepeater` diz os campos, um por linha (ou separados por `;`):
//!
//! ```text
//! product=Product,required
//! qty=Quantity,number
//! unit=Unit,select(Box=box|Can=can)
//! ```

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::config::{Col, ScreenConfig};
use crate::lang::tr;
use crate::render::php_string;

const TYPES: [&str; 5] = ["text", "number", "date", "boolean", "select"];
/// O maximo de linhas sem `colsRepeaterMax`.
const MAX: usize = 100;
const EXCERPT: usize = 120;

#[allow(clippy::unwrap_used)]
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]{0,62}$").unwrap());
#[allow(clippy::unwrap_used)]
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^-?[0-9]+(\.[0-9]+)?$").unwrap());
#[allow(clippy::unwrap_used)]
static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)^([0-9]{4}-[0-9]{2}-[0-9]{2})(?:[T ].*)?$").unwrap());

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Field {
    pub name: String,
    pub label: String,
    pub kind: String,
    pub required: bool,
    pub options: Option<Vec<(String, String)>>,
}

pub(crate) fn is(c: &Col) -> bool {
    c.kind == "repeater"
}

/// Os campos de uma definicao. Um campo errado fica de fora, e o texto diz o que ha de errado com
/// o primeiro.
pub(crate) fn parse(definition: Option<&Value>) -> (Vec<Field>, Option<String>) {
    let mut fields: Vec<Field> = Vec::new();
    let mut problem = None;
    for line in definition.and_then(Value::as_str).unwrap_or_default().split([';', '\r', '\n']) {
        if line.trim().is_empty() {
            continue;
        }
        let parts = split_parts(line);
        let (name, label) = parts[0].split_once('=').unwrap_or((parts[0], ""));
        let (name, label) = (name.trim(), label.trim());
        let mut wrong = None;
        if !NAME.is_match(name) {
            wrong = Some(format!("\"{name}\" is not a valid name"));
        } else if fields.iter().any(|f| f.name == name) {
            wrong = Some(format!("\"{name}\" is repeated"));
        }
        let mut field = Field {
            name: name.to_owned(),
            label: if label.is_empty() { crate::php::ucfirst(&name.replace('_', " ")) } else { label.to_owned() },
            kind: "text".to_owned(),
            required: false,
            options: None,
        };
        for part in &parts[1..] {
            if *part == "required" {
                field.required = true;
            } else if TYPES.contains(part) {
                field.kind = (*part).to_owned();
            } else if let Some(items) = part.strip_prefix("select(").and_then(|p| p.strip_suffix(')')) {
                field.kind = "select".to_owned();
                field.options = Some(options(items)).filter(|o| !o.is_empty());
            } else {
                wrong = wrong.or_else(|| Some(format!("\"{part}\" of \"{name}\" is not known")));
            }
        }
        if field.kind == "select" && field.options.is_none() {
            wrong = wrong.or_else(|| Some(format!("\"{name}\" needs its options, such as select(Box=box|Can=can)")));
        }
        match wrong {
            None => fields.push(field),
            Some(text) => problem = problem.or(Some(text)),
        }
    }
    (fields, problem)
}

/// Separa nas virgulas; a que esta dentro de `select(...)` nao conta.
fn split_parts(line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, _) in line.match_indices(',') {
        let inside = line[i + 1..].find(['(', ')']).is_some_and(|at| line[i + 1 + at..].starts_with(')'));
        if !inside {
            parts.push(line[start..i].trim());
            start = i + 1;
        }
    }
    parts.push(line[start..].trim());
    parts
}

fn options(items: &str) -> Vec<(String, String)> {
    items
        .split('|')
        .filter(|item| !item.trim().is_empty())
        .map(|item| {
            let (label, value) = item.split_once('=').unwrap_or((item, item));
            (label.trim().to_owned(), value.trim().to_owned())
        })
        .collect()
}

fn describe(c: &Col) -> (Vec<Field>, usize, usize) {
    let limit = |key: &str, fallback: usize| {
        let text = c.text(key);
        let valid = !text.is_empty() && text.len() < 7 && text.bytes().all(|b| b.is_ascii_digit());
        text.parse::<usize>().ok().filter(|n| valid && *n > 0).unwrap_or(fallback)
    };
    (parse(c.get("colsRepeater")).0, limit("colsRepeaterMin", 0), limit("colsRepeaterMax", MAX))
}

/// O que um cliente precisa para desenhar o campo.
pub(crate) fn schema(c: &Col) -> Value {
    let (fields, min, max) = describe(c);
    let fields: Vec<Value> = fields
        .into_iter()
        .map(|f| {
            let options = f.options.map(|o| o.into_iter().map(|(label, value)| json!({ "label": label, "value": value })).collect::<Vec<_>>());
            json!({ "name": f.name, "label": f.label, "type": f.kind, "required": f.required, "options": options })
        })
        .collect();
    json!({ "fields": fields, "min": min, "max": max })
}

/// As linhas de um valor guardado ou enviado, so com os campos conhecidos, cada um no seu tipo.
/// Uma linha vazia fica de fora. O valor que nao serve para o tipo fica como veio, e `problem` diz.
pub(crate) fn rows(c: &Col, value: &Value) -> Vec<Value> {
    let decoded = value.as_str().and_then(|text| serde_json::from_str::<Value>(text).ok());
    let Some(list) = decoded.as_ref().unwrap_or(value).as_array() else { return Vec::new() };
    let fields = parse(c.get("colsRepeater")).0;
    list.iter()
        .filter_map(|given| {
            let row: Map<String, Value> = fields.iter().map(|f| (f.name.clone(), cell(f, given.get(&f.name).unwrap_or(&Value::Null)))).collect();
            let empty = row.values().all(|v| v.is_null() || *v == Value::Bool(false));
            (!empty).then_some(Value::Object(row))
        })
        .collect()
}

fn cell(field: &Field, value: &Value) -> Value {
    let text = match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(_) => php_string(value),
        Value::Bool(on) => if *on { "1" } else { "0" }.to_owned(),
        _ => String::new(),
    };
    if field.kind == "boolean" {
        return Value::Bool(text == "1" || text == "true");
    }
    if text.is_empty() {
        return Value::Null;
    }
    if field.kind == "number" {
        // Mais de 15 digitos nao sobrevivem a um numero JSON.
        let number = crate::coerce::decimal_text(&text);
        if NUMBER.is_match(&number) && number.bytes().filter(u8::is_ascii_digit).count() <= 15 {
            let short = if number.contains('.') { number.trim_end_matches('0').trim_end_matches('.') } else { &number };
            return short.parse::<i64>().map(Value::from).or_else(|_| short.parse::<f64>().map(Value::from)).unwrap_or(Value::Null);
        }
    }
    if field.kind == "date"
        && let Some(day) = DATE.captures(&text).map(|found| found[1].to_owned()).filter(|day| is_day(day))
    {
        return Value::String(day);
    }
    Value::String(text)
}

fn is_day(text: &str) -> bool {
    text.len() == 10 && text.parse::<laravel::time::civil::Date>().is_ok()
}

/// Por que estas linhas nao podem ser gravadas.
pub(crate) fn problem(c: &Col, rows: &[Value]) -> Option<String> {
    let (fields, min, max) = describe(c);
    if rows.is_empty() {
        return c.required.then(|| tr("validation_required", &[("label", &c.label)]));
    }
    if rows.len() < min {
        return Some(tr("repeater_min", &[("label", &c.label), ("n", &min.to_string())]));
    }
    if rows.len() > max {
        return Some(tr("repeater_max", &[("label", &c.label), ("n", &max.to_string())]));
    }
    for (i, row) in rows.iter().enumerate() {
        for f in &fields {
            let value = row.get(&f.name).unwrap_or(&Value::Null);
            let text = value.as_str();
            let key = match f.kind.as_str() {
                _ if value.is_null() => f.required.then_some("validation_required"),
                "number" if text.is_some() => Some("validation_numeric"),
                "date" if !text.is_some_and(is_day) => Some("validation_date_invalid"),
                "select" if !f.options.iter().flatten().any(|(_, v)| text == Some(v.as_str())) => Some("sd_value_not_allowed"),
                _ => None,
            };
            if let Some(key) = key {
                return Some(tr("repeater_line", &[("line", &(i + 1).to_string()), ("message", &tr(key, &[("label", &f.label)]))]));
            }
        }
    }
    None
}

/// As linhas num texto so, para a celula, a exportacao e o historico:
/// `Cable, 3, Box; Fuse, 2, Can`. Um booleano mostra o rotulo quando esta ligado.
pub(crate) fn text(c: &Col, value: &Value) -> String {
    let fields = parse(c.get("colsRepeater")).0;
    let line = |row: &Value| {
        let shown: Vec<String> = fields
            .iter()
            .filter_map(|f| match row.get(&f.name)? {
                Value::Null | Value::Bool(false) => None,
                Value::Bool(true) => Some(f.label.clone()),
                Value::String(text) if f.kind == "select" => {
                    Some(f.options.iter().flatten().find(|(_, v)| v == text).map_or_else(|| text.clone(), |(label, _)| label.clone()))
                }
                Value::String(text) if f.kind == "date" && is_day(text) => Some(format!("{}/{}/{}", &text[8..], &text[5..7], &text[..4])),
                other => Some(php_string(other)),
            })
            .collect();
        shown.join(", ")
    };
    rows(c, value).iter().map(line).collect::<Vec<_>>().join("; ")
}

/// O comeco do texto, para uma celula.
pub(crate) fn excerpt(text: &str) -> String {
    if text.chars().count() <= EXCERPT {
        return text.to_owned();
    }
    let start: String = text.chars().take(EXCERPT).collect();
    format!("{}…", start.trim_end_matches(' '))
}

/// Le de novo as listas de um formulario, ao abrir e ao gravar. Num registro novo, null e um campo
/// que ninguem preencheu.
pub(crate) fn tidy(cfg: &ScreenConfig, data: &mut Map<String, Value>, known: bool) {
    for c in cfg.form().filter(|c| is(c)) {
        if let Some(value) = data.get_mut(&c.field)
            && (known || !value.is_null())
        {
            *value = Value::Array(rows(c, value));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIELDS: &str = "product=Product,required\nqty=Quantity,number; unit=Unit,select(Box=box|can)\nday,date; ok=Checked,boolean";

    fn column(extra: Value) -> Col {
        let mut raw = json!({ "colsNomeFisico": "parts", "colsNomeLogico": "Parts", "colsTipo": "repeater", "colsRepeater": FIELDS });
        raw.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let screen = crate::Screen::new("t", "t");
        let columns = [("parts".to_owned(), "jsonb".to_owned(), "YES".to_owned())];
        crate::config::build(&screen, &columns, json!({ "cols": [raw] })).cols[0].clone()
    }

    #[test]
    fn a_definicao_e_um_campo_por_linha() {
        let (fields, problem) = parse(Some(&json!(FIELDS)));
        assert_eq!(problem, None);
        let short: Vec<_> = fields.iter().map(|f| (f.name.as_str(), f.label.as_str(), f.kind.as_str(), f.required)).collect();
        assert_eq!(short, [
            ("product", "Product", "text", true), ("qty", "Quantity", "number", false), ("unit", "Unit", "select", false), ("day", "Day", "date", false),
            ("ok", "Checked", "boolean", false),
        ]);
        assert_eq!(fields[2].options, Some(vec![("Box".into(), "box".into()), ("can".into(), "can".into())]));
        for (bad, says) in [
            ("1a", "not a valid name"), ("a;a", "is repeated"), ("a,money", "\"money\" of \"a\" is not known"), ("a,select", "needs its options"),
            ("a,select()", "needs its options"),
        ] {
            assert!(parse(Some(&json!(bad))).1.unwrap().contains(says), "{bad}");
        }
        assert_eq!(parse(Some(&json!("ok;1a"))).0.len(), 1, "um campo errado fica de fora");
    }

    /// Os mesmos pares rodam nos portes em PHP e Go.
    #[test]
    fn as_linhas_sao_lidas_com_os_tipos() {
        let c = column(json!({}));
        assert!(!c.sortable && !c.filterable);
        let row = |cells: Value| {
            let mut all = json!({ "product": null, "qty": null, "unit": null, "day": null, "ok": false });
            all.as_object_mut().unwrap().extend(cells.as_object().unwrap().clone());
            all
        };
        for (given, want) in [
            (json!(null), vec![]), (json!({ "product": "A" }), vec![]), (json!("[{"), vec![]),
            (json!("[{\"product\":\" A \"}]"), vec![row(json!({ "product": "A" }))]),
            (
                json!([{ "qty": "1.234,50" }, { "qty": 3.0 }, { "qty": "007" }, { "qty": "-0.5" }, { "qty": "x" }, { "qty": "1234567890123456" }]),
                vec![
                    row(json!({ "qty": 1234.5 })), row(json!({ "qty": 3 })), row(json!({ "qty": 7 })), row(json!({ "qty": -0.5 })), row(json!({ "qty": "x" })),
                    row(json!({ "qty": "1234567890123456" })),
                ],
            ),
            (
                json!([{ "day": "2026-02-28T10:00" }, { "day": "2026-02-30" }, { "day": "28/02/2026" }]),
                vec![row(json!({ "day": "2026-02-28" })), row(json!({ "day": "2026-02-30" })), row(json!({ "day": "28/02/2026" }))],
            ),
            (json!([{ "ok": "true" }, { "ok": 1 }, { "ok": "0" }, { "ok": false }]), vec![row(json!({ "ok": true })), row(json!({ "ok": true }))]),
            (json!([[], "x", null, { "admin": 1 }, { "product": " " }, { "product": ["a"] }]), vec![]),
        ] {
            assert_eq!(rows(&c, &given), want, "{given}");
        }
        let shown = json!([{ "product": "A", "qty": 1.50, "unit": "box", "day": "2026-01-31", "ok": true }, { "product": "B" }]);
        assert_eq!(text(&c, &shown), "A, 1.5, Box, 31/01/2026, Checked; B");
        assert_eq!(excerpt(&"é".repeat(121)), format!("{}…", "é".repeat(120)));
    }

    #[test]
    fn o_primeiro_problema_e_dito() {
        let ok = json!({ "product": "A", "qty": 1, "unit": "box", "day": "2026-01-31" });
        let key = |rows: Value, extra: Value| {
            let c = column(extra);
            problem(&c, &super::rows(&c, &rows))
        };
        let line = |n: &str, message: String| Some(tr("repeater_line", &[("line", n), ("message", &message)]));
        assert_eq!(key(json!([ok]), json!({})), None);
        assert_eq!(key(json!([]), json!({ "colsRepeaterMin": 2 })), None);
        assert_eq!(key(json!([]), json!({ "colsRequired": true })), Some(tr("validation_required", &[("label", "Parts")])));
        assert_eq!(key(json!([ok]), json!({ "colsRepeaterMin": "2" })), Some(tr("repeater_min", &[("label", "Parts"), ("n", "2")])));
        assert_eq!(key(json!([ok, ok]), json!({ "colsRepeaterMax": 1 })), Some(tr("repeater_max", &[("label", "Parts"), ("n", "1")])));
        assert_eq!(key(json!([ok, { "qty": 1 }]), json!({})), line("2", tr("validation_required", &[("label", "Product")])));
        assert_eq!(key(json!([{ "product": "A", "qty": "x" }]), json!({})), line("1", tr("validation_numeric", &[("label", "Quantity")])));
        assert_eq!(key(json!([{ "product": "A", "day": "2026-02-30" }]), json!({})), line("1", tr("validation_date_invalid", &[("label", "Day")])));
        assert_eq!(key(json!([{ "product": "A", "unit": "bag" }]), json!({})), line("1", tr("sd_value_not_allowed", &[])));
    }
}
