//! `laravel ptah:forge Product --fields="name:string(120),price:decimal(10,2),active:boolean:default(true)"`
//!
//! Gera no projeto do app, a partir dos campos (o mesmo formato do ptah PHP):
//!   - database/migrations/<data>_create_<tabela>_table.rs
//!   - src/models/<entidade>.rs (`#[model]`) e a linha em src/models/mod.rs
//!   - a config da tela em `crud_configs` (o mesmo JSON do ptah PHP)
//!   - a tela em src/ptah_screens.rs, com a pagina `/<tabela>`
//!   - resources/js/pages/Ptah/Crud.tsx (a pagina generica), se faltar
//!
//! Campo: `nome:tipo[:modificador...]`. Tipos: string(n), char(n), text,
//! integer, bigInteger, smallInteger, decimal(p,s), float, double, boolean,
//! date, datetime, timestamp, time, json, jsonb, foreignId. Modificadores:
//! nullable, unique, index, default(valor), label=Rotulo.
//!
//! `--db`: os campos vem de uma tabela que ja existe (sem migration). `--api`: a API
//! JSON e o documento OpenAPI. `--service`: as regras em
//! `src/services/<entidade>.rs`. `--factory`: a factory do model e um seeder (forge_gen).

use std::fs;
use std::path::{Path, PathBuf};

use laravel::console::{Console, command};
use laravel::db::{self, Value as Db, col};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub(crate) struct Field {
    pub(crate) name: String,
    pub(crate) kind: String,
    /// string(n) / char(n): o tamanho; decimal(p,s): (p, s).
    pub(crate) size: Option<u32>,
    pub(crate) scale: Option<(u32, u32)>,
    pub(crate) nullable: bool,
    pub(crate) unique: bool,
    pub(crate) index: bool,
    pub(crate) default: Option<String>,
    pub(crate) label: Option<String>,
    /// enum(a|b|c): os valores (o tipo e `enum`).
    pub(crate) enum_values: Vec<String>,
    /// foreignId: a tabela que a chave referencia (`constrained`), como o PHP.
    pub(crate) foreign: Option<String>,
}

const TYPES: [&str; 18] = [
    "string", "char", "text", "longtext", "integer", "biginteger", "smallinteger", "decimal", "float", "double", "boolean",
    "date", "datetime", "timestamp", "time", "json", "jsonb", "enum",
];

/// Os nomes de tipo do PHP (`FieldDefinition::TYPES` e os apelidos do `SchemaInspector`) no tipo
/// do forge do Rust: um spec do `ptah:blueprint` (ou um `--fields`) escrito para o PHP funciona aqui.
fn canonical_type(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "int" | "integer" | "unsignedinteger" | "uint" | "uint4" | "mediuminteger" | "unsignedmediuminteger" => "integer",
        "bigint" | "biginteger" | "unsignedbiginteger" | "ubigint" | "ubigint8" => "biginteger",
        "smallinteger" | "tinyinteger" | "unsignedsmallinteger" | "unsignedtinyinteger" => "smallinteger",
        "bool" | "boolean" => "boolean",
        other => return TYPES.iter().find(|t| **t == other).copied(),
    })
}

/// A tabela de um `*_id` (o `relatedTable` do PHP): o plural sem o `_id`, com o prefixo `ptah_`
/// nas tabelas que o ptah cria.
pub(crate) fn related_table(name: &str) -> String {
    let table = plural(name.strip_suffix("_id").unwrap_or(name));
    let ptah = ["companies", "departments", "roles", "pages", "page_objects", "role_permissions", "user_roles", "permission_audits"];
    if ptah.contains(&table.as_str()) { format!("ptah_{table}") } else { table }
}

/// A entidade de um `*_id` (o `relatedModel` do PHP): `business_partner_id` -> `BusinessPartner`.
pub(crate) fn related_model(name: &str) -> String {
    studly(name.strip_suffix("_id").unwrap_or(name))
}

/// `Str::studly`.
pub(crate) fn studly(name: &str) -> String {
    name.split(|c: char| c == '_' || c == '-' || c == ' ')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            chars.next().map_or_else(String::new, |c| c.to_uppercase().collect::<String>() + chars.as_str())
        })
        .collect()
}
const RESERVED: [&str; 7] = ["id", "created_at", "updated_at", "deleted_at", "created_by", "updated_by", "deleted_by"];

/// Generates the migration, the model, the config of the screen and its registration.
#[command("ptah:forge")]
pub async fn forge(
    /// The entity, in PascalCase (e.g. Product).
    entity: String,
    /// The fields: "name:type:modifiers,...". Not needed with --db.
    #[arg(long)]
    fields: Option<String>,
    /// The name of the table (default: the plural of the entity in snake_case).
    #[arg(long)]
    table: Option<String>,
    /// Without the trash (deleted_at).
    #[arg(long)]
    no_soft_deletes: bool,
    /// Overwrites the files and the config that already exist.
    #[arg(long)]
    force: bool,
    /// Reads the fields of a table that already exists (information_schema); generates no migration.
    #[arg(long)]
    db: bool,
    /// Generates the JSON API (handlers + routes in src/routes/api.rs) and docs/openapi/<table>.json.
    #[arg(long)]
    api: bool,
    /// Generates src/services/<entity>.rs with the rules of the entity; the JSON API goes through it.
    #[arg(long)]
    service: bool,
    /// Generates the factory of the model and a seeder (database/seeders/<table>.rs).
    #[arg(long)]
    factory: bool,
    /// Keeps the screen out of the automatic menu (`.hide_from_menu()`), like --no-menu in PHP.
    #[arg(long)]
    no_menu: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let root = std::env::current_dir()?;

    if !is_pascal(&entity) {
        console.error(format!("Invalid entity: `{entity}`. Use PascalCase, like Product or OrderItem."));
        return Ok(1);
    }
    let snake = to_snake(&entity);
    let table = table.unwrap_or_else(|| plural(&snake));
    if !is_ident(&table) {
        console.error(format!("Invalid table: `{table}`."));
        return Ok(1);
    }
    let (fields, soft) = if db {
        let (fields, soft) = db_fields(&table).await?;
        if fields.is_empty() {
            console.error(format!("The table `{table}` does not exist in the public schema (or only has the columns of ptah)."));
            return Ok(1);
        }
        (fields, soft)
    } else {
        let Some(spec) = fields.as_deref() else {
            console.error("Give --fields=\"name:type,...\" (or --db to read a table that already exists).");
            return Ok(1);
        };
        match parse_fields(spec) {
            Ok(fields) => (fields, !no_soft_deletes),
            Err(message) => {
                console.error(message);
                return Ok(1);
            }
        }
    };
    if !root.join("Cargo.toml").exists() || !root.join("src").is_dir() {
        console.error("Run the command at the root of the app (where Cargo.toml is).");
        return Ok(1);
    }

    let mut written = Vec::new();

    // Migration: uma so por tabela (a de antes e mantida, a menos de --force). Com --db a
    // tabela ja existe.
    let migrations = root.join("database").join("migrations");
    let existing = find_migration(&migrations, &table);
    match (&existing, force) {
        _ if db => console.info(format!("--db: the table `{table}` already exists; no migration.")),
        (Some(path), false) => console.warn(format!("Migration already exists: {} (kept; --force to redo it).", rel(&root, path))),
        _ => {
            if let Some(old) = &existing {
                fs::remove_file(old)?;
            }
            let stamp = next_migration_stamp(&migrations);
            let path = migrations.join(format!("{stamp}_create_{table}_table.rs"));
            write(&path, &migration(&table, &fields, soft))?;
            written.push(path);
        }
    }

    // Model.
    let model_path = root.join("src").join("models").join(format!("{snake}.rs"));
    if model_path.exists() && !force {
        console.warn(format!("Model already exists: {} (kept; --force to redo it).", rel(&root, &model_path)));
    } else {
        write(&model_path, &model(&entity, &table, &fields, soft))?;
        written.push(model_path.clone());
        append_once(&root.join("src").join("models").join("mod.rs"), &format!("mod {snake};\npub use {snake}::{entity};\n"), &format!("mod {snake};"))?;
    }

    // --factory: a factory no fim do model e o seeder.
    if factory {
        let current = fs::read_to_string(&model_path).unwrap_or_default();
        if current.contains("#[factory(") {
            console.warn(format!("The model {} already has a factory (kept).", rel(&root, &model_path)));
        } else {
            let mut uses = String::from("use laravel::model::{Faker, IntoCreate, create, factory};\n");
            if fields.iter().any(|f| matches!(f.kind.as_str(), "date" | "datetime" | "timestamp")) {
                uses.push_str("#[allow(unused_imports)]\nuse laravel::prelude::*;\n");
            }
            write(&model_path, &format!("{uses}{current}{}", crate::forge_gen::factory(&entity, &fields)))?;
            let mod_rs = root.join("src").join("models").join("mod.rs");
            let mods = fs::read_to_string(&mod_rs).unwrap_or_default();
            let plain = format!("pub use {snake}::{entity};");
            if mods.contains(&plain) {
                write(&mod_rs, &mods.replace(&plain, &format!("pub use {snake}::{{{entity}, {entity}Factory}};")))?;
            }
            console.success(format!("Factory: {entity}::factory() in {}.", rel(&root, &model_path)));
        }
        let seeder_path = root.join("database").join("seeders").join(format!("{table}.rs"));
        if seeder_path.exists() && !force {
            console.warn(format!("Seeder already exists: {} (kept).", rel(&root, &seeder_path)));
        } else {
            write(&seeder_path, &crate::forge_gen::seeder(&entity, &table))?;
            written.push(seeder_path);
            append_once(&root.join("database").join("seeders").join("mod.rs"), &format!("mod {table};\npub use {table}::{table};\n"), &format!("mod {table};"))?;
        }
    }

    // --service: as regras da entidade num arquivo proprio.
    if service {
        let dir = root.join("src").join("services");
        let path = dir.join(format!("{snake}.rs"));
        if path.exists() && !force {
            console.warn(format!("Service already exists: {} (kept).", rel(&root, &path)));
        } else {
            write(&path, &crate::forge_gen::service(&entity, &table, soft))?;
            written.push(path);
        }
        append_once(&dir.join("mod.rs"), &format!("pub mod {snake};\n"), &format!("mod {snake};"))?;
        append_once(&root.join("src").join("lib.rs"), "pub mod services;\n", "mod services;")?;
    }

    // --api: os handlers, as rotas e o OpenAPI.
    if api {
        let module = format!("{snake}_api");
        let handlers = root.join("src").join("http").join("handlers").join(format!("{module}.rs"));
        if handlers.exists() && !force {
            console.warn(format!("Handlers already exist: {} (kept).", rel(&root, &handlers)));
        } else {
            let code = if service {
                crate::forge_gen::api_handlers_with_service(&entity, &table, &fields, soft, &snake)
            } else {
                crate::forge_gen::api_handlers(&entity, &table, &fields, soft)
            };
            write(&handlers, &code)?;
            written.push(handlers);
            append_once(&root.join("src").join("http").join("handlers").join("mod.rs"), &format!("pub mod {module};\n"), &format!("mod {module};"))?;
        }
        let routes = root.join("src").join("routes").join("api.rs");
        let current = fs::read_to_string(&routes).unwrap_or_default();
        let marker = format!("// ptah:forge --api {entity}\n");
        let head = "pub fn routes(route: &mut Router) {\n";
        if current.contains(&marker) {
            console.warn(format!("The routes of `{table}` are already in src/routes/api.rs."));
        } else if let Some(at) = current.find(head) {
            let at = at + head.len();
            write(&routes, &format!("{}{}{}", &current[..at], crate::forge_gen::api_routes(&entity, &table, &module), &current[at..]))?;
            console.success(format!("Routes /api/{table} in src/routes/api.rs."));
            console.warn("The `api` group has no session: change `Authenticate` to `Authenticate::via::<YourGuard>()` (the RequestGuard of the app's token).");
        } else {
            console.warn("`pub fn routes(route: &mut Router)` was not found in src/routes/api.rs; add the routes:");
            console.line(crate::forge_gen::api_routes(&entity, &table, &module));
        }
        let doc = root.join("docs").join("openapi").join(format!("{table}.json"));
        let title = humanize(&plural(&to_snake(&entity)));
        let json = serde_json::to_string_pretty(&crate::forge_gen::openapi(&entity, &table, &title, &fields, soft)).unwrap_or_default();
        write(&doc, &format!("{json}\n"))?;
        written.push(doc);
    }

    // A tela.
    let screens = root.join("src").join("ptah_screens.rs");
    if !screens.exists() {
        write(&screens, SCREENS_FILE)?;
        written.push(screens.clone());
    }
    let hidden = if no_menu { ".hide_from_menu()" } else { "" };
    let line = format!("        Screen::new(\"{table}\", \"{table}\").page(\"/{table}\"){hidden},\n");
    insert_screen(&screens, &table, &line)?;
    append_once(&root.join("src").join("lib.rs"), "pub mod ptah_screens;\n", "mod ptah_screens;")?;

    if crate::install_vue::is_vue(&root) {
        // F5-B: numa app Vue (o @inertiajs/vue3 no package.json), a pagina e o layout em .vue.
        crate::install_vue::forge_pages(&root, &mut written)?;
    } else {
        let page = root.join("resources").join("js").join("pages").join("Ptah").join("Crud.tsx");
        if !page.exists() {
            write(&page, CRUD_PAGE)?;
            written.push(page);
        }
        // O layout que o Crud.tsx importa.
        let layout = root.join("resources").join("js").join("ptah").join("layout.tsx");
        if !layout.exists() {
            write(&layout, LAYOUT_FILE)?;
            written.push(layout);
        }
    }

    // A config da tela.
    let config = crud_config(&entity, &fields);
    let exists = db::table("crud_configs").filter(col("model").eq(table.clone()) & col("route").eq("")).exists().await?;
    if exists && !force {
        console.warn(format!("The config of the screen `{table}` already exists (kept; --force to redo it)."));
    } else {
        db::table("crud_configs").filter(col("model").eq(table.clone()) & col("route").eq("")).delete().await?;
        db::table("crud_configs")
            .insert(
                db::Values::new()
                    .set("model", table.clone())
                    .set("route", "")
                    .set("config", Db::json(config))
                    .set("created_at", crate::dialect::now())
                    .set("updated_at", crate::dialect::now()),
            )
            .await?;
        console.info(format!("Config of the screen `{table}` saved in crud_configs."));
    }

    for path in &written {
        console.success(format!("Created: {}", rel(&root, path)));
    }

    let app_rs = fs::read_to_string(root.join("src").join("app.rs")).unwrap_or_default();
    if !app_rs.contains("ptah_screens::screens()") {
        console.warn("The screens still have to be registered in src/app.rs:");
        console.line("    .with_providers(|p| { p.add(ptah::PtahServiceProvider::new().screens(crate::ptah_screens::screens())); })");
    }
    console.line(format!("Next: `laravel migrate` (or `cargo run -- migrate`), recompile and open /{table}."));

    Ok(0)
}

// ── Campos ────────────────────────────────────────────────────────────────

/// `--db`: os campos de uma tabela que ja existe, e se ela tem lixeira (`deleted_at`).
async fn db_fields(table: &str) -> laravel::Result<(Vec<Field>, bool)> {
    #[derive(laravel::db::FromRow)]
    struct Column {
        column_name: String,
        data_type: String,
        is_nullable: String,
        column_default: Option<String>,
        character_maximum_length: Option<i32>,
        numeric_precision: Option<i32>,
        numeric_scale: Option<i32>,
    }
    let columns: Vec<Column> = if crate::dialect::mysql() {
        let size = |n: Option<i64>| n.and_then(|n| i32::try_from(n).ok());
        crate::dialect::describe(table).await?.into_iter().map(|c| Column {
            column_name: c.name,
            data_type: c.data_type,
            is_nullable: if c.nullable { "YES" } else { "NO" }.into(),
            column_default: c.default,
            character_maximum_length: size(c.length),
            numeric_precision: size(c.precision),
            numeric_scale: size(c.scale),
        }).collect()
    } else { db::table("information_schema.columns")
        .select(["column_name", "data_type", "is_nullable", "column_default", "character_maximum_length", "numeric_precision", "numeric_scale"])
        .filter(col("table_schema").eq("public") & col("table_name").eq(table.to_owned()))
        .order_by(col("ordinal_position").asc())
        .get::<Column>()
        .await? };
    let soft = columns.iter().any(|c| c.column_name == "deleted_at");
    let fields = columns
        .into_iter()
        .filter_map(|c| {
            crate::forge_gen::field_from_column(&crate::forge_gen::DbColumn {
                nullable: c.is_nullable == "YES",
                default: c.column_default,
                length: c.character_maximum_length.map(i64::from),
                precision: c.numeric_precision.map(i64::from),
                scale: c.numeric_scale.map(i64::from),
                name: c.column_name,
                data_type: c.data_type,
            })
        })
        .collect();
    Ok((fields, soft))
}

pub(crate) fn parse_fields(spec: &str) -> Result<Vec<Field>, String> {
    let mut fields = Vec::new();
    for raw in split_top(spec, ',') {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let parts = split_top(raw, ':');
        let name = parts[0].trim().to_owned();
        if !is_ident(&name) {
            return Err(format!("Invalid field: `{name}` (use snake_case)."));
        }
        if RESERVED.contains(&name.as_str()) {
            return Err(format!("`{name}` is filled in by ptah; remove it from --fields."));
        }
        if fields.iter().any(|f: &Field| f.name == name) {
            return Err(format!("Repeated field: `{name}`."));
        }
        let type_spec = parts.get(1).map(|s| s.trim()).unwrap_or("string");
        let (kind, args) = match type_spec.split_once('(') {
            Some((k, rest)) => (k.trim().to_ascii_lowercase(), rest.trim_end_matches(')').to_owned()),
            None => (type_spec.to_ascii_lowercase(), String::new()),
        };
        // foreignId (e `foreign`): a chave com o `constrained` do PHP, para a tabela pelo nome.
        let foreign = matches!(kind.as_str(), "foreignid" | "foreign").then(|| related_table(&name));
        let kind = if foreign.is_some() { "biginteger".to_owned() } else { canonical_type(&kind).map(str::to_owned).unwrap_or(kind) };
        if !TYPES.contains(&kind.as_str()) {
            return Err(format!("Unknown type in `{raw}`: `{kind}`. Types: {} (and the PHP names: unsignedBigInteger, foreignId, tinyInteger...).", TYPES.join(", ")));
        }
        let mut field = Field {
            name,
            size: None,
            scale: None,
            nullable: false,
            unique: false,
            index: false,
            default: None,
            label: None,
            kind: kind.clone(),
            enum_values: Vec::new(),
            foreign,
        };
        let numbers: Vec<u32> = args.split(',').filter_map(|n| n.trim().parse().ok()).collect();
        match kind.as_str() {
            "string" | "char" => field.size = numbers.first().copied().or(Some(255)),
            "decimal" => field.scale = Some((numbers.first().copied().unwrap_or(10), numbers.get(1).copied().unwrap_or(2))),
            "enum" => {
                field.enum_values = args.split('|').map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned).collect();
                if field.enum_values.is_empty() {
                    return Err(format!("`{raw}`: an enum needs its values, like enum(draft|published)."));
                }
            }
            _ => {}
        }
        for modifier in parts.iter().skip(2).map(|m| m.trim()) {
            match modifier {
                "nullable" => field.nullable = true,
                "unique" => field.unique = true,
                "index" => field.index = true,
                m if m.starts_with("default(") && m.ends_with(')') => field.default = Some(m[8..m.len() - 1].trim().to_owned()),
                // A forma sem parenteses do PHP: `:default=true`.
                m if m.starts_with("default=") => field.default = Some(m[8..].trim().to_owned()),
                m if m.starts_with("label=") => field.label = Some(m[6..].trim().to_owned()),
                m if m.starts_with("surname=") => field.label = Some(m[8..].trim().to_owned()),
                "" => {}
                m => return Err(format!("Unknown modifier in `{raw}`: `{m}`.")),
            }
        }
        fields.push(field);
    }
    if fields.is_empty() {
        return Err("Give at least one field in --fields.".into());
    }
    Ok(fields)
}

/// Separa por `sep` fora de parenteses: `decimal(10,2)` fica inteiro.
pub(crate) fn split_top(text: &str, sep: char) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut depth = 0;
    for ch in text.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if ch == sep && depth == 0 {
            parts.push(String::new());
        } else {
            parts.last_mut().unwrap().push(ch);
        }
    }
    parts
}

// ── Codigo gerado ─────────────────────────────────────────────────────────

pub(crate) fn migration(table: &str, fields: &[Field], soft: bool) -> String {
    let mut body = String::from("            table.id();\n");
    for f in fields {
        body.push_str(&format!("            {}\n", column_line(f)));
    }
    body.push_str("            table.timestamps();\n");
    if soft {
        body.push_str("            table.soft_deletes();\n");
    }

    format!(
        "use laravel::db::Transaction;\n\n\
         // Gerado por `ptah:forge`. Migrations do Laravel Rust so andam para frente:\n\
         // para mudar a tabela, crie outra migration (`laravel make:migration`).\n\
         pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {{\n    \
         tx.schema()\n        .create(\"{table}\", |table| {{\n{body}        }})\n        .await\n}}\n"
    )
}

/// A linha do blueprint de um campo (`table.string("name").length(120).unique();`): a migration
/// de criar do forge e a de alterar do `ptah:field`.
pub(crate) fn column_line(f: &Field) -> String {
    // foreignId: a chave com a restricao (o `constrained` + cascade/null do PHP).
    if let Some(target) = &f.foreign {
        return if f.nullable {
            format!("table.foreign_id(\"{}\").nullable().references(\"{target}\").null_on_delete();", f.name)
        } else {
            format!("table.foreign_id(\"{}\").references(\"{target}\").cascade_on_delete();", f.name)
        };
    }
    {
        let method = match f.kind.as_str() {
            "enum" => format!("enumeration(\"{}\", [{}])", f.name, f.enum_values.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>().join(", ")),
            "string" | "char" => format!("{}(\"{}\").length({})", f.kind, f.name, f.size.unwrap_or(255)),
            "text" => format!("text(\"{}\")", f.name),
            "longtext" => format!("long_text(\"{}\")", f.name),
            "integer" => format!("integer(\"{}\")", f.name),
            "biginteger" => format!("big_integer(\"{}\")", f.name),
            "smallinteger" => format!("small_integer(\"{}\")", f.name),
            "decimal" => {
                let (p, s) = f.scale.unwrap_or((10, 2));
                format!("decimal(\"{}\", {p}, {s})", f.name)
            }
            "float" => format!("float(\"{}\")", f.name),
            "double" => format!("double(\"{}\")", f.name),
            "boolean" => format!("boolean(\"{}\")", f.name),
            "date" => format!("date(\"{}\")", f.name),
            "datetime" => format!("date_time(\"{}\")", f.name),
            "timestamp" => format!("timestamp(\"{}\")", f.name),
            "time" => format!("time(\"{}\")", f.name),
            "json" => format!("json(\"{}\")", f.name),
            "jsonb" => format!("jsonb(\"{}\")", f.name),
            _ => unreachable!(),
        };
        let mut line = format!("table.{method}");
        if f.nullable {
            line.push_str(".nullable()");
        }
        if let Some(default) = &f.default {
            line.push_str(&format!(".default({})", rust_literal(default, &f.kind)));
        }
        // Um `*_id` inteiro sem restricao ganha o indice sozinho (o PHP faz igual).
        if f.unique {
            line.push_str(".unique()");
        } else if f.index || (f.kind == "biginteger" && f.name.ends_with("_id")) {
            line.push_str(".index()");
        }
        line.push(';');
        line
    }
}

pub(crate) fn rust_literal(value: &str, kind: &str) -> String {
    let numeric = matches!(kind, "integer" | "biginteger" | "smallinteger" | "decimal" | "float" | "double");
    if kind == "boolean" && matches!(value, "true" | "false") || numeric && value.parse::<f64>().is_ok() {
        value.to_owned()
    } else {
        format!("{:?}", value.trim_matches(|c| c == '\'' || c == '"'))
    }
}

pub(crate) fn model(entity: &str, table: &str, fields: &[Field], soft: bool) -> String {
    let mut uses = vec!["use laravel::model::model;".to_owned(), "use laravel::time::Timestamp;".to_owned()];
    let mut body = String::from("    pub id: i64,\n");
    for f in fields {
        let ty = model_type(f, &mut uses);
        body.push_str(&format!("    pub {}: {ty},\n", f.name));
    }
    body.push_str("    pub created_at: Option<Timestamp>,\n    pub updated_at: Option<Timestamp>,\n");
    if soft {
        body.push_str("    pub deleted_at: Option<Timestamp>,\n");
    }
    uses.sort();
    // O Laravel for Rust deriva a tabela do nome (snake + plural ingles): `Fornecedor` seria
    // `fornecedors`. Quando a tabela e outra, o atributo diz qual (F5-A: o `ptah:map` mostrava
    // `[NO TABLE]` num model gerado com `--table`).
    let attribute = if table == plural(&crate::relations::to_snake(entity)) { "#[model]".to_owned() } else { format!("#[model(table = \"{table}\")]") };

    format!(
        "{}\n\n/// Tabela `{table}` (gerado por `ptah:forge`). A tela le a config em crud_configs;\n\
         /// este model e para o codigo do app (consultas, relacoes, regras).\n\
         {attribute}\npub struct {entity} {{\n{body}}}\n",
        uses.join("\n")
    )
}

/// O tipo do campo no struct do model (com `Option` quando nullable) e os `use` que ele pede.
pub(crate) fn model_type(f: &Field, uses: &mut Vec<String>) -> String {
    {
        let ty = match f.kind.as_str() {
            "string" | "char" | "text" | "longtext" | "enum" => "String",
            "integer" => "i32",
            "biginteger" => "i64",
            "smallinteger" => "i16",
            "decimal" => {
                push_once(uses,"use laravel::numeric::Decimal;");
                "Decimal"
            }
            "float" | "double" => "f64",
            "boolean" => "bool",
            "date" => {
                push_once(uses,"use laravel::time::civil::Date;");
                "Date"
            }
            "datetime" => {
                push_once(uses,"use laravel::time::civil::DateTime;");
                "DateTime"
            }
            "time" => {
                push_once(uses,"use laravel::time::civil::Time;");
                "Time"
            }
            "timestamp" => "Timestamp",
            "json" | "jsonb" => "serde_json::Value",
            _ => "String",
        };
        if f.nullable { format!("Option<{ty}>") } else { ty.to_owned() }
    }
}

fn push_once(list: &mut Vec<String>, line: &str) {
    if !list.iter().any(|l| l == line) {
        list.push(line.to_owned());
    }
}

/// A config da tela no formato do ptah PHP.
/// A config padrao da tela, com as MESMAS chaves de topo do `CrudConfigGenerator` do ptah PHP
/// (`buildConfig`): a exportacao ligada (`defaultExportConfig`), totalizadores desligados, as
/// permissoes padrao (com o `permissionIdentifier` `page{Entidade}`), o cache, os filtros de data
/// (`buildDateRangeFilters`), `customFilters`/`contitionStyles` vazios. O que o Rust ainda nao le
/// (`cacheStrategy`, `tableClass`...) vai igual, para a config ser portavel entre os dois.
///
/// Diferencas deliberadas: `configLinkLinha` vai vazio (o PHP grava `/{plural}/%id%`, uma rota
/// que o forge nao cria: clicar na linha dava 404); as colunas mantem o tipo/renderer do Rust
/// (booleano como switch, texto longo como textarea, `money`) e o `colsRequired` pelo banco.
pub(crate) fn crud_config(entity: &str, fields: &[Field]) -> Value {
    let mut cols = vec![json!({
        "colsNomeFisico": "id", "colsNomeLogico": "ID", "colsTipo": "number", "colsAlign": "text-center", "colsGravar": false,
        "colsRequired": false, "colsIsFilterable": true,
    })];
    for f in fields {
        cols.push(config_col(f));
    }
    let sort = fields.iter().find(|f| matches!(f.kind.as_str(), "string" | "char")).map_or("id".to_owned(), |f| f.name.clone());
    config_rest(entity, fields, cols, &sort)
}

/// A coluna da config de um campo (o `buildColFromField` do PHP): o forge, o `ptah:field`.
pub(crate) fn config_col(f: &Field) -> Value {
    {
        let (tipo, renderer, align) = match f.kind.as_str() {
            "enum" => ("select", None, None),
            "boolean" => ("boolean", Some("boolean"), None),
            "text" | "longtext" => ("textarea", None, None),
            "integer" | "biginteger" | "smallinteger" | "float" | "double" => ("number", None, Some("right")),
            "decimal" if money_name(&f.name) => ("number", Some("money"), Some("right")),
            "decimal" => ("number", None, Some("right")),
            "date" => ("date", None, None),
            "datetime" | "timestamp" => ("datetime-local", None, None),
            "time" => ("time", None, None),
            _ => ("text", None, None),
        };
        let mut rules: Vec<String> = Vec::new();
        match f.kind.as_str() {
            "string" | "char" => rules.push(format!("maxLength:{}", f.size.unwrap_or(255))),
            "integer" | "biginteger" | "smallinteger" => rules.push("integer".into()),
            "decimal" | "float" | "double" => rules.push("numeric".into()),
            _ => {}
        }
        if f.name.contains("email") {
            rules.push("email".into());
        }
        let mut c = json!({
            "colsNomeFisico": f.name,
            "colsNomeLogico": f.label.clone().unwrap_or_else(|| humanize(&f.name)),
            "colsTipo": tipo,
            "colsGravar": true,
            "colsRequired": !f.nullable && f.default.is_none() && f.kind != "boolean",
            "colsValidations": rules,
            "colsIsFilterable": true,
        });
        if let Some(r) = renderer {
            c["colsRenderer"] = json!(r);
        }
        // `mapAlign` do PHP (text-end/text-center/text-start; o Rust le os tres).
        c["colsAlign"] = json!(match (f.kind.as_str(), align) {
            ("boolean", _) => "text-center",
            ("date" | "datetime" | "timestamp", _) => "text-center",
            (_, Some(_)) => "text-end",
            _ => "text-start",
        });
        // Os `colsHelper` do `buildColFromField` (o renderer, quando ha, vence no Rust).
        match f.kind.as_str() {
            "boolean" => c["colsHelper"] = json!("yesOrNot"),
            "date" | "datetime" | "timestamp" => c["colsHelper"] = json!("dateFormat"),
            "decimal" | "float" | "double" if money_name(&f.name) => {
                c["colsHelper"] = json!("currencyFormat");
                c["colsReverse"] = json!(true);
            }
            _ => {}
        }
        // Uma FK: a relacao fica para preencher (como o PHP).
        if f.name.ends_with("_id") {
            c["colsRelacao"] = json!("");
            c["colsRelacaoExibe"] = json!("");
        }
        if let Some(d) = &f.default {
            c["colsDefaultValue"] = match (f.kind.as_str(), d.as_str()) {
                ("boolean", "true") => json!(true),
                ("boolean", "false") => json!(false),
                ("enum", _) => json!(d.trim_matches(|c| c == '\'' || c == '"')),
                _ => d.trim_matches(|c| c == '\'' || c == '"').parse::<f64>().map_or_else(|_| json!(d.trim_matches(|c| c == '\'' || c == '"')), |n| json!(n)),
            };
        }
        // enum(a|b): um select com as opcoes (o `colsSelect` do PHP) na ordem declarada.
        if f.kind == "enum" {
            let mut options = serde_json::Map::new();
            for v in &f.enum_values {
                options.insert(humanize(v), json!(v));
            }
            c["colsSelect"] = Value::Object(options);
            c["colsSelectOrder"] = json!(f.enum_values);
        }
        c
    }
}

fn config_rest(entity: &str, fields: &[Field], cols: Vec<Value>, sort: &str) -> Value {
    let range = json!({ "enableRange": true, "defaultOperator": "BETWEEN", "quickFilters": [], "disableEndDateWhenEquals": true });
    let mut date_filters = serde_json::Map::new();
    for f in fields.iter().filter(|f| matches!(f.kind.as_str(), "date" | "datetime" | "timestamp")) {
        date_filters.insert(f.name.clone(), range.clone());
    }
    date_filters.insert("created_at".into(), range);

    json!({
        "crud": entity,
        "displayName": humanize(&plural(&to_snake(entity))),
        "displayNameSingular": humanize(&to_snake(entity)),
        "totalizador": false,
        "configLinkLinha": "",
        "tableClass": "table table-hover table-condensed table-sm table-bordered table-nowrap align-middle",
        "theadClass": "",
        "cols": cols,
        "customFilters": [],
        "contitionStyles": [],
        "totalizadores": { "enabled": false, "columns": [] },
        "permissions": {
            "create": null, "edit": null, "delete": null, "export": null, "restore": null,
            "showCreateButton": true, "showEditButton": true, "showDeleteButton": true, "showTrashButton": true,
            "permissionIdentifier": format!("page{entity}"),
        },
        "cacheStrategy": { "enabled": true, "ttl": 300, "tags": [] },
        "exportConfig": default_export_config(),
        "dateRangeFilters": date_filters,
        "uiPreferences": {
            "theme": "light", "compactMode": false, "stickyHeader": true, "highlightOnHover": true,
            "perPage": 25, "defaultSort": sort, "defaultDirection": "asc",
        },
    })
}

/// `defaultExportConfig` do PHP: Excel e PDF ligados; a fila (`asyncExport`) e opt-in por tela.
pub(crate) fn default_export_config() -> Value {
    json!({
        "enabled": true, "asyncThreshold": 1000, "maxRows": 10000, "orientation": "landscape",
        "formats": ["excel", "pdf"], "chunkSize": 500, "notificationChannel": "database",
        "asyncExport": { "enabled": false, "excel": true, "pdf": false },
    })
}

fn money_name(name: &str) -> bool {
    ["price", "preco", "valor", "value", "amount", "total", "cost", "custo", "salario", "salary"].iter().any(|w| name.contains(w))
}

/// O rotulo de um campo, pela mesma regra do ptah PHP (LabelHumanizer): sem o
/// `_id` do fim, o dicionario de campos em portugues, senao Title Case. O
/// usuario ajusta o rotulo na config (ou com `label=` em --fields).
pub(crate) fn humanize(name: &str) -> String {
    let normalized = name.strip_suffix("_id").unwrap_or(name).to_ascii_lowercase();
    if let Some(label) = dictionary(&normalized) {
        return label.to_owned();
    }
    normalized
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            chars.next().map_or_else(String::new, |c| c.to_uppercase().collect::<String>() + chars.as_str())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn dictionary(field: &str) -> Option<&'static str> {
    Some(match field {
        "nome" => "Nome",
        "usuario" => "Usuário",
        "usuarios" => "Usuários",
        "email" => "E-mail",
        "e_mail" => "E-mail",
        "senha" => "Senha",
        "cpf" => "CPF",
        "cnpj" => "CNPJ",
        "rg" => "RG",
        "telefone" => "Telefone",
        "celular" => "Celular",
        "endereco" => "Endereço",
        "cep" => "CEP",
        "cidade" => "Cidade",
        "estado" => "Estado",
        "pais" => "País",
        "bairro" => "Bairro",
        "numero" => "Número",
        "complemento" => "Complemento",
        "descricao" => "Descrição",
        "observacao" => "Observação",
        "observacoes" => "Observações",
        "situacao" => "Situação",
        "status" => "Status",
        "codigo" => "Código",
        "preco" => "Preço",
        "valor" => "Valor",
        "estoque" => "Estoque",
        "quantidade" => "Quantidade",
        "data_nascimento" => "Data de Nascimento",
        "razao_social" => "Razão Social",
        "inscricao_estadual" => "Inscrição Estadual",
        "ativo" => "Ativo",
        "categoria" => "Categoria",
        _ => return None,
    })
}

// ── Nomes ────────────────────────────────────────────────────────────────

pub(crate) fn is_pascal(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && name.chars().all(|c| c.is_ascii_alphanumeric())
}

pub(crate) fn is_ident(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

pub(crate) fn to_snake(name: &str) -> String {
    let mut out = String::new();
    for (i, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// Plural ingles simples (como o Laravel faz com o nome da tabela).
pub(crate) fn plural(word: &str) -> String {
    if let Some(stem) = word.strip_suffix('y').filter(|s| !s.ends_with(['a', 'e', 'i', 'o', 'u'])) {
        format!("{stem}ies")
    } else if word.ends_with('s') || word.ends_with('x') || word.ends_with("ch") || word.ends_with("sh") {
        format!("{word}es")
    } else {
        format!("{word}s")
    }
}

// ── Arquivos ──────────────────────────────────────────────────────────────

pub(crate) fn write(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, content)
}

pub(crate) fn append_once(path: &Path, text: &str, marker: &str) -> std::io::Result<()> {
    let current = fs::read_to_string(path).unwrap_or_default();
    if current.contains(marker) {
        return Ok(());
    }
    let sep = if current.is_empty() || current.ends_with('\n') { "" } else { "\n" };
    write(path, &format!("{current}{sep}{text}"))
}

pub(crate) fn insert_screen(path: &Path, table: &str, line: &str) -> std::io::Result<()> {
    let current = fs::read_to_string(path)?;
    if current.contains(&format!("Screen::new(\"{table}\"")) {
        return Ok(());
    }
    let marker = "        // ptah:forge adiciona as telas acima desta linha\n";
    let updated = match current.find(marker) {
        Some(at) => format!("{}{line}{}", &current[..at], &current[at..]),
        None => current.replacen("vec![\n", &format!("vec![\n{line}"), 1),
    };
    write(path, &updated)
}

/// O ultimo carimbo entregue neste processo (epoch, em segundos).
static LAST_STAMP: std::sync::Mutex<i64> = std::sync::Mutex::new(0);

/// O carimbo `%Y_%m_%d_%H%M%S` de uma migration nova, estritamente crescente: depois do ultimo
/// entregue neste processo e do maior que ja esta na pasta (o `nextMigrationTimestamp` do PHP
/// 1.67.3). O `ptah:blueprint` roda um forge por processo, em sequencia: no mesmo segundo,
/// `create_itens` ficaria com o carimbo de `create_marcas`, que ele referencia, e o migrate os
/// ordenaria pelo nome — antes havia uma espera de 1,1 s entre os forges.
pub(crate) fn next_migration_stamp(dir: &Path) -> String {
    let now = laravel::time::Timestamp::now().as_second();
    let newest = fs::read_dir(dir).ok().into_iter().flatten().filter_map(Result::ok).filter_map(|e| stamp_seconds(&e.file_name().to_string_lossy())).max().unwrap_or(0);
    let mut last = LAST_STAMP.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let next = now.max(newest + 1).max(*last + 1);
    *last = next;
    stamp_of(next)
}

/// `2026_12_02_101112_...` → os segundos desde a epoch (UTC, como o `Timestamp::strftime`).
pub(crate) fn stamp_seconds(name: &str) -> Option<i64> {
    let stamp = name.get(..17)?;
    let dt = laravel::time::civil::DateTime::strptime("%Y_%m_%d_%H%M%S", stamp).ok()?;
    Some(dt.to_zoned_datetime(laravel::time::tz::TimeZone::UTC).ok()?.timestamp().as_second())
}

pub(crate) fn stamp_of(seconds: i64) -> String {
    laravel::time::Timestamp::from_second(seconds).map_or_else(|_| laravel::time::Timestamp::now().strftime("%Y_%m_%d_%H%M%S").to_string(), |t| t.strftime("%Y_%m_%d_%H%M%S").to_string())
}

pub(crate) fn find_migration(dir: &Path, table: &str) -> Option<PathBuf> {
    let suffix = format!("_create_{table}_table.rs");
    fs::read_dir(dir).ok()?.filter_map(Result::ok).map(|e| e.path()).find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(&suffix)))
}

pub(crate) fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).display().to_string().replace('\\', "/")
}

pub(crate) const SCREENS_FILE: &str = "//! As telas do ptah. O `ptah:forge` acrescenta as novas; pode editar a vontade\n\
//! (trocar a pagina, por um gate: `.gate(MeuGate)`, tirar uma tela).\n\
\n\
use ptah::Screen;\n\
\n\
pub fn screens() -> Vec<Screen> {\n    \
vec![\n        \
// ptah:forge adiciona as telas acima desta linha\n    \
]\n\
}\n";

/// A pagina de toda tela, dentro do layout do ptah (`resources/js/ptah/layout.tsx`).
/// O idioma vem do servidor (a prop `locale`: `PTAH_LOCALE`).
pub(crate) const CRUD_PAGE: &str = r#"// A pagina de toda tela do ptah (laravel-rust-ptah): a listagem, o formulario e o
// resto vem da API do ptah, pela chave da tela. Gerado por `ptah:forge`; pode editar.
// O layout (sidebar, barra do topo, menu pessoal) e o de resources/js/ptah/layout.tsx:
// fica montado entre as telas, o Inertia troca so o conteudo.
import { PtahCrud, PtahPageHead, words } from '@ptah-ui/kit/react';
import { ptahLayout } from '../../ptah/layout';

export default function Crud({ screen, title, locale }: { screen: string; title: string; locale?: string }) {
    // O cabecalho da pagina do PHP (view.index.stub): o titulo e Dashboard / titulo.
    const crumbs = [{ label: words(locale).dashboard, url: '/dashboard' }, { label: title }];

    return (
        <>
            {title && <PtahPageHead title={title} crumbs={crumbs} />}
            {/* instant: a ultima listagem que esta aba viu aparece na hora e depois e atualizada.
                locale: o idioma do servidor (PTAH_LOCALE). */}
            <PtahCrud key={screen} screen={screen} locale={locale} instant />
        </>
    );
}

Crud.layout = ptahLayout;
"#;

/// O `Crud.tsx` sem a trilha Dashboard / titulo (antes da paridade 2): o `ptah:install` troca se nao foi editado.
pub(crate) const CRUD_PAGE_V3: &str = r#"// A pagina de toda tela do ptah (laravel-rust-ptah): a listagem, o formulario e o
// resto vem da API do ptah, pela chave da tela. Gerado por `ptah:forge`; pode editar.
// O layout (sidebar, barra do topo, menu pessoal) e o de resources/js/ptah/layout.tsx:
// fica montado entre as telas, o Inertia troca so o conteudo.
import { PtahCrud, PtahPageHead } from '@ptah-ui/kit/react';
import { ptahLayout } from '../../ptah/layout';

export default function Crud({ screen, title, locale }: { screen: string; title: string; locale?: string }) {
    return (
        <>
            {title && <PtahPageHead title={title} />}
            {/* instant: a ultima listagem que esta aba viu aparece na hora e depois e atualizada.
                locale: o idioma do servidor (PTAH_LOCALE). */}
            <PtahCrud key={screen} screen={screen} locale={locale} instant />
        </>
    );
}

Crud.layout = ptahLayout;
"#;

/// O `Crud.tsx` com o idioma fixo em pt_BR (antes do `PTAH_LOCALE`): o `ptah:install` troca se nao foi editado.
pub(crate) const CRUD_PAGE_V2: &str = r#"// A pagina de toda tela do ptah (laravel-rust-ptah): a listagem, o formulario e o
// resto vem da API do ptah, pela chave da tela. Gerado por `ptah:forge`; pode editar.
// O layout (sidebar, barra do topo, menu pessoal) e o de resources/js/ptah/layout.tsx:
// fica montado entre as telas, o Inertia troca so o conteudo.
import { PtahCrud, PtahPageHead } from '@ptah-ui/kit/react';
import { ptahLayout } from '../../ptah/layout';

export default function Crud({ screen, title }: { screen: string; title: string }) {
    return (
        <>
            {title && <PtahPageHead title={title} />}
            {/* instant: a ultima listagem que esta aba viu aparece na hora e depois e atualizada. */}
            <PtahCrud key={screen} screen={screen} locale="pt_BR" instant />
        </>
    );
}

Crud.layout = ptahLayout;
"#;

/// O `Crud.tsx` das versoes sem layout: o `ptah:install` troca pelo novo se nao foi editado.
pub(crate) const CRUD_PAGE_V1: &str = "// A pagina de toda tela do ptah (laravel-rust-ptah): a listagem, o formulario e o\n\
// resto vem da API do ptah, pela chave da tela. Gerado por `ptah:forge`.\n\
import { PtahCrud } from '@ptah-ui/kit/react';\n\
import '@ptah-ui/kit/ui.css';\n\
\n\
export default function Crud({ screen, title }: { screen: string; title: string }) {\n    \
return (\n        \
<main style={{ padding: 24 }}>\n            \
<PtahCrud key={screen} screen={screen} locale=\"pt_BR\" title={title} />\n        \
</main>\n    \
);\n\
}\n";

/// O layout do ptah para o Inertia: o `PtahLayout` do @ptah-ui/kit alimentado pela
/// prop `ptah` (shell::layout_props) e navegando pelo router do Inertia.
pub(crate) const LAYOUT_FILE: &str = r#"// O layout do ptah (laravel-rust-ptah): sidebar com o menu, barra do topo (conta,
// sair, perfil, claro/escuro) e o menu pessoal. Gerado por `ptah:install`; pode editar.
//
// E um "persistent layout" do Inertia: fica montado entre as paginas, e um
// clique no menu troca so o conteudo (router.visit), sem recarregar o documento.
// Uma pagina sua usa o mesmo layout assim:
//
//     import { ptahLayout } from '../ptah/layout';
//     export default function Relatorios() { return <h1>Relatorios</h1>; }
//     Relatorios.layout = ptahLayout;
//
// e, no handler, a prop `ptah` desenha o menu ja no primeiro quadro (opcional:
// sem ela o layout busca o menu e o usuario na API):
//
//     inertia::render("Relatorios", props! { ptah => ptah::layout_props(&request).await? })
import { useEffect, useMemo, useState } from 'react';
import type { MouseEvent, ReactNode } from 'react';
import { router, usePage } from '@inertiajs/react';
import { PtahApi, PtahLayout, setNavigationHandler, setSnapshotScope } from '@ptah-ui/kit/react';
import type { PtahBoot } from '@ptah-ui/kit/react';
import '@ptah-ui/kit/ui.css';

/** A prop `ptah` das paginas (laravel-rust-ptah: shell::layout_props). */
export interface PtahShellInfo {
    boot?: PtahBoot | null;
    api?: string;
    brand?: string;
    locale?: string;
    home?: string;
    profile?: string | null;
    logout?: boolean;
    theme_mode?: string | null;
}

/**
 * Vai para `url` pelo Inertia, sem recarregar o documento. Uma resposta que nao
 * e do Inertia (um arquivo, uma pagina que nao e Inertia, um erro) vira um
 * carregamento comum: o pior caso e o comportamento de sempre.
 */
export function visitPtah(url: string): void {
    router.visit(url, {
        onHttpException: () => {
            window.location.assign(url);

            return false;
        },
    });
}

/** Os links da barra do topo (menu da conta, administracao) e da trilha tambem trocam so o conteudo. */
function followChromeLink(event: MouseEvent<HTMLDivElement>): void {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
        return;
    }
    const anchor = (event.target as Element).closest?.('.pl-dropdown a[href], .pl-crumbs a[href]');
    if (!(anchor instanceof HTMLAnchorElement) || (anchor.target && anchor.target !== '_self') || anchor.hasAttribute('download')) {
        return;
    }
    const url = new URL(anchor.href, window.location.href);
    if (url.origin !== window.location.origin || anchor.getAttribute('href')?.startsWith('#')) {
        return;
    }
    event.preventDefault();
    // O dropdown fica aberto no layout montado: o Esc o fecha, como um clique fora.
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    visitPtah(url.href);
}

export function PtahShell({ children }: { children: ReactNode }) {
    const page = usePage<{ ptah?: PtahShellInfo }>();
    // O layout fica montado: vale o que a primeira pagina trouxe (o boot so vem nela).
    const [info] = useState<PtahShellInfo>(() => page.props.ptah ?? {});
    const [busy, setBusy] = useState(false);
    const api = useMemo(() => new PtahApi({ baseUrl: info.api ?? '/ptah/api' }), [info.api]);

    // As listagens guardadas (instant) sao deste usuario.
    useState(() => setSnapshotScope(info.boot?.me?.user?.id, info.boot?.me?.company_id));

    useEffect(() => {
        // Os links das telas (uma linha, o redirecionamento de um salvar) tambem passam pelo Inertia.
        const unhandle = setNavigationHandler(visitPtah);
        const stopStart = router.on('start', () => setBusy(true));
        const stopFinish = router.on('finish', () => setBusy(false));

        return () => {
            unhandle();
            stopStart();
            stopFinish();
        };
    }, []);

    const logout = async () => {
        const answer = await api.logout().catch(() => null);
        // Documento novo: a sessao e o token de CSRF mudaram.
        window.location.assign(answer?.redirect ?? '/login');
    };
    const path = new URL(page.url, window.location.origin).pathname;

    return (
        <div style={{ display: 'contents' }} onClick={followChromeLink}>
            <PtahLayout
                api={api}
                brand={info.brand}
                locale={info.locale}
                path={path}
                onNavigate={visitPtah}
                profileUrl={info.profile ?? undefined}
                onLogout={info.logout ? () => void logout() : undefined}
                themeModeUrl={info.theme_mode ?? undefined}
                boot={info.boot ?? null}
                busy={busy}
            >
                {children}
            </PtahLayout>
        </div>
    );
}

/** `Pagina.layout = ptahLayout`: a pagina dentro do layout do ptah. */
export const ptahLayout = (page: ReactNode) => <PtahShell>{page}</PtahShell>;
"#;

/// O `layout.tsx` com o idioma padrao fixo em pt_BR: o `ptah:install` troca se nao foi editado.
pub(crate) const LAYOUT_FILE_V1: &str = r#"// O layout do ptah (laravel-rust-ptah): sidebar com o menu, barra do topo (conta,
// sair, perfil, claro/escuro) e o menu pessoal. Gerado por `ptah:install`; pode editar.
//
// E um "persistent layout" do Inertia: fica montado entre as paginas, e um
// clique no menu troca so o conteudo (router.visit), sem recarregar o documento.
// Uma pagina sua usa o mesmo layout assim:
//
//     import { ptahLayout } from '../ptah/layout';
//     export default function Relatorios() { return <h1>Relatorios</h1>; }
//     Relatorios.layout = ptahLayout;
//
// e, no handler, a prop `ptah` desenha o menu ja no primeiro quadro (opcional:
// sem ela o layout busca o menu e o usuario na API):
//
//     inertia::render("Relatorios", props! { ptah => ptah::layout_props(&request).await? })
import { useEffect, useMemo, useState } from 'react';
import type { MouseEvent, ReactNode } from 'react';
import { router, usePage } from '@inertiajs/react';
import { PtahApi, PtahLayout, setNavigationHandler, setSnapshotScope } from '@ptah-ui/kit/react';
import type { PtahBoot } from '@ptah-ui/kit/react';
import '@ptah-ui/kit/ui.css';

/** A prop `ptah` das paginas (laravel-rust-ptah: shell::layout_props). */
export interface PtahShellInfo {
    boot?: PtahBoot | null;
    api?: string;
    brand?: string;
    locale?: string;
    home?: string;
    profile?: string | null;
    logout?: boolean;
    theme_mode?: string | null;
}

/**
 * Vai para `url` pelo Inertia, sem recarregar o documento. Uma resposta que nao
 * e do Inertia (um arquivo, uma pagina que nao e Inertia, um erro) vira um
 * carregamento comum: o pior caso e o comportamento de sempre.
 */
export function visitPtah(url: string): void {
    router.visit(url, {
        onHttpException: () => {
            window.location.assign(url);

            return false;
        },
    });
}

/** Os links da barra do topo (menu da conta, administracao) e da trilha tambem trocam so o conteudo. */
function followChromeLink(event: MouseEvent<HTMLDivElement>): void {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
        return;
    }
    const anchor = (event.target as Element).closest?.('.pl-dropdown a[href], .pl-crumbs a[href]');
    if (!(anchor instanceof HTMLAnchorElement) || (anchor.target && anchor.target !== '_self') || anchor.hasAttribute('download')) {
        return;
    }
    const url = new URL(anchor.href, window.location.href);
    if (url.origin !== window.location.origin || anchor.getAttribute('href')?.startsWith('#')) {
        return;
    }
    event.preventDefault();
    // O dropdown fica aberto no layout montado: o Esc o fecha, como um clique fora.
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    visitPtah(url.href);
}

export function PtahShell({ children }: { children: ReactNode }) {
    const page = usePage<{ ptah?: PtahShellInfo }>();
    // O layout fica montado: vale o que a primeira pagina trouxe (o boot so vem nela).
    const [info] = useState<PtahShellInfo>(() => page.props.ptah ?? {});
    const [busy, setBusy] = useState(false);
    const api = useMemo(() => new PtahApi({ baseUrl: info.api ?? '/ptah/api' }), [info.api]);

    // As listagens guardadas (instant) sao deste usuario.
    useState(() => setSnapshotScope(info.boot?.me?.user?.id, info.boot?.me?.company_id));

    useEffect(() => {
        // Os links das telas (uma linha, o redirecionamento de um salvar) tambem passam pelo Inertia.
        const unhandle = setNavigationHandler(visitPtah);
        const stopStart = router.on('start', () => setBusy(true));
        const stopFinish = router.on('finish', () => setBusy(false));

        return () => {
            unhandle();
            stopStart();
            stopFinish();
        };
    }, []);

    const logout = async () => {
        const answer = await api.logout().catch(() => null);
        // Documento novo: a sessao e o token de CSRF mudaram.
        window.location.assign(answer?.redirect ?? '/login');
    };
    const path = new URL(page.url, window.location.origin).pathname;

    return (
        <div style={{ display: 'contents' }} onClick={followChromeLink}>
            <PtahLayout
                api={api}
                brand={info.brand}
                locale={info.locale ?? 'pt_BR'}
                path={path}
                onNavigate={visitPtah}
                profileUrl={info.profile ?? undefined}
                onLogout={info.logout ? () => void logout() : undefined}
                themeModeUrl={info.theme_mode ?? undefined}
                boot={info.boot ?? null}
                busy={busy}
            >
                {children}
            </PtahLayout>
        </div>
    );
}

/** `Pagina.layout = ptahLayout`: a pagina dentro do layout do ptah. */
export const ptahLayout = (page: ReactNode) => <PtahShell>{page}</PtahShell>;
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_com_tabela_fora_da_convencao() {
        assert!(model("Fornecedor", "fornecedores", &[], false).contains("#[model(table = \"fornecedores\")]\npub struct Fornecedor"));
        assert!(model("OrderItem", "order_items", &[], false).contains("#[model]\npub struct OrderItem"));
        assert!(model("Category", "categories", &[], false).contains("#[model]\npub struct Category"));
    }

    #[test]
    fn carimbo_das_migrations_estritamente_crescente() {
        assert_eq!(stamp_seconds("2026_12_02_101112_create_x_table.rs").map(stamp_of).as_deref(), Some("2026_12_02_101112"));
        assert_eq!(stamp_seconds("README.md"), None);
        let dir = std::env::temp_dir().join(format!("ptah-stamp-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // Uma migration "do futuro" na pasta (outro forge no mesmo segundo, ou um relogio
        // adiantado): a nova vem depois dela, sem esperar.
        let ahead = laravel::time::Timestamp::now().as_second() + 30;
        fs::write(dir.join(format!("{}_create_a_table.rs", stamp_of(ahead))), "").unwrap();
        let first = next_migration_stamp(&dir);
        assert_eq!(stamp_seconds(&first), Some(ahead + 1));
        fs::write(dir.join(format!("{first}_create_b_table.rs")), "").unwrap();
        let second = next_migration_stamp(&dir);
        let third = next_migration_stamp(&dir);
        assert!(first < second && second < third, "{first} {second} {third}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn campos() {
        let f = parse_fields("name:string(120),price:decimal(10,2):default(0),active:boolean:default(true),notes:text:nullable,email:string:unique:label=E-mail").unwrap();
        assert_eq!(f.len(), 5);
        assert_eq!(f[0].size, Some(120));
        assert_eq!(f[1].scale, Some((10, 2)));
        assert_eq!(f[1].default.as_deref(), Some("0"));
        assert!(f[3].nullable);
        assert!(f[4].unique);
        assert_eq!(f[4].label.as_deref(), Some("E-mail"));
        assert!(parse_fields("id:integer").is_err());
        assert!(parse_fields("Nome:string").is_err());
        assert!(parse_fields("x:banana").is_err());
        assert!(parse_fields("x:string:sei_la").is_err());
    }

    #[test]
    fn nomes() {
        assert_eq!(to_snake("OrderItem"), "order_item");
        assert_eq!(plural("category"), "categories");
        assert_eq!(plural("box"), "boxes");
        assert_eq!(plural("day"), "days");
        assert_eq!(humanize("credit_limit"), "Credit Limit");
        assert_eq!(humanize("data_nascimento"), "Data de Nascimento");
        assert_eq!(humanize("categoria_id"), "Categoria");
        assert_eq!(humanize("email"), "E-mail");
        assert!(!is_pascal("product"));
    }

    #[test]
    fn migration_e_model() {
        let f = parse_fields("name:string(120):unique,price:decimal(10,2):default(0),active:boolean:default(true),born:date:nullable").unwrap();
        let m = migration("products", &f, true);
        assert!(m.contains("table.string(\"name\").length(120).unique();"));
        assert!(m.contains("table.decimal(\"price\", 10, 2).default(0);"));
        assert!(m.contains("table.boolean(\"active\").default(true);"));
        assert!(m.contains("table.soft_deletes();"));
        let model = model("Product", "products", &f, true);
        assert!(model.contains("pub price: Decimal,"));
        assert!(model.contains("pub born: Option<Date>,"));
        let cfg = crud_config("Product", &f);
        // As chaves de topo do CrudConfigGenerator::buildConfig do PHP, todas.
        let php_keys = [
            "crud", "totalizador", "configLinkLinha", "tableClass", "theadClass", "cols", "customFilters", "contitionStyles",
            "totalizadores", "permissions", "cacheStrategy", "exportConfig", "dateRangeFilters", "uiPreferences",
        ];
        for key in php_keys {
            assert!(cfg.get(key).is_some(), "falta {key}");
        }
        assert_eq!(cfg["exportConfig"], json!({
            "enabled": true, "asyncThreshold": 1000, "maxRows": 10000, "orientation": "landscape",
            "formats": ["excel", "pdf"], "chunkSize": 500, "notificationChannel": "database",
            "asyncExport": { "enabled": false, "excel": true, "pdf": false },
        }));
        assert_eq!(cfg["totalizadores"], json!({ "enabled": false, "columns": [] }));
        assert_eq!(cfg["cacheStrategy"], json!({ "enabled": true, "ttl": 300, "tags": [] }));
        assert_eq!(cfg["permissions"]["permissionIdentifier"], "pageProduct");
        for flag in ["showCreateButton", "showEditButton", "showDeleteButton", "showTrashButton"] {
            assert_eq!(cfg["permissions"][flag], true);
        }
        for gate in ["create", "edit", "delete", "export", "restore"] {
            assert!(cfg["permissions"][gate].is_null());
        }
        assert!(cfg["dateRangeFilters"].get("created_at").is_some() && cfg["dateRangeFilters"].get("born").is_some());
        assert_eq!(cfg["dateRangeFilters"]["born"]["defaultOperator"], "BETWEEN");
        assert!(cfg["cols"].as_array().unwrap().iter().all(|c| c["colsIsFilterable"] == true));
        assert_eq!(cfg["cols"][0]["colsNomeFisico"], "id");
        assert_eq!(cfg["uiPreferences"]["stickyHeader"], true);
        // A tela gerada mostra o botao Exportar (o schema le exportConfig.enabled + formats).
        let screen = crate::screens::Screen::new("products", "products");
        let columns: Vec<(String, String, String)> = vec![("id".into(), "bigint".into(), "NO".into())];
        let built = crate::config::build(&screen, &columns, cfg.clone());
        assert_eq!(crate::export::formats(&built), ["excel", "pdf"]);
        assert_eq!(cfg["cols"][2]["colsRenderer"], "money");
        assert_eq!(cfg["cols"][1]["colsRequired"], true);
        assert_eq!(cfg["cols"][3]["colsRequired"], false);
    }
}
