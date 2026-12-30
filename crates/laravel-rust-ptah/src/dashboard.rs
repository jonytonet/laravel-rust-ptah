//! O dashboard: os widgets (stat, trend, breakdown, latest) do `config/ptah-dashboard.php` do ptah
//! PHP, calculados pelo `DashboardService` e servidos em `GET /ptah/api/dashboard` (o
//! `ShellApiController::dashboard`) — o `PtahDashboard`/`PtahWidgets` do @ptah-ui/kit desenha.
//!
//! No Rust os widgets sao declarados no provider:
//!
//! ```ignore
//! ptah::PtahServiceProvider::new()
//!     .widget(ptah::Widget::stat("Clientes").table("customers").color("primary").link("/customers"))
//!     .widget(ptah::Widget::trend("Pedidos por dia").table("orders").days(30))
//!     .widget(ptah::Widget::breakdown("Por status").table("orders").group_by("status").period("month"))
//!     .widget(ptah::Widget::latest("Ultimos clientes").table("customers").columns(&["name", "email"]))
//!     // Um grupo proprio (o `'financeiro' => [...]` do PHP): GET /ptah/api/dashboard?group=financeiro
//!     .widget_in("financeiro", ptah::Widget::stat("A receber").table("invoices").aggregate("sum").field("amount").format("money"))
//! ```
//!
//! Cada nome que chega ao SQL passa pela lista do `SqlIdentifier` e cada operador por uma lista
//! fechada: um erro de digitacao vira o erro do widget, nao SQL. Um widget que falha mostra o erro
//! (o texto da definicao, ou uma frase generica fora do debug) sem derrubar a pagina. O escopo: a
//! empresa ativa quando a tabela tem a coluna (`company_field`, padrao `company_id`), a lixeira
//! (`deleted_at`) como o escopo global do SoftDeletes, e `permission` esconde o widget de quem nao
//! tem `read` naquele objeto.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use laravel::cache;
use laravel::db::{self, Condition, col};
use laravel::prelude::*;
use laravel::time::civil::{Date, Time};
use laravel::time::{Span, ToSpan};
use serde_json::{Map, Value, json};

use crate::catalog::{Catalog, is_plain, is_safe};
use crate::config::{HIDDEN, scalar_text};
use crate::filters::week_start;
use crate::gate::{Action, Gate};
use crate::lang::t;
use crate::row::JsonRow;

/// O grupo do `/dashboard` (e o de um widget declarado sem grupo).
pub const DEFAULT_GROUP: &str = "dashboard";
const OPERATORS: [&str; 12] = ["=", "!=", "<>", ">", ">=", "<", "<=", "like", "in", "not in", "null", "not null"];

/// Um widget: as mesmas chaves do `config/ptah-dashboard.php` (`type`, `label`, `table` — no PHP
/// `model` —, `aggregate`, `field`, `period`, `date_field`, `format`, `color`, `link`,
/// `permission`, `cache`, `company_field`, `where`, `days`, `group`, `group_by`, `labels`, `limit`,
/// `columns`).
#[derive(Clone)]
pub struct Widget {
    map: Map<String, Value>,
    stat: Option<Arc<dyn Fn() -> StatFuture + Send + Sync>>,
    gate: Option<Arc<dyn Gate>>,
}

/// O numero de um widget e a cor dele (None fica com a do widget).
pub type StatFuture = Pin<Box<dyn Future<Output = laravel::Result<(f64, Option<&'static str>)>> + Send>>;

impl std::fmt::Debug for Widget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Widget").field(&self.map).finish_non_exhaustive()
    }
}

impl Widget {
    fn of(kind: &str, label: &str) -> Self {
        let mut map = Map::new();
        map.insert("type".into(), json!(kind));
        map.insert("label".into(), json!(label));
        Self { map, stat: None, gate: None }
    }

    /// Um numero (count/sum/avg) no periodo.
    pub fn stat(label: &str) -> Self {
        Self::of("stat", label)
    }

    /// Barras por dia, semana ou mes numa janela de `days`.
    pub fn trend(label: &str) -> Self {
        Self::of("trend", label)
    }

    /// Totais por categoria (`group_by` uma coluna ou `relacao.coluna` de um belongsTo).
    pub fn breakdown(label: &str) -> Self {
        Self::of("breakdown", label)
    }

    /// Os ultimos registros (`columns`).
    pub fn latest(label: &str) -> Self {
        Self::of("latest", label)
    }

    /// Um widget na forma de JSON (as chaves do PHP; `model` vale como a tabela).
    pub fn from_json(value: Value) -> Self {
        Self { map: value.as_object().cloned().unwrap_or_default(), stat: None, gate: None }
    }

    fn set(mut self, key: &str, value: Value) -> Self {
        self.map.insert(key.to_owned(), value);
        self
    }

    /// A tabela consultada (o `model` do PHP).
    #[must_use]
    pub fn table(self, table: &str) -> Self {
        self.set("table", json!(table))
    }
    /// `count` (padrao), `sum` ou `avg` (de `field`).
    #[must_use]
    pub fn aggregate(self, aggregate: &str) -> Self {
        self.set("aggregate", json!(aggregate))
    }
    #[must_use]
    pub fn field(self, field: &str) -> Self {
        self.set("field", json!(field))
    }
    /// `today`, `week`, `month`, `year` ou `all` (padrao) — pela coluna `date_field`.
    #[must_use]
    pub fn period(self, period: &str) -> Self {
        self.set("period", json!(period))
    }
    /// A coluna de data (padrao `created_at`).
    #[must_use]
    pub fn date_field(self, field: &str) -> Self {
        self.set("date_field", json!(field))
    }
    /// `number` (padrao), `money` ou `percent`.
    #[must_use]
    pub fn format(self, format: &str) -> Self {
        self.set("format", json!(format))
    }
    /// `primary` (padrao), `success`, `danger` ou `warn`.
    #[must_use]
    pub fn color(self, color: &str) -> Self {
        self.set("color", json!(color))
    }
    /// O card vira um link (so uma URL segura).
    #[must_use]
    pub fn link(self, url: &str) -> Self {
        self.set("link", json!(url))
    }
    /// A chave do objeto de permissao: quem nao tem `read` nao ve o widget.
    #[must_use]
    pub fn permission(self, key: &str) -> Self {
        self.set("permission", json!(key))
    }
    /// Segundos no cache (padrao 60; 0 desliga).
    #[must_use]
    pub fn cache(self, seconds: u64) -> Self {
        self.set("cache", json!(seconds))
    }
    /// A coluna da empresa (padrao `company_id`).
    #[must_use]
    pub fn company_field(self, field: &str) -> Self {
        self.set("company_field", json!(field))
    }
    /// Uma condicao `[coluna, operador, valor]` (`=`, `!=`, `<>`, `>`, `>=`, `<`, `<=`, `like`,
    /// `in`, `not in`, `null`, `not null`).
    #[must_use]
    pub fn filter(mut self, column: &str, operator: &str, value: Value) -> Self {
        let list = self.map.entry("where").or_insert_with(|| json!([]));
        if let Some(items) = list.as_array_mut() {
            items.push(json!([column, operator, value]));
        }
        self
    }
    /// A janela do trend (2 a 366, padrao 30).
    #[must_use]
    pub fn days(self, days: u32) -> Self {
        self.set("days", json!(days))
    }
    /// O agrupamento do trend: `day` (padrao), `week` ou `month`.
    #[must_use]
    pub fn group(self, group: &str) -> Self {
        self.set("group", json!(group))
    }
    #[must_use]
    pub fn group_by(self, column: &str) -> Self {
        self.set("group_by", json!(column))
    }
    /// Os rotulos dos valores do breakdown (`[("open", "Aberto")]`).
    #[must_use]
    pub fn labels(self, labels: &[(&str, &str)]) -> Self {
        self.set("labels", Value::Object(labels.iter().map(|(k, v)| ((*k).to_owned(), json!(v))).collect()))
    }
    #[must_use]
    pub fn limit(self, limit: u32) -> Self {
        self.set("limit", json!(limit))
    }
    #[must_use]
    pub fn columns(self, columns: &[&str]) -> Self {
        self.set("columns", json!(columns))
    }

    /// O numero de um `stat` vem desta funcao, no lugar da tabela.
    #[must_use]
    pub fn stat_from<F>(mut self, stat: impl Fn() -> F + Send + Sync + 'static) -> Self
    where
        F: Future<Output = laravel::Result<(f64, Option<&'static str>)>> + Send + 'static,
    {
        self.stat = Some(Arc::new(move || Box::pin(stat())));
        self
    }

    /// Esconde o widget de quem nao pode ler.
    #[must_use]
    pub fn gate(mut self, gate: impl Gate) -> Self {
        self.gate = Some(Arc::new(gate));
        self
    }

    pub(crate) fn value(&self) -> &Map<String, Value> {
        &self.map
    }
}

/// Os widgets declarados: (grupo, definicao). Sem grupo, o do dashboard.
static WIDGETS: OnceLock<Vec<(String, Widget)>> = OnceLock::new();

pub(crate) fn set(widgets: Vec<(String, Widget)>) {
    let _ = WIDGETS.set(widgets);
}

fn widgets_of(group: &str) -> Vec<Widget> {
    WIDGETS.get().map(|all| all.iter().filter(|(g, _)| g == group).map(|(_, w)| w.clone()).collect()).unwrap_or_default()
}

/// `hasWidgets`.
pub(crate) fn has_widgets(group: &str) -> bool {
    !widgets_of(group).is_empty()
}

// ── O calculo ────────────────────────────────────────────────────────────────

/// Por que um widget falhou: a definicao (texto do pacote, sempre mostrado) ou o banco.
#[derive(Debug)]
enum Fail {
    Def(String),
    Db(laravel::Error),
}

impl From<laravel::Error> for Fail {
    fn from(e: laravel::Error) -> Self {
        Fail::Db(e)
    }
}

type Out<T> = Result<T, Fail>;

fn text(w: &Map<String, Value>, key: &str) -> String {
    w.get(key).filter(|v| !v.is_null() && !v.is_array() && !v.is_object()).map(scalar_text).unwrap_or_default()
}

fn text_or(w: &Map<String, Value>, key: &str, default: &str) -> String {
    match w.get(key) {
        None | Some(Value::Null) => default.to_owned(),
        Some(_) => text(w, key),
    }
}

fn int(w: &Map<String, Value>, key: &str, default: i64) -> i64 {
    match w.get(key) {
        None | Some(Value::Null) => default,
        Some(v) => crate::php::float_of(v) as i64,
    }
}

/// O que a consulta de um widget precisa saber da tabela.
struct Source {
    table: String,
    query: db::Builder,
    catalog: Catalog,
    /// A consulta de uma tela: cada barra traz o filtro que um clique manda.
    listing: bool,
    /// Somas a dividir por 100.
    cents: bool,
}

impl Source {
    /// A soma de uma linha.
    fn sum(&self, row: &Map<String, Value>) -> f64 {
        number(row, "ptah_s") / if self.cents { 100.0 } else { 1.0 }
    }

    /// `column()`: um nome seguro, qualificado com a tabela quando simples.
    fn column(&self, column: &str) -> Out<String> {
        if !is_safe(column) {
            return Err(Fail::Def(format!("\"{column}\" is not a valid column name.")));
        }
        Ok(if column.contains('.') { column.to_owned() } else { format!("{}.{column}", self.table) })
    }

    async fn kind(&mut self, qualified: &str) -> String {
        let (table, column) = qualified.split_once('.').unwrap_or((self.table.as_str(), qualified));
        let (table, column) = (table.to_owned(), column.to_owned());
        self.catalog.column_type(&table, &column).await.ok().flatten().unwrap_or_default()
    }

    /// Um valor ligado pelo tipo da coluna (o PostgreSQL nao compara texto com numero).
    async fn bind(&mut self, qualified: &str, value: &Value) -> db::Value<'static> {
        let kind = self.kind(qualified).await;
        if !kind.is_empty()
            && !value.is_null()
            && let Some(bound) = crate::filters::bind(&kind, &scalar_text(value))
        {
            return bound;
        }
        crate::relations::db_value(value)
    }
}

/// A consulta base: a tabela, a lixeira, a empresa ativa e o `where` da definicao.
async fn source(w: &Map<String, Value>, company: i64) -> Out<Source> {
    let given = if w.contains_key("table") { text(w, "table") } else { text(w, "model") };
    let mut catalog = Catalog::default();
    let mut table = given.clone();
    if !is_plain(&table) || !catalog.has_table(&table).await? {
        // O `model` do PHP (`App\Models\Order`) aponta a tabela pela convencao.
        let guess = crate::config_cli::table_from_model(&given);
        if !given.is_empty() && is_plain(&guess) && catalog.has_table(&guess).await? {
            table = guess;
        } else {
            return Err(Fail::Def(format!("Model \"{given}\" does not exist.")));
        }
    }
    let mut query = db::table(table.as_str());
    if catalog.has_column(&table, "deleted_at").await? {
        query = query.filter(col(format!("{table}.deleted_at")).is_null());
    }
    let company_field = text_or(w, "company_field", "company_id");
    if company > 0 && is_plain(&company_field) && catalog.has_column(&table, &company_field).await? {
        query = query.filter(col(format!("{table}.{company_field}")).eq(company));
    }
    let mut src = Source { table, query, catalog, listing: false, cents: false };
    for cond in w.get("where").and_then(Value::as_array).cloned().unwrap_or_default() {
        let parts: Vec<Value> = match cond {
            Value::Array(items) => items,
            Value::Object(map) => map.into_iter().map(|(_, v)| v).collect(),
            other => vec![other],
        };
        let column = parts.first().map(scalar_text).unwrap_or_default();
        let op = parts.get(1).map(scalar_text).unwrap_or_default().to_lowercase();
        let value = parts.get(2).cloned().unwrap_or(Value::Null);
        if !OPERATORS.contains(&op.as_str()) {
            return Err(Fail::Def(format!("Operator \"{op}\" is not allowed in a widget.")));
        }
        let qualified = src.column(&column)?;
        let target = || col(qualified.as_str());
        let condition: Condition = match op.as_str() {
            "in" | "not in" => {
                let mut list = Vec::new();
                for item in match &value {
                    Value::Array(a) => a.clone(),
                    Value::Null => Vec::new(),
                    other => vec![other.clone()],
                } {
                    list.push(src.bind(&qualified, &item).await);
                }
                if op == "in" { target().is_in(list) } else { target().is_not_in(list) }
            }
            "null" => target().is_null(),
            "not null" => target().is_not_null(),
            "like" => target().like(scalar_text(&value)),
            _ => {
                let bound = src.bind(&qualified, &value).await;
                match op.as_str() {
                    "=" => target().eq(bound),
                    "!=" | "<>" => target().ne(bound),
                    ">" => target().gt(bound),
                    ">=" => target().ge(bound),
                    "<" => target().lt(bound),
                    _ => target().le(bound),
                }
            }
        };
        src.query = src.query.filter(condition);
    }
    Ok(src)
}

/// O inicio e o fim (fechado nos dois lados) de um periodo, a partir de hoje.
fn period_bounds(period: &str, today: Date) -> Out<Option<(Date, Date)>> {
    Ok(Some(match period {
        "all" => return Ok(None),
        "today" => (today, today),
        "week" => (week_start(today), add_days(week_start(today), 6)),
        "month" => (today.first_of_month(), today.last_of_month()),
        "year" => (Date::new(today.year(), 1, 1).unwrap_or(today), Date::new(today.year(), 12, 31).unwrap_or(today)),
        other => return Err(Fail::Def(format!("Unknown period \"{other}\" (today, week, month, year, all)."))),
    }))
}

fn add_days(d: Date, days: i64) -> Date {
    d.checked_add(Span::new().days(days)).unwrap_or(d)
}

fn add_months(d: Date, months: i64) -> Date {
    d.checked_add(Span::new().months(months)).unwrap_or(d)
}

async fn apply_period(src: &mut Source, w: &Map<String, Value>, today: Date) -> Out<()> {
    let Some((from, to)) = period_bounds(&text_or(w, "period", "all"), today)? else { return Ok(()) };
    let column = src.column(&text_or(w, "date_field", "created_at"))?;
    let kind = src.kind(&column).await;
    let from = crate::filters::temporal(&kind, from.to_datetime(Time::midnight()));
    let to = crate::filters::temporal(&kind, to.to_datetime(Time::new(23, 59, 59, 0).unwrap_or(Time::midnight())));
    src.query = src.query.clone().filter(col(column.as_str()).ge(from) & col(column.as_str()).le(to));
    Ok(())
}

/// `aggregateOf`: count, ou sum/avg com a coluna.
fn aggregate_of(src: &Source, w: &Map<String, Value>) -> Out<(String, Option<String>)> {
    let aggregate = text_or(w, "aggregate", "count");
    match aggregate.as_str() {
        "count" => Ok(("count".into(), None)),
        "sum" | "avg" => Ok((aggregate.clone(), Some(src.column(&text(w, "field"))?))),
        other => Err(Fail::Def(format!("Unknown aggregate \"{other}\" (count, sum, avg)."))),
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// `fold`: o agregado a partir da contagem e da soma (a media nunca e media de medias).
fn fold(aggregate: &str, count: i64, sum: f64) -> Value {
    match aggregate {
        "sum" => json!(round2(sum)),
        "avg" if count > 0 => json!(round2(sum / count as f64)),
        "avg" => json!(0),
        _ => json!(count),
    }
}

/// `format`: money (R$ com virgula), percent, numero (2 casas so com fracao).
pub(crate) fn format(value: &Value, format: &str) -> String {
    let n = crate::php::float_of(value);
    match format {
        "money" => format!("R$ {}", crate::php::number_format(n, 2, ",", ".")),
        // O dinheiro fica na convencao do BRL (a moeda, nao o idioma); numero e
        // percentual seguem os separadores do idioma, como o PHP.
        "percent" => format!("{}%", crate::php::number_format(n, 1, crate::lang::t("number_dec_point"), crate::lang::t("number_thousands"))),
        _ => {
            let fractional = value.is_f64() && n.floor() != n;
            crate::php::number_format(n, if fractional { 2 } else { 0 }, crate::lang::t("number_dec_point"), crate::lang::t("number_thousands"))
        }
    }
}

fn number(row: &Map<String, Value>, key: &str) -> f64 {
    row.get(key).filter(|v| !v.is_null()).map_or(0.0, crate::php::float_of)
}

async fn stat(w: &Map<String, Value>, company: i64, today: Date) -> Out<Map<String, Value>> {
    let mut src = source(w, company).await?;
    apply_period(&mut src, w, today).await?;
    let aggregate = text_or(w, "aggregate", "count");
    let raw = match aggregate.as_str() {
        "count" => json!(src.query.count().await?),
        "sum" | "avg" => {
            let column = src.column(&text(w, "field"))?;
            let target = col(column.as_str());
            let expr = if aggregate == "sum" { target.sum() } else { target.avg() };
            let row = src.query.select([expr.alias("ptah_v")]).first::<JsonRow>().await?.map(|JsonRow(r)| r).unwrap_or_default();
            json!(number(&row, "ptah_v"))
        }
        other => return Err(Fail::Def(format!("Unknown aggregate \"{other}\" (count, sum, avg)."))),
    };
    let mut out = Map::new();
    out.insert("value".into(), json!(format(&raw, &text_or(w, "format", "number"))));
    out.insert("raw".into(), raw);
    Ok(out)
}

/// O inicio do trend, o passo, o balde de um dia e o rotulo.
fn trend_window(group: &str, days: i64, today: Date) -> Out<(Date, fn(Date) -> Date, fn(Date) -> Date, fn(Date) -> String)> {
    match group {
        "day" => Ok((add_days(today, -(days - 1)), |d| add_days(d, 1), |d| d, |d| format!("{:02}/{:02}", d.day(), d.month()))),
        "week" => {
            let weeks = ((days as f64 / 7.0).round() as i64).max(2);
            Ok((add_days(week_start(today), -7 * (weeks - 1)), |d| add_days(d, 7), week_start, |d| format!("{:02}/{:02}", d.day(), d.month())))
        }
        "month" => {
            let months = ((days as f64 / 30.4375).round() as i64).max(2);
            Ok((add_months(today.first_of_month(), -(months - 1)), |d| add_months(d, 1), |d| d.first_of_month(), |d| format!("{:02}/{:04}", d.month(), d.year())))
        }
        other => Err(Fail::Def(format!("Unknown group \"{other}\" (day, week, month)."))),
    }
}

async fn trend(w: &Map<String, Value>, company: i64, today: Date) -> Out<Map<String, Value>> {
    let src = source(w, company).await?;
    trend_of(src, w, today).await
}

async fn trend_of(mut src: Source, w: &Map<String, Value>, today: Date) -> Out<Map<String, Value>> {
    let group = text_or(w, "group", "day");
    let days = int(w, "days", 30).clamp(2, 366);
    let (from, step, bucket, label) = trend_window(&group, days, today)?;
    let date_col = src.column(&text_or(w, "date_field", "created_at"))?;
    let (aggregate, field) = aggregate_of(&src, w)?;
    let kind = src.kind(&date_col).await;
    let lo = crate::filters::temporal(&kind, from.to_datetime(Time::midnight()));
    let hi = crate::filters::temporal(&kind, today.to_datetime(Time::new(23, 59, 59, 0).unwrap_or(Time::midnight())));
    let day = col(date_col.as_str()).date();
    let mut select = vec![day.clone().alias("ptah_day"), col("*").count().alias("ptah_n")];
    if let Some(f) = &field {
        select.push(col(f.as_str()).sum().alias("ptah_s"));
    }
    let rows = src.query.clone().unordered().filter(col(date_col.as_str()).ge(lo) & col(date_col.as_str()).le(hi)).select(select).group_by([day]).get::<JsonRow>().await?;
    let mut n: std::collections::HashMap<Date, i64> = std::collections::HashMap::new();
    let mut s: std::collections::HashMap<Date, f64> = std::collections::HashMap::new();
    for JsonRow(row) in rows {
        let Some(d) = row.get("ptah_day").filter(|v| !v.is_null()).map(scalar_text).and_then(|t| crate::php::parse_date(&t[..t.len().min(10)])) else { continue };
        let key = bucket(d);
        *n.entry(key).or_default() += number(&row, "ptah_n") as i64;
        *s.entry(key).or_default() += src.sum(&row);
    }
    let fmt = text_or(w, "format", "number");
    let mut points = Vec::new();
    let mut values: Vec<f64> = Vec::new();
    let mut d = from;
    while d <= today {
        let count = n.get(&d).copied().unwrap_or(0);
        let value = fold(&aggregate, count, s.get(&d).copied().unwrap_or(0.0));
        values.push(crate::php::float_of(&value));
        let mut point = json!({ "date": d.to_string(), "label": label(d), "count": count, "value": value.clone(), "display": format(&value, &fmt) });
        if src.listing {
            point["filter"] = json!(format!("={d}"));
        }
        points.push(point);
        let next = step(d);
        if next <= d {
            break;
        }
        d = next;
    }
    let total = fold(&aggregate, n.values().sum(), s.values().sum());
    let max = values.iter().copied().fold(1.0_f64, f64::max);
    let mut out = Map::new();
    out.insert("points".into(), Value::Array(points));
    out.insert("display_total".into(), json!(format(&total, &fmt)));
    out.insert("total".into(), total);
    out.insert("max".into(), int_or_float(max));
    out.insert("group".into(), json!(group));
    Ok(out)
}

/// `max(1, ...)` do PHP: um inteiro quando nao tem fracao.
fn int_or_float(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 9.0e15 { json!(v as i64) } else { json!(v) }
}

/// `groupColumn`: uma coluna da tabela, ou `relacao.coluna` de um belongsTo (com o JOIN).
async fn group_column(src: &mut Source, group_by: &str) -> Out<String> {
    if group_by.is_empty() {
        return Err(Fail::Def("A breakdown widget needs \"group_by\".".into()));
    }
    if let Some((name, column)) = group_by.split_once('.')
        && name != src.table
    {
        let table = src.table.clone();
        if let Some(hops) = crate::relations::resolve(&mut src.catalog, &table, name, None).await? {
            let hop = &hops[0];
            if hops.len() != 1 || !hop.belongs_to {
                return Err(Fail::Def(format!("\"{name}\" is not a belongsTo relation (breakdown groups by a belongsTo).")));
            }
            if !is_safe(column) || column.contains('.') || HIDDEN.contains(&column) {
                return Err(Fail::Def(format!("\"{column}\" cannot be grouped by.")));
            }
            src.query = src.query.clone().left_join(format!("{} as ptah_bd", hop.table).as_str(), col(format!("ptah_bd.{}", hop.key)).eq(col(format!("{table}.{}", hop.parent_key))));
            return Ok(format!("ptah_bd.{column}"));
        }
    }
    let qualified = src.column(group_by)?;
    let bare = group_by.rsplit('.').next().unwrap_or(group_by);
    if HIDDEN.contains(&bare) {
        return Err(Fail::Def(format!("\"{group_by}\" cannot be grouped by.")));
    }
    Ok(qualified)
}

async fn breakdown(w: &Map<String, Value>, company: i64, today: Date) -> Out<Map<String, Value>> {
    let mut src = source(w, company).await?;
    apply_period(&mut src, w, today).await?;
    let group_col = group_column(&mut src, &text(w, "group_by")).await?;
    breakdown_of(src, w, group_col).await
}

async fn breakdown_of(src: Source, w: &Map<String, Value>, group_col: String) -> Out<Map<String, Value>> {
    let (aggregate, field) = aggregate_of(&src, w)?;
    let limit = int(w, "limit", 5).clamp(1, 20) as u64;
    let fmt = text_or(w, "format", "number");
    let g = col(group_col.as_str());
    let mut select = vec![g.clone().alias("ptah_g"), col("*").count().alias("ptah_n")];
    if let Some(f) = &field {
        select.push(col(f.as_str()).sum().alias("ptah_s"));
    }
    let order = match (aggregate.as_str(), &field) {
        ("sum", Some(f)) => col(f.as_str()).sum(),
        ("avg", Some(f)) => col(f.as_str()).avg(),
        _ => col("*").count(),
    };
    let grouped = src.query.clone().unordered().select(select).group_by([g.clone()]);
    // O grupo desempata: duas barras iguais nao trocam de lugar a cada visita. Uma soma de nada vale
    // 0 e o grupo sem valor e o ultimo do empate, nos dois bancos.
    let amount = db::expr(db::raw!("coalesce({order}, 0)"));
    let empty = db::expr(db::raw!("case when {g} is null then 1 else 0 end"));
    let rows = grouped.order_by(amount.desc()).order_by(empty.asc()).order_by(g.asc()).limit(limit).get::<JsonRow>().await?;
    let mut totals_select = vec![col("*").count().alias("ptah_n")];
    if let Some(f) = &field {
        totals_select.push(col(f.as_str()).sum().alias("ptah_s"));
    }
    let totals = src.query.clone().unordered().select(totals_select).first::<JsonRow>().await?.map(|JsonRow(r)| r).unwrap_or_default();
    let (total_n, total_s) = (number(&totals, "ptah_n") as i64, src.sum(&totals));
    let labels = w.get("labels").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut items = Vec::new();
    let mut values: Vec<f64> = Vec::new();
    let (mut top_n, mut top_s) = (0_i64, 0.0_f64);
    for JsonRow(row) in rows {
        let raw = match row.get("ptah_g") {
            // Como texto seria vazio: um grupo sem nome.
            Some(Value::Bool(false)) => json!(0),
            other => other.cloned().unwrap_or(Value::Null),
        };
        let (count, sum) = (number(&row, "ptah_n") as i64, src.sum(&row));
        let value = fold(&aggregate, count, sum);
        let (key, reads) = crate::listing_charts::moment(&crate::render::php_string(&raw));
        let label = if raw.is_null() || raw.as_str() == Some("") {
            t("dashboard_no_value").to_owned()
        } else {
            labels.get(&key).filter(|v| !v.is_null()).map_or(reads, scalar_text)
        };
        values.push(crate::php::float_of(&value));
        let mut item = json!({ "label": label, "display": format(&value, &fmt), "value": value });
        if src.listing {
            item["filter"] = json!(if raw.is_null() { "null".to_owned() } else { format!("={key}") });
        }
        items.push(item);
        top_n += count;
        top_s += sum;
    }
    if total_n > top_n {
        let value = fold(&aggregate, total_n - top_n, total_s - top_s);
        values.push(crate::php::float_of(&value));
        let mut item = json!({ "label": t("dashboard_others"), "display": format(&value, &fmt), "value": value, "others": true });
        if src.listing {
            item["filter"] = Value::Null;
        }
        items.push(item);
    }
    let total = fold(&aggregate, total_n, total_s);
    let max = values.iter().copied().fold(1.0_f64, f64::max);
    let mut out = Map::new();
    out.insert("items".into(), Value::Array(items));
    out.insert("display_total".into(), json!(format(&total, &fmt)));
    out.insert("total".into(), total);
    out.insert("max".into(), int_or_float(max));
    Ok(out)
}

/// Um grafico sobre a listagem (`DashboardService::chart`): `query` e a dela, sem a barra do
/// proprio grafico. Uma falha vira o erro do grafico, sem derrubar os outros.
pub(crate) async fn chart(chart: &crate::listing_charts::ListingChart, table: &str, query: db::Builder, catalog: Catalog) -> Map<String, Value> {
    let w = &chart.widget;
    let mut src = Source { table: table.to_owned(), query, catalog, listing: true, cents: chart.cents };
    let drawn = if chart.is_trend() {
        trend_of(src, w, laravel::time::today()).await
    } else {
        let group = match &chart.relation {
            Some(hop) => {
                src.query = src.query.left_join(format!("{} as ptah_bd", hop.table).as_str(), col(format!("ptah_bd.{}", hop.key)).eq(col(format!("{table}.{}", hop.parent_key))));
                format!("ptah_bd.{}", chart.column)
            }
            None => chart.column.clone(),
        };
        breakdown_of(src, w, group).await
    };
    let mut out = Map::new();
    out.insert("error".into(), Value::Null);
    match drawn {
        Ok(values) => out.extend(values),
        Err(fail) => {
            let message = match fail {
                Fail::Def(m) => m,
                Fail::Db(e) => e.to_string(),
            };
            tracing::warn!(chart = %chart.key, error = %message, "[ptah] chart of a listing failed");
            out.insert("error".into(), json!(widget_error(&message, laravel::config().app.debug)));
        }
    }
    out.insert("key".into(), json!(chart.key));
    out.insert("type".into(), json!(text(w, "type")));
    out.insert("label".into(), json!(text(w, "label")));
    out.insert("color".into(), json!(text_or(w, "color", "primary")));
    out
}

/// Uma celula do `latest`: o valor do banco como texto. Uma data sai como o resto do pacote a
/// mostra, `d/m/Y H:i:s` (o `cell()` do `DashboardService` do PHP 1.67.3; antes a celula de uma
/// coluna com cast de data ficava vazia no PHP).
fn cell(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => {
            let b = s.as_bytes();
            let is_date = s.len() >= 10 && b[4] == b'-' && b[7] == b'-' && [0, 1, 2, 3, 5, 6, 8, 9].iter().all(|i| b[*i].is_ascii_digit());
            let br = |s: &str| format!("{}/{}/{}", &s[8..10], &s[5..7], &s[..4]);
            if is_date && s.len() >= 19 && matches!(b[10], b'T' | b' ') && b[13] == b':' && b[16] == b':' {
                // `2026-12-02T10:00:00(.000)(Z)` ou `2026-12-02 10:00:00` → `02/12/2026 10:00:00`.
                format!("{} {}", br(s), &s[11..19])
            } else if is_date && s.len() == 10 {
                // Uma coluna `date` (cast `date` no PHP: um Carbon a meia-noite).
                format!("{} 00:00:00", br(s))
            } else {
                s.clone()
            }
        }
        Some(v @ (Value::Number(_) | Value::Bool(_))) => crate::render::php_string(v),
        _ => String::new(),
    }
}

async fn latest(w: &Map<String, Value>, company: i64) -> Out<Map<String, Value>> {
    let mut src = source(w, company).await?;
    let columns: Vec<String> = w
        .get("columns")
        .map(|c| match c {
            Value::Array(a) => a.iter().map(scalar_text).collect(),
            other => vec![scalar_text(other)],
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|c| is_safe(c) && !HIDDEN.contains(&c.as_str()))
        .filter(|c| !crate::screens::hidden_columns(&src.table).contains(c))
        .collect();
    if columns.is_empty() {
        return Err(Fail::Def("A latest widget needs \"columns\".".into()));
    }
    let table = src.table.clone();
    let default = if src.catalog.has_column(&table, "created_at").await? { "created_at" } else { "id" };
    let order = src.column(&text_or(w, "date_field", default))?;
    let limit = int(w, "limit", 5).clamp(1, 50) as u64;
    let rows = src.query.select([format!("{table}.*")]).order_by(col(order.as_str()).desc()).limit(limit).get::<JsonRow>().await?;
    let rows: Vec<Value> = rows.into_iter().map(|JsonRow(r)| json!(columns.iter().map(|c| cell(r.get(c))).collect::<Vec<_>>())).collect();
    let mut out = Map::new();
    out.insert("columns".into(), json!(columns));
    out.insert("rows".into(), Value::Array(rows));
    Ok(out)
}

async fn data(widget: &Widget, company: i64) -> Out<Map<String, Value>> {
    let w = &widget.map;
    if let Some(stat) = &widget.stat {
        let (number, color) = stat().await?;
        let raw = int_or_float(number);
        let mut out = Map::new();
        out.insert("value".into(), json!(format(&raw, &text_or(w, "format", "number"))));
        out.insert("raw".into(), raw);
        if let Some(color) = color {
            out.insert("color".into(), json!(color));
        }
        return Ok(out);
    }
    let today = laravel::time::today();
    match w.get("type").filter(|v| !v.is_null()).map_or_else(|| "stat".to_owned(), scalar_text).as_str() {
        "stat" => stat(w, company, today).await,
        "trend" => trend(w, company, today).await,
        "latest" => latest(w, company).await,
        "breakdown" => breakdown(w, company, today).await,
        other => Err(Fail::Def(format!("Unknown widget type \"{other}\" (stat, trend, breakdown, latest)."))),
    }
}

/// `compute`: o widget calculado (do cache por `cache` segundos, padrao 60, por empresa e usuario).
async fn compute(widget: &Widget, index: usize, company: i64, user: Option<i64>) -> Value {
    let w = &widget.map;
    let color = text(w, "color");
    let link = text(w, "link");
    let mut base = Map::new();
    base.insert("type".into(), json!(text_or(w, "type", "stat")));
    base.insert("label".into(), json!(text(w, "label")));
    base.insert("color".into(), json!(if ["primary", "success", "danger", "warn"].contains(&color.as_str()) { color } else { "primary".into() }));
    base.insert("link".into(), if !link.is_empty() && crate::menu::safe_url(&link) { json!(link) } else { Value::Null });
    base.insert("error".into(), Value::Null);

    let seconds = int(w, "cache", 60).max(0);
    let digest: String = { use md5::Digest; md5::Md5::digest(Value::Object(w.clone()).to_string().as_bytes()).iter().map(|b| format!("{b:02x}")).collect() };
    let key = format!("ptah.dashboard.{index}.{digest}.{company}.{}", user.map(|u| u.to_string()).unwrap_or_default());
    let result: Out<Map<String, Value>> = if seconds > 0 {
        // So o resultado bom vai ao cache; um erro da definicao volta sem passar por ele.
        match cache::get::<Value>(&key).await {
            Ok(Some(Value::Object(hit))) => Ok(hit),
            _ => match data(widget, company).await {
                Ok(fresh) => {
                    let _ = cache::put(&key, &Value::Object(fresh.clone()), seconds.seconds()).await;
                    Ok(fresh)
                }
                Err(e) => Err(e),
            },
        }
    } else {
        data(widget, company).await
    };
    match result {
        Ok(values) => {
            for (k, v) in values {
                if k == "color" {
                    base.insert(k, v);
                } else {
                    base.entry(k).or_insert(v);
                }
            }
        }
        Err(fail) => {
            let message = match &fail {
                Fail::Def(m) => m.clone(),
                Fail::Db(e) => e.to_string(),
            };
            tracing::warn!(widget = %text(w, "label"), error = %message, "[ptah] dashboard widget failed");
            base.insert("error".into(), json!(widget_error(&message, laravel::config().app.debug)));
        }
    }
    Value::Object(base)
}

/// A mensagem de um widget que falhou (1.68.0, `DashboardService::compute` do PHP): a traduzida,
/// nunca a excecao em ingles ("Model ... does not exist."); o detalhe vai ao log e, em debug,
/// entre parenteses.
fn widget_error(detail: &str, debug: bool) -> String {
    let error = t("dashboard_widget_error");
    if debug { format!("{error} ({detail})") } else { error.to_owned() }
}

/// `canSee`: sem `permission`, ou sem o RBAC ativo, todo mundo ve.
async fn can_see(w: &Map<String, Value>, request: &Request) -> laravel::Result<bool> {
    let key = text(w, "permission");
    if key.is_empty() || !crate::modules::current().enforced() {
        return Ok(true);
    }
    crate::permission::can(request, &key, "read").await
}

/// `visibleWidgets`.
pub(crate) async fn visible(request: &Request, group: &str) -> laravel::Result<Vec<Value>> {
    let company = crate::company::current(request).await?.unwrap_or(0);
    let user = crate::permission::service::user_of(request).await?;
    let mut out = Vec::new();
    for (i, widget) in widgets_of(group).iter().enumerate() {
        if !can_see(&widget.map, request).await? {
            continue;
        }
        if let Some(gate) = &widget.gate
            && !gate.allows(request, Action::Read).await?
        {
            continue;
        }
        out.push(compute(widget, i, company, user).await);
    }
    Ok(out)
}

/// `GET /ptah/api/dashboard[?group=]`: os widgets que esta pessoa ve, calculados; sem nenhum
/// declarado, o que os quatro cards padrao mostram (`fallback`).
pub async fn index(request: Request) -> laravel::Result<Json<Value>> {
    let query = crate::admin::query(&request);
    let group = Some(crate::admin::text(&query, "group")).filter(|g| !g.is_empty());
    let data = visible(&request, group.as_deref().unwrap_or(DEFAULT_GROUP)).await?;
    let fallback = if group.is_none() && !has_widgets(DEFAULT_GROUP) {
        let app = &laravel::config().app;
        json!({ "app": app.name, "environment": crate::php::ucfirst(&app.env.to_string()), "laravel": format!("Laravel for Rust {}", laravel::VERSION) })
    } else {
        Value::Null
    };
    Ok(Json(json!({ "data": data, "fallback": fallback })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widget_com_erro_mostra_a_mensagem_traduzida() {
        // 1.68.0: a excecao em ingles so em debug, entre parenteses; fora dele, a traduzida.
        let detail = "Model \"Nope\" does not exist.";
        assert_eq!(widget_error(detail, false), t("dashboard_widget_error"));
        let debug = widget_error(detail, true);
        assert!(debug.starts_with(&format!("{} (", t("dashboard_widget_error"))) && debug.contains("does not exist"), "{debug}");
    }

    #[test]
    fn formatos_e_agregados() {
        assert_eq!(format(&json!(1234), "number"), "1.234");
        assert_eq!(format(&json!(1234.5), "number"), "1.234,50");
        assert_eq!(format(&json!(150.0), "number"), "150");
        assert_eq!(format(&json!(1234.5), "money"), "R$ 1.234,50");
        assert_eq!(format(&json!(12.345), "percent"), "12,3%");
        assert_eq!(fold("count", 3, 10.0), json!(3));
        assert_eq!(fold("sum", 3, 10.005), json!(10.01));
        assert_eq!(fold("avg", 4, 10.0), json!(2.5));
        assert_eq!(fold("avg", 0, 0.0), json!(0));
        assert_eq!(int_or_float(1.0), json!(1));
        assert_eq!(int_or_float(2.5), json!(2.5));
    }

    #[test]
    fn periodos_e_janelas() {
        let today = Date::new(2026, 12, 2).unwrap(); // quarta
        assert_eq!(period_bounds("week", today).unwrap(), Some((Date::new(2026, 11, 29).unwrap(), Date::new(2026, 12, 5).unwrap())));
        assert_eq!(period_bounds("month", today).unwrap(), Some((Date::new(2026, 12, 1).unwrap(), Date::new(2026, 12, 31).unwrap())));
        assert_eq!(period_bounds("all", today).unwrap(), None);
        assert!(matches!(period_bounds("decade", today), Err(Fail::Def(m)) if m == "Unknown period \"decade\" (today, week, month, year, all)."));
        let (from, step, bucket, label) = trend_window("day", 30, today).unwrap();
        assert_eq!(from, Date::new(2026, 11, 3).unwrap());
        assert_eq!(step(from), Date::new(2026, 11, 4).unwrap());
        assert_eq!(bucket(from), from);
        assert_eq!(label(from), "03/11");
        let (from, _, bucket, _) = trend_window("week", 30, today).unwrap();
        assert_eq!(from, Date::new(2026, 11, 8).unwrap(), "4 semanas, comecando no domingo");
        assert_eq!(bucket(today), Date::new(2026, 11, 29).unwrap());
        let (from, step, _, label) = trend_window("month", 365, today).unwrap();
        assert_eq!(from, Date::new(2026, 1, 1).unwrap(), "12 meses");
        assert_eq!(step(Date::new(2026, 1, 31).unwrap()), Date::new(2026, 2, 28).unwrap(), "sem transbordar");
        assert_eq!(label(from), "01/2026");
        assert!(trend_window("hour", 30, today).is_err());
    }

    #[test]
    fn construtor_e_celula() {
        let w = Widget::stat("Clientes").table("customers").filter("status", "=", json!("active")).filter("deleted_at", "null", Value::Null).value().clone();
        assert_eq!(w["where"], json!([["status", "=", "active"], ["deleted_at", "null", null]]));
        assert_eq!(w["type"], "stat");
        let w = Widget::from_json(json!({"type": "latest", "model": "App\\Models\\Customer", "columns": ["name"]})).value().clone();
        assert_eq!(w["model"], "App\\Models\\Customer");
        // Data nunca vazia: o formato do PHP 1.67.3 (d/m/Y H:i:s).
        assert_eq!(cell(Some(&json!("2026-12-02T10:11:12.000000Z"))), "02/12/2026 10:11:12");
        assert_eq!(cell(Some(&json!("2026-12-02 10:11:12"))), "02/12/2026 10:11:12");
        assert_eq!(cell(Some(&json!("2026-12-02"))), "02/12/2026 00:00:00");
        assert_eq!(cell(Some(&json!("2026-12-0x"))), "2026-12-0x");
        assert_eq!(cell(Some(&json!("Ana"))), "Ana");
        assert_eq!(cell(Some(&json!(true))), "1");
        assert_eq!(cell(Some(&json!({"a": 1}))), "");
        assert_eq!(cell(None), "");
    }
}
