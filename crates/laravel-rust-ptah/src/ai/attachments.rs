//! O que se pode anexar e como chega ao modelo (o `AiAttachmentService` do PHP).
//!
//! A lista e ESTREITADA pelo provedor escolhido: onde documento nao chega (xai, groq, deepseek,
//! ollama), pdf e docx nao sao oferecidos e um pdf e recusado dizendo o motivo — oferecer o que
//! some no caminho seria pior. Texto (txt, md, csv, tsv, json, log) vai embutido em qualquer
//! provedor, com o corte MARCADO. Cada turno com anexo leva um manifesto do que foi.

use super::providers::{DOCUMENT_PROVIDERS, Part};
use super::{AiConfig, tr};

pub const TEXT_EXTENSIONS: [&str; 6] = ["txt", "md", "csv", "tsv", "json", "log"];
pub const IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];

/// Um arquivo recebido (lido inteiro no pedido: o temporario some quando o pedido termina).
#[derive(Debug, Clone)]
pub struct Incoming {
    pub name: String,
    pub mime: String,
    pub data: Vec<u8>,
}

impl Incoming {
    pub fn extension(&self) -> String {
        extension(&self.name)
    }
}

pub fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

pub fn max_files(cfg: &AiConfig) -> usize {
    cfg.attach_max_files.max(1) as usize
}

pub fn max_size_kb(cfg: &AiConfig) -> u64 {
    cfg.attach_max_kb.max(1) as u64
}

fn configured(cfg: &AiConfig) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in cfg.attach_extensions.split(',') {
        let e = e.trim().trim_start_matches('.').to_ascii_lowercase();
        if !e.is_empty() && !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

pub fn takes_documents(provider: &str) -> bool {
    let p = provider.trim().to_ascii_lowercase();
    DOCUMENT_PROVIDERS.contains(&p.as_str()) || p == "fake"
}

/// `allowedExtensions($provider)`: a configuracao, menos os documentos onde nao chegam.
pub fn allowed(cfg: &AiConfig, provider: &str) -> Vec<String> {
    let documents = takes_documents(provider);
    configured(cfg).into_iter().filter(|e| IMAGE_EXTENSIONS.contains(&e.as_str()) || TEXT_EXTENSIONS.contains(&e.as_str()) || documents).collect()
}

/// `blockedExtensions($provider)`: o que a configuracao permite e este provedor nao recebe.
pub fn blocked(cfg: &AiConfig, provider: &str) -> Vec<String> {
    let allowed = allowed(cfg, provider);
    configured(cfg).into_iter().filter(|e| !allowed.contains(e)).collect()
}

/// A recusa de um arquivo (`updatedIncoming`): quantidade, tipo (pelo provedor ou pela
/// configuracao) e tamanho. `count`: os ja aceitos nesta mensagem.
pub fn refusal(cfg: &AiConfig, provider: &str, file: &Incoming, count: usize) -> Option<String> {
    let max = max_files(cfg);
    if count >= max {
        return Some(tr("ai_attach_too_many", &[("max", &max.to_string())]));
    }
    let allowed = allowed(cfg, provider);
    let ext = file.extension();
    if !allowed.is_empty() && !allowed.contains(&ext) {
        return Some(if blocked(cfg, provider).contains(&ext) {
            tr("ai_attach_provider_no_docs", &[("name", &file.name), ("provider", provider)])
        } else {
            tr("ai_attach_bad_type", &[("name", &file.name), ("allowed", &allowed.join(", "))])
        });
    }
    let kb = (file.data.len() as u64).div_ceil(1024);
    if kb > max_size_kb(cfg) {
        return Some(tr("ai_attach_too_big", &[("name", &file.name), ("max", &max_size_kb(cfg).to_string())]));
    }
    None
}

/// O texto de um arquivo de texto, com o corte marcado (`readText`): UTF-8, ou Windows-1252.
pub fn read_text(cfg: &AiConfig, data: &[u8]) -> String {
    let raw = match std::str::from_utf8(data) {
        Ok(s) => s.to_owned(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(data).0.into_owned(),
    };
    let limit = cfg.attach_max_chars.max(1000) as usize;
    if raw.chars().count() > limit {
        return format!("{}\n\n{}", raw.chars().take(limit).collect::<String>(), tr("ai_attach_truncated", &[]));
    }
    raw
}

/// `toPrismParts`: as partes extras da mensagem e as notas (o que NAO chegou), com o manifesto na
/// frente do que foi.
pub fn parts(cfg: &AiConfig, files: &[Incoming], provider: &str) -> Vec<Part> {
    let documents = takes_documents(provider);
    let mut parts = Vec::new();
    let mut notes = Vec::new();
    let mut delivered = Vec::new();
    for file in files {
        let ext = file.extension();
        let mime = file.mime.to_ascii_lowercase();
        if mime.starts_with("image/") || IMAGE_EXTENSIONS.contains(&ext.as_str()) {
            let mime = if mime.starts_with("image/") { mime } else { format!("image/{}", if ext == "jpg" { "jpeg" } else { ext.as_str() }) };
            parts.push(Part::Image { mime, data: file.data.clone() });
            delivered.push(tr("ai_attach_manifest_image", &[("name", &file.name)]));
        } else if TEXT_EXTENSIONS.contains(&ext.as_str()) || mime.starts_with("text/") {
            let text = read_text(cfg, &file.data);
            if text.trim().is_empty() {
                notes.push(tr("ai_attach_note_empty", &[("name", &file.name)]));
                continue;
            }
            parts.push(Part::Text(format!("{}\n\n{text}", tr("ai_attach_inline_header", &[("name", &file.name)]))));
            delivered.push(tr("ai_attach_manifest_text", &[("name", &file.name)]));
        } else if documents {
            let mime = if mime.is_empty() || mime == "application/octet-stream" { document_mime(&ext) } else { mime };
            parts.push(Part::Document { mime, data: file.data.clone(), name: file.name.clone() });
            delivered.push(tr("ai_attach_manifest_document", &[("name", &file.name)]));
        } else {
            notes.push(tr("ai_attach_note_unsupported", &[("name", &file.name), ("provider", provider)]));
        }
    }
    if !delivered.is_empty() {
        parts.insert(0, Part::Text(tr("ai_attach_manifest", &[("list", &delivered.join("; "))])));
    }
    parts.extend(notes.into_iter().map(Part::Text));
    parts
}

fn document_mime(ext: &str) -> String {
    match ext {
        "pdf" => "application/pdf".into(),
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(),
        _ => "application/octet-stream".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: usize) -> Incoming {
        Incoming { name: name.into(), mime: String::new(), data: vec![b'a'; size] }
    }

    #[test]
    fn lista_estreitada_pelo_provedor() {
        // AiAttachmentCapabilityTest
        let cfg = AiConfig::defaults();
        assert!(allowed(&cfg, "anthropic").contains(&"pdf".to_owned()));
        assert!(!allowed(&cfg, "xai").contains(&"pdf".to_owned()) && !allowed(&cfg, "groq").contains(&"docx".to_owned()));
        assert!(allowed(&cfg, "ollama").contains(&"png".to_owned()) && allowed(&cfg, "ollama").contains(&"csv".to_owned()));
        assert_eq!(blocked(&cfg, "deepseek"), vec!["pdf".to_owned(), "docx".to_owned()]);
        assert!(blocked(&cfg, "openai").is_empty());
        // As recusas: provedor sem documento, tipo, tamanho e quantidade.
        assert!(refusal(&cfg, "xai", &file("a.pdf", 1), 0).unwrap().contains("não recebe documentos"));
        assert!(refusal(&cfg, "openai", &file("a.exe", 1), 0).unwrap().contains("não é de um tipo aceito"));
        assert!(refusal(&cfg, "openai", &file("a.png", 8193 * 1024), 0).unwrap().contains("8192 KB"));
        assert!(refusal(&cfg, "openai", &file("a.png", 10), 4).unwrap().contains("No máximo 4"));
        assert!(refusal(&cfg, "openai", &file("a.png", 10), 3).is_none());
    }

    #[test]
    fn partes_com_manifesto_e_corte_marcado() {
        let cfg = AiConfig { attach_max_chars: 1000, ..AiConfig::defaults() };
        let files = vec![file("print.png", 3), Incoming { name: "dados.csv".into(), mime: "text/csv".into(), data: "a;b\n".repeat(400).into_bytes() }, file("doc.pdf", 5)];
        let p = parts(&cfg, &files, "xai");
        let Part::Text(manifest) = &p[0] else { panic!() };
        assert!(manifest.contains("print.png (imagem)") && manifest.contains("dados.csv (arquivo de texto"), "{manifest}");
        assert!(matches!(&p[1], Part::Image { mime, .. } if mime == "image/png"));
        let Part::Text(csv) = &p[2] else { panic!() };
        assert!(csv.contains("documento truncado"), "o corte e marcado");
        let Part::Text(note) = p.last().unwrap() else { panic!() };
        assert!(note.contains("doc.pdf") && note.contains("xai"), "o documento que nao foi vira nota");
        assert!(matches!(parts(&cfg, &[file("doc.pdf", 5)], "anthropic")[1], Part::Document { .. }));
        assert_eq!(read_text(&cfg, &[0x6f, 0xe9]), "oé", "Windows-1252 convertido");
    }
}
