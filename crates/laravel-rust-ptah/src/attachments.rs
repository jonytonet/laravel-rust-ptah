//! Anexos por registro (F4-A): o `HasAttachments` + `Attachment` + `HasCrudAttachments` +
//! `RecordsApiController` (anexos) + `ptah:attachments:install` do PHP.
//!
//! - A tabela `ptah_attachments` (o esquema do stub do PHP), escrita no app pelo
//!   `laravel ptah:attachments:install`; liga por tabela com `Screen::attachments()`.
//! - O arquivo vai para o disco `PTAH_ATTACHMENTS_DISK` (padrao `local`, PRIVADO), em
//!   `ptah-attachments/{tabela}/{id}/` com nome aleatorio; o nome original so na hora de baixar.
//!   Nunca ha URL publica: o download passa pelo handler, que rele o registro pelo escopo da tela
//!   (empresa, travas) e acha o anexo DEBAIXO dele — um id de anexo de outro registro, empresa ou
//!   tela nunca e servido.
//! - Listar e baixar: ler a tela (+ o gate `permissions.attachments`); enviar e remover: editar.
//! - Limites: ate 10 arquivos por envio, `PTAH_ATTACHMENTS_MAX_KB` (10240) cada, as extensoes de
//!   `PTAH_ATTACHMENTS_MIMES` (as do PHP), conferidas pelo CONTEUDO (o nome do cliente so quando o
//!   tipo nao tem assinatura, como um .txt/.csv).
//! - Remover e soft delete: a linha e o arquivo ficam (retencao; um engano se desfaz no banco).

use std::sync::atomic::{AtomicBool, Ordering};

use laravel::db::{self, Values, col};
use laravel::http::UploadedFile;
use laravel::prelude::*;
use laravel::storage;
use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::config::scalar_text;
use crate::lang::{t, tr};
use crate::row::JsonRow;
use crate::runtime::Runtime;

pub const TABLE: &str = "ptah_attachments";
/// Quantos arquivos por envio (`attachmentUploads` `max:10`).
pub const MAX_FILES: usize = 10;
/// Quantos ids por pedido de contagens (uma pagina da listagem).
const MAX_COUNT_IDS: usize = 200;
/// Quantos anexos a lista mostra.
const LIST_LIMIT: u64 = 200;
/// `ptah.attachments.mimes` do PHP.
pub const DEFAULT_MIMES: &str = "pdf,jpg,jpeg,png,webp,txt,csv,xlsx,xls,doc,docx,zip";

static TABLE_SEEN: AtomicBool = AtomicBool::new(false);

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

/// O disco, o tamanho maximo (KB) e as extensoes aceitas (`config('ptah.attachments')`).
pub(crate) struct Limits {
    pub disk: String,
    pub max_kb: u64,
    pub mimes: Vec<String>,
}

pub(crate) fn limits() -> Limits {
    let settings = crate::settings::current();
    let mut mimes: Vec<String> = settings.attachments_mimes.split(',').map(|m| m.trim().trim_start_matches('.').to_ascii_lowercase()).filter(|m| !m.is_empty()).collect();
    if mimes.is_empty() {
        mimes = DEFAULT_MIMES.split(',').map(str::to_owned).collect();
    }
    Limits { disk: settings.attachments_disk.clone(), max_kb: settings.attachments_max_kb.max(1), mimes }
}

impl Runtime {
    /// `attachmentsEnabled`: `attachments.enabled` nao desligou, a tabela aceita anexos, a tabela dos
    /// anexos existe e o gate `permissions.attachments` (se houver) deixa.
    pub(crate) async fn attachments_enabled(&self) -> bool {
        if self.cfg.key("attachments").and_then(|a| a.get("enabled")) == Some(&Value::Bool(false)) {
            return false;
        }
        crate::screens::has_attachments(&self.cfg.table) && installed().await && self.ability(&self.cfg.permission_gate("attachments").unwrap_or_default())
    }

    /// `attachmentsCanWrite`: enviar e remover pedem editar.
    pub(crate) async fn attachments_can_write(&self) -> bool {
        self.perms.update && self.attachments_enabled().await
    }
}

/// `1,5 MB` / `12 KB` como o PHP (`round(.., 1)` e o `(string)` de um float: `2.0` vira `2`).
pub(crate) fn human_size(size: i64) -> String {
    if size >= 1_048_576 {
        let mb = (size as f64 / 1_048_576.0 * 10.0).round() / 10.0;
        let text = if mb.fract() == 0.0 { format!("{}", mb as i64) } else { format!("{mb}") };
        format!("{text} MB")
    } else {
        format!("{} KB", ((size as f64 / 1024.0).round() as i64).max(1))
    }
}

/// A extensao de um arquivo para a regra `mimes`: pelo conteudo; sem assinatura (texto), a do nome.
pub(crate) fn real_extension(file: &UploadedFile) -> String {
    file.extension().or_else(|| file.client_extension()).unwrap_or_default().to_ascii_lowercase()
}

/// A extensao esta na lista (`jpg` e `jpeg` sao a mesma; `txt` cobre o csv/texto sem assinatura).
pub(crate) fn extension_allowed(ext: &str, allowed: &[String]) -> bool {
    !ext.is_empty() && allowed.iter().any(|a| a == ext || (matches!(a.as_str(), "jpg" | "jpeg") && matches!(ext, "jpg" | "jpeg")))
}

fn subject(table: &str, id: &str) -> db::Builder {
    db::table(TABLE).filter(col("subject_type").eq(table.to_owned()) & col("subject_id").eq(id.to_owned()) & col("deleted_at").is_null())
}

async fn items(screen: &str, table: &str, id: &str) -> laravel::Result<Vec<Value>> {
    let rows = subject(table, id).order_by(col("id").desc()).limit(LIST_LIMIT).get::<JsonRow>().await?;
    let lang = crate::lang::current();
    Ok(rows
        .into_iter()
        .map(|JsonRow(a)| {
            let aid = a.get("id").and_then(Value::as_i64).unwrap_or(0);
            let when = a.get("created_at").and_then(Value::as_str).and_then(crate::php::parse_datetime).map(|dt| crate::php::date_format(dt, "d/m/Y H:i", lang)).unwrap_or_default();
            json!({
                "id": aid,
                "name": a.get("original_name").map(scalar_text).unwrap_or_default(),
                "size": human_size(a.get("size").and_then(Value::as_i64).unwrap_or(0)),
                "when": when,
                "mime": a.get("mime").filter(|m| !m.is_null()).map(scalar_text),
                // Relativo: o cliente abre como link na mesma origem.
                "url": format!("/ptah/api/crud/{}/{id}/attachments/{aid}/download", url_segment(screen)),
            })
        })
        .collect())
}

/// O segmento da chave da tela na URL (`rawurlencode`): letras, numeros e `._-` passam.
fn url_segment(key: &str) -> String {
    key.bytes().map(|b| if b.is_ascii_alphanumeric() || b"._-~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

async fn count(table: &str, id: &str) -> laravel::Result<u64> {
    Ok(subject(table, id).count().await?)
}

async fn payload(screen: &str, table: &str, id: &str) -> laravel::Result<Map<String, Value>> {
    let mut out = Map::new();
    out.insert("data".into(), Value::Array(items(screen, table, id).await?));
    out.insert("count".into(), json!(count(table, id).await?));
    Ok(out)
}

/// O motor com o registro aberto, ou a recusa: 403 sem anexos (ou, para mudar, sem editar), 404 com
/// o registro fora do alcance da tela.
async fn open(key: &str, id: &str, request: &Request, write: bool) -> laravel::Result<Runtime> {
    let crud = Runtime::new(key, request, false).await?;
    if !crud.attachments_enabled().await || (write && !crud.attachments_can_write().await) {
        return Err(laravel::abort_with(403, t("crud_permission_denied")));
    }
    if crate::details::row_id(&Value::String(id.to_owned())).is_none() || crud.scoped_find(id, false).await?.is_none() {
        laravel::abort!(404);
    }
    Ok(crud)
}

/// `GET {screen}/{id}/attachments`.
pub async fn index(Params((key, id)): Params<(String, String)>, request: Request) -> laravel::Result<impl IntoResponse> {
    let crud = open(&key, &id, &request, false).await?;
    Ok(Json(Value::Object(payload(&key, &crud.cfg.table, &id).await?)))
}

/// O corpo multipart do envio: `files[]`.
#[laravel::input]
#[validate(authenticated)]
pub struct Upload {
    #[serde(default)]
    files: Vec<UploadedFile>,
}

fn refused(errors: Map<String, Value>) -> Response {
    let message = errors.values().next().and_then(|v| v.get(0)).map(scalar_text).unwrap_or_default();
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "message": message, "errors": errors }))).into_response()
}

/// Os erros do envio (`attachmentUploads` required|array|max:10, cada um file|max|mimes), nas chaves
/// do pedido (`files`, `files.N`).
pub(crate) fn upload_errors(files: &[UploadedFile], limits: &Limits) -> Map<String, Value> {
    let mut errors = Map::new();
    let attribute = t("attr_files");
    if files.is_empty() {
        errors.insert("files".into(), json!([tr("v_required", &[("attribute", attribute)])]));
        return errors;
    }
    if files.len() > MAX_FILES {
        errors.insert("files".into(), json!([tr("v_max_items", &[("attribute", attribute), ("n", &MAX_FILES.to_string())])]));
        return errors;
    }
    for (i, file) in files.iter().enumerate() {
        let name = file.client_name();
        let mut messages = Vec::new();
        if file.size() > limits.max_kb * 1024 {
            messages.push(tr("v_max_kb", &[("attribute", name), ("n", &limits.max_kb.to_string())]));
        }
        if !extension_allowed(&real_extension(file), &limits.mimes) {
            messages.push(tr("v_mimes", &[("attribute", name), ("values", &limits.mimes.join(", "))]));
        }
        if !messages.is_empty() {
            errors.insert(format!("files.{i}"), json!(messages));
        }
    }
    errors
}

/// `POST {screen}/{id}/attachments` (multipart `files[]`): 201 com a lista nova e o toast.
pub async fn upload(Params((key, id)): Params<(String, String)>, request: Request) -> laravel::Result<Response> {
    let crud = open(&key, &id, &request, true).await?;
    let form: Upload = request.validate().await?;
    let limits = limits();
    let errors = upload_errors(&form.files, &limits);
    if !errors.is_empty() {
        return Ok(refused(errors));
    }
    let table = crud.cfg.table.clone();
    let user = crate::permission::service::user_of(&request).await?;
    let dir = format!("ptah-attachments/{table}/{id}");
    for file in &form.files {
        let path = file.store(dir.clone()).disk(limits.disk.clone()).await?;
        let mime = file.content_type().or_else(|| file.client_content_type()).map(str::to_owned);
        let values = Values::new()
            .set("subject_type", table.clone())
            .set("subject_id", id.clone())
            .set("disk", limits.disk.clone())
            .set("path", path)
            .set("original_name", file.client_name().chars().take(255).collect::<String>())
            .set("mime", db::Value::Text(mime.map(|m| m.chars().take(150).collect::<String>().into())))
            .set("size", db::Value::BigInteger(Some(i64::try_from(file.size()).unwrap_or(i64::MAX))))
            .set("user_id", db::Value::BigInteger(user))
            .set("user_guard", db::Value::Text(user.map(|_| "web".into())))
            .set("company_id", db::Value::BigInteger(crud.company.filter(|c| *c > 0)))
            .set("created_at", db::raw!("CURRENT_TIMESTAMP"))
            .set("updated_at", db::raw!("CURRENT_TIMESTAMP"));
        db::table(TABLE).insert(values).await?;
    }
    let mut body = Map::new();
    body.insert("ok".into(), Value::Bool(true));
    body.extend(payload(&key, &table, &id).await?);
    body.insert("messages".into(), json!([{ "text": t("attachments_uploaded"), "level": "success" }]));
    Ok((StatusCode::CREATED, Json(Value::Object(body))).into_response())
}

/// O anexo, so se for do registro aberto (ele mesmo relido pelo escopo da tela).
async fn scoped(table: &str, id: &str, attachment: &str) -> laravel::Result<Option<Map<String, Value>>> {
    let Ok(aid) = attachment.parse::<i64>() else { return Ok(None) };
    Ok(subject(table, id).filter(col("id").eq(aid)).first::<JsonRow>().await?.map(|JsonRow(r)| r))
}

/// `GET {screen}/{id}/attachments/{attachment}/download`: o arquivo pelo handler, com o nome original.
pub async fn download(Params((key, id, attachment)): Params<(String, String, String)>, request: Request) -> laravel::Result<Response> {
    let crud = open(&key, &id, &request, false).await?;
    let missing = || laravel::abort_with(404, t("attachments_missing"));
    let Some(row) = scoped(&crud.cfg.table, &id, &attachment).await? else { return Err(missing()) };
    let disk = row.get("disk").map(scalar_text).unwrap_or_default();
    let path = row.get("path").map(scalar_text).unwrap_or_default();
    let Ok(storage) = storage::disk(&disk) else { return Err(missing()) };
    if path.is_empty() || !storage.exists(&path).await.unwrap_or(false) {
        return Err(missing());
    }
    let name = row.get("original_name").map(scalar_text).filter(|n| !n.is_empty()).unwrap_or_else(|| "download".into());
    Ok(storage.download(&path)?.name(name).into_response())
}

/// `DELETE {screen}/{id}/attachments/{attachment}`: soft delete (a linha e o arquivo ficam).
pub async fn destroy(Params((key, id, attachment)): Params<(String, String, String)>, request: Request) -> laravel::Result<Response> {
    let crud = open(&key, &id, &request, true).await?;
    let table = crud.cfg.table.clone();
    let Some(row) = scoped(&table, &id, &attachment).await? else { laravel::abort!(404) };
    let aid = row.get("id").and_then(Value::as_i64).unwrap_or(0);
    let gone = db::table(TABLE).filter(col("id").eq(aid) & col("deleted_at").is_null()).update(Values::new().set("deleted_at", db::raw!("CURRENT_TIMESTAMP")).set("updated_at", db::raw!("CURRENT_TIMESTAMP"))).await?;
    if gone == 0 {
        laravel::abort!(404);
    }
    let mut body = Map::new();
    body.insert("ok".into(), Value::Bool(true));
    body.extend(payload(&key, &table, &id).await?);
    body.insert("messages".into(), json!([]));
    Ok(Json(Value::Object(body)).into_response())
}

/// `GET {screen}/attachments/counts?ids[]=1&ids[]=2`: as contagens de uma pagina em poucas
/// consultas. Um id fora do alcance da tela conta 0.
pub async fn counts(Params(key): Params<String>, request: Request) -> laravel::Result<impl IntoResponse> {
    let crud = Runtime::new(&key, &request, false).await?;
    if !crud.attachments_enabled().await {
        return Err(laravel::abort_with(403, t("crud_permission_denied")));
    }
    let query = crate::qs::listify(crate::qs::parse(request.uri().query().unwrap_or_default()));
    let raw: Vec<Value> = match query.get("ids") {
        Some(Value::Array(list)) => list.clone(),
        Some(Value::Object(map)) => map.values().cloned().collect(),
        _ => Vec::new(),
    };
    let mut ids: Vec<String> = Vec::new();
    for id in raw.iter().filter_map(crate::details::row_id) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids.truncate(MAX_COUNT_IDS);
    let table = crud.cfg.table.clone();
    // Os ids que a tela alcanca (o escopo do attachmentCount), numa consulta.
    let kind = crud.cfg.column_type("id").unwrap_or("bigint").to_owned();
    let keys: Vec<db::Value<'static>> = ids.iter().filter_map(|id| crate::filters::bind(&kind, id)).collect();
    let reachable: Vec<String> = if keys.is_empty() {
        Vec::new()
    } else {
        crud.scoped_query(false)
            .select([col(format!("{table}.id")).alias("id")])
            .filter(col(format!("{table}.id")).is_in(keys))
            .get::<JsonRow>()
            .await?
            .into_iter()
            .filter_map(|JsonRow(r)| r.get("id").map(scalar_text))
            .collect()
    };
    let mut by_id: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    if !reachable.is_empty() {
        let subjects: Vec<String> = db::table(TABLE)
            .filter(col("subject_type").eq(table.clone()) & col("subject_id").is_in(reachable.clone()) & col("deleted_at").is_null())
            .pluck::<String>("subject_id")
            .await?;
        for subject in subjects {
            *by_id.entry(subject).or_default() += 1;
        }
    }
    let mut out = Map::new();
    for id in ids {
        let n = by_id.get(&id).copied().unwrap_or(0);
        out.insert(id, json!(n));
    }
    Ok(Json(json!({ "counts": out })))
}

// ── O instalador (ptah:attachments:install) ─────────────────────────────────

/// A migration que o `ptah:attachments:install` escreve no app (o stub `migration.attachments` do PHP).
pub(crate) const MIGRATION: &str = r#"use laravel::db::AnyTransaction;

// Os arquivos anexados aos registros das telas com `Screen::attachments()` (o
// `HasAttachments` do ptah PHP). Escrita por `ptah:attachments:install`. So cria se faltar (um
// banco do ptah PHP ja a tem: o mesmo esquema). Migrations so para frente: sem down().
pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    if tx.schema().has_table("ptah_attachments").await? {
        return Ok(());
    }

    tx.schema()
        .create("ptah_attachments", |table| {
            table.id();
            table.string("subject_type").length(191);
            table.string("subject_id").length(64);
            table.string("disk").length(40);
            table.string("path").length(500);
            table.string("original_name").length(255);
            table.string("mime").length(150).nullable();
            table.big_integer("size").default(0);
            table.big_integer("user_id").nullable();
            table.string("user_guard").length(40).nullable();
            table.big_integer("company_id").nullable();
            table.timestamps();
            table.soft_deletes();
            table.index(["subject_type", "subject_id"]).name("ptah_attachments_subject_idx");
        })
        .await
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tamanho_como_o_php() {
        // HasCrudAttachments::loadAttachmentItems
        assert_eq!(human_size(10), "1 KB", "nunca 0 KB");
        assert_eq!(human_size(1536), "2 KB");
        assert_eq!(human_size(1_048_576), "1 MB");
        assert_eq!(human_size(1_572_864), "1.5 MB");
        assert_eq!(human_size(10 * 1_048_576 + 1), "10 MB");
    }

    #[test]
    fn extensoes_aceitas() {
        let allowed: Vec<String> = DEFAULT_MIMES.split(',').map(str::to_owned).collect();
        assert!(extension_allowed("pdf", &allowed));
        assert!(extension_allowed("jpeg", &allowed));
        assert!(!extension_allowed("exe", &allowed));
        assert!(!extension_allowed("svg", &allowed), "svg fora da lista do PHP");
        assert!(!extension_allowed("", &allowed));
    }

    #[test]
    fn url_relativa_do_download() {
        assert_eq!(url_segment("tickets..12.0"), "tickets..12.0");
        assert_eq!(url_segment("a b"), "a%20b");
    }

    #[test]
    fn migration_do_stub() {
        assert!(MIGRATION.contains("table.index([\"subject_type\", \"subject_id\"]).name(\"ptah_attachments_subject_idx\")"));
        assert!(MIGRATION.contains("table.soft_deletes()"));
        assert!(MIGRATION.contains("table.string(\"path\").length(500)"));
    }
}
