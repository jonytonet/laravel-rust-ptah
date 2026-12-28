//! Kanban e calendario (F4-A): o `HasCrudBoards` + `BoardsApiController` do PHP.
//!
//! ```json
//! "kanbanConfig":   { "field": "status", "title": "name", "limit": 50, "locked": ["done"],
//!                     "transitions": { "open": ["doing"] }, "lockedMessage": "..." },
//! "calendarConfig": { "start": "due_on", "end": "ends_on", "title": "name" }
//! ```
//!
//! Os dois sao a MESMA listagem da tabela (`base_query`): busca, filtros, empresa, travas — nenhum
//! mostra uma linha que a tabela nao mostraria. Mover um card e uma edicao de um campo, com o que a
//! edicao do formulario tem: a permissao de editar, o valor conferido contra as opcoes, as colunas
//! travadas e as transicoes, o registro relido pelo escopo, os hooks, o carimbo, o historico.
//!
//! O que sai e lista fechada: um card e id, titulo e subtitulo (sem colunas negadas nem escondidas);
//! a config nunca viaja. `with` (no PHP, as relacoes carregadas para um accessor no titulo): sem
//! models nao ha accessor, entao no Rust um `title` `relacao.coluna` cuja relacao esta em `with`
//! (`"with": ["customer"], "title": "customer.name"`) e lido pela relacao (belongsTo, uma consulta
//! por passo para o quadro inteiro); sem `with`, ou uma relacao que nao resolve, o titulo segue a
//! regra de sempre.

use laravel::db::{self, col};
use laravel::prelude::*;
use laravel::time::Span;
use laravel::time::civil::{Date, Time};
use serde_json::{Map, Value, json};

use crate::config::{HIDDEN, ScreenConfig, scalar_text};
use crate::lang::t;
use crate::row::JsonRow;
use crate::runtime::Runtime;

const KANBAN_LIMIT: i64 = 50;
/// A coluna dos registros cujo valor nao e uma das opcoes. Nunca e destino.
pub const KANBAN_OTHER: &str = "__ptah_other__";
const CALENDAR_LIMIT: usize = 500;

fn section<'a>(cfg: &'a ScreenConfig, name: &str) -> Option<&'a Map<String, Value>> {
    cfg.key(name).and_then(Value::as_object)
}

fn text_of(cfg: &ScreenConfig, name: &str, key: &str) -> String {
    section(cfg, name).and_then(|s| s.get(key)).filter(|v| !v.is_null()).map(scalar_text).unwrap_or_default()
}

fn strings(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(list)) => list.iter().map(scalar_text).collect(),
        Some(Value::Null) | None => Vec::new(),
        Some(other) => vec![scalar_text(other)],
    }
}

// ── O que esta ligado ───────────────────────────────────────────────────────

/// (rotulo, valor) das opcoes do campo do kanban, na ordem das opcoes; `kanbanConfig.columns` (uma
/// lista de valores) poe as colunas que nomeia primeiro, nessa ordem (1.69.3 do PHP).
pub(crate) fn kanban_options(cfg: &ScreenConfig) -> Vec<(String, String)> {
    let field = text_of(cfg, "kanbanConfig", "field");
    let mut options = cfg.cols.iter().find(|c| c.field == field).and_then(|c| c.options.clone()).unwrap_or_default();
    if let Some(Value::Array(wanted)) = section(cfg, "kanbanConfig").and_then(|s| s.get("columns")) {
        let mut ordered = Vec::with_capacity(options.len());
        for key in wanted.iter().map(scalar_text) {
            if let Some(at) = options.iter().position(|(l, v)| *v == key || *l == key) {
                ordered.push(options.remove(at));
            }
        }
        ordered.append(&mut options);
        options = ordered;
    }
    options
}

/// `kanbanEnabled`: o campo, com opcoes, nao negado (e uma coluna da tabela).
pub(crate) fn kanban_enabled(cfg: &ScreenConfig) -> bool {
    let field = text_of(cfg, "kanbanConfig", "field");
    !field.is_empty() && !kanban_options(cfg).is_empty() && !cfg.denied.contains(&field) && cfg.has_column(&field)
}

/// `calendarEnabled`: o inicio e uma coluna da tabela, nao negada.
pub(crate) fn calendar_enabled(cfg: &ScreenConfig) -> bool {
    let start = text_of(cfg, "calendarConfig", "start");
    !start.is_empty() && !cfg.denied.contains(&start) && crate::catalog::is_plain(&start) && cfg.has_column(&start)
}

fn locked(cfg: &ScreenConfig) -> Vec<String> {
    strings(section(cfg, "kanbanConfig").and_then(|s| s.get("locked")))
}

/// `kanbanAllowed`: as colunas travadas nao recebem nem deixam sair; com `transitions`, so as
/// mudancas listadas existem (uma origem fora da lista nao vai a lugar nenhum).
pub(crate) fn kanban_allowed(cfg: &ScreenConfig, from: &str, to: &str) -> bool {
    let locked = locked(cfg);
    let values: Vec<String> = kanban_options(cfg).into_iter().map(|(_, v)| v).collect();
    if from == to || locked.iter().any(|l| l == to || l == from) || !values.iter().any(|v| v == to) {
        return false;
    }
    match section(cfg, "kanbanConfig").and_then(|s| s.get("transitions")) {
        Some(Value::Object(map)) => strings(map.get(from)).iter().any(|v| v == to),
        // Uma lista (o array do PHP com chaves 0..n): a origem e o indice.
        Some(Value::Array(list)) => from.parse::<usize>().ok().and_then(|i| list.get(i)).is_some_and(|v| strings(Some(v)).iter().any(|x| x == to)),
        _ => true,
    }
}

/// `kanbanTargets`: de onde → para onde um card pode ir (a coluna "outros" vai a toda coluna nao travada).
pub(crate) fn kanban_targets(cfg: &ScreenConfig) -> Map<String, Value> {
    let values: Vec<String> = kanban_options(cfg).into_iter().map(|(_, v)| v).collect();
    let locked = locked(cfg);
    let mut map = Map::new();
    for from in values.iter().cloned().chain(std::iter::once(KANBAN_OTHER.to_owned())) {
        let to: Vec<String> = values
            .iter()
            .filter(|to| if from == KANBAN_OTHER { !locked.contains(to) } else { kanban_allowed(cfg, &from, to) })
            .cloned()
            .collect();
        map.insert(from, json!(to));
    }
    map
}

/// `boardCard`: o titulo (o campo `title`, senao a primeira coluna de texto visivel) e o subtitulo
/// (a proxima). Colunas negadas e escondidas nunca aparecem.
pub(crate) fn card(cfg: &ScreenConfig, section_name: &str, row: &Map<String, Value>) -> Value {
    let mut fields: Vec<String> = Vec::new();
    let title = text_of(cfg, section_name, "title");
    if !title.is_empty() && !cfg.denied.contains(&title) && !cfg.is_hidden(&title) {
        fields.push(title);
    }
    for c in &cfg.cols {
        let f = &c.field;
        if f.is_empty() || f == "id" || f.contains('.') || c.kind == "action" || cfg.denied.contains(f) || cfg.is_hidden(f) || fields.contains(f) || !["text", "textarea", "email", ""].contains(&c.kind.as_str()) {
            continue;
        }
        fields.push(f.clone());
        if fields.len() >= 2 {
            break;
        }
    }
    let value = |f: Option<&String>| -> String {
        match f.and_then(|f| row.get(f)) {
            Some(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) => crate::render::php_string(v).trim().to_owned(),
            _ => String::new(),
        }
    };
    let id = row.get("id").cloned().unwrap_or(Value::Null);
    let id = match id {
        Value::Number(_) => id,
        Value::String(_) | Value::Bool(_) => Value::String(scalar_text(&id)),
        _ => Value::String(String::new()),
    };
    let shown = value(fields.first());
    json!({
        "id": id,
        "title": if shown.is_empty() { format!("#{}", scalar_text(&id)) } else { shown },
        "subtitle": value(fields.get(1)),
    })
}

/// `kanbanCard` (1.68.0): o card do quadro com o style da linha (`contitionStyles`) — o mesmo
/// `render::row_style` da listagem, cru ou null. Todo card leva: o da coluna travada e o de "outros
/// valores" tambem. O cliente aplica `rowStyle()` (texto legivel), como na linha. O calendario nao.
pub(crate) fn kanban_card(cfg: &ScreenConfig, row: &Map<String, Value>) -> Value {
    let mut item = card(cfg, "kanbanConfig", row);
    item["style"] = crate::render::row_style(cfg, row).map_or(Value::Null, Value::String);
    item
}

// ── O quadro ────────────────────────────────────────────────────────────────

impl Runtime {
    /// `kanbanColumns`: uma coluna por opcao (+ "outros valores" quando algum registro esta fora).
    pub(crate) async fn kanban_columns(&mut self) -> laravel::Result<Vec<Value>> {
        if !kanban_enabled(&self.cfg) {
            return Ok(Vec::new());
        }
        let table = self.cfg.table.clone();
        let field = text_of(&self.cfg, "kanbanConfig", "field");
        let qualified = format!("{table}.{field}");
        let kind = self.cfg.column_type(&field).unwrap_or("text").to_owned();
        let limit = section(&self.cfg, "kanbanConfig").and_then(|s| s.get("limit")).map_or(KANBAN_LIMIT, |v| crate::php::float_of(v) as i64).max(1) as u64;
        let locked = locked(&self.cfg);
        let options = kanban_options(&self.cfg);
        let mut columns = Vec::new();
        for (label, value) in &options {
            let (total, cards) = match crate::filters::bind(&kind, value) {
                Some(bound) => {
                    let query = self.base_query().await?.filter(col(qualified.as_str()).eq(bound));
                    let total = query.count().await?;
                    let rows: Vec<Map<String, Value>> = query.order_by(col(format!("{table}.id")).desc()).limit(limit).get::<JsonRow>().await?.into_iter().map(|JsonRow(r)| r).collect();
                    (total, self.board_cards("kanbanConfig", rows).await?)
                }
                // Uma opcao que nao cabe no tipo da coluna nunca tem registro.
                None => (0, Vec::new()),
            };
            columns.push(json!({ "label": label, "value": value, "total": total, "locked": locked.contains(value), "other": false, "cards": cards }));
        }
        // Valor fora das opcoes (ou vazio): sem esta coluna o registro sumiria do quadro sem aviso.
        let bound: Vec<db::Value<'static>> = options.iter().filter_map(|(_, v)| crate::filters::bind(&kind, v)).collect();
        let outside = if bound.is_empty() { col(qualified.as_str()).is_null() | col(qualified.as_str()).is_not_null() } else { col(qualified.as_str()).is_not_in(bound) | col(qualified.as_str()).is_null() };
        let query = self.base_query().await?.filter(outside);
        let total = query.count().await?;
        if total > 0 {
            let rows: Vec<Map<String, Value>> = query.order_by(col(format!("{table}.id")).desc()).limit(limit).get::<JsonRow>().await?.into_iter().map(|JsonRow(r)| r).collect();
            let cards = self.board_cards("kanbanConfig", rows).await?;
            columns.push(json!({ "label": t("kanban_other"), "value": KANBAN_OTHER, "total": total, "locked": locked.iter().any(|l| l == KANBAN_OTHER), "other": true, "cards": cards }));
        }
        Ok(columns)
    }

    /// Os cards de linhas cruas (o titulo pela relacao do `with`, quando configurado).
    async fn board_cards(&mut self, section_name: &str, rows: Vec<Map<String, Value>>) -> laravel::Result<Vec<Value>> {
        let titles = self.relation_titles(section_name, &rows).await?;
        Ok(rows
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                // Sobre a linha ja sem as colunas negadas, como na listagem.
                let row = self.visible_row(row);
                let mut item = if section_name == "kanbanConfig" { kanban_card(&self.cfg, &row) } else { card(&self.cfg, section_name, &row) };
                if let Some(title) = titles.as_ref().and_then(|t| t.get(i).cloned().flatten()) {
                    item["title"] = Value::String(title);
                }
                item
            })
            .collect())
    }

    /// `with` no Rust: o `title` `relacao.coluna` lido pela relacao, para todas as linhas de uma vez.
    /// None quando o titulo nao e de relacao, a relacao nao esta em `with` ou nao resolve.
    async fn relation_titles(&mut self, section_name: &str, rows: &[Map<String, Value>]) -> laravel::Result<Option<Vec<Option<String>>>> {
        let title = text_of(&self.cfg, section_name, "title");
        let Some((path, column)) = title.rsplit_once('.') else { return Ok(None) };
        let with = strings(section(&self.cfg, section_name).and_then(|s| s.get("with")));
        if !with.iter().any(|w| w == path) || !crate::catalog::is_plain(column) || HIDDEN.contains(&column) || rows.is_empty() {
            return Ok(None);
        }
        let table = self.cfg.table.clone();
        let Some(hops) = crate::relations::resolve(&mut self.catalog, &table, path, self.cfg.raw.get("relations")).await? else { return Ok(None) };
        let last = hops.last().map(|h| h.table.clone()).unwrap_or_default();
        // A chave da ligacao nao pode ser uma coluna negada a esta pessoa.
        if hops.iter().any(|h| !h.belongs_to) || self.cfg.denied.contains(&hops[0].parent_key) || !self.catalog.has_column(&last, column).await? {
            return Ok(None);
        }
        let values = crate::relations::load_values(&hops, column, rows).await?;
        Ok(Some(
            values
                .into_iter()
                .map(|v| v.filter(|v| !v.is_array() && !v.is_object()).map(|v| crate::render::php_string(&v).trim().to_owned()).filter(|s| !s.is_empty()))
                .collect(),
        ))
    }
}

/// `GET {screen}/kanban`: o quadro com o estado da listagem que o cliente mostra.
pub async fn kanban(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let mut crud = Runtime::new(&key, &request, false).await?;
    if !kanban_enabled(&crud.cfg) {
        laravel::abort!(404);
    }
    let input = crate::qs::listify(crate::qs::parse(request.uri().query().unwrap_or_default()));
    crud.apply_state(&input).await?;
    let can_move = crud.perms.update;
    let columns = crud.kanban_columns().await?;
    let options: Vec<Value> = kanban_options(&crud.cfg).into_iter().map(|(label, value)| json!({ "label": label, "value": value })).collect();
    Ok(Json(json!({
        "columns": columns,
        "options": options,
        // Sem editar nao ha para onde mover: nem alca nem "Mover para".
        "targets": if can_move { Value::Object(kanban_targets(&crud.cfg)) } else { json!({}) },
        "can_move": can_move,
        "locked_message": text_of(&crud.cfg, "kanbanConfig", "lockedMessage"),
    })))
}

fn refused(text: String, level: &str) -> Response {
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "messages": [{ "text": text, "level": level }] }))).into_response()
}

/// `POST {screen}/{id}/move {value}`: 200 movido; 422 recusado (com o motivo, o card volta); 404 o
/// registro nao esta nesta tela.
pub async fn move_card(Params((key, id)): Params<(String, String)>, request: Request) -> laravel::Result<Response> {
    let crud = Runtime::new(&key, &request, false).await?;
    if !crud.perms.update {
        return Err(laravel::abort_with(403, t("crud_permission_denied")));
    }
    if !kanban_enabled(&crud.cfg) {
        laravel::abort!(404);
    }
    let body: Value = request.json().unwrap_or(Value::Null);
    let value = match body.get("value") {
        Some(v @ Value::String(_)) => Some(scalar_text(v)),
        Some(v @ Value::Number(n)) if n.is_i64() || n.is_u64() => Some(scalar_text(v)),
        _ => None,
    };
    let options: Vec<String> = kanban_options(&crud.cfg).into_iter().map(|(_, v)| v).collect();
    let Some(value) = value.filter(|v| options.contains(v)) else {
        return Ok(refused(t("kanban_move_not_allowed").to_owned(), "warn"));
    };
    if crate::details::row_id(&Value::String(id.clone())).is_none() {
        laravel::abort!(404);
    }
    // O registro inteiro pelo escopo da tela (empresa, travas): fora dele, 404 como um show.
    let table = crud.cfg.table.clone();
    let Some(key_db) = crate::filters::bind(crud.cfg.column_type("id").unwrap_or("bigint"), &id) else { laravel::abort!(404) };
    let Some(JsonRow(record)) = crud.scoped_query(false).filter(col(format!("{table}.id")).eq(key_db)).first::<JsonRow>().await? else { laravel::abort!(404) };
    let field = text_of(&crud.cfg, "kanbanConfig", "field");
    let from = record.get(&field).filter(|v| !v.is_null()).map(scalar_text).unwrap_or_default();
    // O destino vem do cliente: a regra de transicao vale aqui tambem.
    let origin = if options.contains(&from) { from } else { KANBAN_OTHER.to_owned() };
    // A coluna em que a pessoa viu o card: outra pessoa pode te-lo movido.
    let seen = body.get("from").filter(|v| v.is_string() || v.is_number()).map(scalar_text);
    if seen.is_some_and(|seen| seen != origin) && crate::conflict::enabled(&crud.cfg) {
        return Ok(refused(t("kanban_already_moved").to_owned(), "warn"));
    }
    let allowed = kanban_targets(&crud.cfg).get(&origin).and_then(Value::as_array).is_some_and(|to| to.iter().any(|v| v.as_str() == Some(value.as_str())));
    if !allowed {
        let message = Some(text_of(&crud.cfg, "kanbanConfig", "lockedMessage")).filter(|m| !m.is_empty()).unwrap_or_else(|| t("kanban_move_not_allowed").to_owned());
        return Ok(refused(message, "warn"));
    }
    let mut data = Map::new();
    data.insert(field, Value::String(value));
    let ctx = crate::hooks::HookContext { screen: &crud.screen.key, table: &table, request: &request };
    match crate::write::update(&crud.screen, &crud.cfg, &request, crud.scope.as_ref(), &record, data).await {
        Ok(_) => Ok(Json(json!({ "ok": true, "messages": [{ "text": t("toast_saved"), "level": "success" }] })).into_response()),
        Err(error) => Ok(refused(error.message(&ctx, "before_update"), "danger")),
    }
}

// ── O calendario ────────────────────────────────────────────────────────────

/// O primeiro dia do mes `Y-m`; um mes fora de 01-12 (`2026-13`, `2026-00`), um ano fora de
/// 1900-2199 (`0000-01`, `9999-12`) ou outro texto, o mes de hoje. (O `createFromFormat('!Y-m')`
/// do PHP transbordava: `2026-13` virava janeiro de 2027 — corrigido nos dois lados; a faixa de
/// anos e a do `calendarStart`/`calendarGoTo` do PHP 1.67.3.)
/// Os anos que o calendario abre (o `(19|20|21)\d{2}` do PHP).
const YEARS: std::ops::RangeInclusive<i16> = 1900..=2199;

pub(crate) fn month_start(month: &str, today: Date) -> Date {
    let valid = month.len() == 7 && month.as_bytes()[4] == b'-' && month[..4].bytes().all(|b| b.is_ascii_digit()) && month[5..].bytes().all(|b| b.is_ascii_digit());
    if valid {
        let (y, m): (i16, i8) = (month[..4].parse().unwrap_or(0), month[5..].parse().unwrap_or(0));
        if (1..=12).contains(&m)
            && YEARS.contains(&y)
            && let Ok(d) = Date::new(y, m, 1)
        {
            return d;
        }
    }
    today.first_of_month()
}

fn add_months(d: Date, months: i64) -> Date {
    d.checked_add(Span::new().months(months)).unwrap_or(d)
}

fn add_days(d: Date, days: i64) -> Date {
    d.checked_add(Span::new().days(days)).unwrap_or(d)
}

fn ym(d: Date) -> String {
    format!("{:04}-{:02}", d.year(), d.month())
}

/// O domingo da semana de `d` e o sabado da semana do fim do mes (a grade do PHP).
pub(crate) fn grid_bounds(month: Date) -> (Date, Date) {
    let start = add_days(month, -i64::from(month.weekday().to_sunday_zero_offset()));
    let last = month.last_of_month();
    let end = add_days(last, 6 - i64::from(last.weekday().to_sunday_zero_offset()));
    (start, end)
}

/// A data (sem hora) de um valor do banco.
fn day_of(value: Option<&Value>) -> Option<Date> {
    let text = value.filter(|v| !v.is_null()).map(scalar_text)?;
    crate::php::parse_datetime(&text).map(|dt| dt.date())
}

impl Runtime {
    /// `calendarGrid`: as semanas (domingo primeiro) do mes, cada dia com os registros.
    pub(crate) async fn calendar_grid(&mut self, month: Date, today: Date) -> laravel::Result<Value> {
        let (grid_start, grid_end) = grid_bounds(month);
        let mut by_date: std::collections::BTreeMap<Date, Vec<Value>> = std::collections::BTreeMap::new();
        let mut overflow = false;
        if calendar_enabled(&self.cfg) {
            let table = self.cfg.table.clone();
            let start = text_of(&self.cfg, "calendarConfig", "start");
            let end = Some(text_of(&self.cfg, "calendarConfig", "end"))
                .filter(|e| !e.is_empty() && crate::catalog::is_plain(e) && self.cfg.has_column(e) && !self.cfg.denied.contains(e));
            let start_kind = self.cfg.column_type(&start).unwrap_or("date").to_owned();
            let from = crate::filters::temporal(&start_kind, grid_start.to_datetime(Time::midnight()));
            let to = crate::filters::temporal(&start_kind, grid_end.to_datetime(Time::new(23, 59, 59, 0).unwrap_or(Time::midnight())));
            let qs = col(format!("{table}.{start}"));
            let mut window = qs.clone().ge(from.clone()) & qs.clone().le(to);
            if let Some(end) = &end {
                // Um evento que comeca antes do mes e termina nele tambem aparece.
                let end_kind = self.cfg.column_type(end).unwrap_or("date").to_owned();
                let since = crate::filters::temporal(&end_kind, grid_start.to_datetime(Time::midnight()));
                window = window | (qs.clone().lt(from) & col(format!("{table}.{end}")).ge(since));
            }
            let rows = self.base_query().await?.filter(window).order_by(qs.asc()).limit((CALENDAR_LIMIT + 1) as u64).get::<JsonRow>().await?;
            overflow = rows.len() > CALENDAR_LIMIT;
            let rows: Vec<Map<String, Value>> = rows.into_iter().take(CALENDAR_LIMIT).map(|JsonRow(r)| r).collect();
            let items = self.board_cards("calendarConfig", rows.clone()).await?;
            for (row, item) in rows.into_iter().zip(items) {
                let row = self.visible_row(row);
                let Some(first) = day_of(row.get(&start)) else { continue };
                let last = end.as_ref().and_then(|e| day_of(row.get(e))).unwrap_or(first);
                let mut d = first.max(grid_start);
                while d <= last.min(grid_end) {
                    by_date.entry(d).or_default().push(item.clone());
                    d = add_days(d, 1);
                }
            }
        }
        let mut weeks: Vec<Vec<Value>> = Vec::new();
        let mut d = grid_start;
        while d <= grid_end {
            if weeks.last().is_none_or(|w| w.len() == 7) {
                weeks.push(Vec::new());
            }
            if let Some(week) = weeks.last_mut() {
                week.push(json!({
                    "date": d.to_string(), "day": d.day(), "in_month": ym(d) == ym(month), "today": d == today,
                    "items": by_date.get(&d).cloned().unwrap_or_default(),
                }));
            }
            d = add_days(d, 1);
        }
        let empty = by_date.is_empty();
        // Mes vazio (1.61.0): diz que esta vazio e aponta o mes com registro mais proximo.
        let nearest = if empty { self.calendar_nearest(month).await } else { None };
        Ok(json!({ "month": ym(month), "weeks": weeks, "overflow": overflow, "empty": empty, "nearest": nearest }))
    }

    /// `Y-m` do registro mais perto do mes (antes ou depois), ou None.
    async fn calendar_nearest(&mut self, month: Date) -> Option<String> {
        if !calendar_enabled(&self.cfg) {
            return None;
        }
        let table = self.cfg.table.clone();
        let start = text_of(&self.cfg, "calendarConfig", "start");
        let kind = self.cfg.column_type(&start).unwrap_or("date").to_owned();
        let first = month.first_of_month();
        let last = month.last_of_month();
        let qs = || col(format!("{table}.{start}"));
        let from = crate::filters::temporal(&kind, first.to_datetime(Time::midnight()));
        let to = crate::filters::temporal(&kind, last.to_datetime(Time::new(23, 59, 59, 0).unwrap_or(Time::midnight())));
        let pick = |rows: Vec<JsonRow>| rows.into_iter().next().and_then(|JsonRow(r)| day_of(r.get("__ptah_d")));
        let next = match self.base_query().await {
            Ok(q) => q.select([qs().alias("__ptah_d")]).filter(qs().gt(to)).order_by(qs().asc()).limit(1).get::<JsonRow>().await.ok().and_then(pick),
            Err(_) => None,
        };
        let prev = match self.base_query().await {
            Ok(q) => q.select([qs().alias("__ptah_d")]).filter(qs().lt(from)).order_by(qs().desc()).limit(1).get::<JsonRow>().await.ok().and_then(pick),
            Err(_) => None,
        };
        let chosen = match (prev, next) {
            (None, None) => None,
            (Some(p), None) => Some(p),
            (None, Some(n)) => Some(n),
            // O mais perto; empate fica com o anterior (`<=` do PHP).
            (Some(p), Some(n)) => Some(if (first - p).get_days().abs() <= (n - last).get_days().abs() { p } else { n }),
        };
        chosen.map(ym)
    }
}

/// `GET {screen}/calendar?month=Y-m&shift=N`: um mes do calendario.
pub async fn calendar(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let mut crud = Runtime::new(&key, &request, false).await?;
    if !calendar_enabled(&crud.cfg) {
        laravel::abort!(404);
    }
    let input = crate::qs::listify(crate::qs::parse(request.uri().query().unwrap_or_default()));
    crud.apply_state(&input).await?;
    let today = laravel::time::today();
    let mut month = month_start(input.get("month").and_then(Value::as_str).unwrap_or_default(), today);
    // `shift`: as setas (de -12 a 12 meses por vez).
    if let Some(shift) = input.get("shift").and_then(Value::as_str) {
        let digits = shift.strip_prefix('-').unwrap_or(shift);
        if !digits.is_empty() && digits.len() <= 3 && digits.bytes().all(|b| b.is_ascii_digit()) {
            let n: i64 = shift.parse().unwrap_or(0);
            let shifted = add_months(month, n.clamp(-12, 12));
            // As setas tambem nao saem da faixa de anos.
            if YEARS.contains(&shifted.year()) {
                month = shifted;
            }
        }
    }
    Ok(Json(crud.calendar_grid(month, today).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(stored: Value) -> ScreenConfig {
        let screen = crate::screens::Screen::new("tickets", "tickets");
        let columns: Vec<(String, String, String)> = [("id", "bigint"), ("title", "character varying"), ("notes", "text"), ("status", "character varying"), ("due_on", "date"), ("ends_on", "date"), ("secret", "text")]
            .iter()
            .map(|(c, t)| ((*c).to_owned(), (*t).to_owned(), "YES".to_owned()))
            .collect();
        crate::config::build(&screen, &columns, stored)
    }

    fn board() -> ScreenConfig {
        cfg(json!({
            "cols": [
                {"colsNomeFisico": "title", "colsTipo": "text"},
                {"colsNomeFisico": "notes", "colsTipo": "textarea"},
                {"colsNomeFisico": "status", "colsTipo": "select", "colsSelect": [{"label": "Aberto", "value": "open"}, {"label": "Fazendo", "value": "doing"}, {"label": "Feito", "value": "done"}]},
            ],
            "kanbanConfig": {"field": "status", "locked": ["done"], "transitions": {"open": ["doing"], "doing": ["open", "done"]}},
            "calendarConfig": {"start": "due_on", "end": "ends_on"},
        }))
    }

    #[test]
    fn kanban_columns_ordena_o_quadro() {
        // kanbanConfig.columns poe as nomeadas primeiro (1.69.3 do PHP); o resto fica na ordem das opcoes.
        let ordered = cfg(json!({
            "cols": [{"colsNomeFisico": "status", "colsTipo": "select", "colsSelect": {"Feito": "done", "Aberto": "open", "Fazendo": "doing"}}],
            "kanbanConfig": {"field": "status", "columns": ["open", "doing"]},
        }));
        let values: Vec<String> = kanban_options(&ordered).into_iter().map(|(_, v)| v).collect();
        assert_eq!(values, ["open", "doing", "done"]);
    }

    #[test]
    fn colunas_travadas_e_transicoes() {
        // CrudBoardsTest: kanban_locked_columns_and_transitions
        let c = board();
        assert!(kanban_enabled(&c));
        assert!(kanban_allowed(&c, "open", "doing"));
        assert!(!kanban_allowed(&c, "open", "done"), "fora das transicoes");
        assert!(!kanban_allowed(&c, "doing", "done"), "destino travado");
        assert!(!kanban_allowed(&c, "done", "open"), "origem travada");
        assert!(!kanban_allowed(&c, "open", "open"));
        assert!(!kanban_allowed(&c, "open", "nope"));
        let targets = kanban_targets(&c);
        assert_eq!(targets["open"], json!(["doing"]));
        assert_eq!(targets["doing"], json!(["open"]));
        assert_eq!(targets["done"], json!([]));
        assert_eq!(targets[KANBAN_OTHER], json!(["open", "doing"]), "outros vao a toda coluna nao travada");
        // Sem `transitions`: todo destino nao travado.
        let free = cfg(json!({"cols": [{"colsNomeFisico": "status", "colsTipo": "select", "colsSelect": {"A": "a", "B": "b"}}], "kanbanConfig": {"field": "status"}}));
        assert!(kanban_allowed(&free, "a", "b"));
        assert!(kanban_allowed(&free, "b", "a"));
    }

    #[test]
    fn kanban_desligado() {
        assert!(!kanban_enabled(&cfg(json!({"kanbanConfig": {"field": "status"}}))), "sem opcoes");
        assert!(!kanban_enabled(&cfg(json!({"cols": [{"colsNomeFisico": "status", "colsSelect": {"A": "a"}}]}))), "sem config");
        let mut denied = board();
        denied.denied = vec!["status".into()];
        assert!(!kanban_enabled(&denied), "campo negado");
        assert!(calendar_enabled(&board()));
        let mut no_start = board();
        no_start.denied = vec!["due_on".into()];
        assert!(!calendar_enabled(&no_start), "inicio negado");
        assert!(!calendar_enabled(&cfg(json!({"calendarConfig": {"start": "nope"}}))), "coluna que nao existe");
    }

    #[test]
    fn card_so_com_o_que_a_tela_mostra() {
        // boardCard: titulo configurado, depois a primeira coluna de texto; nada negado
        let mut c = board();
        let row = json!({"id": 7, "title": " Ticket ", "notes": "Detalhe", "secret": "x"}).as_object().cloned().unwrap();
        assert_eq!(card(&c, "kanbanConfig", &row), json!({"id": 7, "title": "Ticket", "subtitle": "Detalhe"}));
        c.denied = vec!["title".into()];
        c.cols.retain(|col| col.field != "title");
        assert_eq!(card(&c, "kanbanConfig", &row)["title"], json!("Detalhe"));
        let empty = json!({"id": 9}).as_object().cloned().unwrap();
        assert_eq!(card(&board(), "kanbanConfig", &empty), json!({"id": 9, "title": "#9", "subtitle": ""}));
        let titled = cfg(json!({"cols": [{"colsNomeFisico": "title"}], "kanbanConfig": {"title": "password"}}));
        let row = json!({"id": 1, "title": "T", "password": "hash"}).as_object().cloned().unwrap();
        assert_eq!(card(&titled, "kanbanConfig", &row)["title"], json!("T"), "atributo escondido nunca e titulo");
    }

    #[test]
    fn card_do_quadro_com_o_style_da_linha() {
        // 1.68.0 (CrudBoardsTest/BoardsApiTest: each_*_card_*_row_style): o mesmo style da listagem.
        let mut c = cfg(json!({
            "cols": [
                {"colsNomeFisico": "title", "colsTipo": "text"},
                {"colsNomeFisico": "status", "colsTipo": "select", "colsSelect": {"Aberto": "open", "Feito": "done"}},
            ],
            "kanbanConfig": {"field": "status", "locked": ["done"]},
            "contitionStyles": [
                {"field": "status", "condition": "==", "value": "open", "style": "background-color:#fef3c7"},
                {"field": "status", "condition": "==", "value": "done", "style": "background-color:#1e3a8a"},
                {"field": "status", "condition": "==", "value": "waiting", "style": "background-color:#dcfce7"},
                {"field": "secret", "condition": "==", "value": "x", "style": "color:red"},
            ],
        }));
        let row = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(kanban_card(&c, &row(json!({"id": 1, "title": "A", "status": "open"}))), json!({"id": 1, "title": "A", "subtitle": "", "style": "background-color:#fef3c7"}));
        // A coluna travada e "outros valores" tambem.
        assert_eq!(kanban_card(&c, &row(json!({"id": 2, "title": "B", "status": "done"})))["style"], json!("background-color:#1e3a8a"));
        assert_eq!(kanban_card(&c, &row(json!({"id": 3, "title": "C", "status": "waiting"})))["style"], json!("background-color:#dcfce7"));
        // Nenhuma regra: null, como a linha.
        assert_eq!(kanban_card(&c, &row(json!({"id": 4, "title": "D", "status": "nope"})))["style"], Value::Null);
        let r = row(json!({"id": 5, "title": "E", "status": "nope", "secret": "x"}));
        assert_eq!(kanban_card(&c, &r)["style"], crate::render::row_style(&c, &r).map_or(Value::Null, Value::String));
        // O calendario nao muda de forma.
        assert!(card(&c, "calendarConfig", &r).get("style").is_none());
        c.denied = vec!["secret".into()];
        let mut stripped = r.clone();
        crate::permission::strip_denied(&mut stripped, &c.denied);
        assert_eq!(kanban_card(&c, &stripped)["style"], Value::Null, "regra de coluna negada nao pinta");
    }

    #[test]
    fn mes_e_grade() {
        let today = Date::new(2026, 12, 2).unwrap();
        assert_eq!(ym(month_start("2026-09", today)), "2026-09");
        assert_eq!(ym(month_start("", today)), "2026-12");
        assert_eq!(ym(month_start("2026-9", today)), "2026-12", "formato errado: o mes de hoje");
        // Regressao: mes fora de 01-12 nao transborda (era janeiro de 2027 / dezembro de 2025).
        assert_eq!(ym(month_start("2026-13", today)), "2026-12", "mes 13: o mes de hoje");
        assert_eq!(ym(month_start("2026-00", today)), "2026-12", "mes 00: o mes de hoje");
        assert_eq!(ym(month_start("2026-99", today)), "2026-12");
        assert_eq!(ym(month_start("2026-01", today)), "2026-01");
        // A faixa de anos do PHP 1.67.3 (1900-2199).
        assert_eq!(ym(month_start("0000-01", today)), "2026-12", "ano 0000: o mes de hoje");
        assert_eq!(ym(month_start("9999-12", today)), "2026-12");
        assert_eq!(ym(month_start("1899-12", today)), "2026-12");
        assert_eq!(ym(month_start("2200-01", today)), "2026-12");
        assert_eq!(ym(month_start("1900-01", today)), "1900-01");
        assert_eq!(ym(month_start("2199-12", today)), "2199-12");
        assert_eq!(ym(add_months(month_start("2026-12", today), 1)), "2027-01");
        // Dezembro de 2026: comeca numa terca → a grade abre no domingo 29/11 e fecha no sabado 02/01.
        let (s, e) = grid_bounds(Date::new(2026, 12, 1).unwrap());
        assert_eq!((s.to_string(), e.to_string()), ("2026-11-29".into(), "2027-01-02".into()));
        let (s, e) = grid_bounds(Date::new(2026, 11, 1).unwrap());
        assert_eq!((s.to_string(), e.to_string()), ("2026-11-01".into(), "2026-12-05".into()), "mes que comeca no domingo");
    }
}
