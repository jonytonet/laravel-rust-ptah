//! Os filtros da listagem: o FilterDTO, o FilterService e as estrategias do
//! ptah PHP (Text, Numeric, Date, Relation, Array), a mesma regra de cada
//! operador, virando condicoes do query builder do Laravel for Rust.
//!
//! Diferencas conscientes (todas para o lado seguro):
//! - o valor vai no tipo da coluna (o PostgreSQL recusa texto num inteiro);
//!   um valor que nao serve para a coluna (uma data invalida) nao casa nenhuma
//!   linha, em vez da consulta derrubar a listagem;
//! - `LIKE` usa o `ilike` do builder, que escapa `%` e `_` do que foi digitado
//!   (no PHP eles valiam como curinga);
//! - um operador fora da lista vira `=`.

use std::str::FromStr;

use laravel::db::{self, Condition, Expr, col};
use laravel::numeric::Decimal;
use laravel::time::civil::{Date, DateTime, Time};
use serde_json::{Map, Value};

use crate::catalog::{Catalog, is_safe};
use crate::config::{Col, scalar_text};
use crate::php;
use crate::relations;

/// Onde o filtro olha.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// Uma coluna da tela (`status`) ou qualificada de um JOIN (`suppliers.name`).
    Column(String),
    /// `whereHas(path)`: a coluna do fim do caminho.
    Through { path: String, column: String },
    /// Varios lugares para um valor, em OU (`colsRelacaoBusca` com mais de um alvo).
    AnyOf(Vec<(Option<String>, String)>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    Date,
    DateTime,
    Relation,
    Array,
}

/// Um filtro (o FilterDTO).
#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    pub target: Target,
    pub value: Value,
    pub op: String,
    pub kind: Kind,
    /// `options['logic'] = 'OR'`: entra no grupo OU.
    pub or: bool,
    /// Coluna de texto: "vazio" tambem e `''`.
    pub blank: bool,
    /// `aggregate` de um customFilter por relacao (sum, count, avg, min, max).
    pub aggregate: Option<String>,
    /// Compara em minusculas em vez de com `ilike` (a busca global, ver `search_filters`).
    pub fold: bool,
}

impl Filter {
    pub fn new(target: Target, value: Value, op: &str, kind: Kind) -> Self {
        Self { target, value, op: op.to_owned(), kind, or: false, blank: false, aggregate: None, fold: false }
    }

    pub fn or(mut self, or: bool) -> Self {
        self.or = or;
        self
    }

    /// `FilterDTO::isValid`.
    fn is_valid(&self) -> bool {
        if matches!(&self.target, Target::Column(c) if c.is_empty()) {
            return false;
        }
        if is_null_op(&self.op) {
            return true;
        }
        !empty_value(&self.value)
    }
}

pub const NULL_OPERATORS: [&str; 4] = ["IS NULL", "IS NOT NULL", "NULL", "NOT NULL"];

/// IS NULL / IS NOT NULL: filtram pela coluna, sem valor.
pub fn is_null_op(op: &str) -> bool {
    NULL_OPERATORS.contains(&op.trim().to_uppercase().as_str())
}

pub fn empty_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        _ => false,
    }
}

/// `FilterDTO::inferType` (o nome e o valor decidem).
pub fn infer_kind(field: &str, value: &Value) -> Kind {
    if value.is_array() {
        return Kind::Array;
    }
    if field.contains("_at") || field.contains("_date") {
        return Kind::Date;
    }
    if field.ends_with("_id") {
        return Kind::Relation;
    }
    if value.is_boolean() {
        return Kind::Text;
    }
    if php::value_is_numeric(value) && !field.contains("name") && !field.contains("description") {
        return Kind::Number;
    }
    Kind::Text
}

/// O nome de tipo do FilterDTO (`type` de um customFilter, `colsFilterType`).
pub fn kind_named(name: &str) -> Kind {
    match name {
        "number" | "numeric" => Kind::Number,
        "date" => Kind::Date,
        "datetime" | "timestamp" => Kind::DateTime,
        "relation" => Kind::Relation,
        "array" => Kind::Array,
        _ => Kind::Text,
    }
}

// ── Onde e como a consulta e montada ────────────────────────────────────────

/// O que as condicoes precisam saber da tela.
pub struct Ctx<'a> {
    pub table: &'a str,
    pub catalog: &'a mut Catalog,
    /// A chave `relations` da config (opcional).
    pub relations: Option<&'a Value>,
    /// As tabelas dos `joins` da config (validas para `tabela.coluna`).
    pub joined: &'a [String],
}

impl Ctx<'_> {
    /// Uma coluna que pode virar identificador: (nome qualificado, tipo no banco).
    pub async fn column(&mut self, name: &str) -> laravel::Result<Option<(String, String)>> {
        if !is_safe(name) {
            return Ok(None);
        }
        let (table, column) = match name.split_once('.') {
            Some((t, c)) if t == self.table || self.joined.iter().any(|j| j == t) => (t.to_owned(), c.to_owned()),
            Some(_) => return Ok(None),
            None => (self.table.to_owned(), name.to_owned()),
        };
        Ok(self.catalog.column_type(&table, &column).await?.map(|kind| (format!("{table}.{column}"), kind)))
    }

    pub async fn path(&mut self, path: &str) -> laravel::Result<Option<Vec<relations::Hop>>> {
        let table = self.table.to_owned();
        relations::resolve(self.catalog, &table, path, self.relations).await
    }
}

/// `FilterService::applyFilters`: os filtros E, e os de logica OU num grupo so.
pub async fn conditions(ctx: &mut Ctx<'_>, filters: &[Filter]) -> laravel::Result<Vec<Condition>> {
    let mut and = Vec::new();
    let mut or = Vec::new();
    for filter in filters.iter().filter(|f| f.is_valid()) {
        let Some(condition) = condition(ctx, filter).await? else { continue };
        if filter.or { or.push(condition) } else { and.push(condition) }
    }
    if !or.is_empty() {
        and.push(db::any(or));
    }
    Ok(and)
}

/// Um filtro como condicao (`FilterService::applyFilter`). None: o filtro nao se aplica.
pub async fn condition(ctx: &mut Ctx<'_>, filter: &Filter) -> laravel::Result<Option<Condition>> {
    let op = filter.op.trim().to_uppercase();

    if let Target::AnyOf(targets) = &filter.target {
        let mut parts = Vec::new();
        for (path, column) in targets {
            let mut part = match path {
                Some(p) => Filter::new(Target::Through { path: p.clone(), column: column.clone() }, filter.value.clone(), &filter.op, Kind::Relation),
                None => Filter::new(Target::Column(column.clone()), filter.value.clone(), &filter.op, Kind::Text),
            };
            part.fold = filter.fold;
            if let Some(c) = Box::pin(condition(ctx, &part)).await? {
                parts.push(c);
            }
        }
        return Ok((!parts.is_empty()).then(|| db::any(parts)));
    }

    if let Target::Through { path, column } = &filter.target {
        let Some(hops) = ctx.path(path).await? else { return Ok(None) };
        let last = hops.last().map(|h| h.table.clone()).unwrap_or_default();
        if let Some(function) = filter.aggregate.as_deref().map(str::to_lowercase) {
            if empty_value(&filter.value) || !crate::catalog::is_plain(column) || !ctx.catalog.has_column(&last, column).await? {
                return Ok(None);
            }
            let Some(sub) = relations::aggregate_through(&hops, ctx.table, &function, column) else { return Ok(None) };
            let op = relation_op(&filter.op);
            return Ok(Some(compare(db::expr(sub), &op, decimal(php::float_of(&filter.value)))));
        }
        if !crate::catalog::is_plain(column) {
            return Ok(None);
        }
        let Some(kind) = ctx.catalog.column_type(&last, column).await? else { return Ok(None) };
        if empty_value(&filter.value) {
            return Ok(None);
        }
        let op = relation_op(&filter.op);
        let value = filter.value.clone();
        let column = column.clone();
        let mut inner = None;
        let built = relations::exists_through(&hops, ctx.table, |alias| {
            let expr = col(format!("{alias}.{column}"));
            let made = through_condition(expr, &kind, &op, &value);
            let c = made.clone().unwrap_or_else(never);
            inner = made;
            c
        });
        return Ok(inner.map(|_| built));
    }

    let Target::Column(name) = &filter.target else { return Ok(None) };
    let Some((qualified, kind)) = ctx.column(name).await? else { return Ok(None) };
    let expr = col(&qualified);

    // NULL: para qualquer tipo, antes de qualquer estrategia.
    if matches!(op.as_str(), "IS NOT NULL" | "NOT NULL") {
        return Ok(Some(if filter.blank { expr.clone().is_not_null() & expr.ne("") } else { expr.is_not_null() }));
    }
    if matches!(op.as_str(), "IS NULL" | "NULL") {
        return Ok(Some(if filter.blank { expr.clone().is_null() | expr.eq("") } else { expr.is_null() }));
    }

    if filter.fold {
        return Ok(Some(contains_folded(&qualified, &scalar_text(&filter.value))));
    }

    Ok(match filter.kind {
        Kind::Text => text_condition(expr, &kind, &filter.op, &filter.value),
        Kind::Number => number_condition(expr, &kind, &filter.op, &filter.value),
        Kind::Date => date_condition(expr, &kind, &filter.op, &filter.value, false),
        Kind::DateTime => date_condition(expr, &kind, &filter.op, &filter.value, true),
        Kind::Array => array_condition(expr, &kind, &filter.op, &filter.value),
        Kind::Relation => relation_condition(expr, &kind, &filter.op, &filter.value),
    })
}

/// `coluna contem texto` sem diferenciar maiusculas, com `lower()` e `like`: ler a tabela
/// inteira assim custa um terco menos que com `ilike`. `qualified` vem do catalogo.
fn contains_folded(qualified: &str, text: &str) -> Condition {
    let name = qualified.split('.').map(|part| format!("\"{}\"", part.replace('"', "\"\""))).collect::<Vec<_>>().join(".");
    let mut pattern = String::from("%");
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    if crate::dialect::mysql() {
        // A collation do MySQL ja nao diferencia maiusculas.
        return col(qualified).like(pattern);
    }
    db::expr(db::raw!(db::AssertSqlSafe(format!("lower({name}::text)")))).like_case_sensitive(db::raw!("lower({pattern})"))
}

/// Nenhuma linha (um valor que nao serve para a coluna).
pub fn never() -> Condition {
    db::any(Vec::<Condition>::new())
}

// ── Estrategias ─────────────────────────────────────────────────────────────

/// TextFilterStrategy.
pub fn text_condition(expr: Expr, kind: &str, op: &str, value: &Value) -> Option<Condition> {
    if empty_value(value) {
        return None;
    }
    let up = op.trim().to_uppercase();
    if let Value::Array(items) = value {
        return match up.as_str() {
            "IN" => Some(list(expr, kind, items, false)),
            "NOT IN" => Some(list(expr, kind, items, true)),
            _ => None,
        };
    }
    let text = scalar_text(value);
    Some(match up.as_str() {
        "LIKE" => expr.contains(&text),
        "LIKE_START" => expr.starts_with(&text),
        "LIKE_END" => expr.ends_with(&text),
        "NOT LIKE" => !expr.contains(&text),
        "NOT_LIKE_START" => !expr.starts_with(&text),
        "NOT_LIKE_END" => !expr.ends_with(&text),
        "IS NULL" => expr.is_null(),
        "IS NOT NULL" => expr.is_not_null(),
        _ => match bind(kind, &text) {
            Some(v) => compare(expr, op, v),
            None => never(),
        },
    })
}

/// NumericFilterStrategy: o valor e `(float)` do PHP; um par `[de, ate]` e BETWEEN.
pub fn number_condition(expr: Expr, kind: &str, op: &str, value: &Value) -> Option<Condition> {
    if empty_value(value) {
        return None;
    }
    // Um par com chaves (`{from, to}`) vale pela ordem, o `array_values` do PHP (1.67.6).
    let pair;
    let value = match value {
        Value::Object(o) => {
            pair = Value::Array(o.values().cloned().collect());
            &pair
        }
        other => other,
    };
    let up = op.trim().to_uppercase();
    if let Value::Array(items) = value {
        if items.len() == 2 {
            let (from, to) = (scalar_text(&items[0]), scalar_text(&items[1]));
            if from.is_empty() && to.is_empty() {
                return None;
            }
            // Um lado que nao e numero nao casa nada (NumericFilterStrategy::number do PHP 1.67.6).
            let (low, high) = (typed_number(&from), typed_number(&to));
            if (!from.is_empty() && low.is_none()) || (!to.is_empty() && high.is_none()) {
                return Some(never());
            }
            let f = |n: Option<f64>| number_value(kind, n.unwrap_or_default());
            return Some(match (from.is_empty(), to.is_empty()) {
                (false, false) => expr.between(f(low), f(high)),
                (false, true) => expr.ge(f(low)),
                _ => expr.le(f(high)),
            });
        }
        return match up.as_str() {
            "IN" => Some(list(expr, kind, items, false)),
            "NOT IN" => Some(list(expr, kind, items, true)),
            _ => Some(compare(expr, op, number_value(kind, 0.0))),
        };
    }
    let text = scalar_text(value);
    let number = |t: &str| typed_number(t).map(|n| number_value(kind, n));
    Some(match up.as_str() {
        "BETWEEN" => match text.split_once(',').map(|(a, b)| (number(a), number(b))) {
            Some((Some(a), Some(b))) => expr.between(a, b),
            _ => number(&text).map_or_else(never, |n| expr.eq(n)),
        },
        "IS NULL" => expr.is_null(),
        "IS NOT NULL" => expr.is_not_null(),
        "LIKE" => expr.contains(php::float_text(php::float(&text))),
        "NOT LIKE" => !expr.contains(php::float_text(php::float(&text))),
        _ => number(&text).map_or_else(never, |n| compare(expr, op, n)),
    })
}

/// Um numero digitado (NumericFilterStrategy::number do PHP 1.67.6): "1.234,56" e "4,5" do jeito
/// brasileiro, "1234.56", ou None quando nao e numero.
pub fn typed_number(text: &str) -> Option<f64> {
    let t = text.trim();
    let t = if t.contains(',') { t.replace('.', "").replace(',', ".") } else { t.to_owned() };
    if t.is_empty() || !php::is_numeric(&t) {
        return None;
    }
    t.parse::<f64>().ok().or_else(|| Some(php::float(&t)))
}

/// DateFilterStrategy (`datetime`: compara o instante; `date`: compara a data).
pub fn date_condition(expr: Expr, kind: &str, op: &str, value: &Value, datetime: bool) -> Option<Condition> {
    if empty_value(value) {
        return None;
    }
    let up = op.trim().to_uppercase();
    if let Value::Array(items) = value {
        let from = items.first().map(scalar_text).unwrap_or_default();
        let to = items.get(1).map(scalar_text).unwrap_or_default();
        let truthy = |s: &str| !s.is_empty() && s != "0";
        if !truthy(&from) && !truthy(&to) {
            return None;
        }
        // Um dia so (de = ate): a data, que casa em todo banco.
        if truthy(&from) && from == to && from.len() == 10 {
            return Some(match php::parse_date(&from) {
                Some(d) => expr.date().eq(d),
                None => never(),
            });
        }
        return Some(range(expr, kind, truthy(&from).then_some(from.as_str()), truthy(&to).then_some(to.as_str())));
    }
    let text = scalar_text(value);
    if up == "BETWEEN" {
        if let Some((a, b)) = text.split_once(',') {
            let (a, b) = (a.trim(), b.trim());
            return Some(range(expr, kind, (!a.is_empty()).then_some(a), (!b.is_empty()).then_some(b)));
        }
        return Some(match php::parse_date(&text) {
            Some(d) => expr.date().eq(d),
            None => never(),
        });
    }
    if up == "IS NULL" {
        return Some(expr.is_null());
    }
    if up == "IS NOT NULL" {
        return Some(expr.is_not_null());
    }
    if datetime {
        if let Some(dt) = php::parse_datetime(&text) {
            return Some(compare(expr, op, temporal(kind, dt)));
        }
    }
    Some(match php::parse_date(&text) {
        Some(d) => compare(expr.date(), op, db::Value::Date(Some(d))),
        None => never(),
    })
}

/// `applyRange`: do inicio do dia de `from` ao fim do dia de `to`.
fn range(expr: Expr, kind: &str, from: Option<&str>, to: Option<&str>) -> Condition {
    let start = from.map(|f| php::parse_date(f).map(|d| d.to_datetime(Time::midnight())));
    let end = to.map(|t| php::parse_date(t).map(|d| d.to_datetime(end_of_day())));
    // Um limite que nao e data: o PHP compara o texto cru; numa coluna de data isso nao casa.
    let raw = |s: &str| db::Value::Text(Some(s.to_owned().into()));
    let textual = !is_temporal(kind);
    match (start, end) {
        (Some(Some(s)), Some(Some(e))) => expr.between(temporal(kind, s), temporal(kind, e)),
        (Some(Some(s)), None) => expr.ge(temporal(kind, s)),
        (None, Some(Some(e))) => expr.le(temporal(kind, e)),
        (Some(None), Some(_)) | (Some(_), Some(None)) if textual => expr.between(raw(from.unwrap_or_default()), raw(to.unwrap_or_default())),
        (Some(None), None) if textual => expr.ge(raw(from.unwrap_or_default())),
        (None, Some(None)) if textual => expr.le(raw(to.unwrap_or_default())),
        _ => never(),
    }
}

/// ArrayFilterStrategy: uma lista (ou um CSV) com IN / NOT IN.
pub fn array_condition(expr: Expr, kind: &str, op: &str, value: &Value) -> Option<Condition> {
    let items: Vec<Value> = match value {
        Value::String(s) => s.split(',').map(str::trim).filter(|v| !v.is_empty()).map(|v| Value::String(v.to_owned())).collect(),
        Value::Array(a) => a.clone(),
        Value::Null => return None,
        other => vec![other.clone()],
    };
    if items.is_empty() {
        return None;
    }
    Some(list(expr, kind, &items, op.trim().eq_ignore_ascii_case("NOT IN")))
}

/// RelationFilterStrategy sem `whereHas`: `where(coluna, op, valor)` com os operadores da lista.
pub fn relation_condition(expr: Expr, kind: &str, op: &str, value: &Value) -> Option<Condition> {
    if empty_value(value) {
        return None;
    }
    let op = relation_op(op);
    match (op.as_str(), value) {
        ("IN", Value::Array(items)) => Some(list(expr, kind, items, false)),
        ("NOT IN", Value::Array(items)) => Some(list(expr, kind, items, true)),
        ("LIKE", v) => Some(expr.like(scalar_text(v))),
        ("NOT LIKE", v) => Some(!expr.like(scalar_text(v))),
        (_, Value::Array(_)) => None,
        (_, v) => Some(match bind(kind, &scalar_text(v)) {
            Some(b) => compare(expr, &op, b),
            None => never(),
        }),
    }
}

/// Dentro do `whereHas`: LIKE em minusculas, IN, ou a comparacao.
fn through_condition(expr: Expr, kind: &str, op: &str, value: &Value) -> Option<Condition> {
    match op {
        "IN" | "NOT IN" => {
            let items = match value {
                Value::Array(a) => a.clone(),
                other => vec![other.clone()],
            };
            Some(list(expr, kind, &items, op == "NOT IN"))
        }
        _ => {
            let scalar = match value {
                Value::Array(a) => a.first().cloned().unwrap_or(Value::String(String::new())),
                other => other.clone(),
            };
            let text = scalar_text(&scalar);
            Some(match op {
                "LIKE" => expr.contains(&text),
                "NOT LIKE" => !expr.contains(&text),
                _ => match bind(kind, &text) {
                    Some(v) => compare(expr, op, v),
                    None => never(),
                },
            })
        }
    }
}

/// Os operadores da RelationFilterStrategy; outro vira `=`.
fn relation_op(op: &str) -> String {
    let up = op.trim().to_uppercase();
    if ["=", "!=", ">", "<", ">=", "<=", "LIKE", "NOT LIKE", "IN", "NOT IN"].contains(&up.as_str()) { up } else { "=".into() }
}

/// `where(coluna, op, valor)` com os operadores de comparacao; outro vira `=`.
pub fn compare(expr: Expr, op: &str, value: impl db::IntoExpr) -> Condition {
    match op.trim() {
        "!=" | "<>" => expr.ne(value),
        ">" => expr.gt(value),
        ">=" => expr.ge(value),
        "<" => expr.lt(value),
        "<=" => expr.le(value),
        _ => expr.eq(value),
    }
}

pub(crate) fn list(expr: Expr, kind: &str, items: &[Value], negated: bool) -> Condition {
    let mut values = Vec::new();
    for item in items {
        if let Some(v) = bind(kind, &scalar_text(item)) {
            values.push(v);
        }
    }
    if negated { expr.is_not_in(values) } else { expr.is_in(values) }
}

// ── Valores no tipo da coluna ───────────────────────────────────────────────

fn is_temporal(kind: &str) -> bool {
    matches!(kind, "date" | "timestamp without time zone" | "timestamp with time zone")
}

const INTEGER: [&str; 3] = ["smallint", "integer", "bigint"];
const DECIMAL: [&str; 3] = ["numeric", "real", "double precision"];

/// O texto como valor da coluna; None quando nao serve para ela.
pub fn bind(kind: &str, text: &str) -> Option<db::Value<'static>> {
    let text = text.trim_matches(|c: char| c == '\u{0}');
    Some(match kind {
        k if INTEGER.contains(&k) => match text.trim().parse::<i64>() {
            Ok(n) => db::Value::BigInteger(Some(n)),
            Err(_) if php::is_numeric(text) => decimal(php::float(text)),
            Err(_) => return None,
        },
        k if DECIMAL.contains(&k) => {
            if !php::is_numeric(text) {
                return None;
            }
            db::Value::Decimal(Some(std::borrow::Cow::Owned(Decimal::from_str(text.trim()).ok()?)))
        }
        "boolean" => match text.trim().to_lowercase().as_str() {
            "1" | "true" | "t" | "s" | "sim" | "y" | "yes" | "on" => db::Value::Boolean(Some(true)),
            "0" | "false" | "f" | "n" | "nao" | "não" | "no" | "off" | "" => db::Value::Boolean(Some(false)),
            _ => return None,
        },
        "date" => db::Value::Date(Some(php::parse_date(text)?)),
        "timestamp without time zone" | "timestamp with time zone" => temporal(kind, php::parse_datetime(text)?),
        "time without time zone" => db::Value::Time(Some(Time::from_str(text.trim()).ok()?)),
        _ => db::Value::Text(Some(text.to_owned().into())),
    })
}

/// Um numero `(float)` do PHP no tipo da coluna.
fn number_value(kind: &str, value: f64) -> db::Value<'static> {
    // Inteiro numa coluna inteira vai como inteiro: um numeric ligado a um parametro bigint dava
    // "incorrect binary data format" no PostgreSQL (o `?f[client_id]=1` de um link: paridade 1.67.6).
    if INTEGER.contains(&kind) && value.fract() == 0.0 && value.abs() < 9.0e15 {
        #[allow(clippy::cast_possible_truncation)]
        return db::Value::BigInteger(Some(value as i64));
    }
    if INTEGER.contains(&kind) || DECIMAL.contains(&kind) {
        decimal(value)
    } else if kind == "boolean" && (value == 0.0 || value == 1.0) {
        // `active = '1'`: o PHP manda o literal e o PostgreSQL le como booleano; um texto
        // ligado aqui dava "operator does not exist: boolean = text" (500).
        db::Value::Boolean(Some(value == 1.0))
    } else {
        db::Value::Text(Some(php::float_text(value).into()))
    }
}

pub fn decimal(value: f64) -> db::Value<'static> {
    let d = Decimal::from_str(&php::float_text(value)).unwrap_or_default();
    db::Value::Decimal(Some(std::borrow::Cow::Owned(d)))
}

/// Um instante civil no tipo da coluna (UTC numa com fuso).
pub fn temporal(kind: &str, dt: DateTime) -> db::Value<'static> {
    match kind {
        "date" => db::Value::Date(Some(dt.date())),
        "timestamp without time zone" => db::Value::DateTime(Some(dt)),
        "timestamp with time zone" => match dt.to_zoned_datetime(laravel::time::tz::TimeZone::UTC) {
            Ok(z) => db::Value::Timestamp(Some(z.timestamp())),
            Err(_) => db::Value::DateTime(Some(dt)),
        },
        _ => db::Value::Text(Some(dt.strftime("%Y-%m-%d %H:%M:%S").to_string().into())),
    }
}

fn end_of_day() -> Time {
    Time::new(23, 59, 59, 0).unwrap_or(Time::midnight())
}

// ── Pecas do HasCrudFilters / FilterService ─────────────────────────────────

/// O primeiro dia da semana de `day`, como o Carbon: domingo em pt-BR, segunda em ingles.
pub fn week_start(day: Date) -> Date {
    week_start_in(crate::lang::current(), day)
}

fn week_start_in(lang: crate::lang::Lang, day: Date) -> Date {
    let back = match lang {
        crate::lang::Lang::PtBr => day.weekday().to_sunday_zero_offset(),
        crate::lang::Lang::En => day.weekday().to_monday_zero_offset(),
    };
    day.checked_sub(laravel::time::Span::new().days(i64::from(back))).unwrap_or(day)
}

/// `getQuickDateRange`: [de, ate] do periodo, como o Carbon.
pub fn quick_range(period: &str, today: Date) -> Option<(DateTime, DateTime)> {
    let day = |d: Date| (d.to_datetime(Time::midnight()), d.to_datetime(end_of_day()));
    let span = |a: Date, b: Date| Some((a.to_datetime(Time::midnight()), b.to_datetime(end_of_day())));
    let back = |n: i64| today.checked_sub(laravel::time::Span::new().days(n)).ok();
    match period {
        "today" => Some(day(today)),
        "yesterday" => back(1).map(day),
        "last7" => span(back(7)?, today),
        "last30" => span(back(30)?, today),
        "week" => {
            let first = week_start(today);
            span(first, first.checked_add(laravel::time::Span::new().days(6)).ok()?)
        }
        "month" => span(today.first_of_month(), today.last_of_month()),
        "lastMonth" => {
            let last = today.first_of_month().checked_sub(laravel::time::Span::new().days(1)).ok()?;
            span(last.first_of_month(), last)
        }
        "quarter" => {
            let first_month = (today.month() - 1) / 3 * 3 + 1;
            let start = Date::new(today.year(), first_month, 1).ok()?;
            let end = Date::new(today.year(), first_month + 2, 1).ok()?.last_of_month();
            span(start, end)
        }
        "year" => span(Date::new(today.year(), 1, 1).ok()?, Date::new(today.year(), 12, 31).ok()?),
        _ => None,
    }
}

pub const QUICK_PERIODS: [&str; 9] = ["today", "yesterday", "last7", "last30", "week", "month", "lastMonth", "quarter", "year"];

/// `processDateRangeFilters`: `{campo}_start/_end` (com operador por ponta) e o legado `_from/_to`.
pub fn date_range_filters(ranges: &Map<String, Value>, operators: &Map<String, Value>) -> Vec<Filter> {
    let mut out = Vec::new();
    let mut done: Vec<String> = Vec::new();
    let get = |k: &str| ranges.get(k).filter(|v| !empty_value(v)).cloned();
    let op = |k: &str| operators.get(k).map(scalar_text).filter(|s| !s.is_empty());
    let date = |field: &str, value: Value, op: &str| Filter::new(Target::Column(field.to_owned()), value, op, Kind::Date);
    let span = |field: &str, from: Option<Value>, to: Option<Value>| -> Option<Filter> {
        let truthy = |v: &Option<Value>| v.as_ref().is_some_and(crate::render::php_truthy);
        match (truthy(&from), truthy(&to)) {
            (true, true) => Some(date(field, Value::Array(vec![from?, to?]), "BETWEEN")),
            (true, false) => Some(date(field, from?, ">=")),
            (false, true) => Some(date(field, to?, "<=")),
            _ => None,
        }
    };
    for (key, value) in ranges {
        if empty_value(value) {
            continue;
        }
        let (field, modern) = if let Some(f) = key.strip_suffix("_start").or_else(|| key.strip_suffix("_end")) {
            (f.to_owned(), true)
        } else if let Some(f) = key.strip_suffix("_from").or_else(|| key.strip_suffix("_to")) {
            (f.to_owned(), false)
        } else {
            continue;
        };
        if done.contains(&field) {
            continue;
        }
        done.push(field.clone());
        if modern {
            let (from, to) = (get(&format!("{field}_start")), get(&format!("{field}_end")));
            let (op_from, op_to) = (op(&format!("{field}_start")), op(&format!("{field}_end")));
            if op_from.is_some() || op_to.is_some() {
                if let Some(f) = from {
                    out.push(date(&field, f, op_from.as_deref().unwrap_or(">=")));
                }
                if let Some(t) = to {
                    out.push(date(&field, t, op_to.as_deref().unwrap_or("<=")));
                }
            } else if let Some(f) = span(&field, from, to) {
                out.push(f);
            }
        } else if let Some(f) = span(&field, get(&format!("{field}_from")), get(&format!("{field}_to"))) {
            out.push(f);
        }
    }
    out
}

/// `processCustomFilters`: os `customFilters` da config com os valores do painel.
pub fn custom_filters(config: &[Value], filters: &Map<String, Value>) -> Vec<Filter> {
    let mut out = Vec::new();
    for cf in config {
        let text = |k: &str| cf.get(k).map(scalar_text).unwrap_or_default();
        let field = text("field");
        if field.is_empty() {
            continue;
        }
        let col_relation = [text("colRelation"), text("field_relation")].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
        let custom_key = if text("colRelation").is_empty() { field.clone() } else { text("colRelation") };
        let mut value = filters
            .get(&field)
            .filter(|v| !v.is_null())
            .or_else(|| filters.get("custom").and_then(|c| c.get(&custom_key)).filter(|v| !v.is_null()))
            .cloned()
            .unwrap_or(Value::Null);
        if empty_value(&value) {
            continue;
        }
        let where_has = text("whereHas");
        let mut op = [text("operator"), text("defaultOperator")].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| "=".into());
        let type_name = [text("type"), text("colsFilterType")]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| if where_has.is_empty() { "text".into() } else { "relation".into() });
        let mut kind = kind_named(&type_name);
        if op.eq_ignore_ascii_case("IN") {
            if let Value::String(s) = &value {
                value = Value::Array(s.split(',').map(|v| Value::String(v.trim().to_owned())).collect());
                kind = Kind::Array;
                op = "IN".into();
            }
        }
        let or = text("logic").eq_ignore_ascii_case("OR");
        let mut filter = if where_has.is_empty() {
            Filter::new(Target::Column(field), value, &op, kind)
        } else {
            Filter::new(Target::Through { path: where_has, column: col_relation }, value, &op, Kind::Relation)
        };
        if filter.kind == Kind::Relation && !text("aggregate").is_empty() && matches!(filter.target, Target::Through { .. }) {
            filter.aggregate = Some(text("aggregate").to_lowercase()).filter(|a| ["sum", "count", "avg", "max", "min"].contains(&a.as_str()));
        }
        out.push(filter.or(or));
    }
    out
}

/// Os operadores aceitos de um `?f[campo][op]=...` (o resto vira `=`).
const URL_OPERATORS: [&str; 11] = ["=", "!=", ">", ">=", "<", "<=", "LIKE", "NOT LIKE", "IN", "NOT IN", "BETWEEN"];

/// `captureUrlFilters`: `f[campo]=v` (=), `f[campo][op]=..&f[campo][val]=..`, `f[campo][]=..` (IN).
pub fn capture_url_filters(raw: &Value, allowed: &[String]) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(raw) = raw.as_object() else { return out };
    for (field, spec) in raw {
        if !allowed.contains(field) {
            continue;
        }
        let scalar = |v: &Value| matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_));
        let (mut op, mut val) = match spec {
            Value::Object(map) if map.contains_key("val") => {
                let op = map.get("op").and_then(Value::as_str).map_or_else(|| "=".to_owned(), |o| o.trim().to_uppercase());
                let val = map.get("val").cloned().unwrap_or(Value::Null);
                if let Value::Array(items) = &val {
                    if items.iter().any(|v| !scalar(v)) {
                        continue;
                    }
                }
                if let Value::Object(items) = &val {
                    // `f[x][val][a]=1`: uma lista do PHP com chaves; so escalares.
                    if items.values().any(|v| !scalar(v)) {
                        continue;
                    }
                }
                (op, crate::qs::listify(val))
            }
            Value::Object(map) => ("IN".to_owned(), Value::Array(map.values().filter(|v| scalar(v)).cloned().collect())),
            Value::Array(items) => ("IN".to_owned(), Value::Array(items.iter().filter(|v| scalar(v)).cloned().collect())),
            other => ("=".to_owned(), other.clone()),
        };
        if !URL_OPERATORS.contains(&op.as_str()) {
            op = "=".into();
        }
        if op == "BETWEEN" {
            if let Value::String(s) = &val {
                if let Some((a, b)) = s.split_once(',') {
                    val = Value::Array(vec![Value::String(a.trim().into()), Value::String(b.trim().into())]);
                }
            }
        }
        if empty_value(&val) {
            continue;
        }
        let mut spec = Map::new();
        spec.insert("op".into(), Value::String(op));
        spec.insert("val".into(), val);
        out.insert(field.clone(), Value::Object(spec));
    }
    out
}

/// `buildUrlFilterDtos`: o tipo pela coluna da config (uma relacao filtra a FK como numero).
pub fn url_filters(captured: &Map<String, Value>, find: impl Fn(&str) -> Option<Col>) -> Vec<Filter> {
    let mut out = Vec::new();
    for (field, spec) in captured {
        let op = spec.get("op").map(scalar_text).unwrap_or_else(|| "=".into());
        let val = spec.get("val").cloned().unwrap_or(Value::Null);
        let sample = match &val {
            Value::Array(a) => a.first().cloned().unwrap_or(Value::String(String::new())),
            other => other.clone(),
        };
        let kind = if op == "IN" || op == "NOT IN" {
            Kind::Array
        } else {
            match find(field) {
                None => infer_kind(field, &sample),
                Some(c) if c.relation().is_some() => Kind::Number,
                Some(c) => match c.kind.as_str() {
                    "number" => Kind::Number,
                    "date" => Kind::Date,
                    "datetime" => Kind::DateTime,
                    _ => Kind::Text,
                },
            }
        };
        if op == "BETWEEN" && !matches!(kind, Kind::Number | Kind::Date | Kind::DateTime) {
            continue;
        }
        out.push(Filter::new(Target::Column(field.clone()), val, &op, kind));
    }
    out
}

/// `maskedSearchValue`: o que foi digitado com a mascara, como o banco guarda (1.46.1).
pub fn masked_search_value(col: &Col, value: &str) -> String {
    let out = match col.text("colsMaskTransform").as_str() {
        "digits_only" => value.chars().filter(char::is_ascii_digit).collect(),
        "plate_clean" => value.to_uppercase().chars().filter(char::is_ascii_alphanumeric).collect(),
        "uppercase" => value.to_uppercase(),
        "lowercase" => value.to_lowercase(),
        "trim" => value.trim().to_owned(),
        "" => match crate::mask::get(&col.text("colsMask")) {
            Some(mask) if ["digits", "alnum", "alnum_upper", "upper", "lower", "trim"].contains(&mask.store) => crate::mask::store(&mask, value),
            _ => value.to_owned(),
        },
        _ => value.to_owned(),
    };
    if out.is_empty() { value.to_owned() } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use laravel::config::database::{ConnectionConfig, Database};
    use laravel::db::{Connection, DatabaseManager};
    use serde_json::json;

    fn conn() -> Connection {
        DatabaseManager::new(&Database::default(), std::env::temp_dir())
            .connect(ConnectionConfig::new("postgres://ptah:ptah@127.0.0.1:1/ptah"))
            .expect("conexao preguicosa")
    }

    /// O SQL do `where` de uma condicao sobre `orders` (o PostgreSQL do sandbox).
    fn sql(condition: Option<Condition>) -> String {
        let Some(condition) = condition else { return "<nenhum>".into() };
        let text = conn().table("orders").filter(condition).to_sql().expect("compila").text().to_owned();
        text.split_once(" where ").map_or(text.clone(), |(_, w)| w.to_owned())
    }

    fn e() -> Expr {
        col("orders.status")
    }

    #[test]
    fn texto_todos_os_operadores() {
        let v = json!("ab");
        assert_eq!(sql(text_condition(e(), "text", "LIKE", &v)), r#""orders"."status"::text ilike $1"#);
        assert!(sql(text_condition(e(), "text", "NOT LIKE", &v)).contains("not ilike"));
        assert!(sql(text_condition(e(), "text", "LIKE_START", &v)).contains("ilike"));
        assert!(sql(text_condition(e(), "text", "NOT_LIKE_END", &v)).contains("not ilike"));
        assert_eq!(sql(text_condition(e(), "text", "=", &v)), r#""orders"."status" = $1"#);
        assert_eq!(sql(text_condition(e(), "text", "!=", &v)), r#""orders"."status" <> $1"#);
        assert_eq!(sql(text_condition(e(), "text", "IN", &json!(["a", "b"]))), r#""orders"."status" in ($1, $2)"#);
        assert_eq!(sql(text_condition(e(), "text", "LIKE", &json!(""))), "<nenhum>");
        // Um operador desconhecido vira `=`.
        assert_eq!(sql(text_condition(e(), "text", "DROP", &v)), r#""orders"."status" = $1"#);
    }

    #[test]
    fn busca_em_minusculas() {
        let made = sql(Some(contains_folded("orders.status", "50%_A")));
        assert_eq!(made, r#"(lower("orders"."status"::text))::text like lower($1)"#);
    }

    #[test]
    fn numero_entre_e_tipos() {
        let total = col("orders.total");
        assert_eq!(sql(number_condition(total.clone(), "numeric", ">=", &json!("10"))), r#""orders"."total" >= $1"#);
        assert_eq!(sql(number_condition(total.clone(), "numeric", "BETWEEN", &json!(["10", "20"]))), r#""orders"."total" between $1 and $2"#);
        assert_eq!(sql(number_condition(total.clone(), "numeric", "BETWEEN", &json!(["", "20"]))), r#""orders"."total" <= $1"#);
        assert_eq!(sql(number_condition(total.clone(), "numeric", "BETWEEN", &json!(["", ""]))), "<nenhum>");
        assert_eq!(sql(number_condition(total.clone(), "numeric", "BETWEEN", &json!("1,5"))), r#""orders"."total" between $1 and $2"#);
        // Booleano filtrado com 1/0 (o painel manda "1"): liga como booleano, nao como texto.
        assert_eq!(number_value("boolean", 1.0), db::Value::Boolean(Some(true)));
        assert_eq!(number_value("boolean", 0.0), db::Value::Boolean(Some(false)));
        // Um texto que nao serve para um inteiro nao casa nada (em vez de quebrar a consulta).
        assert_eq!(sql(text_condition(col("orders.id"), "bigint", "=", &json!("abc"))), "1 = 0".replace("1 = 0", &sql(Some(never()))));
    }

    #[test]
    fn datas_e_intervalos() {
        let at = col("orders.ordered_at");
        let one_day = sql(date_condition(at.clone(), "date", "BETWEEN", &json!(["2026-12-01", "2026-12-01"]), false));
        assert!(one_day.contains("::date") || one_day.contains("date("), "{one_day}");
        assert_eq!(sql(date_condition(at.clone(), "timestamp with time zone", "BETWEEN", &json!(["2026-12-01", "2026-12-31"]), false)), r#""orders"."ordered_at" between $1 and $2"#);
        assert_eq!(sql(date_condition(at.clone(), "date", ">=", &json!("2026-12-01"), false)).contains(">="), true);
        assert_eq!(sql(date_condition(at.clone(), "date", ">=", &json!("ontem"), false)), sql(Some(never())));
        let f = date_range_filters(
            json!({"ordered_at_start": "2026-12-01", "ordered_at_end": "2026-12-31", "due_from": "2026-01-01", "x_end": ""}).as_object().unwrap(),
            json!({"ordered_at_end": "<"}).as_object().unwrap(),
        );
        assert_eq!(f.len(), 3);
        assert_eq!((f[0].op.as_str(), f[1].op.as_str()), (">=", "<"));
        assert_eq!(f[2].op, ">=");
        let today = Date::new(2026, 12, 2).unwrap();
        let starts = |lang, day| week_start_in(lang, Date::new(2026, 12, day).unwrap()).to_string();
        assert_eq!([starts(crate::lang::Lang::En, 2), starts(crate::lang::Lang::En, 6), starts(crate::lang::Lang::PtBr, 2), starts(crate::lang::Lang::PtBr, 6)], ["2026-11-30", "2026-11-30", "2026-11-29", "2026-12-06"]);
        let (a, b) = quick_range("week", today).unwrap();
        assert_eq!((a.to_string(), b.to_string()), ("2026-11-29T00:00:00".into(), "2026-12-05T23:59:59".into()));
        assert_eq!(quick_range("lastMonth", today).unwrap().0.date().to_string(), "2026-11-01");
        assert_eq!(quick_range("quarter", today).unwrap().0.date().to_string(), "2026-10-01");
        assert_eq!(quick_range("last7", today).unwrap().0.date().to_string(), "2026-11-25");
        assert!(quick_range("x", today).is_none());
    }

    #[test]
    fn lista_url_e_custom() {
        assert_eq!(sql(array_condition(e(), "text", "NOT IN", &json!("a, b"))), r#""orders"."status" not in ($1, $2)"#);
        let captured = capture_url_filters(
            &json!({"status": "paid", "total": {"op": "between", "val": "10,50"}, "id": {"0": "1", "1": "2"}, "password": "x", "customer_id": {"op": "DROP", "val": "3"}}),
            &["status".into(), "total".into(), "id".into(), "customer_id".into()],
        );
        assert_eq!(captured["status"], json!({"op": "=", "val": "paid"}));
        assert_eq!(captured["total"], json!({"op": "BETWEEN", "val": ["10", "50"]}));
        assert_eq!(captured["id"], json!({"op": "IN", "val": ["1", "2"]}));
        assert_eq!(captured["customer_id"]["op"], json!("="));
        assert!(!captured.contains_key("password"));
        let custom = custom_filters(
            &[json!({"field": "items_qty", "whereHas": "items", "colRelation": "qty", "operator": ">=", "aggregate": "sum"}), json!({"field": "tag", "operator": "IN"})],
            json!({"items_qty": "5", "tag": "a,b"}).as_object().unwrap(),
        );
        assert_eq!(custom[0].target, Target::Through { path: "items".into(), column: "qty".into() });
        assert_eq!(custom[0].aggregate.as_deref(), Some("sum"));
        assert_eq!((custom[1].kind, &custom[1].value), (Kind::Array, &json!(["a", "b"])));
        assert_eq!(infer_kind("customer_id", &json!("3")), Kind::Relation);
        assert_eq!(infer_kind("created_at", &json!("x")), Kind::Date);
        assert_eq!(infer_kind("qty", &json!("3")), Kind::Number);
        assert_eq!(infer_kind("name", &json!("3")), Kind::Text);
        assert_eq!(typed_number("4,5"), Some(4.5));
        assert_eq!(typed_number("1.234,56"), Some(1234.56));
        assert_eq!(typed_number(" 1234.5 "), Some(1234.5));
        assert_eq!(typed_number("abc"), None);
        assert!(matches!(number_value("bigint", 1.0), db::Value::BigInteger(Some(1))), "inteiro em coluna bigint");
        assert!(matches!(number_value("integer", 2.5), db::Value::Decimal(_)));
        assert_eq!(typed_number(""), None);
    }
}
