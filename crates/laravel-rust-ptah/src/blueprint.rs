//! `ptah:blueprint catalog.json` — um modulo inteiro a partir de um spec (o `BlueprintCommand` +
//! `BlueprintPlan` do ptah PHP, no MESMO formato de spec):
//!
//! ```json
//! {
//!   "module": "Catalog",                    // opcional: o grupo do menu das entidades
//!   "role": "admin", "grant": "all",       // opcional: ptah:permission:sync --role --grant
//!   "seed": true,                           // opcional: roda os seeders gerados
//!   "entities": {
//!     "Category": { "fields": "name:string(80),is_active:boolean:default(true)" },
//!     "Product":  { "fields": ["name:string", "price:decimal(10,2)", "category_id:foreignId"],
//!                   "columns": ["price:number:renderer=money"], "filters": [], "actions": [],
//!                   "styles": [], "set": [], "permissions": [],
//!                   "api": false, "service": false, "factory": true, "menu": true, "soft_deletes": true }
//!   }
//! }
//! ```
//!
//! O plano: o forge de cada entidade na ordem das chaves estrangeiras (o alvo antes de quem
//! aponta; um ciclo e um erro com os membros), o `migrate`, o `ptah:config` de cada uma, o
//! `ptah:menu-sync`, o `ptah:permission:sync` e os seeders. Cada etapa roda como um processo do
//! proprio app (o `Artisan::call` do PHP) e so a saida de uma etapa que falhou aparece.
//!
//! A diferenca do Rust: o codigo que o forge escreve (migrations, models, seeders, telas) so
//! existe depois de recompilar. A primeira execucao gera os arquivos e para pedindo `cargo build`;
//! a segunda (o mesmo comando) pula o que ja foi feito — o forge nunca sobrescreve sem `--force`
//! — e roda o resto. Com `module`, as telas entram num grupo do menu: `src/ptah_menu.rs` (o
//! `MenuRegistry.php` do PHP), ligado ao provider em `src/app.rs`.

use std::fs;
use std::path::Path;
use std::process::Command;

use laravel::console::{Console, command};
use serde_json::Value;

use crate::forge;

/// O que uma etapa faz.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Kind {
    /// Um comando do app (`ptah:forge`, `migrate`...), com os argumentos.
    Run(String, Vec<String>),
    /// Os grupos do menu do modulo em `src/ptah_menu.rs`: (modulo, [(entidade, tabela)]).
    Menu(String, Vec<(String, String)>),
    /// Recompilar o app (o que o forge gerou entra no binario).
    Build,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Step {
    pub label: String,
    pub kind: Kind,
}

/// Uma entidade do spec, normalizada (o `BlueprintPlan::entities` do PHP).
#[derive(Debug, Clone)]
pub(crate) struct Entity {
    /// O nome dado (Product, ou Catalog/Product).
    pub key: String,
    /// O nome curto, em PascalCase (o alvo de uma FK).
    pub short: String,
    pub table: String,
    pub fields: String,
    pub depends: Vec<String>,
    pub api: bool,
    pub service: bool,
    pub factory: bool,
    pub menu: bool,
    pub soft_deletes: bool,
    /// columns, filters, actions, styles, set, permissions -> as opcoes do ptah:config.
    pub config: Vec<(&'static str, Vec<String>)>,
}

const PASSTHROUGH: [(&str, &str); 6] = [("columns", "column"), ("filters", "filter"), ("actions", "action"), ("styles", "style"), ("set", "set"), ("permissions", "permission")];

fn flag(e: &serde_json::Map<String, Value>, key: &str, default: bool) -> bool {
    match e.get(key) {
        None | Some(Value::Null) => default,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty() && s != "0",
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    match value {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.iter().map(crate::config::scalar_text).collect(),
        Some(other) => vec![crate::config::scalar_text(other)],
    }
}

/// As entidades do spec, na ordem do spec.
pub(crate) fn entities(spec: &Value) -> Result<Vec<Entity>, String> {
    let Some(raw) = spec.get("entities").and_then(Value::as_object).filter(|o| !o.is_empty()) else {
        return Err("The spec needs a non-empty \"entities\" object: { \"Product\": { \"fields\": \"name:string\" } }.".into());
    };
    let module = spec.get("module").map(crate::config::scalar_text).unwrap_or_default().replace('\\', "/").trim_matches('/').to_owned();
    let mut out = Vec::new();
    for (name, e) in raw {
        let pascal = |p: &str| forge::is_pascal(p);
        if name.split('/').any(|p| !pascal(p)) {
            return Err(format!("Entity \"{name}\": the name must be PascalCase (Product, or Catalog/Product)."));
        }
        let empty = serde_json::Map::new();
        let e = e.as_object().unwrap_or(&empty);
        let fields = match e.get("fields") {
            Some(Value::Array(list)) => list.iter().map(crate::config::scalar_text).collect::<Vec<_>>().join(","),
            Some(other) if !other.is_null() => crate::config::scalar_text(other),
            _ => String::new(),
        };
        if fields.trim().is_empty() {
            return Err(format!("Entity \"{name}\": \"fields\" is empty."));
        }
        let short = name.rsplit('/').next().unwrap_or(name).to_owned();
        let key = if name.contains('/') || module.is_empty() { name.clone() } else { format!("{module}/{name}") };
        let parsed = forge::parse_fields(&fields).map_err(|m| format!("Entity \"{name}\": {m}"))?;
        let mut depends: Vec<String> = parsed.iter().filter(|f| f.name.ends_with("_id") && f.kind == "biginteger").map(|f| forge::related_model(&f.name)).collect();
        for d in strings(e.get("depends")) {
            if !depends.contains(&d) {
                depends.push(d);
            }
        }
        depends.dedup();
        out.push(Entity {
            table: forge::plural(&forge::to_snake(&short)),
            key,
            short,
            fields,
            depends,
            api: flag(e, "api", false),
            service: flag(e, "service", false),
            factory: flag(e, "factory", true),
            menu: flag(e, "menu", true),
            soft_deletes: flag(e, "soft_deletes", true),
            config: PASSTHROUGH.iter().map(|(k, opt)| (*opt, strings(e.get(*k)))).collect(),
        });
    }
    Ok(out)
}

/// Os nomes na ordem das dependencias (o alvo de toda FK antes de quem depende dele; a ordem
/// do spec entre iguais). Um ciclo e um erro com os membros.
pub(crate) fn order(entities: &[Entity]) -> Result<Vec<String>, String> {
    fn visit(name: &str, path: &mut Vec<String>, entities: &[Entity], state: &mut Vec<(String, bool)>, sorted: &mut Vec<String>) -> Result<(), String> {
        match state.iter().find(|(n, _)| n == name) {
            Some((_, true)) => return Ok(()),
            Some((_, false)) => {
                let from = path.iter().position(|p| p == name).unwrap_or(0);
                let mut cycle: Vec<String> = path[from..].to_vec();
                cycle.push(name.to_owned());
                return Err(format!(
                    "Foreign key cycle between entities: {} — make one of the FKs nullable and add it with ptah:field once both exist.",
                    cycle.join(" → ")
                ));
            }
            None => {}
        }
        state.push((name.to_owned(), false));
        let entity = entities.iter().find(|e| e.short == name).expect("entity of the spec");
        path.push(name.to_owned());
        for dep in entity.depends.iter().filter(|d| *d != name && entities.iter().any(|e| &e.short == *d)) {
            visit(dep, path, entities, state, sorted)?;
        }
        path.pop();
        if let Some(s) = state.iter_mut().find(|(n, _)| n == name) {
            s.1 = true;
        }
        sorted.push(name.to_owned());
        Ok(())
    }
    let mut state = Vec::new();
    let mut sorted = Vec::new();
    for e in entities {
        visit(&e.short, &mut Vec::new(), entities, &mut state, &mut sorted)?;
    }
    Ok(sorted)
}

/// O plano inteiro (nada roda aqui: o `--dry-run` mostra exatamente o que a execucao faz).
pub(crate) fn steps(spec: &Value, migrate: bool) -> Result<Vec<Step>, String> {
    let all = entities(spec)?;
    let ordered: Vec<&Entity> = order(&all)?.iter().filter_map(|n| all.iter().find(|e| &e.short == n)).collect();
    let mut steps = Vec::new();
    for e in &ordered {
        let mut args = vec![e.short.clone(), format!("--fields={}", e.fields)];
        for (on, name) in [(e.api, "--api"), (e.service, "--service"), (e.factory, "--factory"), (!e.menu, "--no-menu"), (!e.soft_deletes, "--no-soft-deletes")] {
            if on {
                args.push(name.to_owned());
            }
        }
        steps.push(Step { label: format!("forge {}", e.key), kind: Kind::Run("ptah:forge".into(), args) });
    }
    // O grupo do modulo no menu (o MenuRegistry do PHP): so as entidades com menu e um modulo.
    let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for e in &ordered {
        if !e.menu || !e.key.contains('/') {
            continue;
        }
        let module = e.key.rsplit_once('/').map(|(m, _)| m.to_owned()).unwrap_or_default();
        match groups.iter_mut().find(|(m, _)| *m == module) {
            Some((_, items)) => items.push((e.short.clone(), e.table.clone())),
            None => groups.push((module, vec![(e.short.clone(), e.table.clone())])),
        }
    }
    for (module, items) in groups {
        steps.push(Step { label: format!("menu {module}"), kind: Kind::Menu(module, items) });
    }
    steps.push(Step { label: "build".into(), kind: Kind::Build });
    if migrate {
        steps.push(Step { label: "migrate".into(), kind: Kind::Run("migrate".into(), Vec::new()) });
    }
    for e in &ordered {
        let mut args = Vec::new();
        for (option, values) in &e.config {
            for v in values {
                args.push(format!("--{option}={v}"));
            }
        }
        if !args.is_empty() {
            let mut full = vec![e.table.clone(), "--non-interactive".into()];
            full.extend(args);
            steps.push(Step { label: format!("config {}", e.key), kind: Kind::Run("ptah:config".into(), full) });
        }
    }
    if ordered.iter().any(|e| e.menu) {
        steps.push(Step { label: "menu-sync".into(), kind: Kind::Run("ptah:menu-sync".into(), Vec::new()) });
    }
    let role = spec.get("role").map(crate::config::scalar_text).unwrap_or_default();
    if !role.is_empty() {
        let grant = spec.get("grant").map(crate::config::scalar_text).unwrap_or_default();
        // No Rust --role vai com --grant; um role sem grant so cadastra as paginas.
        let args = if grant.is_empty() { Vec::new() } else { vec![format!("--role={role}"), format!("--grant={grant}")] };
        steps.push(Step { label: format!("permission:sync --role={role}"), kind: Kind::Run("ptah:permission:sync".into(), args) });
    }
    if migrate && flag(spec.as_object().unwrap_or(&serde_json::Map::new()), "seed", false) {
        for e in ordered.iter().filter(|e| e.factory) {
            steps.push(Step { label: format!("seed {}", e.key), kind: Kind::Run("db:seed".into(), vec![e.table.clone()]) });
        }
    }
    Ok(steps)
}

/// Builds a module from a JSON spec: forge (in the order of the FKs), migrate, config, menu, permissions, seed.
#[command("ptah:blueprint")]
pub async fn blueprint(
    /// The path of the JSON spec.
    spec: String,
    /// Shows the plan, without running anything.
    #[arg(long)]
    dry_run: bool,
    /// Does not run migrate (and so does not seed).
    #[arg(long)]
    no_migrate: bool,
    /// Allows it to run in production.
    #[arg(long)]
    force: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let root = std::env::current_dir()?;
    let path = if Path::new(&spec).is_file() { Path::new(&spec).to_path_buf() } else { root.join(&spec) };
    let Ok(text) = fs::read_to_string(&path) else {
        console.error(format!("Spec not found: {}", path.display()));
        return Ok(1);
    };
    let parsed: Value = match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(v @ Value::Object(_)) => v,
        Ok(_) => {
            console.error("The spec is not a JSON object.");
            return Ok(1);
        }
        Err(e) => {
            console.error(format!("The spec is not valid JSON: {e}"));
            return Ok(1);
        }
    };
    let plan = match steps(&parsed, !no_migrate) {
        Ok(plan) => plan,
        Err(message) => {
            console.error(message);
            return Ok(1);
        }
    };

    if dry_run {
        console.line(format!("Plan ({} steps, nothing ran):", plan.len()));
        for (i, step) in plan.iter().enumerate() {
            console.line(format!("  {}. {}", i + 1, describe(step)));
        }
        return Ok(0);
    }
    let production = std::env::var("APP_ENV").ok().or_else(|| env_file(&root, "APP_ENV")).is_some_and(|e| e.trim() == "production");
    if production && !force {
        console.error("ptah:blueprint writes files, migrates and seeds — refused in production. Pass --force if that is what you want.");
        return Ok(1);
    }
    let Ok(exe) = std::env::current_exe() else {
        console.error("The binary of the app was not found, so the steps cannot run.");
        return Ok(1);
    };
    let tables: Vec<String> = entities(&parsed).map(|all| all.into_iter().map(|e| e.table).collect()).unwrap_or_default();

    for (i, step) in plan.iter().enumerate() {
        let rest = || plan[i + 1..].iter().map(|s| s.label.clone()).collect::<Vec<_>>().join(", ");
        match &step.kind {
            Kind::Build => {
                // O binario que roda ja tem as telas? Senao o que o forge gerou ainda nao compilou.
                let known = crate::screens::keys();
                let missing: Vec<&String> = tables.iter().filter(|t| !known.contains(t)).collect();
                if missing.is_empty() {
                    console.line("  ✔ build (the app already has the screens)");
                    continue;
                }
                console.line("  · build  needs a recompile: the new screens are not in the binary yet");
                console.line("");
                console.line(format!("The files are ready. Recompile (`cargo build`) and run the same command again: what is done is skipped. Missing: {}", rest()));
                return Ok(0);
            }
            Kind::Menu(module, items) => match write_menu(&root, module, items) {
                Ok(note) => console.line(format!("  ✔ {}  {note}", step.label)),
                Err(e) => {
                    console.line(format!("  ✖ {}  {e}", step.label));
                    return Ok(1);
                }
            },
            Kind::Run(command, args) => {
                if command == "ptah:menu-sync" && !menus_table().await {
                    console.line(format!("  · {}  skipped — no `menus` table (the menu comes from the screens and from src/ptah_menu.rs)", step.label));
                    continue;
                }
                // Sem espera entre os forges: o carimbo da migration de cada um e estritamente
                // maior que o de todas as que ja estao na pasta (`forge::next_migration_stamp`).
                let mut args = args.clone();
                if production && matches!(command.as_str(), "migrate" | "db:seed") {
                    args.push("--force".into());
                }
                let output = Command::new(&exe).arg(command).args(&args).current_dir(&root).output();
                let (code, text) = match output {
                    Ok(out) => (out.status.code().unwrap_or(1), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))),
                    Err(e) => (1, e.to_string()),
                };
                if code == 0 {
                    console.line(format!("  ✔ {}", step.label));
                    continue;
                }
                console.line(format!("  ✖ {}  (exit {code})", step.label));
                console.line(tail(&text, 15));
                console.line("");
                if i + 1 < plan.len() {
                    console.line(format!("Did not run: {}", rest()));
                }
                console.line("Fix the cause and run it again: finished steps are skipped (ptah:forge never overwrites without --force).");
                return Ok(1);
            }
        }
    }
    console.line("");
    console.line(format!("{} steps done.", plan.len()));
    Ok(0)
}

/// Uma etapa como linha de comando (o dry-run do PHP mostra `php artisan ...`).
fn describe(step: &Step) -> String {
    match &step.kind {
        Kind::Run(command, args) => {
            let mut parts = vec![format!("laravel {command}")];
            for a in args {
                parts.push(match a.split_once('=') {
                    Some((k, v)) if k.starts_with("--") => format!("{k}={}", quote(v)),
                    _ => quote(a),
                });
            }
            parts.join(" ")
        }
        Kind::Menu(module, items) => format!("src/ptah_menu.rs: group {module} with {}", items.iter().map(|(e, _)| e.as_str()).collect::<Vec<_>>().join(", ")),
        Kind::Build => "cargo build (what forge generated enters the app; then run the same ptah:blueprint again)".into(),
    }
}

fn quote(value: &str) -> String {
    if !value.is_empty() && value.chars().all(|c| c.is_alphanumeric() || "_/.:,=()|-".contains(c)) { value.to_owned() } else { format!("\"{}\"", value.replace('"', "\\\"")) }
}

fn tail(output: &str, lines: usize) -> String {
    let all: Vec<&str> = output.trim().lines().map(str::trim_end).filter(|l| !l.is_empty()).collect();
    let from = all.len().saturating_sub(lines);
    format!("    {}", all[from..].join("\n    "))
}

fn env_file(root: &Path, key: &str) -> Option<String> {
    let text = fs::read_to_string(root.join(".env")).ok()?;
    text.lines().find_map(|l| l.strip_prefix(&format!("{key}=")).map(|v| v.trim_matches('"').to_owned()))
}

async fn menus_table() -> bool {
    crate::catalog::Catalog::default().has_table("menus").await.unwrap_or(false)
}

/// O nome da funcao do grupo (`Catalog/Vendas` -> `catalog_vendas`).
fn group_fn(module: &str) -> String {
    forge::to_snake(&module.replace(['/', '\\'], "")).replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "_")
}

/// `src/ptah_menu.rs` com o grupo do modulo e os links das telas (os que faltam), ligado ao
/// provider (`crate::ptah_menu::apply(ptah::PtahServiceProvider::new())` em src/app.rs).
fn write_menu(root: &Path, module: &str, items: &[(String, String)]) -> Result<String, String> {
    let path = root.join("src").join("ptah_menu.rs");
    let current = fs::read_to_string(&path).unwrap_or_else(|_| MENU_FILE.to_owned());
    let updated = menu_source(&current, module, items);
    forge::write(&path, &updated).map_err(|e| e.to_string())?;
    forge::append_once(&root.join("src").join("lib.rs"), "pub mod ptah_menu;\n", "mod ptah_menu;").map_err(|e| e.to_string())?;
    let app = root.join("src").join("app.rs");
    let app_code = fs::read_to_string(&app).unwrap_or_default();
    if app_code.contains("ptah_menu::apply(") {
        return Ok("src/ptah_menu.rs".into());
    }
    let anchor = "ptah::PtahServiceProvider::new()";
    match app_code.find(anchor) {
        Some(at) => {
            let patched = format!("{}crate::ptah_menu::apply({anchor}){}", &app_code[..at], &app_code[at + anchor.len()..]);
            forge::write(&app, &patched).map_err(|e| e.to_string())?;
            Ok("src/ptah_menu.rs, connected in src/app.rs".into())
        }
        None => Ok("src/ptah_menu.rs — connect it in the provider: crate::ptah_menu::apply(ptah::PtahServiceProvider::new())".into()),
    }
}

/// O arquivo com o grupo (criado se falta) e os links que ainda nao estao nele.
pub(crate) fn menu_source(current: &str, module: &str, items: &[(String, String)]) -> String {
    let name = group_fn(module);
    let mut code = current.to_owned();
    let links_marker = format!("        // ptah:blueprint links de {module} acima desta linha\n");
    if !code.contains(&format!("fn {name}() -> MenuItem")) {
        let call_marker = "        // ptah:blueprint grupos acima desta linha\n";
        if let Some(at) = code.find(call_marker) {
            code.insert_str(at, &format!("        {name}(),\n"));
        }
        let label = humanize_module(module);
        code.push_str(&format!(
            "\nfn {name}() -> MenuItem {{\n    MenuItem::group({label:?}).icon(\"bx bx-folder\").children([\n{links_marker}    ])\n}}\n"
        ));
    }
    for (entity, table) in items {
        let url = format!("/{table}");
        if code.contains(&format!("\"{url}\")")) {
            continue;
        }
        let label = forge::humanize(&forge::plural(&forge::to_snake(entity)));
        let line = format!("        MenuItem::link({label:?}, {url:?}).icon(\"bx bx-file\"),\n");
        if let Some(at) = code.find(&links_marker) {
            code.insert_str(at, &line);
        }
    }
    code
}

/// `Str::headline` do grupo (`Catalog` -> `Catalog`, `catalogo_geral` -> `Catalogo Geral`).
fn humanize_module(module: &str) -> String {
    let last = module.rsplit('/').next().unwrap_or(module);
    forge::humanize(&forge::to_snake(last))
}

const MENU_FILE: &str = "//! Os grupos do menu dos modulos do `ptah:blueprint` (o MenuRegistry.php do ptah PHP). Pode\n\
//! editar: rotulos, icones, a ordem. As telas que um grupo aponta saem do menu automatico.\n\
\n\
use ptah::MenuItem;\n\
\n\
/// Os grupos, na ordem do menu.\n\
pub fn menu() -> Vec<MenuItem> {\n    \
vec![\n        \
// ptah:blueprint grupos acima desta linha\n    \
]\n\
}\n\
\n\
/// Poe os grupos no provider: `crate::ptah_menu::apply(ptah::PtahServiceProvider::new())`.\n\
pub fn apply(provider: ptah::PtahServiceProvider) -> ptah::PtahServiceProvider {\n    \
menu().into_iter().fold(provider, |p, item| p.menu(item))\n\
}\n";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec() -> Value {
        json!({
            "module": "Catalog",
            "role": "admin", "grant": "all", "seed": true,
            "entities": {
                "Product": { "fields": ["name:string", "price:decimal(10,2)", "category_id:unsignedBigInteger", "brand_id:foreignId"], "columns": ["price:number:renderer=money"], "api": true },
                "Brand": { "fields": "name:string(60)", "menu": false },
                "Category": { "fields": "name:string(80),is_active:boolean:default(true)", "factory": false }
            }
        })
    }

    #[test]
    fn ordem_das_chaves_estrangeiras() {
        let all = entities(&spec()).unwrap();
        assert_eq!(all[0].depends, ["Category", "Brand"]);
        assert_eq!(order(&all).unwrap(), ["Category", "Brand", "Product"]);
        let cycle = json!({ "entities": { "A": { "fields": "b_id:foreignId" }, "B": { "fields": "a_id:foreignId" } } });
        let e = order(&entities(&cycle).unwrap()).unwrap_err();
        assert!(e.contains("A → B → A"), "{e}");
        // Uma FK para fora do spec nao e dependencia; a auto-referencia tambem nao.
        let solo = json!({ "entities": { "Item": { "fields": "user_id:foreignId,parent_id:unsignedBigInteger" } } });
        assert_eq!(order(&entities(&solo).unwrap()).unwrap(), ["Item"]);
    }

    #[test]
    fn spec_invalido() {
        assert!(entities(&json!({})).unwrap_err().contains("\"entities\""));
        assert!(entities(&json!({ "entities": { "product": { "fields": "a:string" } } })).unwrap_err().contains("PascalCase"));
        assert!(entities(&json!({ "entities": { "Product": { "fields": "" } } })).unwrap_err().contains("is empty"));
        assert!(entities(&json!({ "entities": { "Product": { "fields": "a:banana" } } })).is_err());
    }

    #[test]
    fn o_plano() {
        let plan = steps(&spec(), true).unwrap();
        let labels: Vec<&str> = plan.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "forge Catalog/Category", "forge Catalog/Brand", "forge Catalog/Product", "menu Catalog", "build", "migrate", "config Catalog/Product",
                "menu-sync", "permission:sync --role=admin", "seed Catalog/Brand", "seed Catalog/Product",
            ]
        );
        assert_eq!(plan[1].kind, Kind::Run("ptah:forge".into(), vec!["Brand".into(), "--fields=name:string(60)".into(), "--factory".into(), "--no-menu".into()]));
        assert_eq!(plan[3].kind, Kind::Menu("Catalog".into(), vec![("Category".into(), "categories".into()), ("Product".into(), "products".into())]));
        assert_eq!(describe(&plan[6]), "laravel ptah:config products --non-interactive --column=price:number:renderer=money");
        assert!(describe(&plan[2]).contains("--fields=\"name:string,price:decimal(10,2),category_id:unsignedBigInteger,brand_id:foreignId\"") || describe(&plan[2]).contains("--fields=name:string,price"));
        // Sem migrate: sem seed.
        assert!(!steps(&spec(), false).unwrap().iter().any(|s| s.label.starts_with("seed") || s.label == "migrate"));
    }

    #[test]
    fn grupo_do_menu() {
        let code = menu_source(MENU_FILE, "Catalog", &[("Category".into(), "categories".into())]);
        assert!(code.contains("        catalog(),\n        // ptah:blueprint grupos acima desta linha"));
        assert!(code.contains("MenuItem::group(\"Catalog\").icon(\"bx bx-folder\").children(["));
        assert!(code.contains("        MenuItem::link(\"Categories\", \"/categories\").icon(\"bx bx-file\"),\n        // ptah:blueprint links de Catalog"));
        let again = menu_source(&code, "Catalog", &[("Category".into(), "categories".into()), ("Product".into(), "products".into())]);
        assert_eq!(again.matches("fn catalog()").count(), 1);
        assert_eq!(again.matches("\"/categories\"").count(), 1);
        assert!(again.contains("\"/products\""));
    }
}
