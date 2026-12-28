//! Os assets de IDE (o `IdeAssets` do ptah PHP, `resources/ide/*`) e o `ptah:ide`, que os publica
//! no app.
//!
//! A extensao do VS Code (jonytonet.ptah-laravel) le, num app PHP, `vendor/jonytonet/ptah/
//! resources/ide/*.json` — o arquivo da versao instalada. Num app Rust o crate nao fica dentro do
//! projeto: ele esta no registro do Cargo (`~/.cargo/registry/src/*/laravel-rust-ptah-<versao>/`) ou
//! num checkout (`path = ...`). Dois caminhos, nesta ordem:
//!
//! 1. `.ptah/ide/*.json` no app — o que o `laravel ptah:ide` escreve (o `ptah:upgrade-check` avisa
//!    quando ficou de uma versao anterior). E o caminho estavel: nao depende de onde o Cargo pos o
//!    crate.
//! 2. `resources/ide/*.json` do proprio crate, achado com `cargo metadata --format-version 1`
//!    (o `manifest_path` do pacote `laravel-rust-ptah`): os mesmos arquivos, versionados no crate e
//!    conferidos por um teste (`PTAH_REGEN_IDE=1 cargo test` os regenera).
//!
//! O app Rust e reconhecido pelo `Cargo.toml` com `laravel-rust-ptah`; os comandos rodam com o binario
//! do app (`cargo run -- <comando>` ou `target/debug/<app>`) em vez de `php artisan`, e o MCP e
//! `<app> ptah:mcp`. O `components.json` fica vazio: os componentes `<x-forge-*>` sao Blade, e o
//! Rust usa os `Forge*` do @ptah-ui/kit (React/Vue), que o TypeScript ja descreve.

use std::path::{Path, PathBuf};

use laravel::console::{Console, command};
use serde_json::{Value, json};

use super::schema;

/// Caminho relativo → conteudo (o `IdeAssets::files()` do PHP).
pub fn files() -> Vec<(&'static str, String)> {
    vec![
        ("crud-config.schema.json", pretty(&schema::crud_config_schema())),
        ("crud-config-export.schema.json", pretty(&schema::export_file_schema())),
        ("components.json", pretty(&components())),
    ]
}

/// O manifesto dos `<x-forge-*>`: nenhum no Rust (veja o topo do modulo).
pub fn components() -> Value {
    json!({ "version": 1, "components": {} })
}

/// `JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE` + "\n".
fn pretty(value: &Value) -> String {
    format!("{}\n", crate::config_cli::pretty(value))
}

/// Os arquivos de uma pasta que faltam ou diferem dos desta versao.
pub(crate) fn stale(dir: &Path) -> Vec<String> {
    files()
        .into_iter()
        .filter(|(name, content)| std::fs::read_to_string(dir.join(name)).map(|c| c.replace("\r\n", "\n")) .ok().as_deref() != Some(content.as_str()))
        .map(|(name, _)| name.to_owned())
        .collect()
}

/// Publishes the JSON Schema of CrudConfig and the IDE assets in .ptah/ide (the VS Code extension reads them there).
#[command("ptah:ide")]
pub async fn ide(
    /// The folder (default: .ptah/ide).
    #[arg(long)]
    path: Option<String>,
    console: &mut Console,
) -> laravel::Result<u8> {
    let base = super::base_path();
    let dir = path.map_or_else(|| base.join(".ptah").join("ide"), |p| if Path::new(&p).is_absolute() { PathBuf::from(p) } else { base.join(p) });
    for (name, content) in files() {
        let file = dir.join(name);
        let before = std::fs::read_to_string(&file).ok().map(|c| c.replace("\r\n", "\n"));
        crate::forge::write(&file, &content)?;
        let status = match before {
            None => "created",
            Some(old) if old == content => "up to date",
            Some(_) => "updated",
        };
        console.line(format!("  {status}  {}", super::relative(&file, &base)));
    }
    console.info(format!("IDE assets of laravel-rust-ptah {} in {}", env!("CARGO_PKG_VERSION"), super::relative(&dir, &base)));
    console.line("  In crud-config JSON files: \"$schema\": \"./.ptah/ide/crud-config.schema.json\" (or map it in .vscode/settings.json → json.schemas).");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Os arquivos versionados em `resources/ide` sao os que esta versao gera
    /// (`PTAH_REGEN_IDE=1 cargo test` os reescreve).
    #[test]
    fn resources_ide_em_dia() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join("ide");
        if std::env::var("PTAH_REGEN_IDE").is_ok_and(|v| v == "1") {
            for (name, content) in files() {
                crate::forge::write(&dir.join(name), &content).unwrap();
            }
        }
        assert_eq!(stale(&dir), Vec::<String>::new(), "rode PTAH_REGEN_IDE=1 cargo test --lib resources_ide_em_dia");
    }
}
