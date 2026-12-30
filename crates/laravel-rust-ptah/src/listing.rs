//! As rotas da listagem no contrato da API headless do ptah PHP
//! (routes/ptah-api.php, routes/api/crud-filters.php, routes/api/crud-extras.php;
//! types.ts: Schema, Listing, Preferences):
//!
//! - `GET {screen}/schema`, `GET {screen}` (com `restore`/`remember`);
//! - `GET {screen}/charts` (os graficos sobre a listagem, com o estado dela);
//! - `GET|PUT {screen}/preferences`, `POST|DELETE {screen}/saved-filters`;
//! - `GET {screen}/columns`, `POST {screen}/columns/reset`;
//! - `POST {screen}/bulk`;
//! - `GET {screen}/filters/meta`, `GET {screen}/filters/url`,
//!   `POST {screen}/filters/by-cell`, `PUT {screen}/filters/labels`;
//! - `GET|POST {screen}/lookup/{field}` (as opcoes de um searchdropdown).
//!
//! Seguranca: o cliente nomeia a tela, nunca a tabela; so colunas da config
//! que existem no banco viram identificador SQL (veja `catalog` e `runtime`).
//! Login: middleware Authenticate nas rotas; permissao: o gate da tela.

use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::config::{self, ScreenConfig, scalar_text};
use crate::filters::QUICK_PERIODS;
use crate::qs;
use crate::runtime::{COMPARE_MAX, COMPARE_MIN, FILTER_EMPTY, FILTER_FILLED, FILTER_LIST_MAX, Runtime, options};
use crate::screens;

/// A tela e a config dela para este pedido (sem as colunas negadas a esta pessoa).
pub(crate) async fn screen_config(key: &str, request: &Request) -> laravel::Result<(screens::Screen, ScreenConfig)> {
    let Some(screen) = screens::resolve(key, request).await? else { laravel::abort!(404) };
    let Some(config) = crate::permission::screen_config(&screen, request).await? else { laravel::abort!(404) };
    Ok((screen, config))
}

/// A query string como o `$request->query()` do PHP (`filters[status]=a` vira um mapa).
pub(crate) fn query(request: &Request) -> Value {
    qs::listify(qs::parse(request.uri().query().unwrap_or_default()))
}

fn boolean(value: Option<&Value>) -> bool {
    config::truthy_filter(value)
}

/// O corpo JSON; um corpo vazio (ou outro formato) e um objeto vazio.
fn body(request: &Request) -> Value {
    request.json::<Value>().ok().filter(Value::is_object).unwrap_or_else(|| Value::Object(Map::new()))
}

fn unprocessable(body: Value) -> Response {
    (StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response()
}

pub async fn schema(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let crud = Runtime::new(&key, &request, false).await?;
    Ok(Json(crud.schema().await))
}

pub async fn index(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let input = query(&request);
    // restore: reabre onde a pessoa parou; remember: grava o que este pedido aplicou.
    let mut crud = Runtime::new(&key, &request, boolean(input.get("restore"))).await?;
    crud.remember(boolean(input.get("remember")));
    crud.apply_state(&input).await?;
    Ok(Json(crud.listing().await?))
}

pub async fn preferences(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    Ok(Json(Runtime::new(&key, &request, true).await?.preferences()))
}

pub async fn update_preferences(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    // restore: a busca e os filtros salvos sao do mesmo registro e sobrevivem.
    let mut crud = Runtime::new(&key, &request, true).await?;
    crud.update_preferences(&body(&request)).await?;
    Ok(Json(crud.preferences()))
}

pub async fn save_filter(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let input = body(&request);
    let mut crud = Runtime::new(&key, &request, true).await?;
    let filters = input.get("filters").and_then(Value::as_object).cloned().unwrap_or_default();
    crud.save_filter(&input.get("name").map(scalar_text).unwrap_or_default(), &filters).await?;
    Ok(Json(crud.preferences()))
}

pub async fn forget_filter(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let input = body(&request);
    let mut crud = Runtime::new(&key, &request, true).await?;
    crud.forget_filter(&input.get("name").map(scalar_text).unwrap_or_default()).await?;
    Ok(Json(crud.preferences()))
}

pub async fn columns(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let crud = Runtime::new(&key, &request, false).await?;
    Ok(Json(json!({ "data": crud.column_list() })))
}

pub async fn reset_columns(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let input = body(&request);
    let mut crud = Runtime::new(&key, &request, true).await?;
    let field = match input.get("field") {
        None | Some(Value::Null) => None,
        Some(Value::String(f)) if crud.column_list().iter().any(|c| c["field"] == json!(f)) => Some(f.clone()),
        Some(_) => {
            let message = crate::lang::tr("v_selected", &[("attribute", "field")]);
            return Ok(unprocessable(json!({ "message": message, "errors": { "field": [message] } })));
        }
    };
    crud.reset_columns(field.as_deref()).await?;
    Ok(Json(json!({ "preferences": crud.preferences(), "data": crud.column_list() })).into_response())
}

pub async fn bulk(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let input = body(&request);
    let mut crud = Runtime::new(&key, &request, false).await?;
    crud.apply_state(input.get("state").unwrap_or(&Value::Null)).await?;
    // Extensao do Rust: "selecionar todos os N resultados" (selectAllMatching, ate 1000).
    let ids = if boolean(input.get("selectAllMatching")) {
        crud.matching_ids().await?
    } else {
        input.get("ids").and_then(Value::as_array).cloned().unwrap_or_default()
    };
    let action = input.get("action").map(scalar_text).unwrap_or_default();
    let (ok, remaining) = crud.bulk(&action, &ids, &request).await?;
    let answer = json!({ "ok": ok, "remaining": remaining, "messages": crud.messages });
    Ok(if ok { Json(answer).into_response() } else { unprocessable(answer) })
}

/// Os graficos sobre a listagem, com o estado dela na query string.
pub async fn charts(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let mut crud = Runtime::new(&key, &request, false).await?;
    if !crud.has_charts() {
        laravel::abort!(404);
    }
    crud.apply_state(&query(&request)).await?;
    Ok(Json(json!({ "data": crud.charts().await? })))
}

/// De 2 a 10 registros da listagem lado a lado: `POST {ids, state}`.
pub async fn compare(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let input = body(&request);
    let mut crud = Runtime::new(&key, &request, false).await?;
    if !crud.compare_enabled() {
        return Err(laravel::abort_with(403, crate::lang::t("crud_permission_denied")));
    }
    crud.apply_state(input.get("state").unwrap_or(&Value::Null)).await?;
    let ids = input.get("ids").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(match crud.comparison(&ids).await? {
        Some(answer) => Json(answer).into_response(),
        None => unprocessable(json!({ "message": crate::lang::tr("compare_choose", &[("min", &COMPARE_MIN.to_string()), ("max", &COMPARE_MAX.to_string())]) })),
    })
}

pub async fn lookup(Params((key, field)): Params<(String, String)>, request: Request) -> laravel::Result<impl IntoResponse> {
    let input = if request.method().as_str() == "GET" { query(&request) } else { body(&request) };
    let mut crud = Runtime::new(&key, &request, false).await?;
    let context = input.get("context").and_then(Value::as_object).cloned().unwrap_or_default();
    let q = input.get("q").map(scalar_text).unwrap_or_default();
    let data = crud.lookup(&field, q.trim(), &context, boolean(input.get("filter"))).await?;
    Ok(Json(json!({ "data": data })))
}

// ── O painel de filtros (FiltersApiController) ─────────────────────────────

/// Os operadores de cada tipo de filtro, na ordem do painel.
fn operators(kind: &str) -> Vec<&'static str> {
    match kind {
        "text" => vec!["LIKE", "NOT LIKE", "=", "!=", "LIKE_START", "NOT_LIKE_START", "LIKE_END", "NOT_LIKE_END", "IS NULL", "IS NOT NULL"],
        "number" => vec!["=", "!=", ">", ">=", "<", "<=", "BETWEEN", "IS NULL", "IS NOT NULL"],
        "select" => vec!["=", "!="],
        "searchdropdown" => vec!["=", "!=", "IS NULL", "IS NOT NULL"],
        _ => Vec::new(),
    }
}

/// Os filtros do painel, na ordem dele: as colunas filtraveis, depois os customFilters.
/// O tipo de um customFilter: `type` (a chave da documentacao) ou o alias `colsFilterType`, como o
/// FilterService le (paridade PHP 1.67.6: o painel lia so o alias e um `"type": "number"` virava texto).
pub(crate) fn custom_filter_type(cf: &Value) -> String {
    ["type", "colsFilterType"]
        .iter()
        .filter_map(|k| cf.get(*k).map(scalar_text))
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| "text".into())
}

fn definitions(crud: &Runtime) -> Vec<Value> {
    let mut out = Vec::new();
    let mut hidden = Vec::new();
    for c in &crud.cfg.cols {
        if !c.filterable || c.kind == "action" {
            continue;
        }
        if crud.cfg.is_hidden(&c.field) {
            hidden.push(c.field.clone());
            continue;
        }
        let opts = options(c);
        let kind = match c.kind.as_str() {
            "date" => "date",
            "select" if opts.is_some() => "select",
            "searchdropdown" | "manytomany" => "searchdropdown",
            "number" => "number",
            _ => "text",
        };
        let dropdown = kind == "searchdropdown";
        out.push(json!({
            "field": c.field,
            "label": c.label,
            "type": c.kind,
            "kind": kind,
            "custom": false,
            "operators": operators(kind),
            "date_operators": if kind == "date" { json!({ "start": [">=", ">", "="], "end": ["<=", "<", "="] }) } else { Value::Null },
            "options": if kind == "select" { json!(opts) } else { Value::Null },
            "depends_on": if dropdown { Some(c.text("colsSDDependsOn")).filter(|s| !s.is_empty()) } else { None },
            "placeholder": if dropdown { Some(c.text("colsSDPlaceholder")).filter(|s| !s.is_empty()) } else { None },
            "start_list": if dropdown { Some(if c.text("colsSDStartList") == "top" { "top" } else { "bottom" }) } else { None },
            "money_cents": c.renderer.as_deref() == Some("money") && config::truthy_filter(c.get("colsRendererCents")),
            "multiple": c.multiple(),
        }));
    }
    for cf in crud.cfg.key("customFilters").and_then(Value::as_array).into_iter().flatten() {
        let field = cf.get("field").map(scalar_text).unwrap_or_default();
        if field.is_empty() || hidden.contains(&field) {
            continue;
        }
        // `type` e a chave da documentacao; `colsFilterType`, o alias antigo (o FilterService le os dois).
        let kind_name = custom_filter_type(cf);
        let opts = config::select_options(cf.get("colsSelect"), cf.get("colsSelectOrder"))
            .map(|m| m.into_iter().map(|(label, value)| json!({ "label": label, "value": value })).collect::<Vec<_>>());
        let kind = match kind_name.as_str() {
            "date" => "date",
            "number" => "number",
            "select" if opts.is_some() => "select",
            _ => "text",
        };
        out.push(json!({
            "field": field,
            "label": cf.get("label").map(scalar_text).filter(|s| !s.is_empty()).unwrap_or_else(|| field.clone()),
            "type": kind_name,
            "kind": kind,
            "custom": true,
            "operators": [],
            "date_operators": null,
            "options": if kind == "select" { json!(opts) } else { Value::Null },
            "depends_on": null,
            "placeholder": null,
            "start_list": null,
            "money_cents": false,
            "multiple": false,
        }));
    }
    out
}

pub async fn filters_meta(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    // restore: os rotulos dos searchdropdown estao nas preferencias.
    let crud = Runtime::new(&key, &request, true).await?;
    let filters = definitions(&crud);
    let columns: Vec<&Value> = filters.iter().filter(|f| f["custom"] == json!(false)).collect();
    let dropdowns: Vec<String> = columns.iter().filter(|f| f["kind"] == json!("searchdropdown")).filter_map(|f| f["field"].as_str().map(str::to_owned)).collect();
    let mut labels = Map::new();
    for (field, label) in &crud.sd_filter_labels {
        if !dropdowns.contains(field) {
            continue;
        }
        match label {
            Value::String(_) | Value::Number(_) | Value::Bool(_) if !scalar_text(label).is_empty() => {
                labels.insert(field.clone(), Value::String(scalar_text(label)));
            }
            Value::Object(map) if !map.is_empty() => {
                let map: Map<String, Value> = map.iter().filter(|(_, v)| !v.is_object() && !v.is_array() && !v.is_null()).map(|(k, v)| (k.clone(), Value::String(scalar_text(v)))).collect();
                labels.insert(field.clone(), Value::Object(map));
            }
            _ => {}
        }
    }
    let advanced: Vec<Value> = columns
        .iter()
        .map(|f| {
            let kind = match f["type"].as_str().unwrap_or_default() {
                "number" => "number",
                "date" | "datetime" => "date",
                _ => "text",
            };
            json!({ "field": f["field"], "label": f["label"], "kind": kind })
        })
        .collect();
    Ok(Json(json!({
        "filters": filters,
        "sentinels": { "empty": FILTER_EMPTY, "filled": FILTER_FILLED },
        "quick_dates": {
            // Os atalhos so numa tela com um filtro de data.
            "enabled": columns.iter().any(|f| f["kind"] == json!("date")),
            "column": crud.quick_date_column_name(),
            "periods": QUICK_PERIODS,
        },
        "advanced": {
            "enabled": true,
            "fields": advanced,
            "operators": {
                "text": ["LIKE", "NOT LIKE", "=", "!=", "LIKE_START", "LIKE_END"],
                "number": ["=", "!=", ">", ">=", "<", "<="],
                "date": ["=", "!=", ">", ">=", "<", "<="],
            },
        },
        "cell_fields": columns.iter().map(|f| f["field"].clone()).collect::<Vec<_>>(),
        "labels": labels,
    })))
}

pub async fn filters_url(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let input = query(&request);
    let mut crud = Runtime::new(&key, &request, false).await?;
    let mut only_f = Map::new();
    only_f.insert("f".into(), input.get("f").cloned().unwrap_or(Value::Null));
    crud.apply_state(&Value::Object(only_f)).await?;
    let data: Vec<Value> = crud
        .url_filters
        .iter()
        .map(|(field, spec)| {
            let items = match spec.get("val") {
                Some(Value::Array(a)) => a.clone(),
                Some(v) => vec![v.clone()],
                None => Vec::new(),
            };
            let op = spec.get("op").map_or_else(|| "=".to_owned(), scalar_text);
            // O texto da faixa (PHP 1.70.1): rotulo das opcoes e operador por extenso.
            let value = crate::render::url_filter_text(crud.cfg.find(field), &op, &items);
            json!({
                "field": field,
                "label": crud.cfg.find(field).map_or_else(|| field.clone(), |c| c.label.clone()),
                "op": op,
                "value": value,
            })
        })
        .collect();
    // O titulo da faixa desta tela (urlFiltersTitle, PHP 1.71.0); null: o padrao do cliente.
    let title = crate::render::url_filters_title(&crud.cfg);
    Ok(Json(json!({ "data": data, "title": title })))
}

pub async fn filters_by_cell(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let input = body(&request);
    let field = input.get("field").and_then(Value::as_str).unwrap_or_default().to_owned();
    let row = input.get("row").cloned().unwrap_or(Value::Null);
    let row_ok = matches!(&row, Value::Number(n) if n.is_i64()) || matches!(&row, Value::String(s) if !s.is_empty());
    if field.is_empty() || !row_ok {
        return Ok(unprocessable(json!({ "ok": false, "errors": { "field": "required", "row": "required" } })));
    }
    let mut crud = Runtime::new(&key, &request, false).await?;
    crud.apply_state(input.get("state").unwrap_or(&Value::Null)).await?;
    // O filtro da propria coluna e o que esta sendo trocado.
    crud.filters.remove(&field);
    crud.operators.remove(&field);
    crud.date_ranges.remove(&format!("{field}_start"));
    crud.date_ranges.remove(&format!("{field}_end"));
    if !crud.filter_by_cell(&row, &field).await? {
        return Ok(unprocessable(json!({ "ok": false, "state": null })));
    }
    let now = crud.state();
    Ok(Json(json!({
        "ok": true,
        "state": { "filters": now["filters"], "operators": now["operators"], "date_ranges": now["date_ranges"], "date_operators": now["date_operators"] },
    }))
    .into_response())
}

pub async fn filters_labels(Params(key): Params<String>, request: Request) -> laravel::Result<Response> {
    let input = body(&request);
    let Some(labels) = input.get("labels").and_then(Value::as_object).cloned().or_else(|| input.get("labels").is_none().then(Map::new)) else {
        return Ok(unprocessable(json!({ "ok": false, "errors": { "labels": "invalid" } })));
    };
    let mut crud = Runtime::new(&key, &request, true).await?;
    let defs: Vec<Value> = definitions(&crud).into_iter().filter(|f| f["custom"] == json!(false) && f["kind"] == json!("searchdropdown")).collect();
    let dropdowns: Vec<String> = defs.iter().filter_map(|f| f["field"].as_str().map(str::to_owned)).collect();
    let multiple: Vec<String> = defs.iter().filter(|f| f["multiple"] == json!(true)).filter_map(|f| f["field"].as_str().map(str::to_owned)).collect();
    let mut errors = Map::new();
    for (field, label) in &labels {
        if !dropdowns.contains(field) {
            errors.insert(field.clone(), json!("unknown"));
            continue;
        }
        let too_long = |s: &str| s.chars().count() > 255;
        match label {
            Value::Object(map) => {
                let bad = !multiple.contains(field)
                    || map.len() > FILTER_LIST_MAX
                    || map.iter().any(|(v, l)| !matches!(l, Value::String(_) | Value::Number(_) | Value::Bool(_)) || too_long(&scalar_text(l)) || too_long(v));
                if bad {
                    errors.insert(field.clone(), json!("invalid"));
                }
            }
            Value::Array(items) if items.is_empty() => {}
            Value::Null => {}
            Value::String(_) | Value::Number(_) | Value::Bool(_) if !too_long(&scalar_text(label)) => {}
            _ => {
                errors.insert(field.clone(), json!("invalid"));
            }
        }
    }
    if !errors.is_empty() {
        return Ok(unprocessable(json!({ "ok": false, "errors": errors })));
    }
    let mut current = if boolean(input.get("replace")) { Map::new() } else { crud.sd_filter_labels.clone() };
    for (field, label) in labels {
        match label {
            Value::Object(map) if map.is_empty() => {
                current.remove(&field);
            }
            Value::Object(map) => {
                current.insert(field, Value::Object(map.into_iter().map(|(k, v)| (k, Value::String(scalar_text(&v)))).collect()));
            }
            Value::Array(_) | Value::Null => {
                current.remove(&field);
            }
            other if scalar_text(&other).is_empty() => {
                current.remove(&field);
            }
            other => {
                current.insert(field, Value::String(scalar_text(&other)));
            }
        }
    }
    crud.sd_filter_labels = current.clone();
    crud.remember(true);
    match input.get("state") {
        Some(state @ Value::Object(_)) => crud.apply_state(state).await?,
        _ => crud.save_preferences().await?,
    }
    let shown: Map<String, Value> = current.into_iter().filter(|(f, _)| dropdowns.contains(f)).collect();
    Ok(Json(json!({ "ok": true, "labels": shown })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_filter_type_reads_type_then_the_legacy_alias() {
        assert_eq!(custom_filter_type(&json!({"type": "number"})), "number");
        assert_eq!(custom_filter_type(&json!({"colsFilterType": "date"})), "date");
        assert_eq!(custom_filter_type(&json!({"type": "", "colsFilterType": "select"})), "select");
        assert_eq!(custom_filter_type(&json!({"field": "x"})), "text");
    }
}
