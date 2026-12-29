//! Duas pessoas no mesmo registro (o `HasCrudConflicts` do ptah PHP 1.72.0).
//!
//! O formulario abre com uma impressao digital de cada campo (`base`) e a manda de volta ao salvar.
//! O campo que so a outra pessoa mudou fica com o valor dela; o que as duas mudaram para a gravacao,
//! com um 409 que traz o que a tela precisa perguntar. Um cliente que nao manda `base` segue como
//! antes: nada e conferido.
//!
//! ```json
//! "conflictCheck": { "enabled": false }
//! ```
//!
//! Sem a chave na tela vale `PTAH_CRUD_CONFLICT_CHECK` (ligado).

use laravel::db::{self, col};
use laravel::prelude::*;
use serde_json::{Map, Value, json};
use sha2::Digest;

use crate::catalog::Catalog;
use crate::config::{Col, ScreenConfig, scalar_text};
use crate::lang::{t, tr};
use crate::row::JsonRow;
use crate::screens::Screen;

pub(crate) fn enabled(cfg: &ScreenConfig) -> bool {
    match cfg.key("conflictCheck").and_then(|c| c.get("enabled")).filter(|v| !v.is_null()) {
        Some(v) => !crate::crud_store::php_empty(Some(v)),
        None => crate::settings::current().conflict_check,
    }
}

/// Os campos que o formulario grava. Uma senha abre vazia: nao ha com o que comparar.
fn watched(cfg: &ScreenConfig) -> impl Iterator<Item = &Col> {
    cfg.form().filter(|c| c.saved() && !cfg.write_only(c) && !c.field.contains('.'))
}

fn is_decimal(text: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    text.strip_prefix('-').unwrap_or(text).split_once('.').is_some_and(|(int, dec)| digits(int) && digits(dec))
}

fn fingerprint(cfg: &ScreenConfig, id: &Value, c: &Col, value: &Value) -> String {
    let mut text = match value {
        _ if crate::links::is(c) => {
            let mut ids = crate::links::values(value);
            ids.sort();
            ids.join(",")
        }
        Value::Null => String::new(),
        Value::Bool(on) => if *on { "1" } else { "0" }.to_owned(),
        Value::Array(_) | Value::Object(_) => value.to_string(),
        other => scalar_text(other),
    };
    // 1234.50 do banco e 1234.5 da mascara sao o mesmo numero.
    let number = c.kind == "number" || !c.text("colsMask").is_empty() || !c.text("colsMaskTransform").is_empty();
    if number && is_decimal(&text) {
        text = text.trim_end_matches('0').trim_end_matches('.').to_owned();
    }
    let print = sha2::Sha256::digest(format!("{}|{}|{}\0{text}", cfg.table, scalar_text(id), c.field).as_bytes());
    print.iter().take(10).map(|b| format!("{b:02x}")).collect()
}

/// As impressoes de um registro como o formulario o abre; vazio com a checagem desligada.
pub(crate) fn base(cfg: &ScreenConfig, row: &Map<String, Value>) -> Map<String, Value> {
    if !enabled(cfg) {
        return Map::new();
    }
    let data = crate::form::form_data(cfg, row);
    let id = row.get("id").unwrap_or(&Value::Null);
    watched(cfg).map(|c| (c.field.clone(), Value::String(fingerprint(cfg, id, c, data.get(&c.field).unwrap_or(&Value::Null))))).collect()
}

/// O que veio e o valor de `print`? Como foi digitado ou como seria gravado: a mascara pode so ter
/// formatado o campo.
fn matches_print(cfg: &ScreenConfig, id: &Value, c: &Col, sent: &Value, print: &str) -> bool {
    if fingerprint(cfg, id, c, sent) == print {
        return true;
    }
    let mut stored = crate::form::stored_value(c, sent);
    if c.kind == "number" && let Some(text) = stored.as_str().filter(|s| s.contains(',')) {
        stored = Value::String(text.trim().replace('.', "").replace(',', "."));
    }
    fingerprint(cfg, id, c, &stored) == print
}

pub(crate) struct Conflict {
    field: String,
    theirs: Value,
    /// `None`: um arquivo novo.
    mine: Option<Value>,
    base: String,
}

#[derive(Clone)]
pub(crate) struct Merged {
    pub(crate) field: String,
    value: Value,
    base: String,
}

#[derive(Default)]
pub(crate) struct Found {
    pub(crate) conflicts: Vec<Conflict>,
    pub(crate) merged: Vec<Merged>,
}

impl Found {
    fn fields(&self) -> Vec<&str> {
        self.conflicts.iter().map(|c| c.field.as_str()).chain(self.merged.iter().map(|m| m.field.as_str())).collect()
    }
}

/// Compara o registro como esta agora com o que o formulario abriu.
pub(crate) fn reconcile(cfg: &ScreenConfig, base: &Map<String, Value>, sent: &Map<String, Value>, uploading: impl Fn(&str) -> bool, row: &Map<String, Value>) -> Found {
    let now = crate::form::form_data(cfg, row);
    let id = row.get("id").unwrap_or(&Value::Null);
    let mut found = Found::default();
    for c in watched(cfg) {
        let Some(opened) = base.get(&c.field).and_then(Value::as_str) else { continue };
        let theirs = now.get(&c.field).cloned().unwrap_or(Value::Null);
        let print = fingerprint(cfg, id, c, &theirs);
        if opened == print {
            continue;
        }
        let upload = uploading(&c.field);
        let mine = sent.get(&c.field);
        let changed = mine.is_some_and(|v| !matches_print(cfg, id, c, v, opened) && !matches_print(cfg, id, c, v, &print));
        if upload || changed {
            found.conflicts.push(Conflict { field: c.field.clone(), theirs, mine: if upload { None } else { mine.cloned() }, base: print });
        } else {
            found.merged.push(Merged { field: c.field.clone(), value: theirs, base: print });
        }
    }
    found
}

/// O texto de um valor na pergunta: o rotulo do dropdown, a data e o dinheiro como a tela os mostra.
async fn text_of(cfg: &ScreenConfig, c: &Col, value: &Value, id: &Value) -> laravel::Result<String> {
    if let Some(label) = label_of(cfg, c, value, id).await? {
        return Ok(label);
    }
    let lang = crate::lang::current();
    let text = value.as_str().unwrap_or_default();
    let date = match c.kind.as_str() {
        "date" => crate::php::parse_datetime(text).map(|d| crate::php::date_format(d, "d/m/Y", lang)),
        "datetime" | "datetime-local" => crate::php::parse_datetime(text).map(|d| crate::php::date_format(d, "d/m/Y H:i", lang)),
        _ => None,
    };
    if let Some(date) = date {
        return Ok(date);
    }
    if c.text("colsMask") == "money_brl" && let Ok(amount) = scalar_text(value).parse::<f64>() {
        return Ok(format!("R$ {}", crate::php::number_format(amount, 2, ",", ".")));
    }
    Ok(crate::history::display(value, c))
}

/// O rotulo de um searchdropdown preenchido; `None` para qualquer outro campo.
async fn label_of(cfg: &ScreenConfig, c: &Col, value: &Value, id: &Value) -> laravel::Result<Option<String>> {
    if c.kind != "searchdropdown" || crate::filters::empty_value(value) {
        return Ok(None);
    }
    let mut catalog = Catalog::with(&cfg.table, cfg.columns.clone());
    let row: Map<String, Value> = [("id".to_owned(), id.clone()), (c.field.clone(), value.clone())].into_iter().collect();
    Ok(crate::form::sd_label(&mut catalog, cfg, c, value, &row).await?.filter(|s| !s.is_empty()))
}

/// Quem mudou um destes campos por ultimo: pelo historico, que sabe o campo, ou pelo `updated_by`.
async fn editor_of(screen: &Screen, cfg: &ScreenConfig, request: &Request, row: &Map<String, Value>, fields: &[&str]) -> laravel::Result<Value> {
    let me = crate::permission::service::user_of(request).await?;
    let mut found = None;
    if crate::runtime::Runtime::new(&screen.key, request, false).await?.history_enabled().await {
        found = crate::history::last_editor(&cfg.table, &scalar_text(row.get("id").unwrap_or(&Value::Null)), fields).await?;
    }
    if found.is_none() && !cfg.denied.iter().any(|d| d == "updated_by") && !cfg.is_hidden("updated_by") {
        found = row.get("updated_by").and_then(Value::as_i64).map(|user| (user, row.get("updated_at").cloned().unwrap_or(Value::Null)));
    }
    let Some((user, at)) = found else { return Ok(json!({ "name": null, "at": null, "self": false })) };
    let name = crate::history::user_names(&[user]).await.remove(&user);
    let at = at.as_str().and_then(crate::php::parse_datetime).map(|d| crate::php::date_format(d, "d/m/Y H:i", crate::lang::current()));
    Ok(json!({ "name": name, "at": at, "self": me == Some(user) }))
}

/// O 409: o que a tela precisa para perguntar e para seguir do que esta gravado agora.
pub(crate) async fn response(screen: &Screen, cfg: &ScreenConfig, request: &Request, found: &Found, row: &Map<String, Value>) -> laravel::Result<Response> {
    let id = row.get("id").unwrap_or(&Value::Null);
    let by = editor_of(screen, cfg, request, row, &found.fields()).await?;
    let mut conflicts = Vec::new();
    let mut merged = Vec::new();
    for x in &found.conflicts {
        let Some(c) = cfg.form().find(|c| c.field == x.field) else { continue };
        let mine = match &x.mine {
            Some(value) => text_of(cfg, c, value, id).await?,
            None => t("crud_conflict_new_file").to_owned(),
        };
        conflicts.push(json!({ "field": x.field, "label": c.label, "theirs": text_of(cfg, c, &x.theirs, id).await?, "mine": mine, "value": x.theirs, "base": x.base }));
    }
    for x in &found.merged {
        let Some(c) = cfg.form().find(|c| c.field == x.field) else { continue };
        merged.push(json!({ "field": x.field, "label": c.label, "value": x.value, "text": label_of(cfg, c, &x.value, id).await?, "base": x.base }));
    }
    let reason = match by["name"].as_str() {
        _ if by["self"] == true => t("crud_conflict_self").to_owned(),
        Some(name) => tr("crud_conflict_by", &[("name", name)]),
        None => t("crud_conflict_someone").to_owned(),
    };
    let messages = if found.merged.is_empty() { json!([]) } else { json!([merged_text(cfg, found, &by)]) };
    let errors = json!({ "_general": format!("{reason} {}", t("crud_conflict_choose")) });
    let body = json!({ "ok": false, "id": null, "errors": errors, "messages": messages, "redirect": null, "conflicts": conflicts, "merged": merged, "changedBy": by });
    Ok((StatusCode::CONFLICT, Json(body)).into_response())
}

/// O aviso depois de gravar: os campos da outra pessoa que ficaram.
pub(crate) async fn merged_message(screen: &Screen, cfg: &ScreenConfig, request: &Request, found: &Found, row: &Map<String, Value>) -> laravel::Result<Value> {
    let by = editor_of(screen, cfg, request, row, &found.fields()).await?;
    Ok(merged_text(cfg, found, &by))
}

fn merged_text(cfg: &ScreenConfig, found: &Found, by: &Value) -> Value {
    let labels: Vec<&str> = found.merged.iter().filter_map(|m| cfg.form().find(|c| c.field == m.field)).map(|c| c.label.as_str()).collect();
    let fields = labels.join(", ");
    let text = match by["name"].as_str().filter(|_| by["self"] != true) {
        Some(name) => tr("crud_conflict_merged_by", &[("name", name), ("fields", &fields)]),
        None => tr("crud_conflict_merged", &[("fields", &fields)]),
    };
    json!({ "text": text, "level": "info" })
}

/// O registro sumiu com o formulario aberto: a tela diz isso no proprio formulario.
pub(crate) fn gone() -> Response {
    let body = json!({ "ok": false, "id": null, "errors": { "_general": t("crud_record_gone") }, "messages": [], "redirect": null });
    (StatusCode::NOT_FOUND, Json(body)).into_response()
}

/// A linha como esta agora, travada ate o fim da transacao.
pub(crate) async fn locked_row(query: db::Builder, cfg: &ScreenConfig) -> laravel::Result<Option<Map<String, Value>>> {
    let query = if cfg.soft_deletes() { query.filter(col("deleted_at").is_null()) } else { query };
    let Some(JsonRow(mut row)) = query.lock_for_update().first::<JsonRow>().await? else { return Ok(None) };
    crate::links::fill(cfg, &mut row).await?;
    Ok(Some(row))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(stored: Value) -> ScreenConfig {
        let columns: Vec<(String, String, String)> = [("id", "bigint"), ("name", "character varying"), ("price", "numeric"), ("active", "boolean"), ("pin", "character varying")]
            .iter()
            .map(|(c, t)| ((*c).to_owned(), (*t).to_owned(), "YES".to_owned()))
            .collect();
        crate::config::build(&Screen::new("tickets", "tickets"), &columns, stored)
    }

    fn tickets() -> ScreenConfig {
        cfg(json!({ "cols": [
            {"colsNomeFisico": "name", "colsTipo": "text"},
            {"colsNomeFisico": "price", "colsTipo": "text", "colsMask": "money_brl", "colsMaskTransform": "money_to_float"},
            {"colsNomeFisico": "active", "colsTipo": "boolean"},
            {"colsNomeFisico": "pin", "colsTipo": "password"},
        ] }))
    }

    fn row(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn names(found: &Found) -> (Vec<&str>, Vec<&str>) {
        (found.conflicts.iter().map(|c| c.field.as_str()).collect(), found.merged.iter().map(|m| m.field.as_str()).collect())
    }

    #[test]
    fn junta_campos_diferentes_e_pergunta_do_mesmo() {
        let c = tickets();
        let opened = row(json!({"id": 1, "name": "Bolt", "price": "10.00", "active": true, "pin": "x"}));
        let prints = base(&c, &opened);
        assert_eq!(prints.len(), 3, "a senha nao e comparada");
        let now = row(json!({"id": 1, "name": "Bolt M8", "price": "12.50", "active": true, "pin": "y"}));

        let same = reconcile(&c, &prints, &row(json!({"name": "Bolt", "price": "10.00", "active": false})), |_| false, &now);
        assert_eq!(names(&same), (vec![], vec!["name", "price"]));
        let both = reconcile(&c, &prints, &row(json!({"name": "Bolt M10", "price": "10.00"})), |_| false, &now);
        assert_eq!(names(&both), (vec!["name"], vec!["price"]));
        assert_eq!(both.conflicts[0].theirs, json!("Bolt M8"));
        let equal = reconcile(&c, &prints, &row(json!({"name": "Bolt M8", "price": "10.00"})), |_| false, &now);
        assert_eq!(names(&equal), (vec![], vec!["name", "price"]), "as duas escreveram o mesmo");
        let file = reconcile(&c, &prints, &Map::new(), |f| f == "name", &now);
        assert_eq!(names(&file), (vec!["name"], vec!["price"]), "um arquivo novo sempre pergunta");
        assert!(file.conflicts[0].mine.is_none());
    }

    #[test]
    fn a_mascara_nao_conta_como_mudanca() {
        let c = tickets();
        let prints = base(&c, &row(json!({"id": 1, "name": "Bolt", "price": "1234.50", "active": true})));
        let now = row(json!({"id": 1, "name": "Bolt", "price": "99.00", "active": true}));
        for sent in ["1234.5", "1234.50", "R$ 1.234,50"] {
            assert_eq!(names(&reconcile(&c, &prints, &row(json!({"price": sent})), |_| false, &now)), (vec![], vec!["price"]), "{sent}");
        }
        assert_eq!(names(&reconcile(&c, &prints, &row(json!({"price": "R$ 50,00"})), |_| false, &now)), (vec!["price"], vec![]));
        assert!(reconcile(&c, &prints, &Map::new(), |_| false, &row(json!({"id": 1, "name": "Bolt", "price": "1234.5", "active": true}))).merged.is_empty());
        assert!(reconcile(&c, &Map::new(), &row(json!({"name": "x"})), |_| false, &now).conflicts.is_empty(), "sem base nada e conferido");
    }

    #[test]
    fn ligado_pelo_padrao_e_desligado_pela_tela() {
        assert!(enabled(&cfg(json!({}))));
        let off = cfg(json!({"cols": [{"colsNomeFisico": "name"}], "conflictCheck": {"enabled": false}}));
        assert!(!enabled(&off));
        assert!(base(&off, &row(json!({"id": 1, "name": "x"}))).is_empty());
    }
}
