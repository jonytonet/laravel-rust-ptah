//! Importacao de planilha (F4-A): o `HasCrudImport` + `CrudImportReader` + `ImportApiController`
//! do PHP — arquivo → colunas → revisao → concluido.
//!
//! ```json
//! "importConfig": { "enabled": true, "mode": "create|upsert", "key": "sku", "maxRows": 2000, "maxKb": 10240 }
//! ```
//!
//! - Liga por tela (`importConfig.enabled`), para quem pode criar (e o gate `permissions.import`).
//! - Arquivos reais, nao ideais: o CSV do Excel brasileiro (`;`, Windows-1252, BOM), o XLSX/XLS
//!   (calamine), o cabecalho "Preço" para o campo `price`, o rotulo do select ("Ativo") no lugar
//!   da chave, o nome do registro relacionado ("Parafusos") no lugar do id do searchdropdown (so
//!   dentro da empresa ativa), "1.234,56" numa coluna numerica, a data serial do Excel.
//! - Cada linha passa pelo que uma gravacao do formulario passa: so os campos do formulario, as
//!   mesmas regras, o valor do searchdropdown no escopo, as mascaras, os hooks, a empresa e as travas
//!   forcadas, o historico. A revisao nunca e confiavel (o mapeamento e do cliente): o `run` valida
//!   tudo de novo.
//! - Tudo ou nada: as linhas sao gravadas numa transacao so; uma linha que o banco (ou um hook)
//!   recusa desfaz o arquivo inteiro e e informada pela linha.
//! - Sem estado entre os passos: o upload guarda o arquivo UMA vez no disco `local` (privado), em
//!   `ptah-import/`, e responde um token opaco de 40 caracteres preso ao usuario e a tela (2 h); cada
//!   passo seguinte rele e reconfere o arquivo pelo token.

use laravel::db::{self, col};
use laravel::http::UploadedFile;
use laravel::prelude::*;
use laravel::storage;
use serde_json::{Map, Value, json};

use crate::catalog::{Catalog, is_plain};
use crate::config::{Col, ScreenConfig, scalar_text};
use crate::lang::{t, tr};
use crate::row::JsonRow;
use crate::runtime::Runtime;

/// As extensoes aceitas (`CrudImportReader::EXTENSIONS`).
pub const EXTENSIONS: [&str; 4] = ["csv", "txt", "xlsx", "xls"];
/// Onde os uploads esperam entre os passos (o disco `local` e privado).
const DIR: &str = "ptah-import";
/// Um assistente aberto mais que isso recomeca.
const TTL_SECONDS: i64 = 7200;
/// Quantos erros a revisao lista.
const ERRORS_SHOWN: usize = 50;

// ── A leitura (CrudImportReader) ────────────────────────────────────────────

/// Cabecalho e linhas (cada celula um valor JSON: texto, numero, booleano ou nulo).
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Sheet {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

/// `read`: CSV/TXT ou planilha; linhas totalmente vazias nao sao dados; a primeira e o cabecalho.
pub(crate) fn read(bytes: &[u8], extension: &str) -> Result<Sheet, String> {
    let extension = extension.to_ascii_lowercase();
    if !EXTENSIONS.contains(&extension.as_str()) {
        return Err(tr("import_unsupported_type", &[("ext", &extension), ("types", &EXTENSIONS.join(", "))]));
    }
    let table = if extension == "csv" || extension == "txt" { read_csv(bytes) } else { read_spreadsheet(bytes)? };
    let mut table: Vec<Vec<Value>> = table.into_iter().filter(|row| row.iter().any(|c| !blank(c))).collect();
    if table.is_empty() {
        return Ok(Sheet::default());
    }
    let headers = table.remove(0).iter().map(|h| cell_text(h).trim().to_owned()).collect();
    Ok(Sheet { headers, rows: table })
}

fn blank(cell: &Value) -> bool {
    match cell {
        Value::Null => true,
        Value::String(s) => s.trim().is_empty(),
        _ => false,
    }
}

/// `Scalar::text`: o texto de uma celula (`false` e `""`, como o `(string)` do PHP).
fn cell_text(cell: &Value) -> String {
    match cell {
        Value::Null | Value::Bool(false) => String::new(),
        Value::Bool(true) => "1".into(),
        Value::String(s) => s.clone(),
        other => crate::render::php_string(other),
    }
}

/// O CSV: sem o BOM, em UTF-8 (o Windows-1252 dos CSV salvos no Brasil vira UTF-8), o separador
/// pela primeira linha (`;`, tab ou `,`), aspas com `""` (o `fgetcsv` sem escape).
pub(crate) fn read_csv(bytes: &[u8]) -> Vec<Vec<Value>> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(),
    };
    let first = text.split(['\r', '\n']).find(|l| !l.is_empty()).unwrap_or_default();
    let count = |c: char| first.matches(c).count();
    let delimiter = if count(';') > count(',') { ';' } else if count('\t') > count(',') { '\t' } else { ',' };

    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut row: Vec<Value> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let mut started = false;
    while let Some(c) = chars.next() {
        started = true;
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            c if c == delimiter => row.push(Value::String(std::mem::take(&mut field))),
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(Value::String(std::mem::take(&mut field)));
                // Uma linha em branco vira [null] no fgetcsv (e sai no filtro de vazias).
                if row.len() == 1 && row[0] == Value::String(String::new()) {
                    row = vec![Value::Null];
                }
                rows.push(std::mem::take(&mut row));
                started = false;
            }
            other => field.push(other),
        }
    }
    if started || !field.is_empty() || !row.is_empty() {
        row.push(Value::String(field));
        rows.push(row);
    }
    rows
}

/// A primeira aba de um XLSX/XLS: numeros como numero (inteiro quando e inteiro), datas como o
/// serial do Excel (o que o `toArray` do PhpSpreadsheet devolve), vazio como nulo.
fn read_spreadsheet(bytes: &[u8]) -> Result<Vec<Vec<Value>>, String> {
    use calamine::{Data, Reader};
    let mut workbook = calamine::open_workbook_auto_from_rs(std::io::Cursor::new(bytes.to_vec())).map_err(|e| e.to_string())?;
    let Some(range) = workbook.worksheet_range_at(0) else { return Ok(Vec::new()) };
    let range = range.map_err(|e| e.to_string())?;
    Ok(range
        .rows()
        .map(|row| {
            row.iter()
                .map(|cell| match cell {
                    Data::Empty => Value::Null,
                    Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => Value::String(s.clone()),
                    Data::Int(n) => json!(n),
                    Data::Float(f) if f.fract() == 0.0 && f.abs() < 9e15 => json!(*f as i64),
                    Data::Float(f) => json!(f),
                    Data::Bool(b) => Value::Bool(*b),
                    Data::DateTime(dt) => json!(dt.as_f64()),
                    Data::Error(e) => Value::String(format!("{e}")),
                })
                .collect()
        })
        .collect())
}

/// `key`: minusculas, sem acento (o `Str::ascii`), so letras e numeros.
pub(crate) fn key(text: &str) -> String {
    text.chars()
        .flat_map(fold)
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect()
}

/// A letra sem acento (o que importa nos cabecalhos e rotulos em portugues e espanhol).
fn fold(c: char) -> Vec<char> {
    let plain = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ª' => 'a',
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'A',
        'ç' => 'c',
        'Ç' => 'C',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'È' | 'É' | 'Ê' | 'Ë' => 'E',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'Ì' | 'Í' | 'Î' | 'Ï' => 'I',
        'ñ' => 'n',
        'Ñ' => 'N',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'º' => 'o',
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => 'O',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
        'ý' | 'ÿ' => 'y',
        'Ý' => 'Y',
        'ß' => return vec!['s', 's'],
        'æ' => return vec!['a', 'e'],
        'Æ' => return vec!['A', 'E'],
        other => other,
    };
    vec![plain]
}

/// `autoMap`: cabecalho → campo do formulario, pelo nome ou pelo rotulo (sem acento nem caixa), um
/// campo uma vez.
pub(crate) fn auto_map(headers: &[String], cols: &[&Col]) -> Map<String, Value> {
    let mut by_key: Vec<(String, String)> = Vec::new();
    let mut add = |k: String, field: &str| {
        if !k.is_empty() && !by_key.iter().any(|(x, _)| *x == k) {
            by_key.push((k, field.to_owned()));
        }
    };
    for c in cols {
        add(key(&c.field), &c.field);
        if !c.label.is_empty() {
            add(key(&c.label), &c.field);
        }
    }
    let mut map = Map::new();
    let mut taken: Vec<String> = Vec::new();
    for (i, header) in headers.iter().enumerate() {
        let k = key(header);
        if let Some((_, field)) = by_key.iter().find(|(x, _)| *x == k) {
            if !taken.contains(field) {
                map.insert(i.to_string(), Value::String(field.clone()));
                taken.push(field.clone());
            }
        }
    }
    map
}

/// O serial do Excel como data (`Date::excelToDateTimeObject`, base 1899-12-30).
pub(crate) fn excel_date(serial: f64, with_time: bool) -> Option<String> {
    let base = laravel::time::civil::Date::new(1899, 12, 30).ok()?;
    let days = serial.floor() as i64;
    let date = base.checked_add(laravel::time::Span::new().days(days)).ok()?;
    if !with_time {
        return Some(date.to_string());
    }
    let seconds = ((serial - serial.floor()) * 86400.0).round() as i64;
    let (h, m, s) = (seconds / 3600 % 24, seconds % 3600 / 60, seconds % 60);
    Some(format!("{date} {h:02}:{m:02}:{s:02}"))
}

/// `coerce`: a celula como o formulario a teria mandado, ou a mensagem do erro.
pub(crate) async fn coerce(cell: &Value, c: &Col, cfg: &ScreenConfig, company: Option<i64>) -> laravel::Result<(Value, Option<String>)> {
    if blank(cell) {
        return Ok((Value::Null, None));
    }
    let value = match cell {
        Value::String(s) => Value::String(s.trim().to_owned()),
        other => other.clone(),
    };
    let text = cell_text(&value);
    let label = if c.label.is_empty() { c.field.clone() } else { c.label.clone() };

    // select: a planilha traz o rotulo ("Ativo"); o formulario manda a chave.
    if let Some(options) = c.options.as_ref().filter(|o| !o.is_empty()) {
        if let Some((_, v)) = options.iter().find(|(_, v)| *v == text) {
            return Ok((Value::String(v.clone()), None));
        }
        if let Some((_, v)) = options.iter().find(|(l, _)| key(l) == key(&text)) {
            return Ok((Value::String(v.clone()), None));
        }
        return Ok((Value::Null, Some(tr("import_not_option", &[("value", &text), ("label", &label)]))));
    }

    if c.kind == "richtext" {
        let clean = crate::rich_text::clean(&text);
        return Ok((if clean.is_empty() { Value::Null } else { Value::String(clean) }, None));
    }

    if c.kind == "boolean" {
        let k = key(&text);
        return Ok(match k.as_str() {
            "1" | "sim" | "s" | "yes" | "y" | "true" | "verdadeiro" | "x" => (json!(1), None),
            "0" | "nao" | "n" | "no" | "false" | "falso" => (json!(0), None),
            _ => (Value::Null, Some(tr("import_not_boolean", &[("value", &text), ("label", &label)]))),
        });
    }

    // searchdropdown com model: a planilha traz o nome ("Parafusos"); o formulario manda o id.
    if c.kind == "searchdropdown" && !c.text("colsSDModel").is_empty() && !crate::php::value_is_numeric(&value) {
        let label_field = Some(c.text("colsSDLabel")).filter(|s| !s.is_empty()).unwrap_or_else(|| "name".into());
        let value_field = [c.text("colsSDValor"), c.text("colsSDValueField")].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| "id".into());
        let mut catalog = Catalog::with(&cfg.table, cfg.columns.clone());
        let table = crate::form::sd_table(&mut catalog, c).await?;
        let ok_columns = match &table {
            Some(t) => is_plain(&label_field) && is_plain(&value_field) && catalog.has_column(t, &label_field).await? && catalog.has_column(t, &value_field).await?,
            None => false,
        };
        let Some(table) = table.filter(|_| ok_columns) else {
            return Ok((Value::Null, Some(tr("import_sd_unresolved", &[("label", &label), ("value", &text)]))));
        };
        let kind = catalog.column_type(&table, &label_field).await?.unwrap_or_default();
        let Some(bound) = crate::filters::bind(&kind, &text) else {
            return Ok((Value::Null, Some(tr("import_sd_not_found", &[("label", &label), ("value", &text)]))));
        };
        let mut query = db::table(table.as_str()).select([col(value_field.as_str()).alias("v")]).filter(col(label_field.as_str()).eq(bound));
        // `importRelatedScope`: um nome nunca resolve para o registro de outra empresa.
        if let Some(same_company) = crate::runtime::sd_company_scope(&mut catalog, cfg, company, &table).await? {
            query = query.filter(same_company);
        }
        let ids: Vec<Value> = query.limit(2).get::<JsonRow>().await?.into_iter().filter_map(|JsonRow(mut r)| r.remove("v")).collect();
        return Ok(match ids.len() {
            1 => (ids[0].clone(), None),
            0 => (Value::Null, Some(tr("import_sd_not_found", &[("label", &label), ("value", &text)]))),
            _ => (Value::Null, Some(tr("import_sd_ambiguous", &[("label", &label), ("value", &text)]))),
        });
    }

    // "1.234,56" numa coluna numerica sem mascara: e assim que o Excel brasileiro exporta.
    if c.kind == "number" && value.is_string() && c.text("colsMask").is_empty() && brazilian_number(&text) {
        let n: f64 = text.replace('.', "").replace(',', ".").parse().unwrap_or(0.0);
        return Ok((json!(n), None));
    }

    // O Excel guarda data como serial numerico.
    if matches!(c.kind.as_str(), "date" | "datetime" | "datetime-local") && crate::php::value_is_numeric(&value) && crate::php::float_of(&value) > 20000.0 {
        if let Some(date) = excel_date(crate::php::float_of(&value), c.kind != "date") {
            return Ok((Value::String(date), None));
        }
    }

    Ok((value, None))
}

/// `^-?[\d.]*,\d+$`.
fn brazilian_number(text: &str) -> bool {
    let body = text.strip_prefix('-').unwrap_or(text);
    let Some((int, frac)) = body.split_once(',') else { return false };
    int.chars().all(|c| c.is_ascii_digit() || c == '.') && !frac.is_empty() && frac.chars().all(|c| c.is_ascii_digit())
}

// ── O motor (HasCrudImport) ─────────────────────────────────────────────────

impl Runtime {
    /// `importEnabled`: a tela liga, a pessoa pode criar, o gate `permissions.import` (se houver) deixa.
    pub(crate) fn import_enabled(&self) -> bool {
        self.cfg.key("importConfig").and_then(|c| c.get("enabled")).is_some_and(crate::render::php_truthy)
            && self.perms.create
            && self.ability(&self.cfg.permission_gate("import").unwrap_or_default())
    }
}

/// `importFormCols`: exatamente os campos gravaveis do formulario (`getFormCols`: sem os somente
/// leitura), sem imagem e sem os negados. Nem senha nem coluna escondida (`Screen::hidden`): a
/// planilha gravaria o texto como veio, sem o hash nem o hook que cifra.
pub(crate) fn form_cols(cfg: &ScreenConfig) -> Vec<&Col> {
    cfg.form().filter(|c| c.saved() && c.kind != "image" && !crate::repeater::is(c) && !crate::links::is(c) && !cfg.denied.contains(&c.field) && !cfg.write_only(c)).collect()
}

fn fields(cfg: &ScreenConfig) -> Vec<Value> {
    form_cols(cfg).into_iter().map(|c| json!({ "field": c.field, "label": c.label, "required": c.required })).collect()
}

fn max_rows(cfg: &ScreenConfig) -> u64 {
    cfg.key("importConfig").and_then(|c| c.get("maxRows")).map_or(2000, |v| crate::php::float_of(v) as i64).max(1) as u64
}

fn max_kb(cfg: &ScreenConfig) -> u64 {
    cfg.key("importConfig").and_then(|c| c.get("maxKb")).map_or(10240, |v| crate::php::float_of(v) as i64).max(1) as u64
}

/// Uma linha pronta para gravar.
pub(crate) struct Ready {
    pub line: usize,
    pub data: Map<String, Value>,
}

pub(crate) struct Report {
    pub total: usize,
    pub rows: Vec<Ready>,
    pub errors: Vec<Value>,
    pub unmapped_required: Vec<String>,
}

/// `prepareImportRows`: cada linha convertida, transformada e validada como um envio do formulario.
pub(crate) async fn prepare(crud: &Runtime, sheet: &Sheet, mapping: &Map<String, Value>) -> laravel::Result<Report> {
    let cfg = &crud.cfg;
    let cols = form_cols(cfg);
    // O mapeamento vem do cliente: so campos do formulario, cada um uma vez, so cabecalhos que existem.
    let mut mapped: Vec<(usize, &Col)> = Vec::new();
    let mut entries: Vec<(usize, String)> = mapping.iter().filter_map(|(i, f)| Some((i.parse::<usize>().ok()?, f.as_str()?.to_owned()))).collect();
    entries.sort_by_key(|(i, _)| *i);
    for (index, field) in entries {
        if let Some(c) = cols.iter().find(|c| c.field == field) {
            if !mapped.iter().any(|(_, m)| m.field == field) && index < sheet.headers.len() {
                mapped.push((index, c));
            }
        }
    }
    let unmapped_required: Vec<String> = cols.iter().filter(|c| c.required && !mapped.iter().any(|(_, m)| m.field == c.field)).map(|c| c.label.clone()).collect();
    let mut catalog = Catalog::with(&cfg.table, cfg.columns.clone());
    let mut rows = Vec::new();
    let mut errors = Vec::new();
    for (i, cells) in sheet.rows.iter().enumerate() {
        let line = i + 2; // o cabecalho e a linha 1
        let mut data = Map::new();
        let mut row_errors: Vec<(String, String)> = Vec::new();
        for (index, c) in &mapped {
            let (value, error) = coerce(cells.get(*index).unwrap_or(&Value::Null), c, cfg, crud.company).await?;
            if let Some(error) = error {
                row_errors.push((c.field.clone(), error));
            } else if !crate::filters::empty_value(&value) && c.kind == "searchdropdown" && !crate::form::sd_in_scope(&mut catalog, cfg, crud.company, c, &value).await? {
                // A mesma regra do formulario (sdValueInScope): um id de outra empresa nao entra.
                row_errors.push((c.field.clone(), t("sd_value_not_allowed").to_owned()));
            }
            data.insert(c.field.clone(), value);
        }
        // As regras do formulario: os campos mapeados e os obrigatorios.
        let checked: Vec<&Col> = cols.iter().copied().filter(|c| mapped.iter().any(|(_, m)| m.field == c.field) || c.required).collect();
        let mut rule_errors = crate::validate::form(checked.iter().copied(), &data);
        crate::validate::unique_errors(checked.iter().copied(), &data, None, &mut rule_errors).await?;
        for (field, message) in rule_errors {
            if !row_errors.iter().any(|(f, _)| *f == field) {
                row_errors.push((field, scalar_text(&message)));
            }
        }
        if !row_errors.is_empty() {
            for (field, message) in row_errors {
                errors.push(json!({ "line": line, "field": field, "message": message }));
            }
            continue;
        }
        // As mascaras so no que veio preenchido (o vazio fica nulo: o DEFAULT da coluna vale).
        let mut stored = Map::new();
        for (field, value) in data {
            if value.is_null() {
                continue;
            }
            let c = cols.iter().find(|c| c.field == field).copied();
            stored.insert(field, c.map_or(value.clone(), |c| crate::form::stored_value(c, &value)));
        }
        rows.push(Ready { line, data: stored });
    }
    Ok(Report { total: sheet.rows.len(), rows, errors, unmapped_required })
}

fn preview_out(report: &Report) -> Value {
    json!({
        "total": report.total,
        "valid": report.rows.len(),
        "errors": report.errors.iter().take(ERRORS_SHOWN).collect::<Vec<_>>(),
        "more_errors": report.errors.len().saturating_sub(ERRORS_SHOWN),
        "unmapped_required": report.unmapped_required,
    })
}

/// `runImport`: tudo numa transacao. Ok((criados, atualizados)) ou Err((linha, mensagem)).
async fn run_rows(crud: &Runtime, request: &Request, rows: Vec<Ready>) -> Result<(u64, u64), (usize, String)> {
    let cfg = &crud.cfg;
    let mode_upsert = cfg.key("importConfig").and_then(|c| c.get("mode")).and_then(Value::as_str) == Some("upsert");
    let key_field = cfg.key("importConfig").and_then(|c| c.get("key")).map(scalar_text).unwrap_or_default();
    let can_update = crud.perms.update;
    let table = cfg.table.clone();
    let ctx = crate::hooks::HookContext { screen: &crud.screen.key, table: &table, request };
    let state = std::sync::Mutex::new((0usize, String::new(), 0u64, 0u64));
    let outcome = db::transaction(async |_| -> laravel::Result<()> {
        for Ready { line, data } in &rows {
            if let Ok(mut s) = state.lock() {
                s.0 = *line;
            }
            let fail = |message: String| {
                if let Ok(mut s) = state.lock() {
                    s.1 = message;
                }
                laravel::Error::msg("ptah import")
            };
            let mut existing = None;
            if mode_upsert && !key_field.is_empty() && is_plain(&key_field) && cfg.has_column(&key_field) {
                if let Some(v) = data.get(&key_field).filter(|v| !v.is_null()) {
                    if let Some(bound) = crate::filters::bind(cfg.column_type(&key_field).unwrap_or("text"), &scalar_text(v)) {
                        existing = crud.scoped_query(false).filter(col(format!("{table}.{key_field}")).eq(bound)).first::<JsonRow>().await?.map(|JsonRow(r)| r);
                    }
                    if existing.is_some() && !can_update {
                        return Err(fail(t("crud_permission_denied").to_owned()));
                    }
                }
            }
            match existing {
                Some(current) => {
                    crate::write::update(&crud.screen, cfg, request, crud.scope.as_ref(), &current, data.clone()).await.map_err(|e| fail(e.message(&ctx, "before_update")))?;
                    if let Ok(mut s) = state.lock() {
                        s.3 += 1;
                    }
                }
                None => {
                    crate::write::create(&crud.screen, cfg, request, crud.scope.as_ref(), data.clone()).await.map_err(|e| fail(e.message(&ctx, "before_create")))?;
                    if let Ok(mut s) = state.lock() {
                        s.2 += 1;
                    }
                }
            }
        }
        Ok(())
    })
    .await;
    let (line, message, created, updated) = state.into_inner().unwrap_or_default();
    match outcome {
        Ok(()) => Ok((created, updated)),
        Err(error) => Err((line, if message.is_empty() { error.to_string() } else { message })),
    }
}

// ── A API (ImportApiController) ─────────────────────────────────────────────

fn refuse(message: String) -> Response {
    let message = if message.is_empty() { t("import_empty").to_owned() } else { message };
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "errors": { "file": message } }))).into_response()
}

async fn runtime(key: &str, request: &Request) -> laravel::Result<Runtime> {
    let crud = Runtime::new(key, request, false).await?;
    if !crud.import_enabled() {
        return Err(laravel::abort_with(403, t("crud_permission_denied")));
    }
    Ok(crud)
}

/// Quem e dono do upload: o guard e o id (um so guard no Rust; o PHP usa a classe do usuario).
async fn owner(request: &Request) -> laravel::Result<String> {
    use sha2::Digest;
    let Some(user) = crate::shell::user_id(request).await? else { laravel::abort!(403) };
    Ok(sha2::Sha256::digest(format!("web|{}", scalar_text(&user)).as_bytes()).iter().map(|b| format!("{b:02x}")).collect())
}

fn token_ok(token: &str) -> bool {
    token.len() == 40 && token.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn new_token() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = [0u8; 40];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char).collect()
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

async fn forget(token: &str) {
    if !token_ok(token) {
        return;
    }
    if let Ok(disk) = storage::disk("local") {
        let _ = disk.delete(&format!("{DIR}/{token}.upload")).await;
        let _ = disk.delete(&format!("{DIR}/{token}.json")).await;
    }
}

/// O que se sabe do upload, ou None quando o token nao e deste usuario para esta tela (ou venceu).
async fn meta(token: &str, owner: &str, screen: &str) -> Option<Map<String, Value>> {
    if !token_ok(token) {
        return None;
    }
    let disk = storage::disk("local").ok()?;
    let raw = disk.get(&format!("{DIR}/{token}.json")).await.ok()?;
    let meta: Map<String, Value> = serde_json::from_slice(&raw).ok()?;
    if meta.get("expires").and_then(Value::as_i64).unwrap_or(0) < now() {
        forget(token).await;
        return None;
    }
    let same_owner = meta.get("owner").and_then(Value::as_str).is_some_and(|o| subtle::ConstantTimeEq::ct_eq(o.as_bytes(), owner.as_bytes()).into());
    (same_owner && meta.get("screen").and_then(Value::as_str) == Some(screen)).then_some(meta)
}

/// Antes de um upload novo: os vencidos e o arquivo anterior desta pessoa nesta tela saem.
async fn sweep(owner: &str, screen: &str) {
    use laravel::stream::TryStreamExt;
    let Ok(disk) = storage::disk("local") else { return };
    let files: Vec<String> = match disk.files(DIR).try_collect().await {
        Ok(files) => files,
        Err(_) => return,
    };
    for path in files.into_iter().filter(|p| p.ends_with(".json")) {
        let token = path.rsplit('/').next().unwrap_or_default().trim_end_matches(".json").to_owned();
        let meta: Option<Map<String, Value>> = disk.get(&path).await.ok().and_then(|raw| serde_json::from_slice(&raw).ok());
        let expired = meta.as_ref().is_none_or(|m| m.get("expires").and_then(Value::as_i64).unwrap_or(0) < now());
        let mine = meta.as_ref().is_some_and(|m| m.get("owner").and_then(Value::as_str) == Some(owner) && m.get("screen").and_then(Value::as_str) == Some(screen));
        if expired || mine {
            forget(&token).await;
        }
    }
}

/// O arquivo que nao se le (PHP 1.67.3): a mensagem do leitor (caminho, detalhe interno) so em
/// debug; fora dele, a frase generica, e o detalhe vai ao log.
fn unreadable(message: &str, debug: bool) -> String {
    tracing::warn!(%message, "ptah: the spreadsheet of the import could not be read");
    if debug { tr("import_unreadable", &[("message", message)]) } else { t("import_unreadable_generic").to_owned() }
}

/// `updatedImportFile`: a validacao (tamanho, tipo) e os limites da tela, ou a mensagem da recusa.
fn accept(cfg: &ScreenConfig, bytes: &[u8], extension: &str, size: u64) -> Result<Sheet, String> {
    let limit = max_kb(cfg);
    if size > limit * 1024 {
        return Err(tr("v_max_kb", &[("attribute", t("attr_import_file")), ("n", &limit.to_string())]));
    }
    if !EXTENSIONS.contains(&extension) {
        return Err(tr("v_mimes", &[("attribute", t("attr_import_file")), ("values", &EXTENSIONS.join(", "))]));
    }
    let sheet = read(bytes, extension).map_err(|message| unreadable(&message, laravel::config().app.debug))?;
    if sheet.headers.is_empty() || sheet.rows.is_empty() {
        return Err(t("import_empty").to_owned());
    }
    let max = max_rows(cfg);
    if sheet.rows.len() as u64 > max {
        return Err(tr("import_too_many", &[("rows", &sheet.rows.len().to_string()), ("max", &max.to_string())]));
    }
    Ok(sheet)
}

/// A extensao do arquivo: pelo conteudo (xlsx/xls), senao a do nome (csv/txt nao tem assinatura).
fn extension_of(file: &UploadedFile) -> String {
    let client = file.client_extension().unwrap_or_default().to_ascii_lowercase();
    match file.extension().map(str::to_ascii_lowercase) {
        Some(real) if EXTENSIONS.contains(&real.as_str()) => real,
        // Um zip/ole que o detector nomeia diferente (um xlsx e um zip; um xls, um documento OLE).
        Some(real) if matches!(real.as_str(), "zip" | "msi" | "doc" | "ppt" | "cfb") && matches!(client.as_str(), "xlsx" | "xls") => client,
        Some(_) => String::new(),
        None if matches!(client.as_str(), "csv" | "txt") => client,
        None => String::new(),
    }
}

/// `GET {screen}/import`: o que o passo 1 mostra.
pub async fn info(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let crud = runtime(&key, &request).await?;
    Ok(Json(json!({ "max_rows": max_rows(&crud.cfg), "max_kb": max_kb(&crud.cfg), "extensions": EXTENSIONS, "fields": fields(&crud.cfg) })))
}

#[laravel::input]
#[validate(authenticated)]
pub struct ImportUpload {
    file: Option<UploadedFile>,
}

/// `POST {screen}/import` (multipart `file`): o arquivo aceito fica guardado; responde o token, o
/// cabecalho e o mapeamento automatico.
pub async fn upload(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let crud = runtime(&key, &request).await?;
    let form: ImportUpload = request.validate().await?;
    let Some(file) = form.file else { return Ok(refuse(tr("v_required", &[("attribute", t("attr_import_file"))]))) };
    let extension = extension_of(&file);
    let bytes = file.bytes().await?;
    let sheet = match accept(&crud.cfg, &bytes, &extension, file.size()) {
        Ok(sheet) => sheet,
        Err(message) => return Ok(refuse(message)),
    };
    let owner = owner(&request).await?;
    sweep(&owner, &key).await;
    let token = new_token();
    let disk = storage::disk("local")?;
    disk.put(&format!("{DIR}/{token}.upload"), bytes).await?;
    let meta = json!({ "owner": owner, "screen": key, "extension": extension, "expires": now() + TTL_SECONDS });
    disk.put(&format!("{DIR}/{token}.json"), meta.to_string()).await?;
    let cols = form_cols(&crud.cfg);
    Ok(Json(json!({
        "ok": true,
        "token": token,
        "headers": sheet.headers,
        "mapping": auto_map(&sheet.headers, &cols),
        "fields": fields(&crud.cfg),
    }))
    .into_response())
}

/// O arquivo do token de volta, reconferido (um limite mudado no meio do caminho vale), e o
/// mapeamento do cliente. Err: a resposta da recusa.
async fn establish(crud: &Runtime, key: &str, body: &Value, request: &Request) -> laravel::Result<Result<(Sheet, Map<String, Value>, String), Response>> {
    let token = body.get("token").and_then(Value::as_str).unwrap_or_default().to_owned();
    let owner = owner(request).await?;
    // Desconhecido, vencido, de outra pessoa ou de outra tela: a mesma resposta.
    let Some(meta) = meta(&token, &owner, key).await else { laravel::abort!(404) };
    let mapping = match body.get("mapping") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(Value::Array(list)) => list.iter().enumerate().map(|(i, v)| (i.to_string(), v.clone())).collect(),
        Some(_) => {
            let message = crate::lang::tr("v_array", &[("attribute", "mapping")]);
            return Ok(Err((StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "errors": { "mapping": message } }))).into_response()));
        }
    };
    // `mappingIn`: indice numerico → campo em texto.
    let mapping: Map<String, Value> = mapping.into_iter().filter(|(i, f)| crate::php::is_numeric(i) && f.as_str().is_some_and(|s| !s.is_empty())).map(|(i, f)| ((crate::php::float(&i) as i64).to_string(), f)).collect();
    let extension = meta.get("extension").map(scalar_text).unwrap_or_default();
    let disk = storage::disk("local")?;
    let Ok(bytes) = disk.get_with_limit(&format!("{DIR}/{token}.upload"), max_kb(&crud.cfg).saturating_mul(1024).saturating_add(1)).await else {
        return Ok(Err(refuse(tr("v_max_kb", &[("attribute", t("attr_import_file")), ("n", &max_kb(&crud.cfg).to_string())]))));
    };
    match accept(&crud.cfg, &bytes, &extension, bytes.len() as u64) {
        Ok(sheet) => Ok(Ok((sheet, mapping, token))),
        Err(message) => Ok(Err(refuse(message))),
    }
}

fn body(request: &Request) -> Value {
    request.json::<Value>().ok().filter(Value::is_object).unwrap_or_else(|| Value::Object(Map::new()))
}

/// `POST {screen}/import/preview {token, mapping}`: a revisao.
pub async fn preview(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let crud = runtime(&key, &request).await?;
    let (sheet, mapping, _) = match establish(&crud, &key, &body(&request), &request).await? {
        Ok(found) => found,
        Err(refused) => return Ok(refused),
    };
    let report = prepare(&crud, &sheet, &mapping).await?;
    Ok(Json(json!({ "ok": true, "preview": preview_out(&report) })).into_response())
}

/// `POST {screen}/import/run {token, mapping}`: a importacao, tudo ou nada. Uma linha que ficou
/// invalida volta como a revisao (422).
pub async fn run(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let crud = runtime(&key, &request).await?;
    let (sheet, mapping, token) = match establish(&crud, &key, &body(&request), &request).await? {
        Ok(found) => found,
        Err(refused) => return Ok(refused),
    };
    // A revisao nao e confiavel: o mapeamento e estado do cliente.
    let report = prepare(&crud, &sheet, &mapping).await?;
    if !report.errors.is_empty() || !report.unmapped_required.is_empty() {
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "preview": preview_out(&report), "messages": [] }))).into_response());
    }
    let outcome = run_rows(&crud, &request, report.rows).await;
    // O arquivo foi usado: uma segunda rodada importaria duas vezes.
    forget(&token).await;
    Ok(match outcome {
        Ok((created, updated)) => {
            let text = tr("import_done", &[("created", &created.to_string()), ("updated", &updated.to_string())]);
            Json(json!({ "ok": true, "result": { "created": created, "updated": updated, "error": null }, "messages": [{ "text": text, "level": "success" }] })).into_response()
        }
        Err((line, message)) => {
            let error = tr("import_failed", &[("line", &line.to_string()), ("message", &message)]);
            (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "ok": false, "result": { "created": 0, "updated": 0, "error": error }, "messages": [] }))).into_response()
        }
    })
}

/// `DELETE {screen}/import/{token}`: fechar o assistente apaga o arquivo agora.
pub async fn discard(Params((key, token)): Params<(String, String)>, request: Request) -> laravel::Result<impl IntoResponse> {
    runtime(&key, &request).await?;
    if !token_ok(&token) {
        laravel::abort!(404);
    }
    let owner = owner(&request).await?;
    if meta(&token, &owner, &key).await.is_some() {
        forget(&token).await;
    }
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arquivo_ilegivel_sem_detalhe_fora_do_debug() {
        assert_eq!(unreadable("C:/tmp/x.xlsx: zip invalido", false), t("import_unreadable_generic"));
        assert!(unreadable("zip invalido", true).contains("zip invalido"));
    }

    #[test]
    fn csv_do_excel_brasileiro() {
        // CrudImportReaderTest: it_reads_a_semicolon_windows_1252_csv_with_bom
        let mut bytes = b"\xEF\xBB\xBF".to_vec();
        bytes.extend_from_slice("Nome;Preço;Obs\r\nParafuso;1.234,56;\"com ; ponto\"\r\n\r\n;;\r\n\"Aspas \"\"duplas\"\"\";2;\"linha\nquebrada\"\r\n".as_bytes());
        let sheet = read(&bytes, "csv").unwrap();
        assert_eq!(sheet.headers, ["Nome", "Preço", "Obs"]);
        assert_eq!(sheet.rows.len(), 2, "linhas vazias nao sao dados");
        assert_eq!(sheet.rows[0], [json!("Parafuso"), json!("1.234,56"), json!("com ; ponto")]);
        assert_eq!(sheet.rows[1][0], json!("Aspas \"duplas\""));
        assert_eq!(sheet.rows[1][2], json!("linha\nquebrada"));
        // Windows-1252: "Preço" com ç = 0xE7.
        let latin: Vec<u8> = b"Nome;Pre\xE7o\nA;1\n".to_vec();
        assert_eq!(read(&latin, "csv").unwrap().headers, ["Nome", "Preço"]);
        // Virgula e tab.
        assert_eq!(read(b"a,b\n1,2", "csv").unwrap().rows[0], [json!("1"), json!("2")]);
        assert_eq!(read(b"a\tb\n1\t2", "txt").unwrap().rows[0], [json!("1"), json!("2")]);
        assert!(read(b"x", "pdf").is_err());
        assert_eq!(read(b"", "csv").unwrap(), Sheet::default());
    }

    #[test]
    fn xlsx_pela_primeira_aba() {
        let mut book = rust_xlsxwriter::Workbook::new();
        let sheet = book.add_worksheet();
        sheet.write_string(0, 0, "Título").unwrap();
        sheet.write_string(0, 1, "Qtd").unwrap();
        sheet.write_string(1, 0, "A").unwrap();
        sheet.write_number(1, 1, 3.0).unwrap();
        sheet.write_number(2, 1, 2.5).unwrap();
        let bytes = book.save_to_buffer().unwrap();
        let read = read(&bytes, "xlsx").unwrap();
        assert_eq!(read.headers, ["Título", "Qtd"]);
        assert_eq!(read.rows, vec![vec![json!("A"), json!(3)], vec![Value::Null, json!(2.5)]]);
        assert!(super::read(b"not a zip", "xlsx").is_err());
    }

    #[test]
    fn chave_sem_acento_e_mapa_automatico() {
        // CrudImportReaderTest: it_maps_headers_by_name_or_label_ignoring_accents_and_case
        assert_eq!(key("Preço Unitário"), "precounitario");
        assert_eq!(key("  SKU-1 "), "sku1");
        let screen = crate::screens::Screen::new("p", "p");
        let columns: Vec<(String, String, String)> = [("id", "bigint"), ("name", "character varying"), ("price", "numeric"), ("sku", "character varying")].iter().map(|(c, t)| ((*c).to_owned(), (*t).to_owned(), "YES".to_owned())).collect();
        let cfg = crate::config::build(&screen, &columns, json!({"cols": [
            {"colsNomeFisico": "name", "colsNomeLogico": "Nome"},
            {"colsNomeFisico": "price", "colsNomeLogico": "Preço"},
            {"colsNomeFisico": "sku", "colsNomeLogico": "Código"},
        ]}));
        let cols = form_cols(&cfg);
        let headers: Vec<String> = ["PRECO", "nome", "Nome", "codigo", "outro"].iter().map(|s| (*s).to_owned()).collect();
        let map = auto_map(&headers, &cols);
        assert_eq!(Value::Object(map), json!({"0": "price", "1": "name", "3": "sku"}), "um campo uma vez");
        // `getFormCols`: o somente leitura e o que sai do formulario nao entram pela planilha.
        let ro = crate::config::build(&screen, &columns, json!({"cols": [
            {"colsNomeFisico": "name"}, {"colsNomeFisico": "price", "colsReadonly": true}, {"colsNomeFisico": "sku", "colsEditableForm": false},
        ]}));
        assert_eq!(form_cols(&ro).iter().map(|c| c.field.as_str()).collect::<Vec<_>>(), ["name"]);
    }

    #[test]
    fn numero_e_data_do_excel() {
        assert!(brazilian_number("1.234,56"));
        assert!(brazilian_number("-0,5"));
        assert!(!brazilian_number("1234.56"));
        assert!(!brazilian_number("1,"));
        assert_eq!(excel_date(46000.0, false).as_deref(), Some("2025-12-09"));
        assert_eq!(excel_date(46000.5, true).as_deref(), Some("2025-12-09 12:00:00"));
    }

    #[test]
    fn token_opaco() {
        let token = new_token();
        assert!(token_ok(&token));
        assert_ne!(token, new_token());
        assert!(!token_ok("../../etc/passwd"));
        assert!(!token_ok(&"a".repeat(39)));
    }
}
