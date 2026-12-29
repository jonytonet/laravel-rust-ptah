//! Historico de alteracoes por registro (F4-A): o `RecordsHistory` + `RecordHistory` +
//! `HasCrudHistory` + `RecordsApiController::history` + `ptah:history:install` do PHP.
//!
//! - A tabela `ptah_record_history` (o esquema do stub do PHP), escrita no app pelo
//!   `laravel ptah:history:install` (opt-in: nao roda no `migrate` de quem nao pediu).
//! - Liga por TABELA com `Screen::history()` (o `use RecordsHistory;` do model).
//! - O Laravel for Rust nao tem eventos de model para uma linha sem tipo: o motor grava no proprio
//!   caminho de escrita — criar, editar (so com mudanca), excluir (lixeira ou definitiva), restaurar,
//!   as acoes em massa, mover um card do kanban e a importacao. Uma gravacao do app FORA do motor
//!   entra com `ptah::record_history(...)`.
//! - Nunca gravado (o `ptahHistoryFilter`): os atributos escondidos (`password`...), `id`, os
//!   timestamps, `deleted_at` e os carimbos `created_by/updated_by/deleted_by`; texto acima de 500
//!   caracteres e cortado com `…`. Uma falha ao gravar so vai ao log: perder uma linha do historico
//!   nunca perde a mudanca.
//! - `GET {screen}/{id}/history`: o registro relido pelo escopo da tela; so os campos que ESTA tela
//!   (e esta pessoa) mostra saem, com o rotulo e o valor de exibicao (opcao do select, Sim/Nao); os
//!   outros sao contados (`hidden`).

use std::sync::atomic::{AtomicBool, Ordering};

use laravel::db::{self, Values, col};
use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::config::{Col, ScreenConfig, scalar_text};
use crate::lang::t;
use crate::row::JsonRow;
use crate::runtime::Runtime;

pub const TABLE: &str = "ptah_record_history";
/// Quantas entradas o modal mostra (`forSubject($record, 50)`).
const LIMIT: u64 = 50;
/// O tamanho maximo de um valor gravado (`ptahHistoryValue`).
const MAX_VALUE_CHARS: usize = 500;
/// O que nunca entra no historico (alem dos atributos escondidos).
const EXCEPT: [&str; 7] = ["id", "created_at", "updated_at", "deleted_at", "created_by", "updated_by", "deleted_by"];

static TABLE_SEEN: AtomicBool = AtomicBool::new(false);

/// A tabela foi instalada (so um SIM fica guardado: um worker antigo acha a tabela sem reiniciar).
pub async fn installed() -> bool {
    if TABLE_SEEN.load(Ordering::Relaxed) {
        return true;
    }
    let found = Catalog::with("", Vec::new()).has_table(TABLE).await.unwrap_or(false);
    if found {
        TABLE_SEEN.store(true, Ordering::Relaxed);
    }
    found
}

/// A tabela grava historico (`Screen::history()`) e a tabela do historico existe.
pub(crate) async fn recorded(table: &str) -> bool {
    crate::screens::records_history(table) && installed().await
}

// ── O que muda (ptahHistoryDiff / ptahHistoryFilter) ────────────────────────

pub(crate) fn excluded(field: &str) -> bool {
    EXCEPT.contains(&field) || crate::config::HIDDEN.contains(&field)
}

/// `ptahHistoryValue`: texto longo cortado, lista/mapa como JSON.
fn value(v: &Value) -> Value {
    let v = match v {
        Value::Array(_) | Value::Object(_) => Value::String(v.to_string()),
        other => other.clone(),
    };
    match &v {
        Value::String(s) if s.chars().count() > MAX_VALUE_CHARS => Value::String(s.chars().take(MAX_VALUE_CHARS).collect::<String>() + "…"),
        _ => v,
    }
}

/// `{campo: [antes, depois]}` dos campos que mudaram, sem os que nunca entram.
pub(crate) fn diff(before: &Map<String, Value>, after: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for (field, new) in after {
        let old = before.get(field).cloned().unwrap_or(Value::Null);
        if excluded(field) || old == *new {
            continue;
        }
        out.insert(field.clone(), json!([value(&old), value(new)]));
    }
    out
}

// ── Gravar ──────────────────────────────────────────────────────────────────

/// Uma linha do historico (`ptahRecordHistory`): so quando a tabela grava historico. Uma falha so
/// vai ao log.
pub(crate) async fn write(table: &str, id: &Value, event: &str, changes: Map<String, Value>, request: Option<&Request>) {
    if !recorded(table).await {
        return;
    }
    if let Err(error) = insert(table, id, event, changes, request).await {
        tracing::warn!(table, id = %scalar_text(id), event, %error, "Ptah RecordsHistory: history row not written");
    }
}

async fn insert(table: &str, id: &Value, event: &str, mut changes: Map<String, Value>, request: Option<&Request>) -> laravel::Result<()> {
    let (user, company) = match request {
        Some(request) => (crate::permission::service::user_of(request).await?, crate::company::current(request).await?),
        None => (None, None),
    };
    if let Some(by) = request.and_then(|request| crate::impersonation::inside(request, user)) {
        changes.insert(crate::impersonation::HISTORY_KEY.into(), json!([by.id, by.name]));
    }
    let values = Values::new()
        .set("subject_type", table.to_owned())
        .set("subject_id", scalar_text(id))
        .set("event", event.to_owned())
        .set("changes", if changes.is_empty() { db::Value::Json(None) } else { db::Value::json(Value::Object(changes)) })
        .set("user_id", db::Value::BigInteger(user))
        // Um guard so no Laravel for Rust (o `web` do PHP): dois guards repetiriam ids.
        .set("user_guard", if user.is_some() { db::Value::Text(Some("web".into())) } else { db::Value::Text(None) })
        .set("company_id", db::Value::BigInteger(company.filter(|c| *c > 0)))
        .set("created_at", crate::dialect::now());
    db::table(TABLE).insert(values).await?;
    Ok(())
}

/// Criado: os campos gravados (o `getAttributes()` do model recem-criado).
pub(crate) async fn created(table: &str, id: &Value, after: &Map<String, Value>, request: Option<&Request>) {
    write(table, id, "created", without_hidden(table, diff(&Map::new(), after)), request).await;
}

/// Sem as colunas escondidas da tabela (`Screen::hidden`, o `$hidden` do model).
fn without_hidden(table: &str, mut changes: Map<String, Value>) -> Map<String, Value> {
    for field in crate::screens::hidden_columns(table) {
        changes.remove(&field);
    }
    changes
}

/// Editado: so com alguma mudanca que entra no historico.
pub(crate) async fn updated(table: &str, id: &Value, before: &Map<String, Value>, after: &Map<String, Value>, request: Option<&Request>) {
    let changes = without_hidden(table, diff(before, after));
    if !changes.is_empty() {
        write(table, id, "updated", changes, request).await;
    }
}

/// Excluido (lixeira ou definitivo) e restaurado: sem campos.
pub(crate) async fn event(table: &str, id: &Value, event: &str, request: Option<&Request>) {
    write(table, id, event, Map::new(), request).await;
}

/// A linha inteira (todas as colunas) pelo id, para o antes/depois. None sem historico na tabela.
pub(crate) async fn snapshot(table: &str, id_type: &str, id: &Value) -> Option<Map<String, Value>> {
    if !recorded(table).await {
        return None;
    }
    let key = crate::filters::bind(id_type, &scalar_text(id))?;
    db::table(table).filter(col("id").eq(key)).first::<JsonRow>().await.ok().flatten().map(|JsonRow(row)| row)
}

/// `ptah::record_history`: uma gravacao do app fora do motor do ptah (um handler, um job) entra no
/// historico como as do motor. `event`: created, updated, deleted ou restored; `before`/`after`: a
/// linha antes e depois (o que nao mudou, e o que nunca entra, fica de fora). Sem `Screen::history()`
/// na tabela, ou sem a tabela do historico, nada acontece.
pub async fn record_history(request: Option<&Request>, table: &str, id: impl Into<Value>, event: &str, before: Option<&Map<String, Value>>, after: Option<&Map<String, Value>>) {
    let id = id.into();
    let empty = Map::new();
    match event {
        "created" => created(table, &id, after.unwrap_or(&empty), request).await,
        "updated" => updated(table, &id, before.unwrap_or(&empty), after.unwrap_or(&empty), request).await,
        other => self::event(table, &id, other, request).await,
    }
}

// ── Ler (HasCrudHistory + RecordsApiController::history) ────────────────────

impl Runtime {
    /// `historyEnabled`: `history.enabled` nao desligou, a tabela grava historico, a tabela existe e
    /// o gate `permissions.history` (se houver) deixa.
    pub(crate) async fn history_enabled(&self) -> bool {
        if self.cfg.key("history").and_then(|h| h.get("enabled")) == Some(&Value::Bool(false)) {
            return false;
        }
        recorded(&self.cfg.table).await && self.ability(&self.cfg.permission_gate("history").unwrap_or_default())
    }
}

/// `historyValue`: vazio vira `—`; a opcao do select vira o rotulo; booleano vira Sim/Nao.
pub(crate) fn display(v: &Value, c: &Col) -> String {
    if crate::links::is(c) {
        let text = crate::links::text(v);
        return if text.is_empty() { "—".to_owned() } else { text };
    }
    if crate::repeater::is(c) {
        let text = crate::repeater::text(c, v);
        return if text.is_empty() { "—".to_owned() } else { text };
    }
    if v.is_null() || v.as_str() == Some("") {
        return "—".to_owned();
    }
    if let Some(options) = &c.options {
        let text = scalar_text(v);
        if let Some((label, _)) = options.iter().find(|(_, value)| *value == text) {
            return label.clone();
        }
    }
    if c.kind == "boolean" {
        let yes = matches!(v, Value::Bool(true)) || v.as_i64() == Some(1) || matches!(v.as_str(), Some("1" | "true"));
        return t(if yes { "bool_yes" } else { "bool_no" }).to_owned();
    }
    match v {
        Value::String(s) if c.kind == "richtext" => crate::rich_text::text(s),
        Value::String(s) => s.clone(),
        Value::Number(_) | Value::Bool(_) => crate::render::php_string(v),
        other => other.to_string(),
    }
}

/// As colunas desta tela (sem acoes, sem as negadas a esta pessoa): o que o historico pode listar.
fn shown_columns(cfg: &ScreenConfig) -> Vec<&Col> {
    cfg.cols.iter().filter(|c| !c.field.is_empty() && c.kind != "action" && !cfg.denied.contains(&c.field) && !cfg.is_hidden(&c.field)).collect()
}

/// "guard:id" => nome: a tabela `users` (`name`, senao `email`, senao `#id`).
pub(crate) async fn user_names(ids: &[i64]) -> std::collections::HashMap<i64, String> {
    let mut out = std::collections::HashMap::new();
    if ids.is_empty() || !Catalog::with("", Vec::new()).has_table("users").await.unwrap_or(false) {
        return out;
    }
    let mut catalog = Catalog::with("", Vec::new());
    let has_name = catalog.has_column("users", "name").await.unwrap_or(false);
    let has_email = catalog.has_column("users", "email").await.unwrap_or(false);
    let mut select = vec!["id"];
    if has_name {
        select.push("name");
    }
    if has_email {
        select.push("email");
    }
    let rows = db::table("users").select(select).filter(col("id").is_in(ids.iter().map(|id| db::Value::BigInteger(Some(*id))).collect::<Vec<_>>())).get::<JsonRow>().await.unwrap_or_default();
    for JsonRow(row) in rows {
        let Some(id) = row.get("id").and_then(Value::as_i64) else { continue };
        let name = row.get("name").map(scalar_text).filter(|s| !s.is_empty()).or_else(|| row.get("email").map(scalar_text).filter(|s| !s.is_empty())).unwrap_or_else(|| format!("#{id}"));
        out.insert(id, name);
    }
    out
}

/// Quem mudou um destes campos por ultimo, e quando (a pergunta de duas pessoas no mesmo registro).
pub(crate) async fn last_editor(table: &str, id: &str, fields: &[&str]) -> laravel::Result<Option<(i64, Value)>> {
    let entries = db::table(TABLE)
        .filter(col("subject_type").eq(table.to_owned()) & col("subject_id").eq(id.to_owned()))
        .order_by(col("id").desc())
        .limit(10)
        .get::<JsonRow>()
        .await?;
    Ok(entries.into_iter().find_map(|JsonRow(h)| {
        let changes = match h.get("changes") {
            Some(Value::Object(map)) => map.clone(),
            Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_default(),
            _ => Map::new(),
        };
        let user = h.get("user_id").and_then(Value::as_i64)?;
        fields.iter().any(|f| changes.contains_key(*f)).then(|| (user, h.get("created_at").cloned().unwrap_or(Value::Null)))
    }))
}

/// As entradas do historico de um registro ja relido pelo escopo da tela, como o modal mostra.
pub(crate) async fn items(cfg: &ScreenConfig, id: &str) -> laravel::Result<Vec<Value>> {
    let entries = db::table(TABLE)
        .filter(col("subject_type").eq(cfg.table.clone()) & col("subject_id").eq(id.to_owned()))
        .order_by(col("id").desc())
        .limit(LIMIT)
        .get::<JsonRow>()
        .await?;
    let cols = shown_columns(cfg);
    let ids: Vec<i64> = entries.iter().filter_map(|JsonRow(r)| r.get("user_id").and_then(Value::as_i64)).collect();
    let names = user_names(&ids).await;
    let lang = crate::lang::current();
    Ok(entries
        .into_iter()
        .map(|JsonRow(h)| {
            let mut changes = Vec::new();
            let mut hidden = 0;
            let stored = match h.get("changes") {
                Some(Value::Object(map)) => map.clone(),
                Some(Value::String(text)) => serde_json::from_str::<Map<String, Value>>(text).unwrap_or_default(),
                _ => Map::new(),
            };
            for (field, pair) in stored.iter().filter(|(field, _)| *field != crate::impersonation::HISTORY_KEY) {
                let Some(c) = cols.iter().find(|c| c.field == *field) else {
                    hidden += 1;
                    continue;
                };
                let (old, new) = match pair {
                    Value::Array(list) => (list.first().cloned().unwrap_or(Value::Null), list.get(1).cloned().unwrap_or(Value::Null)),
                    other => (other.clone(), Value::Null),
                };
                changes.push(json!({ "label": c.label, "old": display(&old, c), "new": display(&new, c) }));
            }
            let when = h.get("created_at").and_then(Value::as_str).and_then(crate::php::parse_datetime).map(|dt| crate::php::date_format(dt, "d/m/Y H:i", lang)).unwrap_or_default();
            let who = match h.get("user_id").and_then(Value::as_i64) {
                Some(user) => names.get(&user).cloned().unwrap_or_else(|| format!("#{user}")),
                None => t("history_system").to_owned(),
            } + &crate::impersonation::by_whom(&stored);
            json!({ "when": when, "who": who, "event": h.get("event").map(scalar_text).unwrap_or_default(), "changes": changes, "hidden": hidden })
        })
        .collect())
}

/// `GET {screen}/{id}/history`: 403 sem o historico (ou sem a permissao), 404 fora do escopo.
pub async fn history(Params((key, id)): Params<(String, String)>, request: Request) -> laravel::Result<impl IntoResponse> {
    let crud = Runtime::new(&key, &request, false).await?;
    if !crud.history_enabled().await {
        return Err(laravel::abort_with(403, t("crud_permission_denied")));
    }
    if crate::details::row_id(&Value::String(id.clone())).is_none() || crud.scoped_find(&id, false).await?.is_none() {
        laravel::abort!(404);
    }
    Ok(Json(json!({ "data": items(&crud.cfg, &id).await? })))
}

// ── O instalador (ptah:history:install) ─────────────────────────────────────

/// A migration que o `ptah:history:install` escreve no app (o stub `migration.record-history` do PHP).
pub(crate) const MIGRATION: &str = r#"use laravel::db::Transaction;

// O historico de alteracoes dos registros das telas com `Screen::history()` (o
// `RecordsHistory` do ptah PHP). Escrita por `ptah:history:install`. So cria se faltar (um
// banco do ptah PHP ja a tem: o mesmo esquema). Migrations so para frente: sem down().
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_record_history").await? {
        return Ok(());
    }

    tx.schema()
        .create("ptah_record_history", |table| {
            table.id();
            table.string("subject_type").length(191);
            table.string("subject_id").length(64);
            table.string("event").length(20);
            table.json("changes").nullable();
            table.big_integer("user_id").nullable();
            table.string("user_guard").length(40).nullable();
            table.big_integer("company_id").nullable();
            table.timestamp("created_at").nullable();
            table.index(["subject_type", "subject_id", "id"]).name("ptah_record_history_subject_idx");
        })
        .await
}
"#;

/// A migration para o banco do app: no MySQL as mudancas sao um texto (ver `dialect::ordered_json`).
pub(crate) fn migration() -> String {
    if crate::dialect::mysql() { MIGRATION.replace("table.json(", "table.long_text(") } else { MIGRATION.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn so_o_que_mudou_e_pode_entrar() {
        // RecordsHistoryTest: it_records_created_updated_deleted_and_restored / hidden_and_timestamps_are_never_recorded
        let before = map(json!({"id": 1, "name": "A", "price": "10.00", "password": "x", "updated_at": "t1", "notes": null}));
        let after = map(json!({"id": 1, "name": "B", "price": "10.00", "password": "y", "updated_at": "t2", "notes": "oi"}));
        let d = diff(&before, &after);
        assert_eq!(Value::Object(d), json!({"name": ["A", "B"], "notes": [null, "oi"]}));
        let created = diff(&Map::new(), &map(json!({"id": 9, "name": "N", "created_by": 1, "remember_token": "z"})));
        assert_eq!(Value::Object(created), json!({"name": [null, "N"]}));
    }

    #[test]
    fn valor_longo_cortado() {
        // it_truncates_long_values
        let long = "x".repeat(600);
        let d = diff(&Map::new(), &map(json!({"body": long, "tags": ["a", "b"]})));
        let body = d["body"][1].as_str().unwrap();
        assert_eq!(body.chars().count(), 501);
        assert!(body.ends_with('…'));
        assert_eq!(d["tags"][1], json!("[\"a\",\"b\"]"));
    }

    #[test]
    fn valor_de_exibicao() {
        // HasCrudHistory::historyValue
        let screen = crate::screens::Screen::new("t", "t");
        let columns = vec![("status".to_owned(), "character varying".to_owned(), "YES".to_owned()), ("active".to_owned(), "boolean".to_owned(), "YES".to_owned())];
        let cfg = crate::config::build(&screen, &columns, json!({"cols": [
            {"colsNomeFisico": "status", "colsTipo": "select", "colsSelect": {"Aberto": "open"}},
            {"colsNomeFisico": "active", "colsTipo": "boolean"},
        ]}));
        assert_eq!(display(&json!("open"), &cfg.cols[0]), "Aberto");
        assert_eq!(display(&json!("other"), &cfg.cols[0]), "other");
        assert_eq!(display(&Value::Null, &cfg.cols[0]), "—");
        assert_eq!(display(&json!(""), &cfg.cols[0]), "—");
        assert_eq!(display(&json!(true), &cfg.cols[1]), "Sim");
        assert_eq!(display(&json!(0), &cfg.cols[1]), "Não");
    }

    #[test]
    fn migration_do_stub() {
        assert!(MIGRATION.contains("table.index([\"subject_type\", \"subject_id\", \"id\"]).name(\"ptah_record_history_subject_idx\")"));
        assert!(MIGRATION.contains("table.json(\"changes\").nullable()"));
        assert!(MIGRATION.contains("has_table(\"ptah_record_history\")"));
    }
}
