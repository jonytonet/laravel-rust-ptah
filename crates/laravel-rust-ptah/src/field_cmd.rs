//! `ptah:field Product add discount:decimal(5,2) nullable` — um campo novo numa entidade que o
//! `ptah:forge` gerou, em todo lugar de uma vez (o `FieldCommand` do ptah PHP):
//!
//! - a migration de ALTER (`database/migrations/<data>_add_<campo>_to_<tabela>_table.rs`);
//! - o struct do model (`src/models/<entidade>.rs`) e, se houver, a factory dele;
//! - as fill structs da API (`Store`/`Update` de `src/http/handlers/<entidade>_api.rs`, o par
//!   das requests do PHP) e o `docs/openapi/<tabela>.json` do `--api`;
//! - a coluna em toda `crud_configs` da tela (gravada pelo `crud_store::save`, que valida).
//!
//! O campo usa a sintaxe do `--fields` do forge; os pedacos depois do primeiro viram
//! modificadores (`discount:decimal nullable` funciona). So `add`: renomear ou tirar uma coluna
//! destroi dados — isso fica com quem desenvolve, escrito a mao. Todo arquivo que nao deu para
//! editar (faltando, ou mexido a ponto de nao achar onde a linha vai) sai com ⚠: o comando nunca
//! adivinha o lugar.

use std::fs;
use std::path::Path;

use laravel::console::{Console, command};
use serde_json::{Value, json};

use crate::forge::{self, Field};

/// Uma linha do relatorio: feito, pulado ou para editar a mao.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Done,
    Skip,
    Warn,
}

struct Report(Vec<(Status, String, String)>);

impl Report {
    fn note(&mut self, status: Status, target: impl Into<String>, note: impl Into<String>) {
        self.0.push((status, target.into(), note.into()));
    }
}

/// Adds a field to a generated entity: migration, model, API, config.
#[command("ptah:field")]
pub async fn field(
    /// The entity as it was given to ptah:forge (Product; Catalog/Product is also accepted).
    entity: String,
    /// Only `add`.
    action: String,
    /// name:type[:modifiers] — the syntax of --fields in ptah:forge.
    #[arg(required = true)]
    definition: Vec<String>,
    /// The name of the table, when it is not the one of the model (default: what forge wrote in the model).
    #[arg(long)]
    table: Option<String>,
    /// Does not create the migration.
    #[arg(long)]
    no_migration: bool,
    /// Does not add the column to crud_configs.
    #[arg(long)]
    no_config: bool,
    /// Shows what would change, without writing anything.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    if action != "add" {
        console.error("Only \"add\" is supported. Renaming or dropping a column destroys data — write that migration by hand.");
        return Ok(1);
    }
    let raw = definition.iter().map(|d| d.trim()).filter(|d| !d.is_empty()).collect::<Vec<_>>().join(":");
    let parsed = match forge::parse_fields(&raw) {
        Ok(fields) => fields,
        Err(message) => {
            console.error(message);
            return Ok(1);
        }
    };
    if parsed.len() != 1 {
        console.error(format!("Invalid field \"{raw}\" — expected a field like name:type[:modifiers], with a snake_case name."));
        return Ok(1);
    }
    let field = &parsed[0];
    let entity = entity_name(&entity);
    if !forge::is_pascal(&entity) {
        console.error(format!("Invalid entity: `{entity}`. Use the name given to ptah:forge (PascalCase)."));
        return Ok(1);
    }
    let root = std::env::current_dir()?;
    let snake = forge::to_snake(&entity);
    let model_path = root.join("src").join("models").join(format!("{snake}.rs"));
    let Ok(model_code) = fs::read_to_string(&model_path) else {
        console.error(format!("Model not found: {} — is \"{entity}\" the name given to ptah:forge?", forge::rel(&root, &model_path)));
        return Ok(1);
    };
    let table = table.unwrap_or_else(|| table_of(&model_code).unwrap_or_else(|| forge::plural(&snake)));
    if !forge::is_ident(&table) {
        console.error(format!("Invalid table: `{table}`."));
        return Ok(1);
    }
    let mut report = Report(Vec::new());

    // ── migration ─────────────────────────────────────────────────────────
    if !no_migration {
        migration(&root, field, &table, dry_run, &mut report).await;
    }

    // ── model (e a factory dele) ──────────────────────────────────────────
    let mut uses = Vec::new();
    let ty = forge::model_type(field, &mut uses);
    let mut what = "struct".to_owned();
    let mut after = add_to_struct(&model_code, &entity, &field.name, &ty).map(|code| add_uses(&code, &uses));
    if let Some(code) = after.clone()
        && code.contains(&format!("#[factory({entity})]"))
    {
        what.push_str(" + factory");
        after = add_to_factory(&code, &entity, &field.name, &crate::forge_gen::fake_value(field));
        if let Some(code) = &after
            && matches!(field.kind.as_str(), "date" | "datetime" | "timestamp")
            && !code.contains("use laravel::prelude::*;")
        {
            after = Some(format!("#[allow(unused_imports)]\nuse laravel::prelude::*;\n{code}"));
        }
    }
    apply(&root, &model_path, &model_code, after, &what, dry_run, &mut report);

    // ── API (o par das requests do PHP) ───────────────────────────────────
    let handlers = root.join("src").join("http").join("handlers").join(format!("{snake}_api.rs"));
    if let Ok(before) = fs::read_to_string(&handlers) {
        let rules = crate::forge_gen::validations(field);
        let rust = crate::forge_gen::rust_type(field);
        let after = add_to_struct(&before, &format!("Store{entity}"), &field.name, &rust)
            .map(|c| with_rules(&c, &format!("Store{entity}"), &field.name, &rules))
            .and_then(|c| add_to_struct(&c, &format!("Update{entity}"), &field.name, &format!("Sometimes<{rust}>")))
            .map(|c| with_rules(&c, &format!("Update{entity}"), &field.name, &rules));
        apply(&root, &handlers, &before, after, "Store/Update", dry_run, &mut report);
    }
    let doc = root.join("docs").join("openapi").join(format!("{table}.json"));
    if let Ok(before) = fs::read_to_string(&doc) {
        let after = openapi_with(&before, &entity, field);
        apply(&root, &doc, &before, after, "schema", dry_run, &mut report);
    }

    // ── crud configs ──────────────────────────────────────────────────────
    if !no_config {
        crud_configs(&table, field, dry_run, &mut report).await?;
    }

    Ok(print_report(console, &report, dry_run))
}

/// `Catalog/Product` ou `catalog\product` -> `Product` (o Rust nao tem subpastas de entidade).
fn entity_name(raw: &str) -> String {
    let last = raw.split(['/', '\\']).map(str::trim).filter(|p| !p.is_empty()).next_back().unwrap_or_default();
    if forge::is_pascal(last) { last.to_owned() } else { forge::studly(last) }
}

/// A tabela que o forge escreveu no model (`/// Tabela \`x\``) ou um `#[model(table = "x")]`.
fn table_of(code: &str) -> Option<String> {
    if let Some(at) = code.find("table = \"") {
        let rest = &code[at + 9..];
        return rest.find('"').map(|end| rest[..end].to_owned());
    }
    let at = code.find("Tabela `")?;
    let rest = &code[at + 8..];
    rest.find('`').map(|end| rest[..end].to_owned())
}

async fn migration(root: &Path, field: &Field, table: &str, dry: bool, report: &mut Report) {
    let name = format!("add_{}_to_{table}_table", field.name);
    let dir = root.join("database").join("migrations");
    let exists = fs::read_dir(&dir).ok().into_iter().flatten().filter_map(Result::ok).any(|e| e.file_name().to_string_lossy().ends_with(&format!("_{name}.rs")));
    if exists {
        report.note(Status::Skip, format!("migration {name}"), "already exists");
        return;
    }
    // Sem banco acessivel: gera a migration mesmo assim.
    let mut catalog = crate::catalog::Catalog::default();
    if let Ok(true) = catalog.has_column(table, &field.name).await {
        report.note(Status::Skip, format!("migration {name}"), format!("the column {table}.{} already exists in the database", field.name));
        return;
    }
    let stamp = forge::next_migration_stamp(&dir);
    let path = dir.join(format!("{stamp}_{name}.rs"));
    if !dry && let Err(e) = forge::write(&path, &alter_migration(table, field)) {
        report.note(Status::Warn, forge::rel(root, &path), format!("not written: {e}"));
        return;
    }
    report.note(Status::Done, forge::rel(root, &path), "forward only (Laravel for Rust has no down(): to undo it, write another migration)");
    if !field.nullable && field.default.is_none() {
        report.note(Status::Warn, format!("{table}.{}", field.name), "NOT NULL without a default: the database refuses it on a table with rows — consider nullable or :default(x)");
    }
}

/// A migration de alterar a tabela com o campo novo.
pub(crate) fn alter_migration(table: &str, field: &Field) -> String {
    format!(
        "use laravel::db::Transaction;\n\n\
         // Gerado por `ptah:field`. Migrations do Laravel Rust so andam para frente (nao ha down()):\n\
         // para desfazer, escreva outra migration.\n\
         pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {{\n    \
         tx.schema()\n        .alter(\"{table}\", |table| {{\n            {}\n        }})\n        .await\n}}\n",
        forge::column_line(field)
    )
}

/// O campo dentro de `pub struct {name} {` (antes de `created_at`, senao no fim). None: o struct
/// nao esta la (arquivo mexido a mao). O codigo igual: o campo ja estava.
pub(crate) fn add_to_struct(code: &str, name: &str, field: &str, ty: &str) -> Option<String> {
    let head = format!("pub struct {name} {{");
    let start = code.find(&head)? + head.len();
    let end = start + code[start..].find("\n}")?;
    let body = &code[start..end];
    if body.lines().any(|l| l.trim_start().starts_with(&format!("pub {field}:"))) {
        return Some(code.to_owned());
    }
    let line = format!("    pub {field}: {ty},\n");
    let at = body.find("\n    pub created_at:").map_or(end + 1, |i| start + i + 1);
    Some(format!("{}{line}{}", &code[..at], &code[at..]))
}

/// O `#[validate(..)]` da fill struct logo acima do campo (o forge gera assim).
fn with_rules(code: &str, name: &str, field: &str, rules: &str) -> String {
    if rules.is_empty() {
        return code.to_owned();
    }
    let head = format!("pub struct {name} {{");
    let Some(start) = code.find(&head) else { return code.to_owned() };
    let line = format!("    pub {field}:");
    let Some(rel) = code[start..].find(&line) else { return code.to_owned() };
    let at = start + rel;
    if code[..at].ends_with(rules) {
        return code.to_owned();
    }
    format!("{}{rules}{}", &code[..at], &code[at..])
}

/// Os `use` que o tipo novo pede, depois do ultimo `use` do topo.
fn add_uses(code: &str, uses: &[String]) -> String {
    let missing: Vec<&String> = uses.iter().filter(|u| !code.contains(u.as_str())).collect();
    if missing.is_empty() {
        return code.to_owned();
    }
    let block: String = missing.iter().map(|u| format!("{u}\n")).collect();
    let mut offset = 0;
    let mut last_use_end = None;
    for line in code.split_inclusive('\n') {
        if line.starts_with("use ") {
            last_use_end = Some(offset + line.len());
        } else if line.starts_with("#[model") || line.starts_with("pub struct") {
            break;
        }
        offset += line.len();
    }
    match last_use_end {
        Some(at) => format!("{}{block}{}", &code[..at], &code[at..]),
        None => format!("{block}{code}"),
    }
}

/// O valor do campo na factory (`create!({entity} {` dentro do `impl {entity}Factory`).
pub(crate) fn add_to_factory(code: &str, entity: &str, field: &str, fake: &str) -> Option<String> {
    let start = code.find(&format!("impl {entity}Factory"))?;
    let head = format!("create!({entity} {{\n");
    let at = start + code[start..].find(&head)? + head.len();
    let end = at + code[at..].find("})")?;
    if code[at..end].lines().any(|l| l.trim_start().starts_with(&format!("{field}:"))) {
        return Some(code.to_owned());
    }
    Some(format!("{}            {field}: {fake},\n{}", &code[..at], &code[at..]))
}

/// O campo no `docs/openapi/<tabela>.json` (o modelo e a entrada; obrigatorio sem nulo e default).
fn openapi_with(json_text: &str, entity: &str, field: &Field) -> Option<String> {
    let mut doc: Value = serde_json::from_str(json_text).ok()?;
    let schemas = doc.get_mut("components")?.get_mut("schemas")?;
    let schema = crate::forge_gen::schema_type(field);
    let props = schemas.get_mut(entity)?.get_mut("properties")?.as_object_mut()?;
    if props.contains_key(&field.name) {
        return Some(json_text.to_owned());
    }
    props.insert(field.name.clone(), schema.clone());
    let input = schemas.get_mut(format!("{entity}Input"))?;
    input.get_mut("properties")?.as_object_mut()?.insert(field.name.clone(), schema);
    if !field.nullable && field.default.is_none()
        && let Some(Value::Array(required)) = input.get_mut("required")
    {
        required.push(json!(field.name));
    }
    Some(format!("{}\n", serde_json::to_string_pretty(&doc).ok()?))
}

async fn crud_configs(table: &str, field: &Field, dry: bool, report: &mut Report) -> laravel::Result<()> {
    let rows: Vec<_> = crate::crud_store::all().await?.into_iter().filter(|r| r.model == table).collect();
    if rows.is_empty() {
        report.note(Status::Warn, format!("crud_config {table}"), "none — add the column with ptah:config");
        return Ok(());
    }
    let col = forge::config_col(field);
    for row in rows {
        let label = format!("crud_config {table}{}", if row.route.is_empty() { String::new() } else { format!(" [{}]", row.route) });
        let mut config = row.config.clone();
        let has = config.get("cols").and_then(Value::as_array).is_some_and(|cols| cols.iter().any(|c| c.get("colsNomeFisico").and_then(Value::as_str) == Some(field.name.as_str())));
        if has {
            report.note(Status::Skip, label, "column already configured");
            continue;
        }
        if !config.is_object() {
            config = json!({});
        }
        match config.get_mut("cols") {
            Some(Value::Array(cols)) => cols.push(col.clone()),
            _ => config["cols"] = json!([col.clone()]),
        }
        if !dry && let Err(e) = crate::crud_store::save(table, &config, &row.route).await? {
            report.note(Status::Warn, label, format!("the config was refused: {e}"));
            continue;
        }
        report.note(Status::Done, label, format!("column {} \"{}\"", col["colsTipo"].as_str().unwrap_or_default(), col["colsNomeLogico"].as_str().unwrap_or_default()));
    }
    Ok(())
}

fn apply(root: &Path, path: &Path, before: &str, after: Option<String>, what: &str, dry: bool, report: &mut Report) {
    let target = forge::rel(root, path);
    let Some(after) = after else {
        report.note(Status::Warn, target, format!("{what}: the place the generator writes to was not found — edit it by hand"));
        return;
    };
    if after == before {
        report.note(Status::Skip, target, format!("{what}: already there"));
        return;
    }
    if !dry && let Err(e) = forge::write(path, &after) {
        report.note(Status::Warn, target, format!("{what}: not written ({e})"));
        return;
    }
    report.note(Status::Done, target, what);
}

fn print_report(console: &mut Console, report: &Report, dry: bool) -> u8 {
    for (status, target, note) in &report.0 {
        let mark = match status {
            Status::Done => "✔",
            Status::Skip => "·",
            Status::Warn => "⚠",
        };
        console.line(format!("  {mark} {target}  {note}"));
    }
    let pending = report.0.iter().filter(|(s, ..)| *s == Status::Warn).count();
    let mut tail = if dry { "Dry run — nothing written. ".to_owned() } else { String::new() };
    tail.push_str(&if pending > 0 { format!("{pending} item(s) to edit by hand (⚠).") } else { "Next: recompile and run `migrate`.".to_owned() });
    console.line("");
    console.line(tail);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL: &str = "use laravel::model::model;\nuse laravel::time::Timestamp;\n\n/// Tabela `products` (gerado por `ptah:forge`).\n#[model]\npub struct Product {\n    pub id: i64,\n    pub name: String,\n    pub created_at: Option<Timestamp>,\n    pub updated_at: Option<Timestamp>,\n}\n";

    fn one(spec: &str) -> Field {
        forge::parse_fields(spec).unwrap().remove(0)
    }

    #[test]
    fn migration_de_alter() {
        let m = alter_migration("products", &one("discount:decimal(5,2):nullable"));
        assert!(m.contains(".alter(\"products\", |table| {"));
        assert!(m.contains("table.decimal(\"discount\", 5, 2).nullable();"));
        let fk = alter_migration("products", &one("category_id:foreignId"));
        assert!(fk.contains("table.foreign_id(\"category_id\").references(\"categories\").cascade_on_delete();"));
        let fk = alter_migration("products", &one("category_id:foreignId:nullable"));
        assert!(fk.contains(".nullable().references(\"categories\").null_on_delete();"));
        let e = alter_migration("posts", &one("status:enum(draft|published):default(draft)"));
        assert!(e.contains("table.enumeration(\"status\", [\"draft\", \"published\"]).default(\"draft\");"), "{e}");
        assert!(alter_migration("x", &one("user_id:unsignedBigInteger")).contains("table.big_integer(\"user_id\").index();"));
    }

    #[test]
    fn struct_do_model() {
        let mut uses = Vec::new();
        let f = one("discount:decimal(5,2):nullable");
        let ty = forge::model_type(&f, &mut uses);
        let code = add_uses(&add_to_struct(MODEL, "Product", "discount", &ty).unwrap(), &uses);
        assert!(code.contains("    pub name: String,\n    pub discount: Option<Decimal>,\n    pub created_at:"));
        assert!(code.contains("use laravel::time::Timestamp;\nuse laravel::numeric::Decimal;\n"));
        // De novo: nada muda.
        assert_eq!(add_to_struct(&code, "Product", "discount", &ty).unwrap(), code);
        assert!(add_to_struct("pub struct Outro {\n}\n", "Product", "x", "i32").is_none());
        // Sem created_at: no fim do struct.
        let plain = add_to_struct("pub struct Store {\n    pub a: i32,\n}\n", "Store", "b", "String").unwrap();
        assert_eq!(plain, "pub struct Store {\n    pub a: i32,\n    pub b: String,\n}\n");
        assert_eq!(table_of(MODEL).as_deref(), Some("products"));
        assert_eq!(entity_name("Catalog/Product"), "Product");
        assert_eq!(entity_name("order_item"), "OrderItem");
    }

    #[test]
    fn factory_e_api() {
        let model = format!("{MODEL}{}", crate::forge_gen::factory("Product", &[one("name:string")]));
        let code = add_to_factory(&model, "Product", "active", "fake.boolean(80)").unwrap();
        assert!(code.contains("create!(Product {\n            active: fake.boolean(80),\n            name:"));
        assert_eq!(add_to_factory(&code, "Product", "active", "x").unwrap(), code);
        // Uma FK que aceita nulo fica nula na factory (o pai pode nao ter linha).
        assert_eq!(crate::forge_gen::fake_value(&one("serie_id:foreignId:nullable")), "None");
        assert_eq!(crate::forge_gen::fake_value(&one("serie_id:foreignId")), "1");
        assert_eq!(crate::forge_gen::fake_value(&one("tipo:enum(a|b)")), "\"a\".to_owned()");
        let api = crate::forge_gen::api_handlers("Product", "products", &[one("name:string(120)")], true);
        let f = one("sku:string(20)");
        let ty = crate::forge_gen::rust_type(&f);
        let rules = crate::forge_gen::validations(&f);
        let out = with_rules(&add_to_struct(&api, "StoreProduct", "sku", &ty).unwrap(), "StoreProduct", "sku", &rules);
        assert!(out.contains("    #[validate(required, max_length(20))]\n    pub sku: String,\n}"), "{out}");
        let doc = serde_json::to_string_pretty(&crate::forge_gen::openapi("Product", "products", "Produtos", &[one("name:string")], true)).unwrap();
        let doc = openapi_with(&doc, "Product", &f).unwrap();
        let v: Value = serde_json::from_str(&doc).unwrap();
        assert_eq!(v["components"]["schemas"]["ProductInput"]["required"], json!(["name", "sku"]));
    }
}
