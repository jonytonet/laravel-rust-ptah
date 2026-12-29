//! Os geradores opcionais do `ptah:forge` (o `--db`, `--api` e `--factory` do ptah PHP):
//!
//! - `--db`: os campos de uma tabela que ja existe, lidos do `information_schema` (o
//!   SchemaInspector do PHP); sem migration (a tabela ja esta la);
//! - `--api`: os handlers JSON da entidade (index paginado, show, store, update, destroy),
//!   com fill structs validadas, as rotas no `src/routes/api.rs` (grupo `api`: sem sessao,
//!   atras do `Authenticate` — o app registra o guard do token) e um documento OpenAPI 3.1
//!   em `docs/openapi/<tabela>.json`;
//! - `--factory`: a `#[factory]` do model (valores do Faker pelo tipo e pelo nome do campo)
//!   e um `#[seeder]` com 10 registros em `database/seeders/<tabela>.rs`.
//!
//! Tudo aqui e texto puro (testado sem banco); o comando grava os arquivos.

use serde_json::{Map, Value, json};

use crate::forge::Field;

// ── --db ────────────────────────────────────────────────────────────────────

/// Uma coluna do `information_schema.columns`.
#[derive(Debug, Clone, Default)]
pub struct DbColumn {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub length: Option<i64>,
    pub precision: Option<i64>,
    pub scale: Option<i64>,
}

/// As colunas que o ptah preenche (nunca viram campo).
pub const AUTOMATIC: [&str; 7] = ["id", "created_at", "updated_at", "deleted_at", "created_by", "updated_by", "deleted_by"];

/// O campo do forge de uma coluna real; None para as automaticas.
pub fn field_from_column(c: &DbColumn) -> Option<Field> {
    if AUTOMATIC.contains(&c.name.as_str()) {
        return None;
    }
    let to_u32 = |v: Option<i64>| v.and_then(|n| u32::try_from(n).ok());
    let (kind, size, scale) = match c.data_type.as_str() {
        "character varying" => ("string", to_u32(c.length).or(Some(255)), None),
        "character" => ("char", to_u32(c.length).or(Some(1)), None),
        "text" | "citext" => ("text", None, None),
        "integer" => ("integer", None, None),
        "bigint" => ("biginteger", None, None),
        "smallint" => ("smallinteger", None, None),
        "numeric" => ("decimal", None, Some((to_u32(c.precision).unwrap_or(10), to_u32(c.scale).unwrap_or(2)))),
        "real" => ("float", None, None),
        "double precision" => ("double", None, None),
        "boolean" => ("boolean", None, None),
        "date" => ("date", None, None),
        "timestamp without time zone" => ("datetime", None, None),
        "timestamp with time zone" => ("timestamp", None, None),
        "time without time zone" => ("time", None, None),
        "json" => ("json", None, None),
        "jsonb" => ("jsonb", None, None),
        _ => ("text", None, None),
    };
    Some(Field {
        name: c.name.clone(),
        kind: kind.to_owned(),
        size,
        scale,
        nullable: c.nullable,
        unique: false,
        index: false,
        default: c.default.as_deref().and_then(default_literal),
        label: None,
        enum_values: Vec::new(),
        foreign: None,
    })
}

/// O DEFAULT do PostgreSQL como o forge o escreve: `'ativo'::character varying` → `ativo`,
/// `true`, `0`; uma expressao (`nextval(..)`, `now()`) nao vira default de formulario.
pub fn default_literal(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.contains('(') {
        return None;
    }
    let value = raw.split("::").next().unwrap_or(raw).trim();
    let value = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')).map_or_else(|| value.to_owned(), |v| v.replace("''", "'"));
    if value.eq_ignore_ascii_case("null") { None } else { Some(value) }
}

// ── --api ───────────────────────────────────────────────────────────────────

/// O tipo Rust de um campo (o mesmo do model gerado).
pub fn rust_type(f: &Field) -> String {
    let base = match f.kind.as_str() {
        "string" | "char" | "text" | "longtext" | "enum" => "String",
        "integer" => "i32",
        "biginteger" => "i64",
        "smallinteger" => "i16",
        "decimal" => "laravel::numeric::Decimal",
        "float" | "double" => "f64",
        "boolean" => "bool",
        "date" => "laravel::time::civil::Date",
        "datetime" => "laravel::time::civil::DateTime",
        "time" => "laravel::time::civil::Time",
        "timestamp" => "laravel::time::Timestamp",
        _ => "serde_json::Value",
    };
    if f.nullable { format!("Option<{base}>") } else { base.to_owned() }
}

pub(crate) fn validations(f: &Field) -> String {
    let mut rules = Vec::new();
    if !f.nullable && matches!(f.kind.as_str(), "string" | "char" | "text" | "longtext") {
        rules.push("required".to_owned());
    }
    if let (Some(size), true) = (f.size, matches!(f.kind.as_str(), "string" | "char")) {
        rules.push(format!("max_length({size})"));
    }
    if f.name.contains("email") && matches!(f.kind.as_str(), "string" | "char") {
        rules.push("email".to_owned());
    }
    if rules.is_empty() { String::new() } else { format!("    #[validate({})]\n", rules.join(", ")) }
}

/// O modulo dos handlers JSON (`src/http/handlers/<entidade>_api.rs`).
pub fn api_handlers(entity: &str, table: &str, fields: &[Field], soft: bool) -> String {
    let mut store = String::new();
    let mut update = String::new();
    for f in fields {
        let ty = rust_type(f);
        store.push_str(&validations(f));
        store.push_str(&format!("    pub {}: {ty},\n", f.name));
        update.push_str(&validations(f));
        update.push_str(&format!("    pub {}: Sometimes<{ty}>,\n", f.name));
    }
    let live = if soft { format!(".filter({entity}::deleted_at.is_null())") } else { String::new() };
    let delete = if soft {
        "    // A tabela tem lixeira: a API marca `deleted_at`, como a tela do ptah.\n    update!(item { deleted_at: laravel::now() }).await?;\n".to_owned()
    } else {
        "    item.delete().await?;\n".to_owned()
    };
    format!(
        r#"//! A API JSON de `{table}` (gerado por `ptah:forge --api`; pode editar).
//!
//! Rotas em src/routes/api.rs (grupo `api`, prefixo `/api`, sem sessao): GET/POST
//! `/api/{table}`, GET/PUT/DELETE `/api/{table}/{{id}}`. O grupo `api` nao tem sessao:
//! troque o `Authenticate` das rotas por `Authenticate::via::<SeuGuard>()` (o `RequestGuard`
//! do token do app) — sem guard, o Laravel Rust responde 500 e diz isso no log.
//! O contrato esta em docs/openapi/{table}.json.

use laravel::http::{{Created, NoContent}};
use laravel::model::{{create, update}};
use laravel::pagination::Paginator;
use laravel::prelude::*;
use laravel::validation::Sometimes;

use crate::models::{entity};

/// O que o POST grava: so estes campos (o resto do corpo e ignorado).
#[laravel::input(fills = {entity})]
#[validate(authenticated)]
pub struct Store{entity} {{
{store}}}

/// O PUT: so os campos enviados mudam.
#[laravel::input(fills = {entity})]
#[validate(authenticated)]
pub struct Update{entity} {{
{update}}}

/// `GET /api/{table}?page=N`: 25 por pagina, pela chave.
pub async fn index() -> laravel::Result<Json<Paginator<{entity}>>> {{
    let page = {entity}::query(){live}.order_by({entity}::id).paginate(25).await?;
    Ok(Json(page))
}}

pub async fn show(Params(id): Params<i64>) -> laravel::Result<Json<{entity}>> {{
    Ok(Json(find(id).await?))
}}

pub async fn store(Valid(input): Valid<Store{entity}>) -> laravel::Result<Created<{entity}>> {{
    let item = create!({entity} {{ ..input }}).await?;
    Ok(Created(item))
}}

pub async fn update(Params(id): Params<i64>, Valid(input): Valid<Update{entity}>) -> laravel::Result<Json<{entity}>> {{
    let mut item = find(id).await?;
    update!(item {{ ..input }}).await?;
    Ok(Json(item))
}}

pub async fn destroy(Params(id): Params<i64>) -> laravel::Result<NoContent> {{
    #[allow(unused_mut)]
    let mut item = find(id).await?;
{delete}    Ok(NoContent)
}}

/// O registro, ou 404 (um da lixeira tambem e 404).
async fn find(id: i64) -> laravel::Result<{entity}> {{
    match {entity}::query().filter({entity}::id.eq(id)){live}.first().await? {{
        Some(item) => Ok(item),
        None => Err(laravel::abort(404)),
    }}
}}
"#
    )
}

/// `--service`: os mesmos handlers, com a leitura e a gravacao em `src/services/<entidade>.rs`.
/// Os structs `Store`/`Update` ficam aqui (o `ptah:field` mexe neles).
pub fn api_handlers_with_service(entity: &str, table: &str, fields: &[Field], soft: bool, snake: &str) -> String {
    let code = api_handlers(entity, table, fields, soft);
    let (head, _) = code.split_once("/// `GET /api/").unwrap_or((code.as_str(), ""));
    let head = head
        .replace("use laravel::model::{create, update};\n", "")
        .replace(&format!("use crate::models::{entity};\n"), &format!("use crate::models::{entity};\nuse crate::services::{snake} as service;\n"));
    format!(
        r#"{head}/// `GET /api/{table}?page=N`: 25 per page, by key. The rules are in src/services/{snake}.rs.
pub async fn index() -> laravel::Result<Json<Paginator<{entity}>>> {{
    Ok(Json(service::list(25).await?))
}}

pub async fn show(Params(id): Params<i64>) -> laravel::Result<Json<{entity}>> {{
    Ok(Json(service::find(id).await?))
}}

pub async fn store(Valid(input): Valid<Store{entity}>) -> laravel::Result<Created<{entity}>> {{
    Ok(Created(service::create(input).await?))
}}

pub async fn update(Params(id): Params<i64>, Valid(input): Valid<Update{entity}>) -> laravel::Result<Json<{entity}>> {{
    let mut item = service::find(id).await?;
    service::update(&mut item, input).await?;
    Ok(Json(item))
}}

pub async fn destroy(Params(id): Params<i64>) -> laravel::Result<NoContent> {{
    let item = service::find(id).await?;
    service::delete(item).await?;
    Ok(NoContent)
}}
"#
    )
}

/// `--service`: `src/services/<entidade>.rs`.
pub fn service(entity: &str, table: &str, soft: bool) -> String {
    let live = if soft { format!(".filter({entity}::deleted_at.is_null())") } else { String::new() };
    let (doc, arg, delete) = if soft {
        ("Moves the record to the trash.", "mut item", "    update!(item { deleted_at: laravel::now() }).await?;\n")
    } else {
        ("Deletes the record.", "item", "    item.delete().await?;\n")
    };
    format!(
        r#"//! The rules of {table}. The JSON API goes through this file, and so can jobs, commands, and
//! other handlers.

use laravel::model::{{Fill, create, update}};
use laravel::pagination::Paginator;
use laravel::prelude::*;

use crate::models::{entity};

/// The page of {table} the request asks for, by key.
pub async fn list(per_page: u64) -> laravel::Result<Paginator<{entity}>> {{
    Ok({entity}::query(){live}.order_by({entity}::id).paginate(per_page).await?)
}}

/// The record, or an error that answers with 404.
pub async fn find(id: i64) -> laravel::Result<{entity}> {{
    match {entity}::query().filter({entity}::id.eq(id)){live}.first().await? {{
        Some(item) => Ok(item),
        None => Err(laravel::abort(404)),
    }}
}}

/// `data` is any struct with `#[laravel::input(fills = {entity})]` or `#[derive(Fill)]`.
pub async fn create(data: impl Fill<{entity}>) -> laravel::Result<{entity}> {{
    Ok(create!({entity} {{ ..data }}).await?)
}}

/// Changes only the columns `data` sets.
pub async fn update(item: &mut {entity}, data: impl Fill<{entity}>) -> laravel::Result<()> {{
    update!(item {{ ..data }}).await?;
    Ok(())
}}

/// {doc}
pub async fn delete({arg}: {entity}) -> laravel::Result<()> {{
{delete}    Ok(())
}}
"#
    )
}

/// O bloco de rotas que entra em `src/routes/api.rs`.
pub fn api_routes(entity: &str, table: &str, module: &str) -> String {
    format!(
        "    // ptah:forge --api {entity}\n    route.middleware(laravel::auth::Authenticate).group(|route| {{\n        \
         route.get(\"/{table}\", crate::http::handlers::{module}::index);\n        \
         route.post(\"/{table}\", crate::http::handlers::{module}::store);\n        \
         route.get(\"/{table}/{{id}}\", crate::http::handlers::{module}::show);\n        \
         route.put(\"/{table}/{{id}}\", crate::http::handlers::{module}::update);\n        \
         route.delete(\"/{table}/{{id}}\", crate::http::handlers::{module}::destroy);\n    }});\n"
    )
}

pub(crate) fn schema_type(f: &Field) -> Value {
    let mut s = match f.kind.as_str() {
        "string" | "char" => {
            let mut s = json!({ "type": "string" });
            if let Some(n) = f.size {
                s["maxLength"] = json!(n);
            }
            if f.name.contains("email") {
                s["format"] = json!("email");
            }
            s
        }
        "text" | "longtext" => json!({ "type": "string" }),
        "enum" => json!({ "type": "string", "enum": f.enum_values }),
        "integer" | "smallinteger" => json!({ "type": "integer", "format": "int32" }),
        "biginteger" => json!({ "type": "integer", "format": "int64" }),
        // Decimal vai como texto (um float perderia centavos).
        "decimal" => json!({ "type": "string", "format": "decimal", "example": "10.50" }),
        "float" | "double" => json!({ "type": "number" }),
        "boolean" => json!({ "type": "boolean" }),
        "date" => json!({ "type": "string", "format": "date" }),
        "datetime" | "timestamp" => json!({ "type": "string", "format": "date-time" }),
        "time" => json!({ "type": "string", "format": "time" }),
        _ => json!({}),
    };
    if f.nullable {
        if let Some(t) = s.get("type").cloned() {
            s["type"] = json!([t, "null"]);
        }
    }
    s
}

/// O documento OpenAPI 3.1 da API gerada.
pub fn openapi(entity: &str, table: &str, title: &str, fields: &[Field], soft: bool) -> Value {
    let mut props = Map::new();
    props.insert("id".into(), json!({ "type": "integer", "format": "int64", "readOnly": true }));
    let mut input = Map::new();
    for f in fields {
        props.insert(f.name.clone(), schema_type(f));
        input.insert(f.name.clone(), schema_type(f));
    }
    for stamp in ["created_at", "updated_at"].into_iter().chain(soft.then_some("deleted_at")) {
        props.insert(stamp.into(), json!({ "type": ["string", "null"], "format": "date-time", "readOnly": true }));
    }
    let required: Vec<&str> = fields.iter().filter(|f| !f.nullable && f.default.is_none()).map(|f| f.name.as_str()).collect();
    let item = format!("#/components/schemas/{entity}");
    let id_param = json!([{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer", "format": "int64" } }]);
    let invalid = json!({ "description": "Invalid data", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ValidationError" } } } });
    let not_found = json!({ "description": "Not found" });
    let body = |schema: &str| json!({ "required": true, "content": { "application/json": { "schema": { "$ref": format!("#/components/schemas/{schema}") } } } });
    let one = json!({ "description": "OK", "content": { "application/json": { "schema": { "$ref": item } } } });
    json!({
        "openapi": "3.1.0",
        "info": { "title": format!("{title} (ptah:forge --api)"), "version": "1.0.0" },
        "servers": [{ "url": "/api" }],
        "security": [{ "bearer": [] }],
        "paths": {
            format!("/{table}"): {
                "get": {
                    "operationId": format!("list{entity}"), "summary": format!("List {table} (25 per page)"),
                    "parameters": [{ "name": "page", "in": "query", "schema": { "type": "integer", "minimum": 1 } }],
                    "responses": { "200": { "description": "One page", "content": { "application/json": { "schema": {
                        "type": "object", "properties": { "data": { "type": "array", "items": { "$ref": item } } } } } } } }
                },
                "post": {
                    "operationId": format!("create{entity}"), "requestBody": body(&format!("{entity}Input")),
                    "responses": { "201": { "description": "Created", "content": { "application/json": { "schema": { "$ref": item } } } }, "422": invalid }
                }
            },
            format!("/{table}/{{id}}"): {
                "parameters": id_param,
                "get": { "operationId": format!("show{entity}"), "responses": { "200": one, "404": not_found } },
                "put": {
                    "operationId": format!("update{entity}"), "description": "Only the fields sent change.",
                    "requestBody": body(&format!("{entity}Input")),
                    "responses": { "200": one, "404": not_found, "422": invalid }
                },
                "delete": {
                    "operationId": format!("delete{entity}"),
                    "description": if soft { "Sets deleted_at (trash)." } else { "Deletes the record." },
                    "responses": { "204": { "description": "Deleted" }, "404": not_found }
                }
            }
        },
        "components": {
            "securitySchemes": { "bearer": { "type": "http", "scheme": "bearer" } },
            "schemas": {
                entity: { "type": "object", "properties": props },
                format!("{entity}Input"): { "type": "object", "properties": input, "required": required },
                "ValidationError": { "type": "object", "properties": {
                    "message": { "type": "string" },
                    "errors": { "type": "object", "additionalProperties": { "type": "array", "items": { "type": "string" } } } } }
            }
        }
    })
}

// ── --factory ───────────────────────────────────────────────────────────────

/// O valor do Faker de um campo, pelo nome e pelo tipo.
pub fn fake_value(f: &Field) -> String {
    let name = f.name.as_str();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    match f.kind.as_str() {
        "string" | "char" => {
            let size = f.size.unwrap_or(255) as usize;
            let unique = if f.unique { "unique()." } else { "" };
            if size < 12 {
                return format!("fake.{unique}alphanumeric({})", size.clamp(1, 8));
            }
            if has(&["email"]) {
                format!("fake.{unique}email()")
            } else if has(&["phone", "telefone", "celular", "fone"]) {
                "fake.phone_number()".to_owned()
            } else if has(&["city", "cidade"]) {
                "fake.city()".to_owned()
            } else if has(&["company", "empresa", "razao"]) {
                format!("fake.{unique}company()")
            } else if has(&["url", "site", "link"]) {
                format!("fake.{unique}url()")
            } else if has(&["name", "nome"]) {
                format!("fake.{unique}name()")
            } else if f.unique {
                format!("fake.unique().alphanumeric({})", size.min(12))
            } else if size < 40 {
                "fake.word()".to_owned()
            } else {
                "fake.words(3)".to_owned()
            }
        }
        "text" | "longtext" => "fake.paragraph()".to_owned(),
        "enum" => format!("{:?}.to_owned()", f.enum_values.first().map_or("", String::as_str)),
        // Uma chave estrangeira: o registro 1 (troque pela factory da relacao); a que aceita nulo
        // fica nula, como o `fakerExpression` do PHP (o pai pode nao ter linha nenhuma).
        "integer" | "biginteger" | "smallinteger" if name.ends_with("_id") && f.nullable => "None".to_owned(),
        "integer" | "biginteger" | "smallinteger" if name.ends_with("_id") => "1".to_owned(),
        "integer" => "fake.number::<i32>(1..=1000)".to_owned(),
        "biginteger" => "fake.number::<i64>(1..=1000)".to_owned(),
        "smallinteger" => "fake.number::<i16>(1..=100)".to_owned(),
        "decimal" => {
            let (precision, scale) = f.scale.unwrap_or((10, 2));
            let digits = precision.saturating_sub(scale).min(6);
            let top = 10i64.pow(digits).saturating_sub(1).clamp(1, 1000);
            format!("fake.decimal(0..{top}, {scale})")
        }
        "float" | "double" => "fake.float(0.0..1000.0)".to_owned(),
        "boolean" => "fake.boolean(80)".to_owned(),
        "date" => "fake.past_date(365.days())".to_owned(),
        "datetime" => "fake.past_date(30.days()).at(10, 0, 0, 0)".to_owned(),
        "timestamp" => "fake.past(30.days())".to_owned(),
        "time" => "laravel::time::civil::time(10, 30, 0, 0)".to_owned(),
        _ => "serde_json::json!({})".to_owned(),
    }
}

/// O bloco da factory que entra no fim do model.
pub fn factory(entity: &str, fields: &[Field]) -> String {
    let mut body = String::new();
    for f in fields {
        body.push_str(&format!("            {}: {},\n", f.name, fake_value(f)));
    }
    format!(
        "\n/// Registros de exemplo (gerado por `ptah:forge --factory`): `{entity}::factory().count(10).create().await?`.\n\
         #[factory({entity})]\npub struct {entity}Factory;\n\n\
         impl {entity}Factory {{\n    \
         fn definition(fake: &mut Faker) -> impl IntoCreate<{entity}> {{\n        \
         create!({entity} {{\n{body}        }})\n    }}\n}}\n"
    )
}

/// O seeder da entidade (`database/seeders/<tabela>.rs`).
pub fn seeder(entity: &str, table: &str) -> String {
    format!(
        "//! Gerado por `ptah:forge --factory`: `laravel db:seed {table}` (ou chame do seeder `database`).\n\n\
         use laravel::db::seeder;\n\nuse crate::models::{entity};\n\n\
         #[seeder(without_events)]\npub async fn {table}() -> laravel::Result<()> {{\n    \
         {entity}::factory().count(10).create().await?;\n\n    Ok(())\n}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str, kind: &str) -> Field {
        Field { name: name.into(), kind: kind.into(), size: None, scale: None, nullable: false, unique: false, index: false, default: None, label: None, enum_values: Vec::new(), foreign: None }
    }

    #[test]
    fn colunas_do_banco_viram_campos() {
        let col = |name: &str, t: &str| DbColumn { name: name.into(), data_type: t.into(), ..DbColumn::default() };
        assert!(field_from_column(&col("id", "bigint")).is_none());
        assert!(field_from_column(&col("deleted_at", "timestamp with time zone")).is_none());
        let name = field_from_column(&DbColumn { length: Some(120), ..col("name", "character varying") }).unwrap();
        assert_eq!((name.kind.as_str(), name.size), ("string", Some(120)));
        let price = field_from_column(&DbColumn { precision: Some(12), scale: Some(3), ..col("price", "numeric") }).unwrap();
        assert_eq!(price.scale, Some((12, 3)));
        assert_eq!(field_from_column(&col("born", "date")).unwrap().kind, "date");
        assert_eq!(field_from_column(&col("at", "timestamp without time zone")).unwrap().kind, "datetime");
        assert_eq!(field_from_column(&col("tags", "ARRAY")).unwrap().kind, "text", "um tipo desconhecido e texto");
        let active = field_from_column(&DbColumn { nullable: true, default: Some("true".into()), ..col("active", "boolean") }).unwrap();
        assert!(active.nullable);
        assert_eq!(active.default.as_deref(), Some("true"));
        assert_eq!(default_literal("'ativo'::character varying").as_deref(), Some("ativo"));
        assert_eq!(default_literal("'it''s'::text").as_deref(), Some("it's"));
        assert_eq!(default_literal("nextval('x_id_seq'::regclass)"), None);
        assert_eq!(default_literal("now()"), None);
        assert_eq!(default_literal("0").as_deref(), Some("0"));
    }

    #[test]
    fn api_handlers_e_rotas() {
        let mut name = field("name", "string");
        name.size = Some(120);
        let mut price = field("price", "decimal");
        price.scale = Some((10, 2));
        price.nullable = true;
        let code = api_handlers("Product", "products", &[name.clone(), price.clone()], true);
        assert!(code.contains("#[laravel::input(fills = Product)]"));
        assert!(code.contains("#[validate(required, max_length(120))]\n    pub name: String,"));
        assert!(code.contains("pub price: Option<laravel::numeric::Decimal>,"));
        assert!(code.contains("pub price: Sometimes<Option<laravel::numeric::Decimal>>,"));
        assert!(code.contains(".filter(Product::deleted_at.is_null())"), "a lixeira fica fora");
        assert!(code.contains("update!(item { deleted_at: laravel::now() })"));
        let hard = api_handlers("Product", "products", &[name], false);
        assert!(hard.contains("item.delete().await?;"));
        let routes = api_routes("Product", "products", "product_api");
        assert!(routes.contains("route.put(\"/products/{id}\", crate::http::handlers::product_api::update);"));
        assert!(routes.contains("Authenticate"));
    }

    #[test]
    fn api_com_service() {
        let code = api_handlers_with_service("OrderItem", "order_items", &[field("name", "string")], true, "order_item");
        assert!(code.contains("use crate::services::order_item as service;"));
        assert!(code.contains("pub struct StoreOrderItem {") && code.contains("pub struct UpdateOrderItem {"));
        assert!(!code.contains("query()") && !code.contains("create!") && !code.contains("fn find("), "{code}");
        for name in ["index", "show", "store", "update", "destroy"] {
            assert_eq!(code.matches(&format!("pub async fn {name}(")).count(), 1);
        }
        let soft = service("OrderItem", "order_items", true);
        assert_eq!(soft.matches(".filter(OrderItem::deleted_at.is_null())").count(), 2, "a lixeira fica fora");
        assert!(soft.contains("update!(item { deleted_at: laravel::now() })"));
        let hard = service("OrderItem", "order_items", false);
        assert!(hard.contains("pub async fn delete(item: OrderItem)") && hard.contains("item.delete().await?;"));
        assert!(!hard.contains("deleted_at"));
    }

    #[test]
    fn documento_openapi() {
        let mut name = field("name", "string");
        name.size = Some(120);
        let mut email = field("email", "string");
        email.nullable = true;
        email.size = Some(255);
        let doc = openapi("Product", "products", "Produtos", &[name, email], true);
        assert_eq!(doc["openapi"], json!("3.1.0"));
        let ops = &doc["paths"]["/products/{id}"];
        assert!(ops["get"].is_object() && ops["put"].is_object() && ops["delete"].is_object());
        assert!(doc["paths"]["/products"]["post"]["responses"]["422"].is_object());
        let input = &doc["components"]["schemas"]["ProductInput"];
        assert_eq!(input["required"], json!(["name"]));
        assert_eq!(input["properties"]["email"]["type"], json!(["string", "null"]));
        assert_eq!(input["properties"]["email"]["format"], json!("email"));
        assert!(doc["components"]["schemas"]["Product"]["properties"]["deleted_at"].is_object());
    }

    #[test]
    fn factory_e_seeder() {
        let mut email = field("email", "string");
        email.unique = true;
        let mut sku = field("sku", "string");
        sku.size = Some(8);
        let mut price = field("price", "decimal");
        price.scale = Some((10, 2));
        let fields = [email, sku, price, field("customer_id", "biginteger"), field("active", "boolean"), field("born", "date"), field("notes", "text")];
        let code = factory("Product", &fields);
        assert!(code.contains("#[factory(Product)]"));
        assert!(code.contains("email: fake.unique().email(),"));
        assert!(code.contains("sku: fake.alphanumeric(8),"));
        assert!(code.contains("price: fake.decimal(0..1000, 2),"));
        assert!(code.contains("customer_id: 1,"), "chave estrangeira aponta um registro");
        assert!(code.contains("born: fake.past_date(365.days()),"));
        let seed = seeder("Product", "products");
        assert!(seed.contains("pub async fn products()"));
        assert!(seed.contains("Product::factory().count(10).create().await?;"));
    }
}
