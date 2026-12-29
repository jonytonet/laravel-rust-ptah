//! Exportar e imprimir a listagem (HasCrudExport + ExportController + CrudPrintController
//! do ptah PHP), no contrato da API headless:
//!
//! - `POST {screen}/export {format, state, ids}`: o estado da listagem decide QUAIS linhas
//!   (a mesma busca e os mesmos filtros); `ids` (a selecao) e re-escopado por ela. O teto e
//!   `exportConfig.maxRows` (5000). A resposta e o `ActionResult` com `url`: um link de uso
//!   unico (10 minutos, so de quem pediu) para `/ptah/export/download/{token}` (excel, pdf)
//!   ou `/ptah/print/{token}` (`print`, a tela de impressao).
//! - o download gera o arquivo lendo as linhas em blocos de 500, pela ordem da listagem,
//!   com as colunas visiveis (sem acao nem senha) conferidas de novo contra a config:
//!   Excel (`rust_xlsxwriter`, planilha em memoria constante) ou PDF (`pdf::PtahPdf`).
//! - `canExport`: `exportConfig.enabled` e o gate `permissions.export`; os formatos,
//!   `exportConfig.formats` (excel, pdf).
//!
//! A exportacao em fila (`asyncExport` + `asyncThreshold`) esta em `queue`: o mesmo arquivo,
//! gerado por um job e baixado do painel de exportacoes.

mod fonts;
pub mod pdf;
pub(crate) mod queue;
mod xlsx;

use laravel::cache;
use laravel::http::Download;
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::aggregate::Aggregate;
use crate::config::{Col, ScreenConfig, scalar_text};
use crate::lang::{self, t, tr};
use crate::runtime::{EXPORT_SHOWN, Runtime};
use crate::{php, render};

/// Linhas lidas por consulta ao gerar o arquivo.
const CHUNK: usize = 500;
/// Linhas medidas para repartir a largura das colunas.
const SAMPLE: usize = 100;
const DEFAULT_MAX_ROWS: u64 = 5000;

/// Os formatos que a config oferece (`exportConfig.formats`, padrao excel).
pub fn formats(cfg: &ScreenConfig) -> Vec<String> {
    let wanted: Vec<String> = match cfg.key("exportConfig").and_then(|e| e.get("formats")) {
        Some(Value::Array(list)) => list.iter().map(scalar_text).collect(),
        Some(Value::String(s)) => s.split(',').map(|f| f.trim().to_owned()).collect(),
        _ => vec!["excel".into()],
    };
    ["excel", "pdf"].iter().filter(|f| wanted.iter().any(|w| w == *f)).map(|f| (*f).to_owned()).collect()
}

fn max_rows(cfg: &ScreenConfig) -> u64 {
    cfg.key("exportConfig").and_then(|e| e.get("maxRows")).map_or(DEFAULT_MAX_ROWS, |v| php::float_of(v) as u64).max(1)
}

fn body(request: &Request) -> Value {
    request.json::<Value>().ok().filter(Value::is_object).unwrap_or_else(|| Value::Object(Map::new()))
}

fn token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("system random generator");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `POST {screen}/export`.
pub async fn start(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let input = body(&request);
    let mut crud = Runtime::new(&key, &request, false).await?;
    if !crud.perms.export {
        laravel::abort!(403);
    }
    // O recurso desligado (`exportConfig.enabled`): o 422 do PHP, sem arquivo e sem mensagem.
    if !crud.export_on() {
        return Ok((laravel::http::StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "url": null, "messages": [] }))).into_response());
    }
    crud.apply_state(input.get("state").unwrap_or(&Value::Null)).await?;
    let format = input.get("format").map(scalar_text).unwrap_or_else(|| "excel".into());
    let max = max_rows(&crud.cfg);
    let mut messages: Vec<Value> = Vec::new();
    let limited = |messages: &mut Vec<Value>| {
        let n = php::number_format(max as f64, 0, t("number_dec_point"), t("number_thousands"));
        messages.push(json!({ "text": tr("print_truncated", &[("n", &n)]), "level": "warn" }));
    };
    let base = json!({ "version": 1, "user": crud.user, "screen": crud.screen.key, "trashed": crud.trashed });

    let url = if format == "print" {
        let cols = crud.export_columns();
        let (rows, truncated) = crud.print_rows(max, &cols).await?;
        let totals = crud.totals().await?;
        let columns: Vec<Value> = cols
            .iter()
            .map(|c| {
                let here: Vec<&Value> = totals.iter().filter(|t| t["field"] == json!(c.field) && !t["text"].is_null()).collect();
                let parts: Vec<String> = here
                    .iter()
                    .map(|t| {
                        let name = if here.len() > 1 { format!("{} ", tr(&format!("export_{}", scalar_text(&t["aggregate"])), &[])) } else { String::new() };
                        format!("{name}{}", scalar_text(&t["text"]))
                    })
                    .collect();
                json!({ "label": c.label, "align": c.align.clone().unwrap_or_else(|| "left".into()), "total": if parts.is_empty() { Value::Null } else { json!(parts.join(" · ")) } })
            })
            .collect();
        let mut payload = base;
        payload["title"] = json!(crud.cfg.title);
        payload["columns"] = json!(columns);
        payload["total"] = json!(rows.len());
        payload["rows"] = json!(rows);
        payload["filters"] = json!(print_filters(&crud));
        payload["truncated"] = json!(truncated);
        payload["maxRows"] = json!(max);
        payload["generatedAt"] = json!(now_text());
        if truncated {
            limited(&mut messages);
        }
        let token = token();
        cache::put(&format!("ptah:print:{token}"), payload, 10.minutes()).await?;
        format!("/ptah/print/{token}")
    } else {
        let format = if format == "pdf" { "pdf" } else { "excel" };
        let selected = input.get("ids").and_then(Value::as_array).cloned().unwrap_or_default();
        // `asyncThreshold`: a listagem inteira grande demais vai para a fila (a selecao, nunca).
        if selected.is_empty() {
            if let Some(answer) = queue::maybe_queue(&mut crud, format, &request).await? {
                return Ok(answer);
            }
        }
        let (ids, truncated) = if selected.is_empty() { crud.listing_ids(max).await? } else { (crud.scoped_ids(&selected, max).await?, false) };
        if ids.is_empty() {
            let answer = json!({ "ok": false, "url": null, "messages": [{ "text": t("export_no_data"), "level": "warn" }] });
            return Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(answer)).into_response());
        }
        if truncated {
            limited(&mut messages);
        }
        let mut payload = base;
        payload["format"] = json!(format);
        payload["ids"] = json!(ids);
        payload["columns"] = json!(crud.export_columns().iter().map(|c| c.field.clone()).collect::<Vec<_>>());
        payload["truncated"] = json!(truncated);
        payload["maxRows"] = json!(max);
        let token = token();
        cache::put(&format!("ptah:export:{token}"), payload, 10.minutes()).await?;
        format!("/ptah/export/download/{token}")
    };
    Ok(Json(json!({ "ok": true, "url": url, "messages": messages })).into_response())
}

/// O link de uso unico: o dono e o de quem pediu; a tela e relida (gate de ler e de exportar).
async fn claim(kind: &str, token: &str, request: &Request) -> laravel::Result<(Value, Runtime)> {
    if token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        laravel::abort!(404);
    }
    let Some(payload) = cache::pull::<Value>(&format!("ptah:{kind}:{token}")).await? else { laravel::abort!(404) };
    let user = crate::shell::user_id(request).await?;
    if payload.get("user").cloned().unwrap_or(Value::Null) != user.clone().map_or(Value::Null, |u| u) {
        laravel::abort!(403);
    }
    let mut crud = Runtime::new(payload["screen"].as_str().unwrap_or_default(), request, false).await?;
    if !crud.export_on() {
        laravel::abort!(403);
    }
    crud.trashed = payload["trashed"] == json!(true) && crud.cfg.allows("restore");
    Ok((payload, crud))
}

fn now_text() -> String {
    let now = laravel::now().strftime("%Y-%m-%d %H:%M:%S").to_string();
    php::parse_datetime(&now).map_or(now, |dt| php::date_format(dt, "d/m/Y H:i:s", lang::Lang::PtBr))
}

/// O que esta filtrado, para o cabecalho da impressao (buildPrintFilterSummary).
fn print_filters(crud: &Runtime) -> Vec<Value> {
    let mut out = Vec::new();
    if !crud.search.is_empty() {
        out.push(json!({ "label": t("search_placeholder"), "value": crud.search }));
    }
    for (field, value) in &crud.filters {
        let text = match value {
            Value::Array(items) => items.iter().map(scalar_text).collect::<Vec<_>>().join(", "),
            other => scalar_text(other),
        };
        if text.is_empty() {
            continue;
        }
        let col = crud.cfg.find(field);
        let shown = col.and_then(|c| c.options.as_ref()).and_then(|o| o.iter().find(|(_, v)| *v == text).map(|(l, _)| l.clone())).unwrap_or(text);
        out.push(json!({ "label": col.map_or_else(|| field.clone(), |c| c.label.clone()), "value": shown }));
    }
    for (key, value) in &crud.date_ranges {
        let text = scalar_text(value);
        if !text.is_empty() {
            let field = crate::runtime::base_field(key);
            let label = crud.cfg.find(&field).map_or(field, |c| c.label.clone());
            let side = if key.ends_with("_start") || key.ends_with("_from") { "≥" } else { "≤" };
            out.push(json!({ "label": format!("{label} {side}"), "value": text }));
        }
    }
    out
}

// ── O texto de cada celula no arquivo ───────────────────────────────────────

/// Um valor de celula do arquivo: numero (o Excel soma) ou texto.
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Number(f64),
    Text(String),
    Empty,
}

impl Cell {
    /// O texto do PDF (numero com as casas do valor; vazio vira `-`, como o PHP).
    fn pdf_text(&self, cents: bool) -> String {
        match self {
            Cell::Number(n) if cents => php::number_format(*n, 2, t("number_dec_point"), t("number_thousands")),
            Cell::Number(n) => php::float_text(*n),
            Cell::Text(s) if s.chars().count() > 100 => format!("{}...", s.chars().take(100).collect::<String>()),
            Cell::Text(s) => s.clone(),
            Cell::Empty => "-".into(),
        }
    }
}

/// O texto de uma celula no PDF. Um numero que o banco devolve em texto (`numeric`: `1.50`) sai
/// como veio, como o PHP o imprime (era `1.5`); centavos e inteiros seguem o `pdf_text`.
fn pdf_cell(c: &Col, row: &Map<String, Value>) -> String {
    let value = cell(c, row);
    // Um texto vazio fica vazio; so o nulo vira `-` (o `$value ?? '-'` do PHP).
    if value == Cell::Empty && !row.contains_key(&format!("{EXPORT_SHOWN}{}", c.field)) && (crate::links::is(c) || row.get(&c.field) == Some(&Value::String(String::new()))) {
        return String::new();
    }
    if matches!(value, Cell::Number(_)) && !c.cents()
        && let Some(Value::String(raw)) = row.get(&c.field)
        && php::is_numeric(raw)
    {
        return raw.trim().to_owned();
    }
    value.pdf_text(c.cents())
}

fn yes_no(on: bool) -> String {
    t(if on { "export_yes" } else { "export_no" }).to_owned()
}

/// O valor exportado de uma coluna: centavos em reais, o rotulo da relacao e da opcao do
/// select, Sim/Nao, data em d/m/Y (e hora), numero de coluna numerica como numero.
pub fn cell(c: &Col, row: &Map<String, Value>) -> Cell {
    if let Some(shown) = row.get(&format!("{EXPORT_SHOWN}{}", c.field)) {
        return if shown.is_null() { Cell::Empty } else { Cell::Text(render::php_string(shown)) };
    }
    let value = row.get(&c.field).cloned().unwrap_or(Value::Null);
    match &value {
        Value::Null => Cell::Empty,
        _ if crate::links::is(c) => Some(crate::links::text(&value)).filter(|s| !s.is_empty()).map_or(Cell::Empty, Cell::Text),
        _ if crate::repeater::is(c) => Cell::Text(crate::repeater::text(c, &value)),
        _ if c.cents() && php::value_is_numeric(&value) => Cell::Number(php::float_of(&value) / 100.0),
        Value::Bool(b) => Cell::Text(yes_no(*b)),
        Value::Array(_) | Value::Object(_) => Cell::Text(value.to_string()),
        _ => {
            let text = scalar_text(&value);
            if c.kind == "richtext" {
                return Cell::Text(crate::rich_text::text(&text));
            }
            if let Some((label, _)) = c.options.as_ref().and_then(|o| o.iter().find(|(_, v)| *v == text)) {
                return Cell::Text(label.clone());
            }
            let temporal = match c.data_type.as_str() {
                "date" => Some("d/m/Y"),
                "timestamp without time zone" | "timestamp with time zone" => Some("d/m/Y H:i:s"),
                _ => None,
            };
            if let Some(format) = temporal {
                if let Some(dt) = php::parse_datetime(&text) {
                    return Cell::Text(php::date_format(dt, format, lang::current()));
                }
            }
            let numeric_column = matches!(c.data_type.as_str(), "smallint" | "integer" | "bigint" | "numeric" | "real" | "double precision");
            if numeric_column && php::is_numeric(&text) {
                return Cell::Number(php::float(&text));
            }
            if text.is_empty() { Cell::Empty } else { Cell::Text(text) }
        }
    }
}

/// O cabecalho de uma coluna: o rotulo, ou o campo em Title Case.
fn heading(c: &Col) -> String {
    if c.label.trim().is_empty() || c.label == c.field {
        c.field.split('_').filter(|w| !w.is_empty()).map(|w| php::ucfirst(w)).collect::<Vec<_>>().join(" ")
    } else {
        c.label.clone()
    }
}

/// `PdfExportLayout`: paisagem quando configurado, ou quando o retrato nao cabe (> 6 colunas).
pub fn orientation(configured: Option<&str>, columns: usize) -> &'static str {
    if configured == Some("landscape") || columns > 6 { "landscape" } else { "portrait" }
}

/// O corpo do PDF em px (o tamanho da fonte do dompdf), menor com mais colunas.
pub fn font_px(columns: usize) -> f32 {
    match columns {
        c if c > 16 => 6.0,
        c if c > 12 => 7.0,
        c if c > 8 => 8.0,
        _ => 9.0,
    }
}

// ── GET /ptah/export/download/{token} ───────────────────────────────────────

pub async fn download(Params(token): Params<String>, request: Request) -> laravel::Result<Response> {
    let (payload, mut crud) = claim("export", &token, &request).await?;
    let stamp = laravel::now().strftime("%Y-%m-%d-%H%M%S").to_string();
    let slug = slug(&crud.screen.key);
    let Some((extension, bytes, _)) = build_file(&mut crud, &payload).await? else { laravel::abort!(403) };
    Ok(Download::new(format!("{slug}-{stamp}.{extension}"), bytes).into_response())
}

/// O nome da tela no arquivo (`orders`, `pedidos-2026`).
pub(crate) fn slug(key: &str) -> String {
    key.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect()
}

/// O arquivo de um pedido (o do link de uso unico ou o da fila): a extensao, os bytes e quantas
/// linhas sairam. None: nenhuma das colunas de entao a config ainda mostra.
pub(crate) async fn build_file(crud: &mut Runtime, payload: &Value) -> laravel::Result<Option<(&'static str, Vec<u8>, usize)>> {
    // As colunas de entao (as visiveis ao pedir), re-autorizadas agora contra a config.
    let allowed = crud.exportable_columns();
    let wanted: Vec<String> = payload["columns"].as_array().into_iter().flatten().map(scalar_text).collect();
    let cols: Vec<Col> = wanted.iter().filter_map(|f| allowed.iter().find(|c| c.field == *f).cloned()).collect();
    if cols.is_empty() {
        return Ok(None);
    }
    let ids: Vec<Value> = payload["ids"].as_array().cloned().unwrap_or_default();

    if payload["format"] == json!("pdf") {
        let (bytes, rows) = render_pdf(crud, &cols, &ids, payload).await?;
        return Ok(Some(("pdf", bytes, rows)));
    }

    let mut sheet = xlsx::Sheet::new(cols.iter().map(heading).collect());
    let mut pending: Vec<Vec<Cell>> = Vec::new();
    let mut started = false;
    let mut rows = 0;
    for chunk in ids.chunks(CHUNK) {
        for row in crud.export_rows(chunk, &cols).await? {
            rows += 1;
            let cells: Vec<Cell> = cols.iter().map(|c| cell(c, &row)).collect();
            if started {
                sheet.row(&cells)?;
            } else {
                pending.push(cells);
            }
        }
        if !started {
            sheet.start(&pending)?;
            for cells in pending.drain(..) {
                sheet.row(&cells)?;
            }
            started = true;
        }
    }
    if !started {
        sheet.start(&[])?;
    }
    Ok(Some(("xlsx", sheet.finish()?, rows)))
}

async fn render_pdf(crud: &mut Runtime, cols: &[Col], ids: &[Value], payload: &Value) -> laravel::Result<(Vec<u8>, usize)> {
    let headers: Vec<String> = cols.iter().map(|c| heading(c).to_uppercase()).collect();
    let configured = crud.cfg.key("exportConfig").and_then(|e| e.get("orientation")).and_then(Value::as_str).map(str::to_owned);
    let mut doc = pdf::PtahPdf::new(orientation(configured.as_deref(), cols.len()), (font_px(cols.len()) * 0.75).max(5.0), &tr("export_page_of", &[("page", "{p}"), ("total", "{nb}")]));
    // Os totalizadores, somados enquanto as linhas passam (as mesmas linhas do arquivo).
    let mut totals: Vec<(String, String, Aggregate)> = crud.totals_config().into_iter().filter_map(|(f, a)| Aggregate::new(&a).map(|agg| (f, a, agg))).collect();
    let meta = format!("{}: {} | {}: {}", t("export_date"), now_text(), t("export_total_records"), ids.len());
    let notice = (payload["truncated"] == json!(true)).then(|| {
        let max = php::float_of(&payload["maxRows"]);
        tr("print_truncated", &[("n", &php::number_format(max, 0, t("number_dec_point"), t("number_thousands")))])
    });
    let title = crud.cfg.title.clone();
    let mut sample: Vec<Vec<String>> = Vec::new();
    let mut started = false;
    let mut count = 0;
    let start = |doc: &mut pdf::PtahPdf, sample: &[Vec<String>]| {
        doc.title(&title, &meta, notice.as_deref());
        // A largura acompanha o texto: o maior do cabecalho e da amostra, entre 4 e 30 caracteres.
        let weights: Vec<f32> = headers
            .iter()
            .enumerate()
            .map(|(i, h)| sample.iter().map(|cells| cells[i].chars().count()).chain([h.chars().count()]).max().unwrap_or(4).clamp(4, 30) as f32)
            .collect();
        let sum: f32 = weights.iter().sum();
        let width = doc.usable_width();
        doc.start_table(&headers, weights.iter().map(|w| width * w / sum).collect());
        for cells in sample {
            doc.table_row(cells);
        }
    };
    for chunk in ids.chunks(CHUNK) {
        for row in crud.export_rows(chunk, cols).await? {
            count += 1;
            for (field, _, agg) in &mut totals {
                agg.push(row.get(field.as_str()).unwrap_or(&Value::Null));
            }
            let cells: Vec<String> = cols.iter().map(|c| pdf_cell(c, &row)).collect();
            if started {
                doc.table_row(&cells);
                continue;
            }
            sample.push(cells);
            if sample.len() >= SAMPLE {
                start(&mut doc, &sample);
                sample.clear();
                started = true;
            }
        }
    }
    if !started {
        start(&mut doc, &sample);
    }
    if !totals.is_empty() {
        let items: Vec<(String, String)> = totals
            .iter()
            .map(|(field, name, agg)| {
                let col = crud.cfg.find(field);
                let label = col.map_or_else(|| field.clone(), |c| c.label.clone());
                let mut value = agg.value();
                if name != "count" && col.is_some_and(Col::cents) && php::value_is_numeric(&value) {
                    value = json!(php::float_of(&value) / 100.0);
                }
                let text = match &value {
                    Value::Null => String::new(),
                    v if name == "count" => php::number_format(php::float_of(v), 0, t("number_dec_point"), t("number_thousands")),
                    v if php::value_is_numeric(v) => php::number_format(php::float_of(v), 2, t("number_dec_point"), t("number_thousands")),
                    v => scalar_text(v),
                };
                (format!("{label} ({})", t(&format!("export_{name}"))), text)
            })
            .collect();
        doc.totalizers(t("export_totalizers"), &items);
    }
    Ok((doc.finish(&title), count))
}

// ── GET /ptah/print/{token} ─────────────────────────────────────────────────

pub async fn print(Params(token): Params<String>, request: Request) -> laravel::Result<Response> {
    let (payload, _) = claim("print", &token, &request).await?;
    let html = print_page(&payload);
    Ok(([("content-type", "text/html; charset=utf-8")], html).into_response())
}

/// A tela de impressao (crud-print.blade.php): titulo, data, total, filtros, o aviso do
/// limite, a tabela (o HTML das celulas da listagem) e a linha dos totais.
pub fn print_page(payload: &Value) -> String {
    let e = |v: &Value| render::escape(&scalar_text(v));
    let align = |a: &Value| match a.as_str() {
        Some("right") => "text-end",
        Some("center") => "text-center",
        _ => "text-start",
    };
    let columns = payload["columns"].as_array().cloned().unwrap_or_default();
    let rows = payload["rows"].as_array().cloned().unwrap_or_default();
    let mut filters = String::new();
    for f in payload["filters"].as_array().into_iter().flatten() {
        let value: String = scalar_text(&f["value"]).chars().take(40).collect();
        filters.push_str(&format!("<span class=\"chip\"><b>{}:</b> {}</span>", e(&f["label"]), render::escape(&value)));
    }
    if filters.is_empty() {
        filters = format!("<span class=\"chip\">{}</span>", render::escape(t("print_no_filters")));
    }
    let notice = if payload["truncated"] == json!(true) {
        let n = php::number_format(php::float_of(&payload["maxRows"]), 0, t("number_dec_point"), t("number_thousands"));
        format!("<div class=\"truncated-note\">{}</div>", render::escape(&tr("print_truncated", &[("n", &n)])))
    } else {
        String::new()
    };
    let mut table = String::new();
    if rows.is_empty() {
        table.push_str(&format!("<div class=\"no-data\">{}</div>", render::escape(t("print_no_data"))));
    } else {
        table.push_str("<div class=\"table-wrap\"><table class=\"print-table\" id=\"ptah-print-table\"><thead><tr>");
        for c in &columns {
            table.push_str(&format!("<th class=\"{}\">{}</th>", align(&c["align"]), e(&c["label"])));
        }
        table.push_str("</tr></thead><tbody>");
        for row in &rows {
            let style = row["style"].as_str().filter(|s| !s.is_empty()).map(|s| format!(" style=\"{}\"", render::escape(s))).unwrap_or_default();
            table.push_str(&format!("<tr{style}>"));
            for (i, cell) in row["cells"].as_array().into_iter().flatten().enumerate() {
                // O HTML da celula ja vem escapado pelo renderer (o mesmo da listagem).
                table.push_str(&format!("<td class=\"{}\">{}</td>", columns.get(i).map_or("text-start", |c| align(&c["align"])), cell.as_str().unwrap_or_default()));
            }
            table.push_str("</tr>");
        }
        table.push_str("</tbody>");
        if columns.iter().any(|c| !c["total"].is_null()) {
            table.push_str("<tfoot><tr>");
            let mut placed = false;
            for c in &columns {
                if !c["total"].is_null() {
                    table.push_str(&format!("<td class=\"{}\">{}</td>", align(&c["align"]), e(&c["total"])));
                } else if !placed {
                    placed = true;
                    table.push_str(&format!("<td>{}</td>", render::escape(t("print_totals_label"))));
                } else {
                    table.push_str("<td></td>");
                }
            }
            table.push_str("</tr></tfoot>");
        }
        table.push_str("</table></div>");
    }
    let total = php::number_format(php::float_of(&payload["total"]), 0, t("number_dec_point"), t("number_thousands"));
    let copy_ok = serde_json::to_string(t("print_copy_success")).unwrap_or_default();
    let copy_fail = serde_json::to_string(t("print_copy_failed")).unwrap_or_default();
    format!(
        include_str!("print.html"),
        lang = lang::current().html(),
        title = e(&payload["title"]),
        copy = render::escape(t("print_btn_copy")),
        print = render::escape(t("print_btn_print")),
        close = render::escape(t("print_btn_close")),
        generated_label = render::escape(t("print_generated_at")),
        generated = e(&payload["generatedAt"]),
        total_label = render::escape(t("print_total_records")),
        total = total,
        filters = filters,
        notice = notice,
        table = table,
        copy_ok = copy_ok,
        copy_fail = copy_fail,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(cols: Value, export: Value) -> ScreenConfig {
        let columns: Vec<(String, String, String)> = [("id", "bigint"), ("total_cents", "bigint"), ("status", "character varying"), ("ordered_at", "date"), ("active", "boolean"), ("discount", "numeric")]
            .iter()
            .map(|(n, t)| ((*n).into(), (*t).into(), "YES".into()))
            .collect();
        crate::config::build(&crate::screens::Screen::new("orders", "orders"), &columns, json!({ "cols": cols, "exportConfig": export }))
    }

    #[test]
    fn formatos_e_layout() {
        let c = cfg(json!([]), json!({"enabled": true, "formats": ["pdf", "csv", "excel"]}));
        assert_eq!(formats(&c), ["excel", "pdf"], "so os dois que existem, na ordem do menu");
        assert_eq!(formats(&cfg(json!([]), json!({"enabled": true}))), ["excel"]);
        assert_eq!(max_rows(&cfg(json!([]), json!({"maxRows": 10}))), 10);
        assert_eq!(max_rows(&cfg(json!([]), json!({}))), 5000);
        assert_eq!(orientation(None, 6), "portrait");
        assert_eq!(orientation(None, 7), "landscape");
        assert_eq!(orientation(Some("landscape"), 2), "landscape");
        assert_eq!(font_px(13), 7.0);
    }

    #[test]
    fn celulas_do_arquivo() {
        let c = cfg(
            json!([
                {"colsNomeFisico": "total_cents", "colsRenderer": "money", "colsRendererCents": true},
                {"colsNomeFisico": "status", "colsTipo": "select", "colsSelect": {"Pago": "paid"}},
                {"colsNomeFisico": "ordered_at", "colsTipo": "date"},
                {"colsNomeFisico": "active", "colsTipo": "boolean"},
                {"colsNomeFisico": "discount"}
            ]),
            json!({}),
        );
        let row: Map<String, Value> = json!({"total_cents": 123456, "status": "paid", "ordered_at": "2026-12-02", "active": true, "discount": "1.50"}).as_object().unwrap().clone();
        let cells: Vec<Cell> = c.cols.iter().map(|col| cell(col, &row)).collect();
        assert_eq!(cells[0], Cell::Number(1234.56), "centavos saem em reais, numero");
        assert_eq!(cells[1], Cell::Text("Pago".into()), "o rotulo da opcao");
        assert_eq!(cells[2], Cell::Text("02/12/2026".into()));
        assert_eq!(cells[4], Cell::Number(1.5));
        assert_eq!(cells[0].pdf_text(true), php::number_format(1234.56, 2, t("number_dec_point"), t("number_thousands")));
        assert_eq!(Cell::Empty.pdf_text(false), "-");
        assert_eq!(pdf_cell(&c.cols[4], &row), "1.50", "o numeric no PDF sai como o banco o devolve (o PHP)");
        let mut blank = row.clone();
        blank.insert("status".into(), json!(""));
        assert_eq!(pdf_cell(&c.cols[1], &blank), "", "texto vazio fica vazio no PDF (o PHP)");
        blank.insert("status".into(), Value::Null);
        assert_eq!(pdf_cell(&c.cols[1], &blank), "-", "so o nulo vira -");
        assert_eq!(pdf_cell(&c.cols[0], &row), cells[0].pdf_text(true), "centavos seguem formatados");
        let mut shown = row.clone();
        shown.insert(format!("{EXPORT_SHOWN}status"), json!("Mostrado"));
        assert_eq!(cell(&c.cols[1], &shown), Cell::Text("Mostrado".into()), "o valor mostrado da relacao vence");
    }

    #[test]
    fn tela_de_impressao_escapa() {
        let html = print_page(&json!({
            "title": "<Pedidos>", "columns": [{"label": "Total", "align": "right", "total": "R$ 1,00"}, {"label": "X", "align": "left", "total": null}],
            "rows": [{"cells": ["<b>ok</b>", "y"], "style": null}], "filters": [], "truncated": true, "maxRows": 5000, "total": 1, "generatedAt": "02/12/2026 10:00:00"
        }));
        assert!(html.contains("&lt;Pedidos&gt;"));
        assert!(html.contains("<td class=\"text-end\"><b>ok</b></td>"), "a celula e o HTML do renderer");
        assert!(html.contains("truncated-note"));
        assert!(html.contains("R$ 1,00"));
    }
}
