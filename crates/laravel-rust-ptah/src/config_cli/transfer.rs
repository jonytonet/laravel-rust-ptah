//! `ptah:config:export-all` e `ptah:config:import-all` (o ptah PHP): um JSON por (model, rota),
//! no envelope `{model, route, config}` que os dois lados leem.
//!
//! Compatibilidade: no export do Rust o `model` e a chave do PHP (`config.crud`, senao o
//! StudlySingular da tabela) e vai junto `"table"` (o PHP ignora chaves a mais). No import vale
//! `table`; sem ela, uma tela registrada daquela tabela, uma linha cujo `config.crud` e o model,
//! ou a tabela que o nome do model daria (`Product` → `products`).

use std::path::{Path, PathBuf};

use laravel::console::{Console, command};
use serde_json::{Value, json};

use super::{model_from_table, pretty, resolve_table, table_from_model};
use crate::crud_store;

const DEFAULT_DIR: &str = "database/ptah/crud-configs";

fn dir_of(path: Option<String>) -> laravel::Result<PathBuf> {
    let path = path.unwrap_or_else(|| DEFAULT_DIR.to_owned());
    let p = Path::new(&path);
    Ok(if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir()?.join(p) })
}

/// O nome do arquivo (o `fileName` do PHP): `Model.json` ou `Model__rota.json`, `/` vira `.`.
pub(crate) fn file_name(model: &str, route: &str) -> String {
    let mut name = model.replace('/', ".");
    if !route.is_empty() {
        name.push_str("__");
        name.push_str(&route.replace('/', "."));
    }
    format!("{name}.json")
}

/// O envelope de uma linha (a forma do PHP + `table`).
pub(crate) fn envelope(table: &str, route: &str, config: &Value) -> Value {
    let model = config
        .get("crud")
        .and_then(Value::as_str)
        .map(|c| c.trim().trim_start_matches(['\\', '/']).replace('\\', "/"))
        .map(|c| c.strip_prefix("App/Models/").map(str::to_owned).unwrap_or(c))
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| model_from_table(table));
    json!({ "model": model, "route": route, "config": if config.is_object() { config.clone() } else { json!({}) }, "table": table })
}

/// Exporta todas as configs para uma pasta versionavel (um JSON por model/rota).
#[command("ptah:config:export-all")]
pub async fn export_all(
    /// A pasta (padrao: database/ptah/crud-configs).
    path: Option<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let dir = dir_of(path)?;
    std::fs::create_dir_all(&dir)?;
    let rows = crud_store::all().await?;
    if rows.is_empty() {
        console.info("No crud_configs to export.");
        return Ok(0);
    }
    for row in &rows {
        let payload = envelope(&row.model, &row.route, &row.config);
        let model = payload["model"].as_str().unwrap_or_default().to_owned();
        std::fs::write(dir.join(file_name(&model, &row.route)), format!("{}\n", pretty(&payload)))?;
        console.line(format!("  exported {model}{}", if row.route.is_empty() { String::new() } else { format!(" @{}", row.route) }));
    }
    console.new_line();
    console.info(format!("Exported {} config(s) to {}", rows.len(), dir.display()));
    Ok(0)
}

/// A tabela de um envelope (veja o topo do modulo).
pub(crate) async fn envelope_table(payload: &Value) -> laravel::Result<String> {
    if let Some(t) = payload.get("table").and_then(Value::as_str).filter(|t| !t.is_empty()) {
        return Ok(t.to_owned());
    }
    let model = payload.get("model").map(crate::config::scalar_text).unwrap_or_default();
    Ok(resolve_table(&model).await?.unwrap_or_else(|| table_from_model(&model)))
}

/// Reconstroi todas as configs de uma pasta do `ptah:config:export-all` (idempotente).
#[command("ptah:config:import-all")]
pub async fn import_all(
    /// A pasta (padrao: database/ptah/crud-configs).
    path: Option<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let dir = dir_of(path)?;
    if !dir.is_dir() {
        console.error(format!("Directory not found: {}", dir.display()));
        return Ok(1);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    if files.is_empty() {
        console.info(format!("No .json config files found in {}", dir.display()));
        return Ok(0);
    }
    let (mut imported, mut skipped) = (0, 0);
    let mut refused: Vec<String> = Vec::new();
    for file in files {
        let base = file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let payload: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or(Value::Null);
        if !payload.is_object() || payload.get("model").is_none() || !payload.get("config").is_some_and(Value::is_object) {
            console.line(format!("  🟡 skipped {base}: not a valid config export"));
            skipped += 1;
            continue;
        }
        let table = envelope_table(&payload).await?;
        let route = payload.get("route").map(crate::config::scalar_text).unwrap_or_default();
        // Uma config recusada nao interrompe as proximas: entra na lista (PHP 1.67.3).
        if let Err(e) = crud_store::save(&table, &payload["config"], &route).await? {
            console.line(format!("  refused {base}: {}", e.message));
            refused.push(base);
            continue;
        }
        console.line(format!("  imported {table}{}", if route.is_empty() { String::new() } else { format!(" @{route}") }));
        imported += 1;
    }
    console.new_line();
    let (summary, failure) = import_summary(imported, skipped, &refused, &dir.display().to_string());
    console.info(summary);
    if let Some(failure) = failure {
        console.error(failure);
        return Ok(1);
    }
    Ok(0)
}

/// O fim do `import-all`: o resumo e, havendo recusadas, a linha de erro (o comando sai com 1).
pub(crate) fn import_summary(imported: usize, skipped: usize, refused: &[String], dir: &str) -> (String, Option<String>) {
    let summary = format!("Imported {imported} config(s){} from {dir}", if skipped > 0 { format!(", skipped {skipped}") } else { String::new() });
    let failure = (!refused.is_empty()).then(|| format!("Refused {} config(s) that failed validation: {}", refused.len(), refused.join(", ")));
    (summary, failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_e_nome_de_arquivo() {
        let e = envelope("products", "", &json!({"crud": "App\\Models\\Product", "cols": []}));
        assert_eq!(e["model"], "Product");
        assert_eq!(e["table"], "products");
        assert_eq!(e["route"], "");
        assert_eq!(envelope("order_items", "", &json!({}))["model"], "OrderItem");
        assert_eq!(envelope("x", "", &json!({"crud": "Catalog/Product"}))["model"], "Catalog/Product");
        assert_eq!(file_name("Catalog/Product", "admin/products"), "Catalog.Product__admin.products.json");
        assert_eq!(file_name("Product", ""), "Product.json");
    }

    #[test]
    fn import_all_lista_as_recusadas_e_falha() {
        let (summary, failure) = import_summary(2, 1, &["A.json".into(), "B.json".into()], "/d");
        assert_eq!(summary, "Imported 2 config(s), skipped 1 from /d");
        assert_eq!(failure.as_deref(), Some("Refused 2 config(s) that failed validation: A.json, B.json"));
        assert_eq!(import_summary(3, 0, &[], "/d"), ("Imported 3 config(s) from /d".to_owned(), None));
    }
}
