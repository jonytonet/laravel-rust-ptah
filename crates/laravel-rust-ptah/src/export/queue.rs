//! A exportacao em fila ("grande volume", HasCrudExport::queueExport + GenerateCrudExportJob +
//! ExportsPanel + ShellExtrasApiController + ExportController::file + ExportPruneCommand do PHP):
//!
//! - `exportConfig.asyncExport {enabled, excel, pdf}` (excel ligado por padrao com `enabled`, pdf
//!   so com `pdf: true`) + `exportConfig.asyncThreshold`: acima do limiar, o `POST export` de
//!   toda a listagem (nao a selecao) vai para a fila sozinho, com uma fila de verdade (a conexao
//!   padrao nao e `sync`) e a tabela `ptah_exports` migrada. O motor resolve os ids filtrados e
//!   ordenados na hora do pedido (ate `PTAH_EXPORT_ASYNC_MAX_ROWS`, 0 = sem teto) e grava o
//!   pedido; o job so gera o arquivo a partir deles (os mesmos escritores do Excel e do PDF).
//! - o arquivo vai para `PTAH_EXPORT_DISK` (local) em `PTAH_EXPORT_PATH` (ptah-exports), fica
//!   `PTAH_EXPORT_TTL_HOURS` (48) e e baixado em `/ptah/export/file/{id}` (so o dono, gate da tela
//!   relido, 404 antes de pronto, 410 vencido).
//! - o painel (`GET /ptah/api/exports`, `DELETE /ptah/api/exports/{id}`): as exportacoes de quem
//!   esta logado, 10 por pagina, as mais novas primeiro, `poll_ms` enquanto alguma nao terminou.
//! - `ptah:export-prune` (agendado de hora em hora pelo provider): apaga os vencidos e os
//!   pedidos que nunca terminaram mais velhos que o TTL, arquivo e linha.

use laravel::console::{Console, command};
use laravel::db::{self, Values, col};
use laravel::prelude::*;
use laravel::queue::{Queueable, job};
use laravel::storage;
use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::config::{ScreenConfig, scalar_text};
use crate::lang::t;
use crate::row::JsonRow;
use crate::runtime::Runtime;
use crate::{php, render, settings};

const TABLE: &str = "ptah_exports";
/// O painel recarrega a cada 5s enquanto algo esta na fila (`wire:poll.5s`).
const POLL_MS: u64 = 5000;
const PER_PAGE: u64 = 10;

/// Este formato pode ir para a fila (`asyncFormatAllowed`): `asyncExport.enabled`, depois por
/// formato: `excel` ligado por padrao, `pdf` desligado.
pub(crate) fn format_allowed(cfg: &ScreenConfig, format: &str) -> bool {
    let Some(async_cfg) = cfg.key("exportConfig").and_then(|e| e.get("asyncExport")).filter(|a| a.is_object()) else { return false };
    if !async_cfg.get("enabled").is_some_and(render::php_truthy) {
        return false;
    }
    match format {
        "excel" => async_cfg.get("excel") != Some(&Value::Bool(false)),
        "pdf" => async_cfg.get("pdf").is_some_and(render::php_truthy),
        _ => false,
    }
}

/// Ha uma fila de verdade (`hasRealExportQueue`): a conexao padrao nao roda na hora e a tabela
/// existe. `discard` tambem nao conta (o pedido ficaria na fila para sempre).
pub(crate) async fn real_queue() -> laravel::Result<bool> {
    let default = laravel::config().section::<laravel::config::queue::Queue>().default.clone();
    if matches!(default.as_str(), "sync" | "discard") {
        return Ok(false);
    }
    Catalog::with("", Vec::new()).has_table(TABLE).await
}

/// O id inteiro do usuario (a coluna `user_id` e bigint, como no PHP).
fn owner_id(user: Option<&Value>) -> Option<i64> {
    match user? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// `asyncThreshold`: o `POST export` de toda a listagem passou do limiar? Entao grava o pedido,
/// despacha o job e responde o toast. None: segue na hora.
pub(crate) async fn maybe_queue(crud: &mut Runtime, format: &str, request: &Request) -> laravel::Result<Option<Response>> {
    let threshold = crud.cfg.key("exportConfig").and_then(|e| e.get("asyncThreshold")).map_or(0, |v| php::float_of(v) as i64);
    if threshold <= 0 || !format_allowed(&crud.cfg, format) {
        return Ok(None);
    }
    let Some(user) = owner_id(crud.user.as_ref()) else { return Ok(None) };
    if !real_queue().await? || crud.listing_count().await? <= threshold as u64 {
        return Ok(None);
    }
    let cap = settings::current().export_async_max_rows;
    let (ids, _) = crud.listing_ids(if cap == 0 { i64::MAX as u64 - 1 } else { cap }).await?;
    let payload = json!({
        "version": 1,
        "userId": user,
        "guard": null,
        "screen": crud.screen.key,
        "ids": ids,
        "columns": crud.export_columns().iter().map(|c| c.field.clone()).collect::<Vec<_>>(),
        "order": crud.sort,
        "direction": crud.direction,
        "format": format,
        "orientation": crud.cfg.key("exportConfig").and_then(|e| e.get("orientation")).cloned().unwrap_or(Value::Null),
        "trashed": crud.trashed,
    });
    let id = db::table(TABLE)
        .insert_get_id(
            Values::new()
                .set("user_id", user)
                .set("company_id", db::Value::BigInteger(crud.company))
                .set("model", crud.screen.key.clone())
                .set("route", request.path().trim_start_matches('/').to_owned())
                .set("format", format.to_owned())
                .set("status", "queued")
                .set("payload", db::Value::json(&payload))
                .set("created_at", db::raw!("CURRENT_TIMESTAMP"))
                .set("updated_at", db::raw!("CURRENT_TIMESTAMP")),
            "id",
        )
        .await?;
    GenerateCrudExport { export_id: id }.dispatch().await?;
    Ok(Some(Json(json!({ "ok": true, "url": null, "messages": [{ "text": t("export_queued_toast"), "level": "success" }] })).into_response()))
}

// ── O job ───────────────────────────────────────────────────────────────────

/// Gera o arquivo de um pedido da `ptah_exports` (GenerateCrudExportJob).
#[derive(Queueable)]
pub struct GenerateCrudExport {
    pub export_id: i64,
}

#[job(name = "ptah.export", tries = 2, backoff = 30.seconds(), timeout = 10.minutes())]
impl GenerateCrudExport {
    async fn handle(self) -> laravel::Result<()> {
        generate(self.export_id).await
    }

    /// Esgotou as tentativas: o painel mostra o erro.
    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        tracing::error!(export = self.export_id, %error, "ptah: a exportacao em fila falhou");
        mark_failed(self.export_id, &failure_text(error, laravel::config().app.debug)).await
    }
}

/// O erro que o dono do export ve no painel: um erro do banco (SQL, valores) so em debug; fora
/// dele, a frase generica (o `GenerateCrudExportJob::failed` do PHP 1.67.3).
fn failure_text(error: &laravel::Error, debug: bool) -> String {
    if crate::write::is_db_error(error) && !debug { crate::lang::t("export_error_generic").to_owned() } else { error.to_string() }
}

async fn mark_failed(id: i64, message: &str) -> laravel::Result<()> {
    db::table(TABLE)
        .filter(col("id").eq(id))
        .update(Values::new().set("status", "failed").set("error", message.to_owned()).set("updated_at", db::raw!("CURRENT_TIMESTAMP")))
        .await?;
    Ok(())
}

/// Um instante do banco (`timestamp` sem fuso, gravado em UTC) ja passou.
fn is_past(value: Option<&Value>) -> bool {
    is_past_at(value, laravel::now().timestamp())
}

fn is_past_at(value: Option<&Value>, now: laravel::time::Timestamp) -> bool {
    let Some(text) = value.and_then(Value::as_str) else { return false };
    let stamp = if text.ends_with('Z') || text.contains('+') { text.to_owned() } else { format!("{text}Z") };
    stamp.parse::<laravel::time::Timestamp>().is_ok_and(|at| at < now)
}

async fn generate(id: i64) -> laravel::Result<()> {
    let Some(JsonRow(export)) = db::table(TABLE).filter(col("id").eq(id)).first::<JsonRow>().await? else { return Ok(()) };
    if is_past(export.get("expires_at")) {
        return Ok(());
    }
    let payload = export.get("payload").cloned().unwrap_or(Value::Null);
    let key = payload["screen"].as_str().unwrap_or_default().to_owned();
    let format = if payload["format"] == json!("pdf") { "pdf" } else { "excel" };
    // Defesa em profundidade: a tela ainda existe e ainda exporta este formato (o gate do app
    // precisa do pedido: foi conferido ao pedir e e relido no download).
    // A empresa do pedido (o escopo e as colunas que o dono le nela): `ptah_exports.company_id`.
    let company = export.get("company_id").and_then(Value::as_i64);
    let Some(mut crud) = Runtime::for_owner(&key, payload.get("userId").cloned().filter(|u| !u.is_null()), company).await? else {
        return mark_failed(id, &crate::lang::tr("export_failed_screen", &[("screen", &key)])).await;
    };
    if !crud.export_on() || !format_allowed(&crud.cfg, format) {
        return mark_failed(id, &crate::lang::tr("export_failed_disabled", &[("screen", &key)])).await;
    }
    crud.trashed = payload["trashed"] == json!(true) && crud.cfg.allows("restore");
    db::table(TABLE).filter(col("id").eq(id)).update(Values::new().set("status", "processing").set("updated_at", db::raw!("CURRENT_TIMESTAMP"))).await?;

    let Some((extension, bytes, rows)) = super::build_file(&mut crud, &payload).await? else {
        return mark_failed(id, crate::lang::t("export_failed_no_columns")).await;
    };
    let settings = settings::current();
    let base = settings.export_path.trim_matches('/').to_owned();
    let mut random = [0u8; 4];
    getrandom::fill(&mut random).expect("gerador do sistema");
    // O id e um sufixo aleatorio no nome: dois pedidos no mesmo segundo nao dividem o arquivo.
    let name = format!(
        "{}-{id}-{}-{}.{extension}",
        super::slug(&key),
        laravel::now().strftime("%Y-%m-%d-%H%M%S"),
        random.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let path = if base.is_empty() { name } else { format!("{base}/{name}") };
    storage::disk(&settings.export_disk)?.put(&path, bytes).await?;
    let expires = laravel::now().checked_add(settings.export_ttl_hours.max(0).hours())?.timestamp();
    db::table(TABLE)
        .filter(col("id").eq(id))
        .update(
            Values::new()
                .set("status", "done")
                .set("file_disk", settings.export_disk.clone())
                .set("file_path", path)
                .set("rows", i64::try_from(rows).unwrap_or(i64::MAX))
                .set("expires_at", db::Value::Timestamp(Some(expires)))
                .set("updated_at", db::raw!("CURRENT_TIMESTAMP")),
        )
        .await?;
    Ok(())
}

// ── O painel de exportacoes ─────────────────────────────────────────────────

/// O nome da tela de um pedido (o `class_basename` do model no PHP): o titulo da config.
async fn screen_title(key: &str, cache: &mut Vec<(String, String)>) -> String {
    if let Some((_, title)) = cache.iter().find(|(k, _)| k == key) {
        return title.clone();
    }
    let title = match crate::screens::find(key) {
        Some(screen) => crate::config::load(&screen).await.ok().flatten().map_or_else(|| key.to_owned(), |cfg| cfg.title),
        None => key.to_owned(),
    };
    cache.push((key.to_owned(), title.clone()));
    title
}

/// O que o painel desenha de um pedido: nunca o payload, o caminho do arquivo ou o dono.
async fn row_json(row: &Map<String, Value>, cache: &mut Vec<(String, String)>) -> Value {
    let id = row.get("id").and_then(Value::as_i64).unwrap_or(0);
    let status = row.get("status").map(scalar_text).unwrap_or_default();
    let expired = row.get("expires_at").is_some_and(|v| !v.is_null()) && is_past(row.get("expires_at"));
    let created = row.get("created_at").and_then(Value::as_str).and_then(php::parse_datetime);
    json!({
        "id": id,
        "model": screen_title(&row.get("model").map(scalar_text).unwrap_or_default(), cache).await,
        "format": row.get("format").map(scalar_text).unwrap_or_default(),
        "status": status,
        "error": if status == "failed" { row.get("error").map(scalar_text).filter(|e| !e.is_empty()) } else { None },
        "rows": row.get("rows").cloned().unwrap_or(Value::Null),
        "created_at": created.map(|dt| format!("{}+00:00", dt.strftime("%Y-%m-%dT%H:%M:%S"))),
        "created_at_display": created.map(|dt| php::date_format(dt, "d/m/Y H:i:s", crate::lang::current())),
        "expired": expired,
        "download_url": (status == "done" && !expired).then(|| format!("/ptah/export/file/{id}")),
    })
}

async fn panel(user: Option<i64>, page: u64) -> laravel::Result<Value> {
    let Some(user) = user else {
        // Visitante nao e dono de nada.
        return Ok(json!({ "data": [], "meta": { "current_page": 1, "last_page": 1, "per_page": PER_PAGE, "total": 0 }, "has_pending": false, "poll_ms": null }));
    };
    let mine = || db::table(TABLE).filter(col("user_id").eq(user));
    let total = mine().count().await?;
    let last = total.div_ceil(PER_PAGE).max(1);
    // Uma pagina depois da ultima (a ultima linha dela acabou de sair) mostra a ultima.
    let page = page.clamp(1, last);
    let rows = mine().order_by(col("created_at").desc()).order_by(col("id").desc()).for_page(page, PER_PAGE).get::<JsonRow>().await?;
    let pending = mine().filter(col("status").is_in(["queued", "processing"])).exists().await?;
    let mut cache = Vec::new();
    let mut data = Vec::new();
    for JsonRow(row) in &rows {
        data.push(row_json(row, &mut cache).await);
    }
    Ok(json!({
        "data": data,
        "meta": { "current_page": page, "last_page": last, "per_page": PER_PAGE, "total": total },
        "has_pending": pending,
        "poll_ms": if pending { Some(POLL_MS) } else { None },
    }))
}

fn page_of(request: &Request) -> u64 {
    let query = crate::qs::parse(request.uri().query().unwrap_or_default());
    query.get("page").map(scalar_text).and_then(|p| p.trim().parse::<i64>().ok()).map_or(1, |p| p.max(1) as u64)
}

/// `GET /ptah/api/exports?page=`.
pub async fn list(request: Request) -> laravel::Result<Json<Value>> {
    let user = owner_id(crate::shell::user_id(&request).await?.as_ref());
    if !Catalog::with("", Vec::new()).has_table(TABLE).await? {
        return Ok(Json(panel(None, 1).await?));
    }
    Ok(Json(panel(user, page_of(&request)).await?))
}

/// Um pedido do usuario logado (`ownedByMe`), ou None.
async fn owned(id: &str, user: Option<i64>) -> laravel::Result<Option<Map<String, Value>>> {
    let (Some(user), Ok(id)) = (user, id.parse::<i64>()) else { return Ok(None) };
    if !Catalog::with("", Vec::new()).has_table(TABLE).await? {
        return Ok(None);
    }
    Ok(db::table(TABLE).filter(col("id").eq(id) & col("user_id").eq(user)).first::<JsonRow>().await?.map(|JsonRow(r)| r))
}

/// Apaga o arquivo (se houver) e a linha.
async fn forget(row: &Map<String, Value>) -> laravel::Result<bool> {
    let disk = row.get("file_disk").map(scalar_text).unwrap_or_default();
    let path = row.get("file_path").map(scalar_text).unwrap_or_default();
    let mut removed = false;
    if !disk.is_empty() && !path.is_empty() {
        if let Ok(d) = storage::disk(&disk) {
            removed = d.delete(&path).await.is_ok();
        }
    }
    let id = row.get("id").and_then(Value::as_i64).unwrap_or(0);
    db::table(TABLE).filter(col("id").eq(id)).delete().await?;
    Ok(removed)
}

/// `DELETE /ptah/api/exports/{id}`: so um pedido do proprio usuario (senao 404); responde a pagina.
pub async fn remove(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let user = owner_id(crate::shell::user_id(&request).await?.as_ref());
    if !id.bytes().all(|b| b.is_ascii_digit()) {
        laravel::abort!(404);
    }
    let Some(row) = owned(&id, user).await? else { laravel::abort!(404) };
    forget(&row).await?;
    let mut answer = panel(user, page_of(&request)).await?;
    answer["ok"] = json!(true);
    Ok(Json(answer).into_response())
}

/// `GET /ptah/export/file/{id}`: o arquivo pronto, so para o dono, com o gate da tela relido.
pub async fn file(Params(id): Params<String>, request: Request) -> laravel::Result<Response> {
    let user = owner_id(crate::shell::user_id(&request).await?.as_ref());
    if !id.bytes().all(|b| b.is_ascii_digit()) {
        laravel::abort!(404);
    }
    let Ok(numeric) = id.parse::<i64>() else { laravel::abort!(404) };
    if !Catalog::with("", Vec::new()).has_table(TABLE).await? {
        laravel::abort!(404);
    }
    let Some(JsonRow(row)) = db::table(TABLE).filter(col("id").eq(numeric)).first::<JsonRow>().await? else { laravel::abort!(404) };
    if user.is_none() || row.get("user_id").and_then(Value::as_i64) != user {
        laravel::abort!(403);
    }
    // A autorizacao nao fica congelada: a tela e o gate dela sao relidos agora.
    let key = row.get("model").map(scalar_text).unwrap_or_default();
    let crud = Runtime::new(&key, &request, false).await?;
    if !crud.export_on() {
        laravel::abort!(403);
    }
    if row.get("status").map(scalar_text).as_deref() != Some("done") {
        laravel::abort!(404);
    }
    if is_past(row.get("expires_at")) {
        laravel::abort!(410);
    }
    let disk = row.get("file_disk").map(scalar_text).unwrap_or_default();
    let path = row.get("file_path").map(scalar_text).unwrap_or_default();
    if disk.is_empty() || path.is_empty() {
        laravel::abort!(404);
    }
    let disk = storage::disk(&disk)?;
    if !disk.exists(&path).await? {
        laravel::abort!(404);
    }
    Ok(disk.download(&path)?.into_response())
}

// ── ptah:export-prune ───────────────────────────────────────────────────────

/// Apaga as exportacoes em fila vencidas e as que nunca terminaram (arquivo e linha).
#[command("ptah:export-prune")]
pub async fn prune(console: &mut Console) -> laravel::Result<u8> {
    if !Catalog::with("", Vec::new()).has_table(TABLE).await? {
        console.info("A tabela ptah_exports nao existe (rode o migrate): nada a apagar.");
        return Ok(0);
    }
    let ttl = settings::current().export_ttl_hours.max(0);
    let now = laravel::now();
    let cutoff = now.checked_sub(ttl.hours())?.timestamp();
    let expired = db::table(TABLE).filter(col("expires_at").is_not_null() & col("expires_at").lt(db::Value::Timestamp(Some(now.timestamp())))).get::<JsonRow>().await?;
    let orphans = db::table(TABLE)
        .filter(col("status").is_in(["queued", "processing", "failed"]) & col("created_at").lt(db::Value::Timestamp(Some(cutoff))))
        .get::<JsonRow>()
        .await?;
    let mut seen: Vec<i64> = Vec::new();
    let mut files = 0;
    for JsonRow(row) in expired.iter().chain(orphans.iter()) {
        let id = row.get("id").and_then(Value::as_i64).unwrap_or(0);
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        if forget(row).await? {
            files += 1;
        }
    }
    if seen.is_empty() {
        console.info("Nenhuma exportacao vencida para apagar.");
    } else {
        console.info(format!("{} exportacao(oes) vencida(s) apagada(s) ({files} arquivo(s) removido(s)).", seen.len()));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(export: Value) -> ScreenConfig {
        let columns = vec![("id".to_owned(), "bigint".to_owned(), "NO".to_owned())];
        crate::config::build(&crate::screens::Screen::new("orders", "orders"), &columns, json!({ "exportConfig": export }))
    }

    #[test]
    fn falha_do_export_sem_sql_fora_do_debug() {
        let db = laravel::Error::from(laravel::db::sqlx::Error::Protocol("relation \"orders\" does not exist".into()));
        assert_eq!(failure_text(&db, false), crate::lang::t("export_error_generic"));
        assert!(failure_text(&db, true).contains("orders"));
        let other = laravel::Error::from(std::io::Error::other("sem espaco"));
        assert!(failure_text(&other, false).contains("sem espaco"));
    }

    #[test]
    fn formatos_da_fila() {
        let on = cfg(json!({"enabled": true, "asyncExport": {"enabled": true}}));
        assert!(format_allowed(&on, "excel"), "excel ligado por padrao");
        assert!(!format_allowed(&on, "pdf"), "pdf so com asyncExport.pdf");
        assert!(!format_allowed(&on, "print"));
        let pdf = cfg(json!({"asyncExport": {"enabled": true, "excel": false, "pdf": true}}));
        assert!(!format_allowed(&pdf, "excel") && format_allowed(&pdf, "pdf"));
        assert!(!format_allowed(&cfg(json!({"asyncExport": {"excel": true}})), "excel"), "sem enabled, nada");
        assert!(!format_allowed(&cfg(json!({})), "excel"));
    }

    #[test]
    fn dono_e_vencimento() {
        assert_eq!(owner_id(Some(&json!(7))), Some(7));
        assert_eq!(owner_id(Some(&json!("7"))), Some(7));
        assert_eq!(owner_id(Some(&json!("abc"))), None);
        assert_eq!(owner_id(None), None);
        let now: laravel::time::Timestamp = "2026-12-02T12:00:00Z".parse().unwrap();
        assert!(is_past_at(Some(&json!("2026-12-02T11:59:59")), now), "o banco devolve sem fuso: UTC");
        assert!(!is_past_at(Some(&json!("2026-12-02T12:00:01.5")), now));
        assert!(!is_past_at(Some(&Value::Null), now));
    }
}
