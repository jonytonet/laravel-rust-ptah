//! Os graficos sobre a listagem (`ListingCharts` do PHP), com as chaves dos widgets do dashboard:
//!
//! ```json
//! "charts": [
//!   {"key": "month", "type": "trend", "label": "Revenue", "aggregate": "sum", "field": "total",
//!    "format": "money", "date_field": "issued_at", "group": "month", "days": 365},
//!   {"key": "status", "type": "breakdown", "label": "By status", "group_by": "status"}
//! ]
//! ```
//!
//! Contam os registros da listagem. Uma barra escolhida e um filtro a mais dela e dos outros
//! graficos; o proprio grafico mantem todas as barras, para que outra possa ser escolhida.

use std::sync::LazyLock;

use laravel::db::{self, Condition, col};
use laravel::time::Span;
use laravel::time::civil::{Date, Time};
use regex::Regex;
use serde_json::{Map, Value, json};

use crate::catalog::is_plain;
use crate::filters;
use crate::lang::t;
use crate::listing_tabs;
use crate::php;
use crate::relations::{self, Hop};
use crate::render::php_string;

pub(crate) const TYPES: [&str; 2] = ["trend", "breakdown"];
/// Como cada tipo pode ser desenhado; o primeiro e o padrao.
const TREND_STYLES: [&str; 3] = ["bar", "line", "area"];
const BREAKDOWN_STYLES: [&str; 2] = ["bar", "donut"];
pub(crate) const STYLES: [&str; 4] = ["bar", "line", "area", "donut"];
pub(crate) const AGGREGATES: [&str; 3] = ["count", "sum", "avg"];
pub(crate) const GROUPS: [&str; 3] = ["day", "week", "month"];
pub(crate) const FORMATS: [&str; 3] = ["number", "money", "percent"];
pub(crate) const COLORS: [&str; 4] = ["primary", "success", "danger", "warn"];
/// As opcoes de uma linha, na ordem em que `line` as escreve.
const OPTIONS: [&str; 13] = ["type", "style", "label", "aggregate", "field", "format", "date_field", "group", "days", "group_by", "limit", "color", "labels"];

static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{1,40}$").expect("regex"));

static MOMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([0-9]{4})-([0-9]{2})-([0-9]{2})(?:[ T]([0-9]{2}:[0-9]{2})(:[0-9]{2})(?:\.([0-9]+))?(?:Z|[+-][0-9]{2}(?::?[0-9]{2})?)?)?$").expect("regex"));

/// Uma data, com ou sem hora, como cada banco a escreve: o valor que um filtro recebe e como uma
/// pessoa a le. Outro texto e os dois.
pub(crate) fn moment(text: &str) -> (String, String) {
    let Some(m) = MOMENT.captures(text) else { return (text.to_owned(), text.to_owned()) };
    let day = format!("{}/{}/{}", &m[3], &m[2], &m[1]);
    let Some(time) = m.get(4) else { return (text.to_owned(), day) };
    let fraction = m.get(6).map_or("", |f| f.as_str().trim_end_matches('0'));
    let dot = if fraction.is_empty() { "" } else { "." };
    (format!("{}-{}-{} {}{}{dot}{fraction}", &m[1], &m[2], &m[3], time.as_str(), &m[5]), format!("{day} {}", time.as_str()))
}

/// Um grafico que esta pessoa pode ver.
#[derive(Debug, Clone)]
pub struct ListingChart {
    pub key: String,
    /// A definicao do widget, com as colunas ja qualificadas e os nomes dos valores em `labels`.
    pub widget: Map<String, Value>,
    /// A coluna por que uma barra filtra (a data, ou o grupo) e o tipo dela.
    pub column: String,
    pub kind: String,
    /// Onde esta o grupo, quando e a coluna de um belongsTo.
    pub relation: Option<Hop>,
    pub cents: bool,
}

fn scalar(value: Option<&Value>) -> String {
    match value {
        Some(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) => php_string(v),
        _ => String::new(),
    }
}

/// Os nomes que o grafico da aos valores. Uma lista nomeia 0, 1, ...
pub(crate) fn labels(chart: &Value) -> Map<String, Value> {
    match chart.get("labels") {
        Some(Value::Object(map)) => map.iter().map(|(value, label)| (value.clone(), json!(scalar(Some(label))))).collect(),
        Some(Value::Array(list)) => list.iter().enumerate().map(|(i, label)| (i.to_string(), json!(scalar(Some(label))))).collect(),
        _ => Map::new(),
    }
}

/// Por que um grafico nao aparece, ou `None`.
pub(crate) fn problem(chart: &Value) -> Option<String> {
    if !chart.is_object() {
        return Some("it is not an object".into());
    }
    let given = |key: &str| chart.get(key).filter(|v| !v.is_null());
    let text = |key: &str| given(key).and_then(Value::as_str).unwrap_or_default();
    if !KEY.is_match(text("key")) {
        return Some(r#"the key takes letters, digits, "-" and "_""#.into());
    }
    if text("label").trim().is_empty() {
        return Some("it has no label".into());
    }
    if !TYPES.contains(&text("type")) {
        return Some(format!("the type is not one of {}", TYPES.join(", ")));
    }
    let known = if text("type") == "trend" { &TREND_STYLES[..] } else { &BREAKDOWN_STYLES };
    if given("style").is_some() && !known.contains(&text("style")) {
        return Some(format!("the style of a {} is not one of {}", text("type"), known.join(", ")));
    }
    if text("style") == "donut" && text("aggregate") == "avg" {
        return Some("a donut takes count or sum: averages do not add up to a whole".into());
    }
    for (name, known) in [("aggregate", &AGGREGATES[..]), ("group", &GROUPS), ("format", &FORMATS), ("color", &COLORS)] {
        if given(name).is_some() && !known.contains(&text(name)) {
            return Some(format!("the {name} is not one of {}", known.join(", ")));
        }
    }
    for (name, most) in [("days", 366), ("limit", 20)] {
        if given(name).is_some_and(|v| !php::value_is_numeric(v) || !(1.0..=f64::from(most)).contains(&php::float_of(v))) {
            return Some(format!("{name} goes from 1 to {most}"));
        }
    }
    if given("labels").is_some_and(|v| !v.is_object() && !v.is_array()) {
        return Some("labels is not an object".into());
    }
    if !matches!(text("aggregate"), "" | "count") && !is_plain(text("field")) {
        return Some(format!("{} needs a valid field", text("aggregate")));
    }
    if text("type") == "trend" {
        return (given("date_field").is_some() && !is_plain(text("date_field"))).then(|| "the date_field is not valid".into());
    }
    let parts: Vec<&str> = text("group_by").split('.').collect();
    (parts.len() > 2 || !parts.iter().all(|part| is_plain(part))).then(|| "a breakdown needs a valid group_by".into())
}

fn day(value: &str) -> Option<Date> {
    let text = value.strip_prefix('=')?;
    let date: Date = text.parse().ok()?;
    (date.to_string() == text).then_some(date)
}

impl ListingChart {
    pub fn is_trend(&self) -> bool {
        self.widget.get("type").and_then(Value::as_str) == Some("trend")
    }

    fn group(&self) -> &str {
        self.widget.get("group").and_then(Value::as_str).unwrap_or("day")
    }

    pub fn style(&self) -> &str {
        self.widget.get("style").and_then(Value::as_str).unwrap_or("bar")
    }

    pub fn schema(&self) -> Value {
        json!({ "key": self.key, "type": self.widget["type"], "style": self.style(), "label": self.widget["label"] })
    }

    /// `=valor`, ou `null` para os registros sem um.
    pub fn accepts(&self, value: &str) -> bool {
        if self.is_trend() { day(value).is_some() } else { value == "null" || value.starts_with('=') && value.len() <= 1000 }
    }

    /// Os registros de uma barra.
    pub fn condition(&self, table: &str, value: &str) -> Condition {
        if self.is_trend() {
            let Some(from) = day(value) else { return filters::never() };
            let step = match self.group() {
                "month" => Span::new().months(1),
                "week" => Span::new().days(7),
                _ => Span::new().days(1),
            };
            let to = from.checked_add(step).unwrap_or(from);
            let at = |d: Date| filters::temporal(&self.kind, d.to_datetime(Time::midnight()));
            return col(self.column.as_str()).ge(at(from)) & col(self.column.as_str()).lt(at(to));
        }
        let matches = |name: &str| match value.strip_prefix('=') {
            Some(raw) => filters::bind(&self.kind, raw).map_or_else(filters::never, |bound| col(name).eq(bound)),
            None => col(name).is_null(),
        };
        let Some(hop) = &self.relation else { return matches(&self.column) };
        // O registro da relacao, como a barra o conta: por um join.
        let exists = |inner: &dyn Fn(&str) -> Condition| relations::exists_through(std::slice::from_ref(hop), table, |alias| inner(&format!("{alias}.{}", self.column)));
        if value == "null" { !exists(&|name| col(name).is_not_null()) } else { exists(&matches) }
    }

    pub fn value_label(&self, value: &str) -> String {
        if self.is_trend() {
            let Some(d) = day(value) else { return String::new() };
            return if self.group() == "month" { format!("{:02}/{:04}", d.month(), d.year()) } else { format!("{:02}/{:02}", d.day(), d.month()) };
        }
        match value.strip_prefix('=') {
            None | Some("") => t("dashboard_no_value").to_owned(),
            Some(raw) => self.widget.get("labels").and_then(|l| l.get(raw)).map_or_else(|| moment(raw).1, |label| scalar(Some(label))),
        }
    }
}

/// A consulta com uma linha por registro: um JOIN pode trazer o mesmo mais de uma vez.
pub(crate) fn one_row_each(table: &str, query: db::Builder) -> db::Builder {
    let key = format!("{table}.id");
    db::table(table).filter(col(key.as_str()).is_in(query.unordered().select([key.as_str()])))
}

/// Um grafico como `ptah:config --chart=` e uma linha do editor o escrevem:
///
/// `month:type=trend:label=Revenue:aggregate=sum:field=total:format=money:group=month:days=365`
/// `status:type=breakdown:label=By status:group_by=status:labels=open=Open;paid=Paid`
pub(crate) fn parse(line: &str) -> Value {
    let mut parts = listing_tabs::split_options(line, &OPTIONS);
    let key = parts.remove(0).trim().to_owned();
    let mut chart = Map::new();
    chart.insert("label".into(), json!(crate::config_cli::parsers::title(&key.replace(['_', '-'], " "))));
    chart.insert("key".into(), json!(key));
    for part in parts {
        let (name, value) = part.split_once('=').unwrap_or_default();
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let digits = matches!(name, "days" | "limit") && value.len() < 10 && value.bytes().all(|b| b.is_ascii_digit());
        chart.insert(
            name.to_owned(),
            if digits {
                json!(value.parse::<i64>().unwrap_or(0))
            } else if name == "labels" {
                let pairs = value.split(';').filter_map(|pair| pair.split_once('=')).map(|(v, l)| (v.trim(), l.trim())).filter(|(v, l)| !v.is_empty() && !l.is_empty());
                Value::Object(pairs.map(|(v, l)| (v.to_owned(), json!(l))).collect())
            } else {
                json!(value)
            },
        );
    }
    Value::Object(chart)
}

pub(crate) fn line(chart: &Value) -> String {
    let mut line = scalar(chart.get("key"));
    for name in OPTIONS {
        let value = if name == "labels" {
            let mut pairs: Vec<(String, String)> = labels(chart).into_iter().map(|(v, l)| (v, scalar(Some(&l)))).collect();
            // As palavras, e depois 2 antes de 10.
            pairs.sort_by(|a, b| php::float(&a.0).total_cmp(&php::float(&b.0)).then_with(|| a.0.cmp(&b.0)));
            pairs.iter().map(|(v, l)| format!("{v}={l}")).collect::<Vec<_>>().join(";")
        } else {
            scalar(chart.get(name))
        };
        if !value.is_empty() {
            line.push_str(&format!(":{name}={value}"));
        }
    }
    line
}

/// O que o editor mostra: um grafico por linha.
pub(crate) fn to_text(charts: Option<&Value>) -> String {
    listing_tabs::items(charts).into_iter().filter(|c| c.is_object()).map(line).collect::<Vec<_>>().join("\n")
}

pub(crate) fn from_text(text: &str) -> Vec<Value> {
    text.split(['\r', '\n']).filter(|l| !l.trim().is_empty()).map(parse).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uma_linha_vai_e_volta() {
        let written = "month:type=trend:label=Revenue: total:aggregate=sum:field=total:format=money:date_field=paid_at:group=month:days=365:color=success";
        let chart = parse(written);
        assert_eq!(problem(&chart), None);
        assert_eq!(chart["label"], "Revenue: total");
        assert_eq!(chart["days"], 365);
        assert_eq!(line(&chart), written);
        let written = "by_status:type=breakdown:label=By Status:group_by=status:limit=3:labels=late=Late!;open=Open;2=Two;10=Ten";
        assert_eq!(line(&parse("by_status:type=breakdown:group_by=status:limit=3:labels=open=Open; 10=Ten;late=Late!;2=Two;x")), written);
        assert_eq!(labels(&json!({"labels": ["No", "Yes"]})), *json!({"0": "No", "1": "Yes"}).as_object().unwrap());
        let written = "a:type=breakdown:style=donut:label=A:aggregate=sum:field=total:group_by=status";
        assert_eq!((problem(&parse(written)), line(&parse(written))), (None, written.to_owned()));
        assert_eq!(from_text("a:type=trend\r\n\r\nb:type=trend").len(), 2);
    }

    #[test]
    fn o_que_nao_se_le_e_recusado() {
        for wrong in [
            "", "x", "x:type=pie:group_by=a", "x y:type=breakdown:group_by=a", "x:type=breakdown", "x:type=breakdown:group_by=a.b.c", "x:type=breakdown:group_by=a;b",
            "x:type=trend:aggregate=sum", "x:type=trend:aggregate=max:field=a", "x:type=trend:group=year", "x:type=trend:days=900", "x:type=trend:days=ten",
            "x:type=trend:date_field=a.b", "x:type=trend:format=hex", "x:type=trend:color=pink", "x:type=breakdown:group_by=a:limit=0",
            "x:type=trend:style=donut", "x:type=breakdown:group_by=a:style=line", "x:type=breakdown:group_by=a:style=donut:aggregate=avg:field=b",
        ] {
            assert!(problem(&parse(wrong)).is_some(), "{wrong}");
        }
        assert_eq!(problem(&json!(1)).as_deref(), Some("it is not an object"));
        assert_eq!(problem(&json!({"key": "a", "type": "trend", "label": "A", "days": "30", "format": null})), None);
        assert_eq!(problem(&json!({"key": "a", "type": "trend", "label": "A", "days": 400})).as_deref(), Some("days goes from 1 to 366"));
    }

    #[test]
    fn a_barra_de_um_periodo() {
        let chart = |kind: &str| ListingChart {
            key: "a".into(),
            widget: json!({"type": kind, "label": "A", "group": "month", "labels": {"1": "One"}}).as_object().cloned().unwrap(),
            column: "t.at".into(),
            kind: "date".into(),
            relation: None,
            cents: false,
        };
        let trend = chart("trend");
        assert!(trend.accepts("=2026-02-28"));
        for wrong in ["2026-02-01", "=2026-02-31", "=2026-2-1", "null", "="] {
            assert!(!trend.accepts(wrong), "{wrong}");
        }
        assert_eq!(trend.value_label("=2026-02-01"), "02/2026");
        let groups = chart("breakdown");
        assert!(groups.accepts("null") && groups.accepts("=") && !groups.accepts("open"));
        assert_eq!(groups.value_label("=1"), "One");
        assert_eq!(groups.value_label("=2"), "2");
        assert_eq!(groups.value_label("=2026-10-08 10:00:00"), "08/10/2026 10:00");
        assert_eq!(moment("2026-02-01"), ("2026-02-01".into(), "01/02/2026".into()));
        assert_eq!(moment("2026-02-01T10:00:00.500000+00:00"), ("2026-02-01 10:00:00.5".into(), "01/02/2026 10:00".into()));
        assert_eq!(moment("2026-02").1, "2026-02");
    }
}
