//! A coluna `colsTipo: manytomany` (o `ManyToMany` do PHP 1.73.0): as etiquetas de um produto, as
//! equipes de uma pessoa. A coluna nao esta na tabela da tela: os vinculos sao linhas de uma tabela
//! pivo.
//!
//! ```json
//! {"colsNomeFisico": "tags", "colsTipo": "manytomany", "colsSDModel": "Tag", "colsSDLabel": "name",
//!  "colsPivotTable": "product_tag", "colsPivotForeign": "product_id", "colsPivotRelated": "tag_id"}
//! ```
//!
//! O registro leva os vinculos no campo, como uma lista de `{value, label}`.

use std::collections::HashMap;

use laravel::db::{self, Condition, Values, col};
use serde_json::{Map, Value, json};

use crate::catalog::{Catalog, is_plain};
use crate::config::{Col, ScreenConfig, scalar_text};
use crate::filters;
use crate::form::{SdColumn, sd_column, sd_settings, sd_table};
use crate::lang::{t, tr};
use crate::render::{escape, php_string};
use crate::row::JsonRow;

const PIVOT_KEYS: [&str; 3] = ["colsPivotTable", "colsPivotForeign", "colsPivotRelated"];
/// Quantos vinculos a celula desenha; os outros viram um "+3".
const SHOWN: usize = 5;

pub(crate) fn is(c: &Col) -> bool {
    c.kind == "manytomany"
}

/// A primeira chave que falta (ou que nao serve de nome no banco) numa coluna.
pub(crate) fn missing(column: &Value) -> Option<&'static str> {
    let text = |key: &str| column.get(key).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_owned();
    PIVOT_KEYS.into_iter().find(|key| !is_plain(&text(key))).or_else(|| text("colsSDModel").is_empty().then_some("colsSDModel"))
}

/// As tabelas por tras da coluna, com os tipos.
struct Pivot {
    table: String,
    foreign: String,
    foreign_kind: String,
    related: String,
    related_kind: String,
    target: String,
    value: String,
    value_kind: String,
    label: Option<SdColumn>,
    mask: String,
    soft_deletes: bool,
    stamps: Vec<&'static str>,
}

/// None quando uma tabela ou coluna nao existe.
async fn pivot(catalog: &mut Catalog, c: &Col) -> laravel::Result<Option<Pivot>> {
    let name = |key: &str| c.text(key).trim().to_owned();
    let (table, foreign, related) = (name("colsPivotTable"), name("colsPivotForeign"), name("colsPivotRelated"));
    let settings = sd_settings(c);
    let Some(target) = sd_table(catalog, c).await? else { return Ok(None) };
    if ![&table, &foreign, &related, &settings.value].iter().all(|n| is_plain(n)) {
        return Ok(None);
    }
    let Some(foreign_kind) = catalog.column_type(&table, &foreign).await? else { return Ok(None) };
    let Some(related_kind) = catalog.column_type(&table, &related).await? else { return Ok(None) };
    let Some(value_kind) = catalog.column_type(&target, &settings.value).await? else { return Ok(None) };
    let mut stamps = Vec::new();
    for column in ["created_at", "updated_at"] {
        if catalog.has_column(&table, column).await? {
            stamps.push(column);
        }
    }
    let label = sd_column(catalog, &target, &settings.label).await?;
    let soft_deletes = catalog.has_column(&target, "deleted_at").await?;
    Ok(Some(Pivot { table, foreign, foreign_kind, related, related_kind, target, value: settings.value, value_kind, label, mask: c.text("colsSDMaskOne"), soft_deletes, stamps }))
}

impl Pivot {
    /// O pivo com os registros relacionados; os da lixeira ficam de fora.
    fn joined(&self) -> db::Builder {
        let query = db::table(format!("{} as ptah_p", self.table))
            .join(format!("{} as ptah_r", self.target), col(format!("ptah_r.{}", self.value)).eq(col(format!("ptah_p.{}", self.related))));
        if self.soft_deletes { query.filter(col("ptah_r.deleted_at").is_null()) } else { query }
    }

    /// Os vinculos dos registros `ids`, por id e por rotulo.
    async fn linked(&self, ids: &[Value]) -> laravel::Result<HashMap<String, Vec<Value>>> {
        let mut select = vec![col(format!("ptah_p.{}", self.foreign)).alias("ptah_id"), col(format!("ptah_r.{}", self.value)).alias("ptah_value")];
        if let Some(label) = &self.label {
            let column = label.select_column();
            select.push(col(format!("ptah_r.{column}")).alias(column.as_str()));
        }
        let owners = filters::text_condition(col(format!("ptah_p.{}", self.foreign)), &self.foreign_kind, "IN", &Value::Array(ids.to_vec())).unwrap_or_else(filters::never);
        let rows: Vec<Map<String, Value>> = self.joined().filter(owners).select(select).get::<JsonRow>().await?.into_iter().map(|JsonRow(r)| r).collect();
        let labels = match &self.label {
            Some(label) => label.values(&rows).await?,
            None => vec![None; rows.len()],
        };
        let mut out: HashMap<String, Vec<Value>> = HashMap::new();
        for (row, label) in rows.iter().zip(labels) {
            let value = row.get("ptah_value").map(scalar_text).unwrap_or_default();
            let label = crate::sd::apply(&label.as_ref().map(php_string).unwrap_or_default(), &self.mask);
            let items = out.entry(row.get("ptah_id").map(scalar_text).unwrap_or_default()).or_default();
            if !items.iter().any(|i| i["value"] == value.as_str()) {
                items.push(json!({ "value": value, "label": if label.is_empty() { &value } else { &label } }));
            }
        }
        for items in out.values_mut() {
            items.sort_by_cached_key(|i| (part(i, "label").to_lowercase(), part(i, "value")));
        }
        Ok(out)
    }
}

fn part(item: &Value, key: &str) -> String {
    item.get(key).map(scalar_text).unwrap_or_default()
}

/// Os vinculos de `c` em cada linha, com uma consulta para todas.
pub(crate) async fn read(catalog: &mut Catalog, c: &Col, rows: &[Map<String, Value>]) -> laravel::Result<Vec<Value>> {
    let ids: Vec<Value> = rows.iter().filter_map(|r| r.get("id")).filter(|v| !v.is_null()).cloned().collect();
    let mut found = match pivot(catalog, c).await? {
        Some(pivot) if !ids.is_empty() => pivot.linked(&ids).await?,
        _ => HashMap::new(),
    };
    Ok(rows.iter().map(|r| Value::Array(r.get("id").and_then(|id| found.remove(&scalar_text(id))).unwrap_or_default())).collect())
}

/// Os vinculos nos campos do formulario de um registro.
pub(crate) async fn fill(cfg: &ScreenConfig, row: &mut Map<String, Value>) -> laravel::Result<()> {
    let mut catalog = Catalog::with(&cfg.table, cfg.columns.clone());
    for c in cfg.form().filter(|c| is(c)) {
        let list = read(&mut catalog, c, std::slice::from_ref(row)).await?.pop().unwrap_or_else(|| json!([]));
        row.insert(c.field.clone(), list);
    }
    Ok(())
}

/// O que o formulario manda: uma lista de valores, ou de `{value, label}`.
pub(crate) fn items(value: &Value) -> Vec<Value> {
    let single = std::slice::from_ref(value);
    let mut out: Vec<Value> = Vec::new();
    for item in value.as_array().map_or(single, Vec::as_slice) {
        let (id, label) = match item {
            Value::Object(pair) => (pair.get("value").cloned().unwrap_or(Value::Null), part(item, "label")),
            other => (other.clone(), String::new()),
        };
        let id = if id.is_array() || id.is_object() { String::new() } else { scalar_text(&id).trim().to_owned() };
        if !id.is_empty() && !out.iter().any(|i| i["value"] == id.as_str()) {
            out.push(json!({ "value": id, "label": if label.is_empty() { &id } else { &label } }));
        }
    }
    out
}

pub(crate) fn values(value: &Value) -> Vec<String> {
    items(value).iter().map(|i| part(i, "value")).collect()
}

pub(crate) fn text(value: &Value) -> String {
    items(value).iter().map(|i| part(i, "label")).collect::<Vec<_>>().join(", ")
}

pub(crate) fn html(value: &Value, whole: bool) -> String {
    let items = items(value);
    if items.is_empty() {
        return String::new();
    }
    let (shown, rest) = items.split_at(if whole { items.len() } else { items.len().min(SHOWN) });
    let mut out: String = shown.iter().map(|i| format!(r#"<span class="ptah-tag">{}</span>"#, escape(&part(i, "label")))).collect();
    if !rest.is_empty() {
        out += &format!(r#"<span class="ptah-tag ptah-tag--more" title="{}">+{}</span>"#, escape(&text(&Value::Array(rest.to_vec()))), rest.len());
    }
    format!(r#"<span class="ptah-tags">{out}</span>"#)
}

/// Le de novo os vinculos de um formulario. Num registro novo, null e um campo que ninguem
/// preencheu.
pub(crate) fn tidy(cfg: &ScreenConfig, data: &mut Map<String, Value>, known: bool) {
    for c in cfg.form().filter(|c| is(c)) {
        if let Some(value) = data.get_mut(&c.field)
            && (known || !value.is_null())
        {
            *value = Value::Array(items(value));
        }
    }
}

/// Por que os vinculos de um campo nao podem ser gravados. O que o registro ja tem continua
/// valendo; um novo precisa ser uma opcao que o campo ofereceria.
pub(crate) async fn problem(catalog: &mut Catalog, cfg: &ScreenConfig, company: Option<i64>, c: &Col, value: &Value, current: Option<&Map<String, Value>>) -> laravel::Result<Option<String>> {
    let sent = values(value);
    if sent.is_empty() {
        return Ok(c.required.then(|| tr("validation_required", &[("label", &c.label)])));
    }
    let had = current.and_then(|row| row.get(&c.field)).map(values).unwrap_or_default();
    let known = pivot(catalog, c).await?.is_some();
    for id in sent.into_iter().filter(|id| !had.contains(id)) {
        if !known || !crate::form::sd_in_scope(catalog, cfg, company, c, &Value::String(id)).await? {
            return Ok(Some(t("sd_value_not_allowed").to_owned()));
        }
    }
    Ok(None)
}

/// Acrescenta os vinculos novos e tira os que a pessoa removeu. Devolve o que mudou, em texto:
/// `{campo: (antes, depois)}`. Roda na transacao do registro.
pub(crate) async fn save(cfg: &ScreenConfig, id: &Value, record: &Map<String, Value>, skip: &[crate::conflict::Merged]) -> laravel::Result<Vec<(String, Value, Value)>> {
    let mut catalog = Catalog::with(&cfg.table, cfg.columns.clone());
    let mut changed = Vec::new();
    for c in cfg.form().filter(|c| is(c) && c.saved() && !skip.iter().any(|m| m.field == c.field)) {
        let Some(value) = record.get(&c.field) else { continue };
        let Some(pivot) = pivot(&mut catalog, c).await? else { continue };
        let me = std::slice::from_ref(id);
        let before = pivot.linked(me).await?.remove(&scalar_text(id)).unwrap_or_default();
        let had: Vec<String> = before.iter().map(|i| part(i, "value")).collect();
        let sent = values(value);
        let add: Vec<&String> = sent.iter().filter(|v| !had.contains(v)).collect();
        let remove: Vec<Value> = had.iter().filter(|v| !sent.contains(v)).cloned().map(Value::String).collect();
        if add.is_empty() && remove.is_empty() {
            continue;
        }
        let Some(owner) = filters::bind(&pivot.foreign_kind, &scalar_text(id)) else { continue };
        if !remove.is_empty() {
            let gone = filters::text_condition(col(pivot.related.as_str()), &pivot.related_kind, "IN", &Value::Array(remove)).unwrap_or_else(filters::never);
            db::table(pivot.table.as_str()).filter(col(pivot.foreign.as_str()).eq(owner.clone())).filter(gone).delete().await?;
        }
        for v in add {
            let Some(related) = filters::bind(&pivot.related_kind, v) else { continue };
            let mut row = Values::new().set(pivot.foreign.as_str(), owner.clone()).set(pivot.related.as_str(), related);
            for stamp in &pivot.stamps {
                row = row.set(*stamp, db::raw!("CURRENT_TIMESTAMP"));
            }
            db::table(pivot.table.as_str()).insert(row).await?;
        }
        let after = pivot.linked(me).await?.remove(&scalar_text(id)).unwrap_or_default();
        let shown = |list: Vec<Value>| Some(text(&Value::Array(list))).filter(|s| !s.is_empty()).map_or(Value::Null, Value::String);
        changed.push((c.field.clone(), shown(before), shown(after)));
    }
    Ok(changed)
}

/// O filtro do painel ou do endereco sobre os vinculos.
pub(crate) async fn condition(catalog: &mut Catalog, table: &str, c: &Col, op: &str, value: &Value) -> laravel::Result<Option<Condition>> {
    let op = match value.as_str() {
        Some(crate::runtime::FILTER_EMPTY) => "IS NULL".to_owned(),
        Some(crate::runtime::FILTER_FILLED) => "IS NOT NULL".to_owned(),
        _ => op.trim().to_uppercase(),
    };
    let single = std::slice::from_ref(value);
    let list = crate::runtime::filter_value_list(value.as_array().map_or(single, Vec::as_slice));
    let none = filters::is_null_op(&op);
    if list.is_empty() && !none {
        return Ok(None);
    }
    let Some(pivot) = pivot(catalog, c).await? else { return Ok(None) };
    let mut query = pivot.joined().filter(col(format!("ptah_p.{}", pivot.foreign)).eq(col(format!("{table}.id"))));
    let mut without = matches!(op.as_str(), "!=" | "<>" | "NOT IN");
    if none {
        without = !op.contains("NOT");
    } else {
        let list = Value::Array(list.into_iter().map(Value::String).collect());
        query = query.filter(filters::text_condition(col(format!("ptah_r.{}", pivot.value)), &pivot.value_kind, "IN", &list).unwrap_or_else(filters::never));
    }
    let found = db::exists(query);
    Ok(Some(if without { !found } else { found }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn o_que_o_formulario_manda() {
        let sent = json!([1, { "value": "2", "label": "Blue" }, "2", null, "", [3], { "label": "x" }]);
        assert_eq!(items(&sent), vec![json!({"value": "1", "label": "1"}), json!({"value": "2", "label": "Blue"})]);
        assert_eq!(values(&json!(7)), ["7"]);
        assert_eq!(text(&sent), "1, Blue");
        assert!(items(&Value::Null).is_empty());
    }

    #[test]
    fn a_celula_mostra_cinco_e_conta_o_resto() {
        let list: Vec<Value> = ["a", "b", "c", "d", "e", "<f>", "g"].iter().enumerate().map(|(i, l)| json!({"value": i, "label": l})).collect();
        let list = Value::Array(list);
        let short = html(&list, false);
        assert_eq!(short.matches(r#"<span class="ptah-tag">"#).count(), 5);
        assert!(short.ends_with(r#"<span class="ptah-tag ptah-tag--more" title="&lt;f&gt;, g">+2</span></span>"#));
        assert_eq!(html(&list, true).matches(r#"<span class="ptah-tag">"#).count(), 7);
        assert_eq!(html(&json!([]), false), "");
    }

    #[test]
    fn uma_coluna_fora_da_tabela_que_entra_no_formulario() {
        let raw = json!({"colsNomeFisico": "tags", "colsTipo": "manytomany", "colsSDModel": "Tag", "colsIsFilterable": true, "colsFilterMultiple": true,
            "colsPivotTable": "product_tag", "colsPivotForeign": "product_id", "colsPivotRelated": "tag_id"});
        let mut wrong = raw.clone();
        wrong["colsPivotRelated"] = json!("tag id");
        assert_eq!((missing(&raw), missing(&wrong), missing(&json!({"colsPivotTable": "a", "colsPivotForeign": "b", "colsPivotRelated": "c"}))), (None, Some("colsPivotRelated"), Some("colsSDModel")));

        let columns = [("id".to_owned(), "bigint".to_owned(), "NO".to_owned())];
        let cfg = crate::config::build(&crate::Screen::new("t", "t"), &columns, json!({ "cols": [raw, wrong] }));
        assert_eq!(cfg.cols.len(), 1);
        let c = &cfg.cols[0];
        assert!(c.saved() && c.multiple() && c.filterable && !c.sortable && !c.real);

        let mut data = Map::from_iter([("tags".to_owned(), json!([3]))]);
        tidy(&cfg, &mut data, true);
        assert_eq!(data["tags"], json!([{"value": "3", "label": "3"}]));
    }
}
