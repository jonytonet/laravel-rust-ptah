//! Os campos `image` e `file` do formulario (UploadDisk + validateImageUploads +
//! processImageUploads do ptah PHP).
//!
//! - o disco e `colsUploadDisk` quando o app o configurou (`config/filesystems`), senao `public`;
//! - o arquivo vai para `colsUploadPath`, senao `images/<tabela>` (o PHP derivava do model);
//! - tamanho maximo `colsUploadMaxSize` (KB, padrao 2048); tipos `colsUploadAllowedTypes`
//!   (`png,jpg` ou lista); num `image`, o tipo REAL (os primeiros bytes) tem de ser uma imagem
//!   e nunca SVG (script servido do disco publico);
//! - a URL da previa sai do disco; um valor absoluto (`/x.png`, `https://`, `data:`) fica como esta;
//! - trocar o arquivo apaga o anterior do disco (o PHP deixava o antigo para tras).

use laravel::http::UploadedFile;
use laravel::storage;

use crate::config::Col;
use crate::lang::tr;

pub const DEFAULT_DISK: &str = "public";

/// O disco da coluna: o configurado, se existe; `public` senao.
pub fn disk(col: &Col) -> String {
    let wanted = col.text("colsUploadDisk");
    if !wanted.is_empty() && storage::disk(&wanted).is_ok() { wanted } else { DEFAULT_DISK.to_owned() }
}

fn is_absolute(value: &str) -> bool {
    value.starts_with("http://") || value.starts_with("https://") || value.starts_with("data:") || value.starts_with('/')
}

/// A URL de um valor salvo (a previa do formulario).
pub async fn url(col: &Col, value: &str) -> String {
    if value.is_empty() || is_absolute(value) {
        return value.to_owned();
    }
    match storage::disk(&disk(col)) {
        Ok(d) => match d.url(value).await {
            Ok(url) => url,
            Err(_) => format!("/storage/{}", value.trim_start_matches('/')),
        },
        Err(_) => format!("/storage/{}", value.trim_start_matches('/')),
    }
}

/// `colsUploadAllowedTypes` como lista (`png`, `jpg`), sem ponto, minusculas.
pub fn allowed_types(col: &Col) -> Vec<String> {
    let list: Vec<String> = match col.get("colsUploadAllowedTypes") {
        Some(serde_json::Value::Array(items)) => items.iter().map(crate::config::scalar_text).collect(),
        Some(serde_json::Value::String(s)) => s.split(',').map(str::to_owned).collect(),
        _ => Vec::new(),
    };
    list.into_iter().map(|t| t.trim().trim_start_matches('.').to_ascii_lowercase()).filter(|t| !t.is_empty()).collect()
}

/// O `accept` do input (`.png,.jpg`, senao `image/*`), so num `image`.
pub fn accept(col: &Col) -> Option<String> {
    if col.kind != "image" {
        return None;
    }
    let types = allowed_types(col);
    Some(if types.is_empty() { "image/*".to_owned() } else { types.iter().map(|t| format!(".{t}")).collect::<Vec<_>>().join(",") })
}

/// O erro do arquivo enviado, ou None quando ele serve.
pub fn check(col: &Col, file: &UploadedFile) -> Option<String> {
    let max_kb = col.get("colsUploadMaxSize").map_or(2048, |v| crate::php::float_of(v) as u64).max(1);
    if file.size() > max_kb * 1024 {
        return Some(tr("image_error_size", &[("max", &max_kb.to_string())]));
    }
    if col.kind == "image" {
        let real = file.content_type().unwrap_or_default().to_ascii_lowercase();
        if !real.starts_with("image/") || real == "image/svg+xml" {
            return Some(tr("image_error_mime", &[]));
        }
    }
    let allowed = allowed_types(col);
    if !allowed.is_empty() {
        // A extensao pelo conteudo (o nome do cliente so quando o tipo nao tem assinatura).
        let ext = file.extension().or_else(|| file.client_extension()).unwrap_or_default().to_ascii_lowercase();
        let same = |a: &str| a == ext || (matches!(a, "jpg" | "jpeg") && matches!(ext.as_str(), "jpg" | "jpeg"));
        if !allowed.iter().any(|a| same(a)) {
            return Some(tr("image_error_type", &[("types", &allowed.join(", "))]));
        }
    }
    None
}

/// Onde o arquivo vai: `colsUploadPath`, senao `images/<tabela>`.
pub fn directory(col: &Col, table: &str) -> String {
    let own = col.text("colsUploadPath");
    let own = own.trim().trim_matches('/');
    if own.is_empty() || own.split('/').any(|p| p == ".." || p.is_empty()) {
        format!("images/{}", table.replace('_', "-"))
    } else {
        own.to_owned()
    }
}

/// Guarda o arquivo (nome aleatorio, extensao pelo conteudo) e devolve o caminho no disco.
pub async fn store(col: &Col, table: &str, file: &UploadedFile) -> laravel::Result<String> {
    file.store(directory(col, table)).disk(disk(col)).await
}

/// Apaga um arquivo salvo antes (um caminho do disco; uma URL absoluta nao e do ptah).
pub async fn forget(col: &Col, value: &str) {
    if value.is_empty() || is_absolute(value) || value.contains("..") {
        return;
    }
    if let Ok(d) = storage::disk(&disk(col)) {
        if let Err(error) = d.delete(value).await {
            tracing::warn!(%error, path = value, "ptah: the old file was not deleted");
        }
    }
}
