//! `ptah:mcp`: o servidor MCP do ptah (o `PtahServer` do PHP, `php artisan mcp:start ptah`), por
//! stdio, com as mesmas ferramentas: ptah-map, ptah-screen, ptah-check, ptah-docs, ptah-why-empty,
//! ptah-last-error, ptah-upgrade-check, ptah-doctor e ptah-validate-config — todas so leitura.
//!
//! Como o `RunsPtahCommand` do PHP, cada ferramenta roda o comando de verdade (o proprio binario do
//! app, `<app> ptah:map ...`) e devolve o texto: uma ferramenta que reimplementasse o comando
//! derivaria da CLI; esta nao. Um exit != 0 com texto e a resposta (o `ptah:check` com uma tela
//! falhando), nao uma falha da ferramenta.
//!
//! O protocolo (JSON-RPC 2.0, uma mensagem por linha no stdin/stdout) e implementado aqui, sem
//! dependencia: `initialize` (negocia a versao), `ping`, `tools/list`, `tools/call`; as
//! notificacoes sao aceitas e ignoradas. Nada alem das respostas vai ao stdout — o log do
//! framework vai ao stderr.
//!
//! No cliente (Claude Code, o `.mcp.json` do projeto):
//! `{"mcpServers": {"ptah": {"command": "target/debug/app", "args": ["ptah:mcp"]}}}`.

use std::io::{BufRead, Write};

use laravel::console::{Console, command};
use serde_json::{Map, Value, json};

/// As versoes do protocolo que este servidor fala (a primeira e a preferida).
const PROTOCOLS: [&str; 4] = ["2025-06-18", "2025-03-26", "2024-11-05", "2025-11-25"];

pub const INSTRUCTIONS: &str = "Tools for a Laravel for Rust app built with laravel-rust-ptah (config-driven CRUD screens, stored as JSON in crud_configs). Prefer them to reading files: ptah-map for what exists, ptah-screen before editing a screen, ptah-docs for options and documentation, ptah-validate-config before saving a config you wrote, ptah-check and ptah-doctor after changes, ptah-why-empty and ptah-last-error when something does not show up or breaks. All are read-only. Screen and column permissions follow PTAH_PERMISSION_DRIVER: \"ptah\" (this package's ACL) or \"gate\" (the app's ptah::Gate); ptah-screen says which one checks a screen.";

fn prop(kind: &str, description: &str) -> Value {
    json!({ "type": kind, "description": description })
}

fn schema(props: &[(&str, Value)], required: &[&str]) -> Value {
    let properties: Map<String, Value> = props.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
    let mut s = json!({ "type": "object", "properties": properties });
    if !required.is_empty() {
        s["required"] = json!(required);
    }
    s
}

/// As ferramentas (nome, descricao, schema de entrada) — as descricoes do PHP, no vocabulario do Rust.
pub fn tools() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "ptah-map",
            "Compact map of this ptah project: every #[model] entity (table, typed fields, FK targets, relations), every configured screen (route, permission, column and filter counts), the database menu and the TODOs the generators left. Call this first in a session instead of opening models, migrations and configs.",
            schema(&[], &[]),
        ),
        (
            "ptah-screen",
            "One ptah screen summarized in ~20 lines: columns (type, label, form/required/filter/hidden, renderer, mask, relation, searchdropdown, rules, column permission), filters, row actions, styles, joins, hooks, permission and settings. Use before editing a screen instead of reading its JSON config.",
            schema(
                &[
                    ("model", prop("string", "The screen: its table (the crud_configs key in Rust), its registered key, or a PHP model name (Product).")),
                    ("route", prop("string", "Only the route-specific config for this path (optional).")),
                ],
                &["model"],
            ),
        ),
        (
            "ptah-check",
            "Smoke-test ptah screens: opens each configured screen through the engine (the listing query) and checks its config against the table (columns not in the table, NOT NULL columns the form never fills, invalid relations/sort/filter columns, unregistered masks). Read-only. Run after changing models, migrations or configs.",
            schema(
                &[
                    ("model", prop("string", "Only screens that match (table, screen key or PHP model name). Omit for all screens.")),
                    ("user_id", prop("integer", "Open as this user (screens behind permissions return 403 anonymously).")),
                    ("guard", prop("string", "Kept for parity with the PHP tool; the Rust app has one user type.")),
                ],
                &[],
            ),
        ),
        (
            "ptah-docs",
            "Ptah documentation. With `topic`: the option reference for `laravel ptah:config`, generated from the parser itself (column types, renderers, modifiers, filter/style/action/join syntax, masks). With `search`: the best-matching sections of the docs shipped with the INSTALLED laravel-rust-ptah version (e.g. \"column permission\", \"bulk action handler\"). Use instead of reading the README whole.",
            schema(
                &[
                    ("topic", prop("string", "column, filter, style, action, join or mask. Omit (and omit search) to list topics.")),
                    ("search", prop("string", "Free-text search over the docs, by section. English words match best; accents and case are ignored.")),
                    ("limit", prop("integer", "How many sections a search returns (default 3).")),
                ],
                &[],
            ),
        ),
        (
            "ptah-why-empty",
            "Explain why a ptah screen lists no rows for a user: opens the real screen as that user (saved preferences, active company) and prints the row count after each layer (soft deletes, company, search, saved filters, date ranges), marking the one that emptied it, plus the final SQL. Also reports a failing listing query, which the screen shows as empty.",
            schema(
                &[
                    ("model", prop("string", "The screen: its registered key (or the table of a screen).")),
                    ("user_id", prop("integer", "The user who sees the empty screen. Preferences and company are per user.")),
                    ("guard", prop("string", "Kept for parity with the PHP tool; no effect.")),
                    ("route", prop("string", "Kept for parity with the PHP tool; the Rust engine reads the global config.")),
                ],
                &["model"],
            ),
        ),
        (
            "ptah-last-error",
            "The last ERROR entry of the application log, compact: error type, message, the SQL separated from it, where it was raised and the request id. Reads storage/logs (LOG_CHANNEL with daily) or the file given.",
            schema(&[("frames", prop("integer", "Kept for parity with the PHP tool (Rust errors carry no stack).")), ("file", prop("string", "The log file (e.g. where the server's stderr goes)."))], &[]),
        ),
        (
            "ptah-upgrade-check",
            "After updating laravel-rust-ptah: what THIS project must do — PTAH_* keys in .env no longer read, files generated by ptah:install that are edited or from an older version, the user_preferences FK vs the app's user table, pending migrations, agent skills and IDE schemas of another version.",
            schema(&[], &[]),
        ),
        (
            "ptah-doctor",
            "Audit every saved screen config (crud_configs) for the silent failures: keys the runtime never reads (with \"did you mean\"), legacy sections (actions, filters, styles), unrenderable selects, hooks and bulk/searchdropdown handlers that never run, notification rules that reach nobody, permission collisions. Read-only — never runs --fix; tell the user to run `laravel ptah:config:doctor --fix` when it says so.",
            schema(&[], &[]),
        ),
        (
            "ptah-validate-config",
            "Check a screen config JSON BEFORE saving it — the same audit ptah:config:doctor runs on saved configs, on one config that is not saved (nothing is written). Catches keys the runtime never reads (e.g. a top-level \"actions\"/\"filters\"/\"rowStyles\", a misspelled cols* key), malformed sections and handlers that would never run. Call it on any config you wrote by hand; exit 1 in the text means errors.",
            schema(
                &[
                    ("config", prop("string", "The config as a JSON string: the bare config ({\"cols\": [...], ...}) or an export envelope ({\"model\", \"route\", \"config\"}).")),
                    ("model", prop("string", "The screen it is for (its table, or a PHP model name). Optional for an export envelope.")),
                    ("route", prop("string", "Route of a route-specific config.")),
                ],
                &["config"],
            ),
        ),
    ]
}

fn text_arg(args: &Map<String, Value>, key: &str) -> Option<String> {
    match args.get(key)? {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// O comando e os argumentos de uma chamada (o `handle` de cada Tool do PHP). Err: ferramenta
/// desconhecida ou argumento obrigatorio faltando.
pub fn command_for(tool: &str, args: &Map<String, Value>) -> Result<(String, Vec<String>), String> {
    let opt = |name: &str, key: &str| text_arg(args, key).map(|v| format!("--{name}={v}"));
    let required = |key: &str| text_arg(args, key).ok_or_else(|| format!("Missing required argument \"{key}\"."));
    Ok(match tool {
        "ptah-map" => ("ptah:map".into(), Vec::new()),
        "ptah-screen" => ("ptah:screen".into(), [Some(required("model")?), opt("route", "route")].into_iter().flatten().collect()),
        "ptah-check" => ("ptah:check".into(), [text_arg(args, "model"), opt("as", "user_id"), opt("guard", "guard")].into_iter().flatten().collect()),
        "ptah-docs" => match text_arg(args, "search") {
            Some(search) => ("ptah:docs".into(), [Some(format!("--search={search}")), opt("limit", "limit")].into_iter().flatten().collect()),
            None => ("ptah:docs".into(), text_arg(args, "topic").into_iter().collect()),
        },
        "ptah-why-empty" => ("ptah:why-empty".into(), [Some(required("model")?), opt("as", "user_id"), opt("guard", "guard"), opt("route", "route")].into_iter().flatten().collect()),
        "ptah-last-error" => ("ptah:last-error".into(), [opt("frames", "frames"), opt("file", "file")].into_iter().flatten().collect()),
        "ptah-upgrade-check" => ("ptah:upgrade-check".into(), Vec::new()),
        "ptah-doctor" => ("ptah:config:doctor".into(), Vec::new()),
        "ptah-validate-config" => ("ptah:config:doctor".into(), [Some(format!("--config={}", required("config")?)), opt("model", "model"), opt("route", "route")].into_iter().flatten().collect()),
        other => return Err(format!("Unknown tool \"{other}\".")),
    })
}

/// Roda o comando no proprio binario do app e devolve (texto, erro?) — o `RunsPtahCommand::run`.
fn run(command: &str, args: &[String]) -> (String, bool) {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => return (format!("{command} failed: {e}"), true),
    };
    let output = std::process::Command::new(exe)
        .arg(command)
        .args(args)
        .current_dir(super::base_path())
        .env("NO_COLOR", "1")
        // Sem as linhas de log do framework no texto da ferramenta.
        .env("LOG_LEVEL", "error")
        .stdin(std::process::Stdio::null())
        .output();
    let output = match output {
        Ok(o) => o,
        Err(e) => return (format!("{command} failed: {e}"), true),
    };
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let text = [stdout, stderr].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
    let code = output.status.code().unwrap_or(1);
    if code != 0 {
        return if text.is_empty() { (format!("{command} exited with code {code}."), true) } else { (format!("{text}\n(exit {code})"), false) };
    }
    (if text.is_empty() { "(no output)".into() } else { text }, false)
}

fn result(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Uma mensagem → a resposta (None para notificacoes). `runner` executa o comando (o teste troca).
pub fn handle(message: &Value, runner: &dyn Fn(&str, &[String]) -> (String, bool)) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
    let Some(id) = id else { return None };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            let wanted = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOLS[0]);
            let version = if PROTOCOLS.contains(&wanted) { wanted } else { PROTOCOLS[0] };
            result(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "ptah", "title": "ptah (laravel-rust-ptah)", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        "ping" => result(&id, json!({})),
        "tools/list" => result(
            &id,
            json!({
                "tools": tools().into_iter().map(|(name, description, input)| json!({
                    "name": name,
                    "description": description,
                    "inputSchema": input,
                    "annotations": { "readOnlyHint": true },
                })).collect::<Vec<_>>(),
            }),
        ),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
            let args = params.get("arguments").and_then(Value::as_object).cloned().unwrap_or_default();
            match command_for(name, &args) {
                Ok((command, argv)) => {
                    let (text, is_error) = runner(&command, &argv);
                    result(&id, json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
                }
                Err(message) if message.starts_with("Unknown tool") => error(&id, -32602, &message),
                Err(message) => result(&id, json!({ "content": [{ "type": "text", "text": message }], "isError": true })),
            }
        }
        "resources/list" => result(&id, json!({ "resources": [] })),
        "prompts/list" => result(&id, json!({ "prompts": [] })),
        _ => error(&id, -32601, &format!("Method not found: {method}")),
    })
}

/// O servidor MCP do ptah (stdio): as ferramentas ptah-map, ptah-screen, ptah-check, ptah-docs... para agentes.
#[command("ptah:mcp")]
pub async fn mcp(console: &mut Console) -> laravel::Result<u8> {
    let _ = console;
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(line) {
            Ok(Value::Array(batch)) => {
                let replies: Vec<Value> = batch.iter().filter_map(|m| handle(m, &run)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            Ok(message) => handle(&message, &run),
            Err(e) => Some(error(&Value::Null, -32700, &format!("Parse error: {e}"))),
        };
        if let Some(reply) = reply {
            writeln!(stdout, "{reply}")?;
            stdout.flush()?;
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(command: &str, args: &[String]) -> (String, bool) {
        (format!("{command} {}", args.join(" ")).trim().to_owned(), false)
    }

    #[test]
    fn protocolo_e_ferramentas() {
        let init = handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}}), &fake).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(init["result"]["serverInfo"]["name"], "ptah");
        assert!(handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), &fake).is_none());
        let list = handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}), &fake).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["ptah-map", "ptah-screen", "ptah-check", "ptah-docs", "ptah-why-empty", "ptah-last-error", "ptah-upgrade-check", "ptah-doctor", "ptah-validate-config"]);
        let call = |name: &str, args: Value| handle(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": name, "arguments": args}}), &fake).unwrap();
        assert_eq!(call("ptah-screen", json!({"model": "products", "route": "admin/p"}))["result"]["content"][0]["text"], "ptah:screen products --route=admin/p");
        assert_eq!(call("ptah-check", json!({"user_id": 7}))["result"]["content"][0]["text"], "ptah:check --as=7");
        assert_eq!(call("ptah-docs", json!({"search": "bulk action", "limit": 2}))["result"]["content"][0]["text"], "ptah:docs --search=bulk action --limit=2");
        assert_eq!(call("ptah-docs", json!({"topic": "column"}))["result"]["content"][0]["text"], "ptah:docs column");
        assert_eq!(call("ptah-validate-config", json!({"config": "{\"cols\":[]}", "model": "products"}))["result"]["content"][0]["text"], "ptah:config:doctor --config={\"cols\":[]} --model=products");
        let missing = call("ptah-screen", json!({}));
        assert_eq!(missing["result"]["isError"], true);
        assert_eq!(call("nope", json!({}))["error"]["code"], -32602);
        assert_eq!(handle(&json!({"jsonrpc": "2.0", "id": 9, "method": "x/y"}), &fake).unwrap()["error"]["code"], -32601);
    }
}
