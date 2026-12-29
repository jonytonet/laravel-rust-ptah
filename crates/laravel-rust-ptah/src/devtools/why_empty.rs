//! `ptah:why-empty` (o WhyEmptyCommand + WhyEmptyInspector do ptah PHP): por que uma tela nao lista
//! nada para um usuario — abre a tela de verdade como ele (preferencias salvas, empresa ativa) e
//! mostra quantas linhas sobram depois de cada camada (escopos, empresa, busca, filtros salvos,
//! intervalos de data), marcando a que esvaziou, e o SQL final. Tambem acusa uma consulta da
//! listagem que falha (a tela a mostra vazia).
//!
//! No Rust nao ha global scopes: a camada "model global scopes" e a lixeira do ptah (`deleted_at`),
//! que e o que o `SoftDeletingScope` faz no PHP. A empresa ativa vem de `--company` ou, sem ela,
//! da padrao do usuario (a sessao vazia do PHP faz o mesmo).

use laravel::console::{Console, command};
use laravel::db::{self, col};
use serde_json::{Map, Value, json};

use super::{json_line, one_line, pairs};
use crate::config::scalar_text;
use crate::runtime::{Layers, Runtime};

fn layer(name: &str, rows: Option<u64>, note: &str) -> Value {
    json!({ "layer": name, "rows": rows, "note": note })
}

async fn count(crud: &mut Runtime) -> Option<u64> {
    let query = crud.base_query().await.ok()?;
    query.count().await.ok()
}

fn is_empty_state(v: &Value) -> bool {
    matches!(v, Value::Null | Value::Bool(false)) || v.as_str() == Some("") || v.as_array().is_some_and(Vec::is_empty) || v.as_object().is_some_and(Map::is_empty) || v.as_i64() == Some(0)
}

fn non_empty(map: &Map<String, Value>) -> Map<String, Value> {
    map.iter().filter(|(_, v)| !is_empty_state(v)).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// `WhyEmptyInspector::inspect`. A tela e a chave registrada (ou a tabela de uma tela).
pub(crate) async fn inspect(model: &str, user: Option<&Value>, company: Option<i64>) -> laravel::Result<Value> {
    let key = crate::screens::find(model).map(|s| s.key).or_else(|| super::screens_for(model).first().map(|s| s.key.clone()));
    let mut out = json!({ "model": model, "table": null, "layers": [], "final": null, "sql": null, "error": null, "can_read": false, "state": {} });
    let Some(key) = key else {
        out["error"] = json!(format!("no registered screen \"{model}\" (nor a screen of that table)"));
        return Ok(out);
    };
    let screen = crate::screens::find(&key).expect("registrada");
    let table = screen.table.clone();
    out["table"] = json!(table);
    out["can_read"] = json!(super::can_read(&table, user, company).await?.unwrap_or(true));
    if crate::crud_store::find_exact(&table, "").await?.is_none() && screen.defaults.is_none() {
        out["error"] = json!(format!("no crud_config for \"{table}\" — the screen lists every column of the table"));
    }
    let Some(mut crud) = Runtime::for_inspection(&key, user.cloned(), company).await? else {
        out["error"] = json!(format!("table \"{table}\" does not exist — run the migration"));
        return Ok(out);
    };
    let mut layers = Vec::new();
    match db::table(table.as_str()).count().await {
        Ok(n) => layers.push(layer(&format!("table {table}"), Some(n), "every row, no scope")),
        Err(e) => {
            out["error"] = json!(format!("table: {}", one_line(&e.to_string(), 400)));
            return Ok(out);
        }
    }
    let soft = crud.cfg.soft_deletes();
    let scoped = if soft { db::table(table.as_str()).filter(col("deleted_at").is_null()).count().await.ok() } else { layers[0]["rows"].as_u64() };
    layers.push(layer("model global scopes", scoped, if soft { "SoftDeletes (deleted_at)" } else { "none" }));

    let saved = crud.take_layers();
    out["state"] = state(&saved, crud.company);
    layers.push(layer("screen base (locked, whereHas, custom)", count(&mut crud).await, &base_note(&crud, soft)));
    let steps: [(&str, &str, bool); 6] = [
        ("trash", "trash view", saved.trashed),
        ("company", "company filter", saved.scope.is_some()),
        ("search", "global search", !saved.search.is_empty()),
        ("filters", "column filters", !non_empty(&saved.filters).is_empty() || !saved.url_filters.is_empty() || !saved.advanced.is_empty() || !non_empty(&saved.operators).is_empty()),
        ("dates", "date ranges", !non_empty(&saved.date_ranges).is_empty()),
        ("quick", "quick date filter", !saved.quick_date.is_empty()),
    ];
    for (which, label, active) in steps {
        crud.restore_layer(&saved, which);
        if !active {
            continue;
        }
        let note = describe(which, &saved, &crud);
        layers.push(layer(label, count(&mut crud).await, &note));
    }
    out["layers"] = Value::Array(layers);
    match crud.base_query().await {
        Ok(query) => {
            out["sql"] = json!(super::sql_of(&query));
            match query.clone().count().await {
                Ok(n) => {
                    out["final"] = json!(n);
                    // O que a listagem faz — um erro aqui vira tela vazia la.
                    if let Err(e) = query.limit(1).get::<crate::row::JsonRow>().await {
                        out["error"] = json!(failing(&e));
                    }
                }
                Err(e) => out["error"] = json!(failing(&e)),
            }
        }
        Err(e) => out["error"] = json!(failing(&e)),
    }
    Ok(out)
}

fn failing(e: &laravel::Error) -> String {
    format!("the listing query fails — the screen shows an empty page and clears the user's preferences: {}", one_line(&e.to_string(), 400))
}

fn state(saved: &Layers, company: Option<i64>) -> Value {
    json!({
        "showTrashed": saved.trashed,
        "companyFilter": saved.scope.as_ref().map(|(_, c)| *c).or(company).unwrap_or(0),
        "search": saved.search,
        "filters": non_empty(&saved.filters),
        "dateRanges": non_empty(&saved.date_ranges),
        "quickDateFilter": saved.quick_date,
    })
}

fn base_note(crud: &Runtime, soft: bool) -> String {
    let mut parts = Vec::new();
    let locked = crud.screen.locked.clone();
    if !locked.is_empty() {
        parts.push(format!("locked {}", locked.iter().map(|(k, v)| format!("{k}='{v}'")).collect::<Vec<_>>().join(", ")));
    }
    if !crud.cfg.key("customFilters").and_then(Value::as_array).is_none_or(Vec::is_empty) {
        parts.push("customFilters".to_owned());
    }
    if soft {
        parts.push("soft deletes hidden".to_owned());
    }
    if parts.is_empty() { "nothing extra".into() } else { parts.join("; ") }
}

fn describe(which: &str, saved: &Layers, crud: &Runtime) -> String {
    match which {
        "trash" => "only deleted records are listed (trash view saved in preferences)".into(),
        "company" => saved.scope.as_ref().map(|(field, c)| format!("{field} = {c} (the user's active company)")).unwrap_or_default(),
        "search" => format!("\"{}\" (saved search)", saved.search),
        "filters" => {
            let mut all = non_empty(&saved.filters);
            all.extend(saved.url_filters.clone());
            let mut text = format!("{} (saved or URL filters)", pairs(&all));
            if !saved.advanced.is_empty() {
                text.push_str(&format!("; advanced search {}", Value::Array(saved.advanced.clone())));
            }
            text
        }
        "dates" => pairs(&non_empty(&saved.date_ranges)),
        "quick" => format!("{} on {}", saved.quick_date, crud.quick_date_column_name()),
        _ => String::new(),
    }
}

/// O relatorio em texto (o `handle` do WhyEmptyCommand).
pub(crate) fn to_text(report: &Value, who: &str) -> Vec<String> {
    let mut lines = vec![format!("{} as {who}", scalar_text(&report["model"]))];
    if !report["can_read"].as_bool().unwrap_or(true) {
        lines.push("  ✖ this user cannot READ the screen — the listing is hidden, not empty. See: laravel ptah:permission:why".into());
    }
    let mut previous: Option<u64> = None;
    for l in report["layers"].as_array().into_iter().flatten() {
        let rows = l["rows"].as_u64();
        let drop = matches!((previous, rows), (Some(p), Some(r)) if r < p);
        let emptied = drop && rows == Some(0);
        lines.push(format!(
            "  {} {:<40} {:>8}  {}",
            if emptied { "←" } else if drop { "↓" } else { " " },
            scalar_text(&l["layer"]),
            rows.map_or_else(|| "error".to_owned(), |r| r.to_string()),
            scalar_text(&l["note"])
        ));
        if rows.is_some() {
            previous = rows;
        }
    }
    if let Some(n) = report["final"].as_u64() {
        lines.push(format!("  rows on screen: {n}"));
    }
    if let Some(sql) = report["sql"].as_str().filter(|s| !s.is_empty()) {
        lines.push(format!("  SQL: {sql}"));
    }
    if let Some(error) = report["error"].as_str() {
        lines.push(format!("  ✖ {error}"));
    }
    lines
}

/// Why a screen lists nothing for a user: the rows after each layer, and the final SQL.
#[command("ptah:why-empty")]
pub async fn why_empty(
    /// The screen: the registered key (or the table of a screen).
    model: String,
    /// The user (preferences and company are per user).
    #[arg(long = "as")]
    as_user: Option<String>,
    /// No effect in Rust (kept as in PHP).
    #[arg(long)]
    guard: Option<String>,
    /// No effect in Rust: the engine reads the global config (route "").
    #[arg(long)]
    route: Option<String>,
    /// The active company (default: the default one of the user, with the company module).
    #[arg(long)]
    company: Option<i64>,
    /// JSON output.
    #[arg(long)]
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let _ = (guard, route);
    let user = match &as_user {
        Some(id) => {
            let value = super::user_value(id);
            if !super::user_exists(&value).await? {
                console.error(format!("No user with id {id} on guard \"web\"."));
                return Ok(1);
            }
            Some(value)
        }
        None => None,
    };
    let company = match company {
        Some(c) => Some(c),
        None => super::default_company(user.as_ref()).await?,
    };
    let report = match inspect(&model, user.as_ref(), company).await {
        Ok(r) => r,
        Err(e) => {
            console.error(format!("Mounting the screen failed: {e}"));
            return Ok(1);
        }
    };
    if json {
        console.line(json_line(&report));
        return Ok(0);
    }
    let who = match &as_user {
        Some(id) => format!("user {id}"),
        None => "anonymous (pass --as=<id>: preferences and company are per user)".to_owned(),
    };
    for line in to_text(&report, &who) {
        console.line(line);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texto_marca_a_camada_que_esvaziou() {
        let report = json!({
            "model": "products", "can_read": true, "final": 0, "sql": "select * from \"products\"", "error": null,
            "layers": [
                {"layer": "table products", "rows": 10, "note": "every row, no scope"},
                {"layer": "model global scopes", "rows": 8, "note": "SoftDeletes (deleted_at)"},
                {"layer": "global search", "rows": 0, "note": "\"zzz\" (saved search)"},
            ],
        });
        let lines = to_text(&report, "user 1");
        assert_eq!(lines[0], "products as user 1");
        assert!(lines[2].starts_with("  ↓ model global scopes"), "{}", lines[2]);
        assert!(lines[3].starts_with("  ← global search") && lines[3].contains("       0  \"zzz\""), "{}", lines[3]);
        assert_eq!(lines[4], "  rows on screen: 0");
        let blocked = to_text(&json!({"model": "x", "can_read": false, "layers": []}), "user 2");
        assert!(blocked[1].contains("cannot READ"));
        assert!(is_empty_state(&json!("")) && is_empty_state(&json!([])) && !is_empty_state(&json!("a")));
    }
}
