//! `ptah:last-error` (o LastErrorCommand + LogErrorReader do ptah PHP): o ultimo erro do log,
//! compacto — o tipo, a mensagem, o SQL separado dela, onde aconteceu, e a requisicao.
//!
//! O log do Laravel for Rust: o canal `daily` grava `storage/logs/laravel.AAAA-MM-DD.log` (texto ou
//! JSON, `LOG_FORMAT`); o padrao de um app novo e so `stderr` — entao `--file` aceita qualquer
//! arquivo para onde o stderr do servidor foi redirecionado. Uma linha de erro do Rust nao tem
//! pilha (o handler grava `type` e `location`; um panic, o arquivo e a linha): `frames` fica
//! vazio, e o id da requisicao faz o papel do `ptahErrorId` do PHP.

use std::path::{Path, PathBuf};

use laravel::console::{Console, command};
use serde_json::{Value, json};

use super::{base_path, json_line};

/// Quanto do fim do arquivo e lido (1 MB, como o PHP).
const TAIL_BYTES: u64 = 1_048_576;

/// O `*.log` escrito por ultimo numa pasta.
pub(crate) fn latest_log_file(dir: &Path) -> Option<PathBuf> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "log"))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.into_iter().next().map(|(_, p)| p)
}

fn tail(path: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else { return String::new() };
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    if size > TAIL_BYTES {
        let _ = file.seek(SeekFrom::End(-(TAIL_BYTES as i64)));
    }
    let mut bytes = Vec::new();
    let _ = file.read_to_end(&mut bytes);
    // Sem as cores ANSI de um terminal que foi redirecionado.
    let text = String::from_utf8_lossy(&bytes).into_owned();
    strip_ansi(&text)
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for n in chars.by_ref() {
                if n.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Uma entrada de erro do log, lida (o formato de `LogErrorReader::lastError`).
pub(crate) fn last_error(text: &str, base: Option<&Path>) -> Option<Value> {
    for line in text.lines().rev() {
        let line = line.trim();
        if line.starts_with('{') {
            if let Ok(entry) = serde_json::from_str::<Value>(line)
                && entry.get("level").and_then(Value::as_str).is_some_and(|l| l.eq_ignore_ascii_case("error"))
            {
                return Some(from_json(&entry, base));
            }
            continue;
        }
        if let Some(entry) = from_text(line, base) {
            return Some(entry);
        }
    }
    None
}

/// `(Connection: x, Driver: y, SQL: ...)` no fim da mensagem: o SQL sai dela.
fn split_sql(message: &str) -> (String, Option<String>) {
    match message.find(" (Connection: ") {
        Some(at) => {
            let tail = &message[at..];
            let sql = tail.find("SQL: ").map(|s| { let sql = tail[s + 5..].trim_end(); sql.strip_suffix(')').unwrap_or(sql).to_owned() });
            (message[..at].trim().to_owned(), sql)
        }
        None => (message.trim().to_owned(), None),
    }
}

/// `src/x.rs:42:31` → (`src/x.rs`, 42).
fn location(loc: &str, base: Option<&Path>) -> (Option<String>, Option<u64>) {
    let mut parts: Vec<&str> = loc.rsplitn(3, ':').collect();
    parts.reverse();
    let (file, line) = match parts.as_slice() {
        [file, line, _col] => (file.to_string(), line.parse().ok()),
        [file, line] => (file.to_string(), line.parse().ok()),
        _ => (loc.to_owned(), None),
    };
    let file = file.replace('\\', "/");
    let file = base.map_or(file.clone(), |b| {
        let b = format!("{}/", b.display().to_string().replace('\\', "/").trim_end_matches('/'));
        file.strip_prefix(&b).map_or(file.clone(), str::to_owned)
    });
    (Some(file), line)
}

fn entry(timestamp: &str, env: &str, kind: Option<String>, message: &str, loc: Option<&str>, request: Option<String>, base: Option<&Path>) -> Value {
    let (message, sql) = split_sql(message);
    let (file, line) = loc.map_or((None, None), |l| location(l, base));
    json!({
        "timestamp": timestamp, "env": env, "level": "ERROR",
        "exception": kind, "code": null, "message": message, "sql": sql,
        "file": file, "line": line, "frames": [], "hidden_frames": 0, "error_id": request,
    })
}

/// Um campo `chave=valor` / `chave="valor com \"aspas\""` de uma linha de texto do tracing.
fn field(text: &str, key: &str) -> Option<String> {
    let needle = format!(" {key}=");
    let at = text.find(&needle)? + needle.len();
    let rest = &text[at..];
    if let Some(quoted) = rest.strip_prefix('"') {
        let mut out = String::new();
        let mut escaped = false;
        for c in quoted.chars() {
            match (escaped, c) {
                (true, _) => {
                    out.push(c);
                    escaped = false;
                }
                (false, '\\') => escaped = true,
                (false, '"') => return Some(out),
                (false, _) => out.push(c),
            }
        }
        Some(out)
    } else {
        Some(rest.split(|c: char| c.is_whitespace() || c == '}').next().unwrap_or_default().to_owned())
    }
}

fn from_text(line: &str, base: Option<&Path>) -> Option<Value> {
    let (timestamp, rest) = line.split_once(char::is_whitespace)?;
    if !(timestamp.len() >= 19 && timestamp.as_bytes()[4] == b'-' && timestamp.contains('T')) {
        return None;
    }
    let rest = rest.trim_start();
    let rest = rest.strip_prefix("ERROR")?.trim_start();
    // `request{id=... method=GET path=/x}: alvo: mensagem campos`.
    let request = rest.strip_prefix("request{id=").map(|r| r.split(|c: char| c.is_whitespace() || c == '}').next().unwrap_or_default().to_owned());
    let body = match rest.find("}: ") {
        Some(at) if rest[..at].contains('{') => &rest[at + 3..],
        _ => rest,
    };
    let body = match body.split_once(": ") {
        Some((target, msg)) if !target.contains(' ') => msg,
        _ => body,
    };
    // A mensagem vai ate o primeiro campo ` nome=`.
    let mut message_end = body.len();
    for key in [" type=", " location=", " error=", " screen=", " export=", " message="] {
        if let Some(at) = body.find(key) {
            message_end = message_end.min(at);
        }
    }
    let mut message = body[..message_end].trim().to_owned();
    if let Some(error) = field(body, "error") {
        message = format!("{message}: {error}");
    }
    let kind = field(body, "type");
    let loc = field(body, "location");
    Some(entry(timestamp, "local", kind, &message, loc.as_deref(), request, base))
}

fn from_json(e: &Value, base: Option<&Path>) -> Value {
    let s = |v: &Value| v.as_str().map(str::to_owned);
    let mut message = e.get("message").and_then(Value::as_str).unwrap_or_default().to_owned();
    if let Some(error) = e.get("fields").and_then(|f| f.get("error")).and_then(Value::as_str) {
        message = format!("{message}: {error}");
    }
    let error = e.get("error");
    entry(
        e.get("time").and_then(Value::as_str).unwrap_or_default(),
        "local",
        error.and_then(|x| x.get("type")).and_then(s),
        &message,
        error.and_then(|x| x.get("location")).and_then(Value::as_str),
        e.get("request").and_then(|r| r.get("id")).and_then(s),
        base,
    )
}

/// The last error of the log, compact: type, message, SQL and where it happened.
#[command("ptah:last-error")]
pub async fn last_error_command(
    /// The log file (default: the most recent *.log of storage/logs).
    #[arg(long)]
    file: Option<String>,
    /// How many frames of the app to show (Rust records no stack: no effect).
    #[arg(long, default_value_t = 6)]
    frames: usize,
    /// JSON output.
    #[arg(long)]
    json: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let _ = frames;
    let base = base_path();
    let file = match file {
        Some(f) => Some(if Path::new(&f).is_absolute() { PathBuf::from(f) } else { base.join(f) }),
        None => latest_log_file(&base.join("storage").join("logs")),
    };
    let Some(file) = file.filter(|f| f.is_file()) else {
        console.info("No log file found in storage/logs.");
        console.line("  (The default channel is stderr only: LOG_CHANNEL=stderr,daily keeps errors in storage/logs, or pass --file=<the file stderr goes to>.)");
        return Ok(0);
    };
    let Some(error) = last_error(&tail(&file), Some(&base)) else {
        console.info(format!("No ERROR-level entry in the tail of {}.", file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        return Ok(0);
    };
    if json {
        console.line(json_line(&error));
        return Ok(0);
    }
    let t = |k: &str| error.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut head = format!("[{}] {}", t("timestamp"), t("level"));
    if !t("exception").is_empty() {
        head.push_str(&format!("  {}", t("exception")));
    }
    console.line(head);
    console.line(t("message"));
    if !t("sql").is_empty() {
        console.line(format!("SQL: {}", t("sql")));
    }
    if !t("file").is_empty() {
        console.line(format!("at {}:{}", t("file"), error["line"].as_u64().map_or_else(|| "?".into(), |l| l.to_string())));
    }
    if !t("error_id").is_empty() {
        console.line(format!("request: {}", t("error_id")));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ultimo_erro_em_texto_e_em_json() {
        let log = "2026-12-03T01:00:00.1Z  INFO laravel::request: ok\n\
2026-12-03T01:18:35.741394Z ERROR request{id=c4c7 method=POST path=/x route=\"/x\"}: ptah::write: ptah: a gravacao falhou screen=\"tickets\" error=\"value too long (Connection: postgres, Driver: PostgreSQL, SQL: insert into \\\"tickets\\\" (\\\"title\\\") values ($1))\"\n\
2026-12-03T01:19:00.0Z  WARN x: y\n";
        let e = last_error(log, None).unwrap();
        assert_eq!(e["timestamp"], "2026-12-03T01:18:35.741394Z");
        assert_eq!(e["message"], "ptah: a gravacao falhou: value too long");
        assert_eq!(e["sql"], "insert into \"tickets\" (\"title\") values ($1)");
        assert_eq!(e["error_id"], "c4c7");
        let handler = "2026-12-03T02:00:00Z ERROR request{id=ab method=GET path=/r}: laravel::errors: No such file type=\"core::io::error::Error\" location=C:/app/src/http/r.rs:42:31";
        let e = last_error(handler, Some(Path::new("C:/app"))).unwrap();
        assert_eq!(e["exception"], "core::io::error::Error");
        assert_eq!(e["file"], "src/http/r.rs");
        assert_eq!(e["line"], 42);
        assert_eq!(e["message"], "No such file");
        let json_log = r#"{"time":"2026-11-25T15:02:58Z","level":"error","message":"the report couldn't be read","target":"laravel::errors","error":{"type":"io::Error","location":"src/a.rs:4:2"},"request":{"id":"4bf"}}"#;
        let e = last_error(json_log, None).unwrap();
        assert_eq!((e["exception"].as_str(), e["line"].as_u64(), e["error_id"].as_str()), (Some("io::Error"), Some(4), Some("4bf")));
        assert!(last_error("2026-12-03T01:00:00Z  INFO a: b", None).is_none());
        assert_eq!(strip_ansi("\u{1b}[31mERROR\u{1b}[0m x"), "ERROR x");
    }
}
