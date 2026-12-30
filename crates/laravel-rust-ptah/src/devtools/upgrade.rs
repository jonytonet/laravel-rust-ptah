//! `ptah:upgrade-check` (o UpgradeCheckCommand + UpgradeInspector do ptah PHP): depois de atualizar
//! o crate, o que ESTE projeto precisa fazer. Os achados do PHP no equivalente do Rust:
//!
//! | PHP | Rust |
//! |---|---|
//! | chaves do `config/ptah.php` publicado (faltando / nao lidas) | `PTAH_*` do `.env` que esta versao nao le (as que faltam valem pelo padrao) |
//! | views e stubs publicados que escondem os do pacote | arquivos do `ptah:install` editados (nao recebem mais as correcoes) ou ainda de uma versao anterior |
//! | FK de `user_preferences` | `user_preferences.user_id` aponta para outra tabela que a do usuario do app |
//! | migrations pendentes | as do `migrate:status` do app que nao rodaram |
//! | `PTAH_STRUCTURE_EDITOR` desligado | igual |
//! | Boost sem o ptah no `boost.json` | `.agents/skills/ptah-*` e o bloco do `AGENTS.md` ausentes ou de outra versao (`ptah:skills`) |
//! | `composer.json` com versao exata | `Cargo.toml` com `laravel-rust-ptah = "=x.y.z"` |
//! | — | `.ptah/ide` de outra versao (`ptah:ide`) |
//!
//! O PDF (dompdf/FPDF) e o modo Bootstrap nao existem no Rust.

use std::path::Path;

use laravel::console::{Console, command};
use serde_json::{Value, json};

use super::{base_path, json_line};

const MAX_LISTED: usize = 15;

/// As variaveis `PTAH_*` que esta versao le (o teste `env_conhecidas_em_dia` confere com o codigo).
pub(crate) const ENV_KEYS: &[&str] = &[
    "PTAH_ADMIN_EMAIL", "PTAH_ADMIN_NAME", "PTAH_AI_ALLOW_GUESTS", "PTAH_AI_ATTACHMENTS", "PTAH_AI_ATTACH_EXTENSIONS", "PTAH_AI_ATTACH_MAX_CHARS",
    "PTAH_AI_ATTACH_MAX_FILES", "PTAH_AI_ATTACH_MAX_KB", "PTAH_AI_CONFIRMATION_TTL", "PTAH_AI_DAILY_TOKEN_LIMIT", "PTAH_AI_EXPOSE_SYSTEM_DETAILS", "PTAH_AI_FAKE_PROVIDER",
    "PTAH_AI_MAX_HISTORY", "PTAH_AI_MAX_MESSAGE_CHARS", "PTAH_AI_MAX_PREVIEW_ROWS", "PTAH_AI_MAX_STEPS", "PTAH_AI_MAX_STORED_MESSAGES", "PTAH_AI_NORMALIZE_TOOL_SCHEMA",
    "PTAH_AI_RATE_LIMIT", "PTAH_AI_REQUEST_TIMEOUT", "PTAH_AI_STREAM", "PTAH_AI_SYSTEM_PROMPT", "PTAH_AI_TOOL_RESULT_HISTORY_BYTES", "PTAH_MODULE_AI_AGENT", "PTAH_ADMIN_PASSWORD", "PTAH_ATTACHMENTS_DISK", "PTAH_ATTACHMENTS_MAX_KB", "PTAH_ATTACHMENTS_MIMES", "PTAH_BRAND_LOGO",
    "PTAH_BRAND_LOGO_DARK", "PTAH_COLOR_DANGER", "PTAH_COLOR_DARK", "PTAH_COLOR_PRIMARY", "PTAH_COLOR_SUCCESS", "PTAH_COLOR_WARN", "PTAH_COMPANY_SESSION_KEY",
    "PTAH_CONFIG_EDITOR", "PTAH_CRUD_COMPARE", "PTAH_CRUD_CONFLICT_CHECK", "PTAH_CRUD_FILTER_PANEL", "PTAH_CRUD_FORM_DRAFT", "PTAH_CRUD_RESPONSIVE_CARDS", "PTAH_CRUD_ROW_ACTIONS", "PTAH_EXPORT_ASYNC_MAX_ROWS",
    "PTAH_EXPORT_DISK", "PTAH_EXPORT_PATH", "PTAH_EXPORT_TTL_HOURS", "PTAH_LOCALE", "PTAH_LOGO_DISK", "PTAH_MASK_PRESETS", "PTAH_MENU_CACHE", "PTAH_MENU_CACHE_TTL",
    "PTAH_MENU_DRIVER", "PTAH_MENU_MAX_DEPTH", "PTAH_MENU_PERSONAL", "PTAH_MODULE_COMPANY", "PTAH_MODULE_MENU", "PTAH_MODULE_NOTIFICATIONS", "PTAH_MODULE_PERMISSIONS",
    "PTAH_MULTI_COMPANY", "PTAH_NAVBAR_NOTIFICATIONS", "PTAH_NOTIFICATIONS_BROADCAST", "PTAH_NOTIFICATIONS_DROPDOWN_LIMIT", "PTAH_NOTIFICATIONS_POLL",
    "PTAH_NOTIFICATIONS_QUEUE_CONNECTION", "PTAH_NOTIFICATIONS_RETENTION_DAYS", "PTAH_PERMISSION_ALLOW_GUEST", "PTAH_PERMISSION_AUDIT", "PTAH_PERMISSION_AUDIT_DENIED",
    "PTAH_PERMISSION_AUDIT_MASTER", "PTAH_PERMISSION_AUDIT_RETENTION_DAYS", "PTAH_PERMISSION_CACHE", "PTAH_PERMISSION_CACHE_TTL", "PTAH_PERMISSION_DRIVER",
    "PTAH_PERMISSION_GATE_ABILITY", "PTAH_SETTINGS_PER_COMPANY", "PTAH_GLOBAL_SEARCH", "PTAH_IMPERSONATION", "PTAH_SIDEBAR_JUMP", "PTAH_SIDEBAR_JUMP_MIN", "PTAH_STRUCTURE_EDITOR",
];

fn finding(check: &str, level: &str, message: String, action: &str) -> Value {
    json!({ "check": check, "level": level, "message": message, "action": action })
}

fn list(items: &[String]) -> String {
    let shown: Vec<&str> = items.iter().take(MAX_LISTED).map(String::as_str).collect();
    let more = items.len().saturating_sub(MAX_LISTED);
    format!("{}{}", shown.join(", "), if more > 0 { format!(" … (+{more})") } else { String::new() })
}

/// As chaves `PTAH_*` de um `.env` que esta versao nao le.
pub(crate) fn dead_env_keys(env: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in env.lines() {
        let line = line.trim().trim_start_matches("export ").trim();
        if line.starts_with('#') {
            continue;
        }
        let Some((key, _)) = line.split_once('=') else { continue };
        let key = key.trim();
        if key.starts_with("PTAH_") && !ENV_KEYS.contains(&key) && !out.iter().any(|k| k == key) {
            out.push(key.to_owned());
        }
    }
    out
}

fn env_check(root: &Path) -> Vec<Value> {
    let dead = dead_env_keys(&std::fs::read_to_string(root.join(".env")).unwrap_or_default());
    if dead.is_empty() {
        return Vec::new();
    }
    vec![finding("config", "info", format!("{} key(s) in .env are not read by this version: {}", dead.len(), list(&dead)), "remove them — they look meaningful and do nothing")]
}

fn generated_check(root: &Path) -> Vec<Value> {
    let (mut edited, mut older) = (Vec::new(), Vec::new());
    for (rel, path, content, previous) in crate::install::generated_files(root) {
        match crate::install::generated_state(&path, &content, &previous) {
            Some("edited") => edited.push(rel),
            Some("older") => older.push(rel),
            _ => {}
        }
    }
    let mut out = Vec::new();
    if !older.is_empty() {
        out.push(finding("views", "warn", format!("{} file(s) generated by an older ptah:install (not edited): {}", older.len(), list(&older)), "laravel ptah:install (it replaces only unedited files)"));
    }
    if !edited.is_empty() {
        out.push(finding(
            "views",
            "warn",
            format!("{} generated file(s) differ from this version and no longer receive its changes (fixes included): {}", edited.len(), list(&edited)),
            "diff each against the crate's template (ptah:install leaves edited files alone) and re-apply your edit on the new version",
        ));
    }
    out
}

async fn preferences_fk() -> Vec<Value> {
    let Ok(fks) = super::foreign_keys("user_preferences").await else { return Vec::new() };
    let current = fks.iter().find(|(c, _, _)| c == "user_id").map(|(_, t, _)| t.clone());
    let (wanted, _) = crate::auth::store::users_table();
    match current {
        Some(t) if t != wanted => vec![finding(
            "preferences",
            "warn",
            format!("user_preferences.user_id points at {t}, the app's user is {wanted} — saving preferences can fail on the FK"),
            "a forward migration that drops the FK and points it at the user table",
        )],
        _ => Vec::new(),
    }
}

/// As migrations que o `migrate:status` do app lista como pendentes.
pub(crate) fn pending_from_status(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|l| {
            let parts: Vec<&str> = l.split_whitespace().collect();
            // "pending" ou "pending, out of order"; o que ja rodou tem o lote na segunda coluna.
            (parts.get(1).is_some_and(|s| s.trim_end_matches(',').eq_ignore_ascii_case("pending")) && parts[0].chars().next().is_some_and(|c| c.is_ascii_digit())).then(|| parts[0].to_owned())
        })
        .collect()
}

/// As migracoes do app e dos pacotes que ainda nao rodaram. Pergunta ao `migrate:status` deste mesmo
/// programa, entao nao precisa dos fontes. Num teste, nada.
pub async fn pending_migrations() -> laravel::Result<Vec<String>> {
    let program = std::env::current_exe()?;
    if program.parent().is_some_and(|dir| dir.ends_with("deps")) {
        return Ok(Vec::new());
    }
    let mut command = tokio::process::Command::new(program);
    command.arg("migrate:status").current_dir(&laravel::config().app.base_path).env("NO_COLOR", "1").kill_on_drop(true);
    let out = command.output().await?;
    if !out.status.success() {
        return Err(laravel::Error::msg(format!("ptah: migrate:status failed: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(pending_from_status(&String::from_utf8_lossy(&out.stdout)))
}

fn check_migrations(root: &Path) -> Vec<Value> {
    let Ok(exe) = std::env::current_exe() else { return Vec::new() };
    let Ok(out) = std::process::Command::new(exe).arg("migrate:status").current_dir(root).env("NO_COLOR", "1").output() else { return Vec::new() };
    let pending = pending_from_status(&String::from_utf8_lossy(&out.stdout));
    if pending.is_empty() {
        return Vec::new();
    }
    vec![finding("migrations", "warn", format!("{} migration(s) not run: {}", pending.len(), list(&pending)), "laravel migrate (back up production first)")]
}

fn structure_editor() -> Vec<Value> {
    let m = crate::modules::current();
    let menu = m.menu;
    if m.structure_editor || m.permissions || (!menu && !m.company) {
        return Vec::new();
    }
    vec![finding(
        "structure_editor",
        "info",
        "the menu/company screens (/ptah-menu, /ptah-companies) are closed: PTAH_STRUCTURE_EDITOR is off (default)".into(),
        "set PTAH_STRUCTURE_EDITOR=true only where administrators edit the menu or companies from the UI",
    )]
}

fn agents(root: &Path) -> Vec<Value> {
    let stale = super::skills::stale(root);
    if stale.is_empty() {
        return Vec::new();
    }
    vec![finding("agents", "warn", format!("ptah's agent skills and instructions are missing or from another version: {}", list(&stale)), "laravel ptah:skills (--force replaces edited ones)")]
}

fn ide(root: &Path) -> Vec<Value> {
    let dir = root.join(".ptah").join("ide");
    if !dir.is_dir() {
        return Vec::new();
    }
    let stale = super::ide::stale(&dir);
    if stale.is_empty() {
        return Vec::new();
    }
    vec![finding("ide", "warn", format!(".ptah/ide is not the schema of the installed ptah: {}", list(&stale)), "laravel ptah:ide")]
}

/// `laravel-rust-ptah = "=0.0.1"` (ou `{ version = "=..." }`): o `cargo update` nao o move.
pub(crate) fn pinned(cargo_toml: &str) -> Option<String> {
    for line in cargo_toml.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("laravel-rust-ptah").map(str::trim_start).and_then(|r| r.strip_prefix('=')) else { continue };
        let rest = rest.trim();
        let spec = if rest.starts_with('{') {
            rest.split("version").nth(1).and_then(|v| v.split('"').nth(1)).map(str::to_owned)
        } else {
            rest.split('"').nth(1).map(str::to_owned)
        };
        if let Some(spec) = spec.filter(|s| s.trim_start().starts_with('=')) {
            return Some(spec);
        }
    }
    None
}

fn cargo_constraint(root: &Path) -> Vec<Value> {
    let Some(spec) = pinned(&std::fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default()) else { return Vec::new() };
    let version = env!("CARGO_PKG_VERSION");
    let caret = version.rsplit_once('.').map_or(version, |(a, _)| a);
    vec![finding(
        "cargo",
        "info",
        format!("Cargo.toml pins laravel-rust-ptah to the exact version \"{spec}\": cargo update -p laravel-rust-ptah will not move it, and says nothing"),
        &format!("laravel-rust-ptah = \"{caret}\" (follows new releases of this minor), or edit the version by hand at each upgrade"),
    )]
}

/// O frontend com o nome antigo (`@ptah/ui`, local, nunca publicado): agora e `@ptah-ui/kit`.
fn ui_package(root: &Path) -> Vec<Value> {
    use crate::install::{OLD_UI_PACKAGE, UI_PACKAGE};
    let mut out = Vec::new();
    let package = std::fs::read_to_string(root.join("package.json")).unwrap_or_default();
    if package.contains(&format!("\"{OLD_UI_PACKAGE}\"")) {
        out.push(finding(
            "ui_package",
            "warn",
            format!("package.json depends on {OLD_UI_PACKAGE}, the old name of the front end: it is published as {UI_PACKAGE}"),
            &format!("npm uninstall {OLD_UI_PACKAGE} && npm install {UI_PACKAGE} (or the path of your ptah-ui checkout)"),
        ));
    }
    let stale = crate::install::old_ui_imports(root);
    if !stale.is_empty() {
        out.push(finding(
            "ui_package",
            "warn",
            format!("{} file(s) import {OLD_UI_PACKAGE}: {}", stale.len(), list(&stale)),
            &format!("replace {OLD_UI_PACKAGE}/ with {UI_PACKAGE}/ in the imports (same subpaths); laravel ptah:install updates the unedited generated pages"),
        ));
    }
    out
}

/// A plugin has a panel, and the project has the pages of ptah without the one that draws it.
fn panel_page(root: &Path) -> Vec<Value> {
    let pages = root.join("resources").join("js").join("pages").join("Ptah");
    let missing = ["tsx", "vue"].iter().any(|extension| pages.join(format!("Crud.{extension}")).exists() && !pages.join(format!("Panel.{extension}")).exists());
    if !missing || !crate::screens::all().iter().any(|screen| screen.panel.is_some()) {
        return Vec::new();
    }
    vec![finding(
        "panel_page",
        "warn",
        "a plugin has a panel, and the page that draws it (resources/js/pages/Ptah/Panel) is missing".to_owned(),
        "npm install @ptah-ui/kit@latest (0.7.0 or newer), laravel ptah:install, then npm run build",
    )]
}

pub(crate) async fn inspect(root: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    out.extend(env_check(root));
    out.extend(ui_package(root));
    out.extend(generated_check(root));
    out.extend(panel_page(root));
    out.extend(preferences_fk().await);
    out.extend(check_migrations(root));
    out.extend(structure_editor());
    out.extend(agents(root));
    out.extend(cargo_constraint(root));
    out.extend(ide(root));
    out
}

/// After updating ptah: what this project has to do (env, generated files, FK, migrations, skills).
#[command("ptah:upgrade-check")]
pub async fn upgrade_check(
    /// JSON output.
    #[arg(long)]
    json: bool,
    /// Exits with 1 when there is something to do.
    #[arg(long)]
    strict: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let version = env!("CARGO_PKG_VERSION");
    let findings = inspect(&base_path()).await;
    let warnings = findings.iter().filter(|f| f["level"] == "warn").count();
    let exit = u8::from(strict && warnings > 0);
    if json {
        console.line(json_line(&json!({ "version": version, "findings": findings })));
        return Ok(exit);
    }
    if findings.is_empty() {
        console.info(format!("ptah {version}: nothing to do in this project."));
        return Ok(0);
    }
    for f in &findings {
        let s = |k: &str| f[k].as_str().unwrap_or_default().to_owned();
        console.line(format!("{} [{}] {}", if s("level") == "warn" { "⚠" } else { "·" }, s("check"), s("message")));
        console.line(format!("    → {}", s("action")));
    }
    console.new_line();
    console.line(format!("{warnings} to act on, {} informational.", findings.len() - warnings));
    Ok(exit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_conhecidas_em_dia() {
        // Toda `"PTAH_*"` do codigo do crate (menos as de teste) esta na lista.
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let re = regex::Regex::new(r#""(PTAH_[A-Z0-9_]+)""#).unwrap();
        for file in super::super::files_under(&src, "rs").into_iter().filter(|f| !f.ends_with(Path::new("devtools").join("upgrade.rs"))) {
            for m in re.captures_iter(&std::fs::read_to_string(&file).unwrap()) {
                let key = &m[1];
                assert!(ENV_KEYS.contains(&key) || key == "PTAH_REGEN_IDE", "{key} ({}) falta em ENV_KEYS", file.display());
            }
        }
    }

    #[test]
    fn achados_puros() {
        assert_eq!(dead_env_keys("PTAH_LOCALE=en\n# PTAH_OLD=1\nPTAH_CSS=bootstrap\nAPP_ENV=x\nexport PTAH_PDF_DRIVER=fpdf\n"), ["PTAH_CSS", "PTAH_PDF_DRIVER"]);
        assert_eq!(pending_from_status("Migration  Batch  Status\n2026_01_01_000000_create_x 1 ran\n2026_02_02_000000_create_y   pending\n2026_01_02_000000_pending  1  ran\n2026_01_03_000000_z   pending, out of order\n"), ["2026_02_02_000000_create_y", "2026_01_03_000000_z"]);
        assert_eq!(pinned("[dependencies]\nlaravel-rust-ptah = \"=0.0.1\"\n").as_deref(), Some("=0.0.1"));
        assert_eq!(pinned("laravel-rust-ptah = { version = \"=0.1.2\", path = \"x\" }").as_deref(), Some("=0.1.2"));
        assert_eq!(pinned("laravel-rust-ptah = \"0.1\"\nlaravel-rust-ptah-x = \"=1\"\n"), None);
        assert_eq!(pinned("laravel-rust-ptah = { path = \"../x\" }"), None);
    }

    #[test]
    fn achado_do_pacote_antigo() {
        let root = std::env::temp_dir().join(format!("ptah-upgrade-{}-oldui", std::process::id()));
        // O Windows repete os numeros de processo: a pasta pode ser a de uma rodada antiga.
        let _ = std::fs::remove_dir_all(&root);
        let pages = root.join("resources").join("js").join("pages");
        std::fs::create_dir_all(&pages).unwrap();
        std::fs::write(root.join("package.json"), "{\"dependencies\":{\"@ptah-ui/kit\":\"^0.1.0\"}}").unwrap();
        std::fs::write(pages.join("Crud.tsx"), "import { PtahCrud } from '@ptah-ui/kit/react';\n").unwrap();
        assert!(ui_package(&root).is_empty(), "o nome novo nao e achado");

        std::fs::write(root.join("package.json"), "{\"dependencies\":{\"@ptah/ui\":\"file:../ptah-ui\"}}").unwrap();
        std::fs::write(pages.join("Mine.vue"), "<script setup>import { PtahCrud } from \"@ptah/ui/vue\";</script>\n").unwrap();
        let found = ui_package(&root);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.iter().all(|f| f["check"] == "ui_package" && f["level"] == "warn"));
        assert!(found[1]["message"].as_str().unwrap().contains("resources/js/pages/Mine.vue"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
