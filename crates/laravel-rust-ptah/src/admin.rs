//! O que as telas de administracao (empresas, departamentos, roles, paginas, usuarios,
//! auditoria) dividem: a pagina de uma listagem (uma pagina depois da ultima mostra a ultima,
//! como os controllers do PHP), o `meta`, a resposta de uma acao (`{ok, error, errors,
//! messages}`, 422 quando recusada) e a leitura do corpo.

use laravel::prelude::*;
use serde_json::{Map, Value, json};

/// A pagina pedida (`?page=`), no minimo 1.
pub(crate) fn page_of(query: &Map<String, Value>) -> u64 {
    query.get("page").map(crate::config::scalar_text).and_then(|p| p.trim().parse::<u64>().ok()).unwrap_or(1).max(1)
}

/// A query string como mapa (os valores repetidos ficam com o ultimo).
pub(crate) fn query(request: &Request) -> Map<String, Value> {
    let parsed = crate::qs::listify(crate::qs::parse(request.uri().query().unwrap_or_default()));
    parsed.as_object().cloned().unwrap_or_default()
}

/// Um texto da query ou do corpo; um mapa ou lista vira vazio (o `text()` dos controllers).
pub(crate) fn text(map: &Map<String, Value>, key: &str) -> String {
    match map.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => if *b { "1".into() } else { String::new() },
        _ => String::new(),
    }
}

/// `$request->boolean(key, default)`.
pub(crate) fn boolean(map: &Map<String, Value>, key: &str, default: bool) -> bool {
    if !map.contains_key(key) {
        return default;
    }
    match map.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::String(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes"),
        _ => false,
    }
}

/// Um inteiro (`$request->integer(key)`), 0 quando falta ou nao e numero.
pub(crate) fn integer(map: &Map<String, Value>, key: &str) -> i64 {
    match map.get(key) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        Some(Value::Bool(true)) => 1,
        _ => 0,
    }
}

/// O corpo JSON (vazio se nao for um objeto).
pub(crate) fn body(request: &Request) -> Map<String, Value> {
    request.json::<Value>().ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// A pagina efetiva de uma listagem com `total` linhas: depois da ultima, a ultima.
pub(crate) fn clamp_page(page: u64, total: u64, per_page: u64) -> (u64, u64) {
    let last = total.div_ceil(per_page.max(1)).max(1);
    (page.min(last), last)
}

/// O `meta` dos controllers de empresa e de roles (`page`, `from`/`to` nulos numa lista vazia).
pub(crate) fn meta(page: u64, per_page: u64, total: u64, count: usize, nullable_range: bool) -> Value {
    let last = total.div_ceil(per_page.max(1)).max(1);
    let from = if count == 0 { None } else { Some((page - 1) * per_page + 1) };
    let to = from.map(|f| f + count as u64 - 1);
    let range = |v: Option<u64>| if nullable_range { json!(v) } else { json!(v.unwrap_or(0)) };
    json!({ "page": page, "last_page": last, "per_page": per_page, "total": total, "from": range(from), "to": range(to) })
}

/// Um toast.
pub(crate) fn toast(text: impl Into<String>, level: &str) -> Value {
    json!({ "text": text.into(), "level": level })
}

/// O resultado de uma acao (o `answer`/`outcome` dos controllers PHP): recusada quando um toast
/// `danger` ou um erro de campo apareceu; 422 nesse caso.
pub(crate) fn outcome(messages: Vec<Value>, errors: Map<String, Value>, extra: Map<String, Value>, with_errors: bool) -> Response {
    let failure = messages.iter().find(|m| m["level"] == "danger").and_then(|m| m["text"].as_str()).map(str::to_owned);
    let ok = failure.is_none() && errors.is_empty();
    let mut out = Map::new();
    out.insert("ok".into(), json!(ok));
    out.insert("error".into(), if errors.is_empty() { json!(failure) } else { Value::Null });
    if with_errors {
        out.insert("errors".into(), Value::Object(errors));
    }
    out.insert("messages".into(), Value::Array(messages));
    out.extend(extra);
    let status = if ok { StatusCode::OK } else { StatusCode::UNPROCESSABLE_ENTITY };
    (status, Json(Value::Object(out))).into_response()
}

/// O 422 do validador do Laravel (`{message, errors: {campo: [..]}}`).
pub(crate) fn invalid(errors: &[(String, String)]) -> Response {
    let message = errors.first().map(|(_, m)| m.clone()).unwrap_or_default();
    let map: Map<String, Value> = errors.iter().map(|(f, m)| (f.clone(), json!([m]))).collect();
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "message": message, "errors": map }))).into_response()
}

/// As mensagens das regras do validador que estas telas usam (as do Laravel, por campo).
pub(crate) fn rule(key: &str, attribute: &str, n: Option<usize>) -> String {
    crate::lang::tr(key, &[("attribute", attribute), ("n", &n.map(|n| n.to_string()).unwrap_or_default())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pagina_e_meta() {
        assert_eq!(clamp_page(5, 41, 20), (3, 3));
        assert_eq!(clamp_page(1, 0, 20), (1, 1));
        assert_eq!(meta(2, 20, 41, 20, true), json!({"page": 2, "last_page": 3, "per_page": 20, "total": 41, "from": 21, "to": 40}));
        assert_eq!(meta(1, 20, 0, 0, true)["from"], Value::Null);
        assert_eq!(meta(1, 20, 0, 0, false)["from"], json!(0));
    }

    #[test]
    fn resposta_de_acao() {
        let r = outcome(vec![toast("x", "success")], Map::new(), Map::new(), true);
        assert_eq!(r.status(), StatusCode::OK);
        let r = outcome(vec![toast("nao", "danger")], Map::new(), Map::new(), true);
        assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let mut e = Map::new();
        e.insert("name".into(), json!("obrigatorio"));
        assert_eq!(outcome(Vec::new(), e, Map::new(), true).status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
}
