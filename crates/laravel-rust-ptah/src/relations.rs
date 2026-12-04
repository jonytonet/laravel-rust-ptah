//! Relacoes sem models: o PHP pergunta ao Eloquent (`$model->customer()`); o
//! Rust le o caminho (`customer`, `customer.city`) e resolve cada passo pelo
//! banco, sempre contra as tabelas e colunas reais (`Catalog`).
//!
//! A regra de cada passo `seg`, a partir da tabela `T`:
//!
//! 1. so no primeiro passo, a chave `relations` da config (extensao do Rust,
//!    opcional): `{"customer": {"table": "clientes", "foreignKey": "cliente_id",
//!    "ownerKey": "id", "type": "belongsTo"}}` (`type` `hasMany` le `foreignKey`
//!    na tabela relacionada, `localKey` na da tela);
//! 2. belongsTo pela convencao do Laravel: `T` tem `snake(seg)_id` → a tabela
//!    `plural(snake(seg))` (ou `snake(seg)`), pela chave `id`;
//! 3. hasMany: a tabela `snake(seg)` (ou o plural) tem `singular(T)_id` → pela
//!    chave `id` de `T`.
//!
//! Sem nenhuma, a relacao nao existe para a tela: o filtro, a busca e a ordem
//! por ela sao ignorados e a celula mostra o valor da propria coluna.

use laravel::db::{self, Condition, col};
use serde_json::{Map, Value};

use crate::catalog::{Catalog, is_plain};

/// Um passo: a tabela relacionada e a ligacao `pai.parent_key = rel.key`.
#[derive(Debug, Clone, PartialEq)]
pub struct Hop {
    pub table: String,
    pub parent_key: String,
    pub key: String,
    /// belongsTo (a FK esta no pai): da um so registro por linha.
    pub belongs_to: bool,
}

/// Os passos de `path` a partir de `table`, ou None quando algum nao resolve.
pub async fn resolve(catalog: &mut Catalog, table: &str, path: &str, explicit: Option<&Value>) -> laravel::Result<Option<Vec<Hop>>> {
    let mut hops = Vec::new();
    let mut current = table.to_owned();
    for (i, seg) in path.split('.').enumerate() {
        if !is_plain(seg) {
            return Ok(None);
        }
        let given = if i == 0 { explicit.and_then(|e| e.get(seg)) } else { None };
        let hop = match given {
            Some(spec) => declared(catalog, &current, spec).await?,
            None => conventional(catalog, &current, seg).await?,
        };
        let Some(hop) = hop else { return Ok(None) };
        current = hop.table.clone();
        hops.push(hop);
    }
    Ok((!hops.is_empty()).then_some(hops))
}

async fn declared(catalog: &mut Catalog, parent: &str, spec: &Value) -> laravel::Result<Option<Hop>> {
    let text = |k: &str| spec.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    let table = text("table");
    if !catalog.has_table(&table).await? {
        return Ok(None);
    }
    let has_many = text("type").eq_ignore_ascii_case("hasMany");
    let hop = if has_many {
        let fk = non_empty(text("foreignKey")).unwrap_or_else(|| format!("{}_id", singular(parent)));
        let local = non_empty(text("localKey")).unwrap_or_else(|| "id".into());
        Hop { table, parent_key: local, key: fk, belongs_to: false }
    } else {
        let fk = non_empty(text("foreignKey")).unwrap_or_default();
        let owner = non_empty(text("ownerKey")).unwrap_or_else(|| "id".into());
        Hop { table, parent_key: fk, key: owner, belongs_to: true }
    };
    let ok = is_plain(&hop.parent_key)
        && is_plain(&hop.key)
        && catalog.has_column(parent, &hop.parent_key).await?
        && catalog.has_column(&hop.table, &hop.key).await?;
    Ok(ok.then_some(hop))
}

async fn conventional(catalog: &mut Catalog, parent: &str, seg: &str) -> laravel::Result<Option<Hop>> {
    let snake = to_snake(seg);
    let fk = format!("{snake}_id");
    if catalog.has_column(parent, &fk).await? {
        for table in [plural(&snake), snake.clone()] {
            if catalog.has_column(&table, "id").await? {
                return Ok(Some(Hop { table, parent_key: fk, key: "id".into(), belongs_to: true }));
            }
        }
    }
    let back = format!("{}_id", singular(parent));
    if catalog.has_column(parent, "id").await? {
        // `items` de `orders`: `items`, `itemses`... e o nome do model `OrderItem` (`order_items`).
        let owned = format!("{}_{snake}", singular(parent));
        for table in [snake.clone(), plural(&snake), owned] {
            if catalog.has_column(&table, &back).await? {
                return Ok(Some(Hop { table, parent_key: "id".into(), key: back, belongs_to: false }));
            }
        }
    }
    Ok(None)
}

/// O alias da tabela do passo `depth` dentro das subconsultas (uma tabela pode aparecer duas vezes).
pub fn alias(depth: usize) -> String {
    format!("ptah_r{depth}")
}

/// `whereHas`: existe um registro pelo caminho em que `inner(alias_do_ultimo)` vale.
/// `outer` e como a consulta de fora chama a tabela da tela.
pub fn exists_through(hops: &[Hop], outer: &str, inner: impl FnOnce(&str) -> Condition) -> Condition {
    build_exists(hops, 0, outer, inner)
}

fn build_exists(hops: &[Hop], depth: usize, parent: &str, inner: impl FnOnce(&str) -> Condition) -> Condition {
    let hop = &hops[depth];
    let me = alias(depth);
    let link = col(format!("{me}.{}", hop.key)).eq(col(format!("{parent}.{}", hop.parent_key)));
    let rest = if depth + 1 == hops.len() { inner(&me) } else { build_exists(hops, depth + 1, &me, inner) };
    db::exists(db::table(format!("{} as {me}", hop.table)).filter(link & rest))
}

/// Uma subconsulta escalar com um agregado sobre a relacao (o `aggregate` do customFilters):
/// `(select SUM(r.col) from rel r where r.fk = tela.id)`.
pub fn aggregate_through(hops: &[Hop], outer: &str, function: &str, column: &str) -> Option<db::Builder> {
    if hops.len() != 1 {
        return None;
    }
    let hop = &hops[0];
    let me = alias(0);
    let target = col(format!("{me}.{column}"));
    let expr = match function {
        "sum" => target.sum(),
        "count" => target.count(),
        "avg" => target.avg(),
        "min" => target.min(),
        "max" => target.max(),
        _ => return None,
    };
    Some(
        db::table(format!("{} as {me}", hop.table))
            .select([expr])
            .filter(col(format!("{me}.{}", hop.key)).eq(col(format!("{outer}.{}", hop.parent_key)))),
    )
}

/// O valor de `column` no fim do caminho, para cada linha (o `data_get($row, 'a.b.col')`):
/// so por belongsTo, uma consulta por passo para a pagina inteira.
pub async fn load_values(hops: &[Hop], column: &str, rows: &[Map<String, Value>]) -> laravel::Result<Vec<Option<Value>>> {
    let mut keys: Vec<Option<Value>> = rows.iter().map(|row| row.get(&hops[0].parent_key).cloned().filter(|v| !v.is_null())).collect();
    for (i, hop) in hops.iter().enumerate() {
        if !hop.belongs_to {
            return Ok(vec![None; rows.len()]);
        }
        let wanted = if i + 1 == hops.len() { column.to_owned() } else { hops[i + 1].parent_key.clone() };
        let mut distinct: Vec<Value> = Vec::new();
        for key in keys.iter().flatten() {
            if !distinct.contains(key) {
                distinct.push(key.clone());
            }
        }
        if distinct.is_empty() {
            return Ok(vec![None; rows.len()]);
        }
        let list: Vec<db::Value<'static>> = distinct.iter().map(db_value).collect();
        let found: Vec<crate::row::JsonRow> = db::table(hop.table.as_str())
            .select([hop.key.as_str(), wanted.as_str()])
            .filter(col(&hop.key).is_in(list))
            .get()
            .await?;
        keys = keys
            .into_iter()
            .map(|key| {
                let key = key?;
                found
                    .iter()
                    .find(|crate::row::JsonRow(r)| r.get(&hop.key).is_some_and(|k| same(k, &key)))
                    .and_then(|crate::row::JsonRow(r)| r.get(&wanted).cloned())
                    .filter(|v| !v.is_null())
            })
            .collect();
    }
    Ok(keys)
}

fn same(a: &Value, b: &Value) -> bool {
    crate::config::scalar_text(a) == crate::config::scalar_text(b)
}

/// Um valor JSON de uma linha como valor do banco (inteiro, texto...).
pub fn db_value(value: &Value) -> db::Value<'static> {
    match value {
        Value::Number(n) if n.is_i64() => db::Value::BigInteger(n.as_i64()),
        Value::Number(n) => db::Value::Text(Some(n.to_string().into())),
        Value::Bool(b) => db::Value::Boolean(Some(*b)),
        Value::String(s) => db::Value::Text(Some(s.clone().into())),
        Value::Null => db::Value::Text(None),
        other => db::Value::Text(Some(other.to_string().into())),
    }
}

fn non_empty(s: String) -> Option<String> {
    (!s.trim().is_empty()).then_some(s)
}

/// `businessPartner` → `business_partner` (Str::snake).
pub fn to_snake(name: &str) -> String {
    let mut out = String::new();
    for (i, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 && !out.ends_with('_') {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// O plural ingles simples do Laravel (o mesmo do `ptah:forge`).
pub fn plural(word: &str) -> String {
    if let Some(stem) = word.strip_suffix('y').filter(|s| !s.ends_with(['a', 'e', 'i', 'o', 'u'])) {
        format!("{stem}ies")
    } else if word.ends_with('s') || word.ends_with('x') || word.ends_with("ch") || word.ends_with("sh") {
        format!("{word}es")
    } else {
        format!("{word}s")
    }
}

/// O singular de um nome de tabela (`orders` → `order`, `categories` → `category`).
pub fn singular(word: &str) -> String {
    if let Some(stem) = word.strip_suffix("ies") {
        format!("{stem}y")
    } else if let Some(stem) = word.strip_suffix("ses").or_else(|| word.strip_suffix("xes")).or_else(|| word.strip_suffix("ches")).or_else(|| word.strip_suffix("shes")) {
        format!("{stem}{}", &word[stem.len()..word.len() - 2])
    } else if let Some(stem) = word.strip_suffix('s') {
        stem.to_owned()
    } else {
        word.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nomes_da_convencao() {
        assert_eq!(to_snake("businessPartner"), "business_partner");
        assert_eq!(plural("customer"), "customers");
        assert_eq!(plural("category"), "categories");
        assert_eq!(singular("orders"), "order");
        assert_eq!(singular("categories"), "category");
        assert_eq!(singular("boxes"), "box");
        assert_eq!(singular("addresses"), "address");
    }
}
