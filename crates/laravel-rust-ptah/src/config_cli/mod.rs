//! A CLI da config das telas (F4-B), o `ptah:config` e a familia do ptah PHP:
//!
//! - `ptah:config {tela}`: as opcoes declarativas (`--column`, `--action`, `--filter`, `--style`,
//!   `--join`, `--set`, `--permission`), `--list`, `--reset`, `--import`, `--export`, `--route`,
//!   `--dry-run`, `--only`/`--skip` e o assistente interativo (`command.rs`, `wizard.rs`);
//! - `ptah:config:doctor` (`doctor.rs`), `ptah:config:export-all` / `import-all` (`transfer.rs`),
//!   `ptah:config:relabel` (`relabel.rs`) e `ptah:docs` (`docs.rs`).
//!
//! No Rust a chave da config (`crud_configs.model`) e a TABELA da tela. O argumento aceita a
//! tabela, a chave de uma tela registrada ou o nome de um model do PHP (`Product`,
//! `App\Models\Product` → `products`), para os comandos e os exports dos dois lados servirem.

mod command;
mod docs;
mod doctor;
pub(crate) mod parsers;
mod relabel;
mod table;
mod transfer;
mod wizard;

use serde_json::Value;

use crate::catalog::Catalog;
use crate::relations::{plural, to_snake};

/// O nome de tabela que um nome de model do PHP daria (`App\Models\OrderItem` → `order_items`).
pub(crate) fn table_from_model(model: &str) -> String {
    let normalized = model.trim().trim_matches(['\\', '/']).replace('/', "\\");
    let base = normalized.rsplit('\\').next().unwrap_or(&normalized);
    plural(&to_snake(base))
}

/// `StudlySingular` de uma tabela (`order_items` → `OrderItem`): o model do PHP que ela teria.
pub(crate) fn model_from_table(table: &str) -> String {
    let singular = crate::relations::singular(table);
    singular.split('_').filter(|w| !w.is_empty()).map(crate::php::ucfirst).collect()
}

/// A tabela da config para o argumento: uma tela registrada, uma tabela que existe, uma linha
/// cujo `config.crud` e esse nome, ou o nome de um model do PHP. None: nada encontrado.
pub(crate) async fn resolve_table(arg: &str) -> laravel::Result<Option<String>> {
    let arg = arg.trim();
    if arg.is_empty() {
        return Ok(None);
    }
    if let Some(screen) = crate::screens::find(arg) {
        return Ok(Some(screen.table));
    }
    let mut catalog = Catalog::default();
    if catalog.has_table(arg).await? {
        return Ok(Some(arg.to_owned()));
    }
    let short = arg.trim_matches(['\\', '/']).replace('/', "\\");
    let short = short.rsplit('\\').next().unwrap_or(&short).to_owned();
    for row in crate::crud_store::all().await? {
        let crud = row.config.get("crud").and_then(Value::as_str).unwrap_or_default();
        let crud_short = crud.trim_matches(['\\', '/']).replace('/', "\\");
        let crud_short = crud_short.rsplit('\\').next().unwrap_or_default().to_owned();
        if !crud.is_empty() && (crud == arg || crud_short == short) && catalog.has_table(&row.model).await? {
            return Ok(Some(row.model));
        }
    }
    let derived = table_from_model(arg);
    if catalog.has_table(&derived).await? {
        return Ok(Some(derived));
    }
    Ok(None)
}

/// JSON com 4 espacos (o `JSON_PRETTY_PRINT` do PHP).
pub(crate) fn pretty(value: &Value) -> String {
    use serde::Serialize;
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, formatter);
    let _ = value.serialize(&mut ser);
    String::from_utf8(out).unwrap_or_default()
}

/// `Str::ascii` para comparar rotulos: sem acentos.
pub(crate) fn ascii(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii() {
                return c.to_string();
            }
            let plain = crate::menu::fold(&c.to_string());
            if c.is_uppercase() { plain.to_uppercase() } else { plain }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nomes_de_model_e_tabela() {
        assert_eq!(table_from_model("App\\Models\\OrderItem"), "order_items");
        assert_eq!(table_from_model("Catalog/Product"), "products");
        assert_eq!(table_from_model("Category"), "categories");
        assert_eq!(model_from_table("order_items"), "OrderItem");
        assert_eq!(model_from_table("categories"), "Category");
        assert!(pretty(&serde_json::json!({"a": [1]})).contains("\n    \"a\""));
    }
}
