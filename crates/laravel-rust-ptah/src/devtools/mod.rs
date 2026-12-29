//! F5-A: as ferramentas para quem desenvolve (o "ptah para agentes" do PHP).
//!
//! - `ptah:map`, `ptah:screen`, `ptah:check`, `ptah:why-empty`, `ptah:last-error` e
//!   `ptah:upgrade-check`: os comandos de diagnostico do PHP, com a mesma saida;
//! - `ptah:mcp`: o servidor MCP (stdio) com as mesmas ferramentas do `PtahServer` do PHP;
//! - `ptah:ide`: o JSON Schema da CrudConfig (o `JsonSchemaBuilder`) e os assets de IDE;
//! - `ptah:skills`: as skills de agente (`.agents/skills`) e o bloco do ptah no `AGENTS.md`.
//!
//! O que no PHP vem da reflexao do Eloquent (o model, as relacoes, os casts) aqui vem do banco
//! (`information_schema`, as FKs), das telas registradas no provider e dos `#[model]` do
//! `src/models` — o mesmo que o motor do ptah usa.

mod check;
pub(crate) mod ide;
mod last_error;
mod map;
pub(crate) mod mcp;
pub(crate) mod schema;
mod screen;
pub(crate) mod skills;
mod upgrade;
pub use upgrade::pending_migrations;
mod why_empty;

use laravel::db::{self, col};
use serde_json::{Map, Value, json};

use crate::row::JsonRow;
use crate::screens::Screen;

/// As colunas que toda entidade gerada tem: resumidas, nao listadas (o `MANAGED` do PHP).
pub(crate) const MANAGED: [&str; 7] = ["id", "created_at", "updated_at", "deleted_at", "created_by", "updated_by", "deleted_by"];

/// Uma linha so, cortada em `max` caracteres (o `oneLine` do PHP).
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > max { format!("{}…", text.chars().take(max).collect::<String>()) } else { text }
}

/// Uma coluna como o `Schema::getColumns()` do Laravel a descreve.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    /// O tipo como o PostgreSQL o escreve (`character varying`, `int8`...): `udt_name`.
    pub udt: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub auto_increment: bool,
    /// O tamanho de um `varchar(n)`/`char(n)`.
    pub length: Option<i32>,
}

/// As colunas de uma tabela (ou view), na ordem do banco. Vazio: nao existe.
pub(crate) async fn table_columns(table: &str) -> laravel::Result<Vec<ColumnInfo>> {
    if !crate::catalog::is_plain(table) {
        return Ok(Vec::new());
    }
    if crate::dialect::mysql() {
        return Ok(crate::dialect::describe(table)
            .await?
            .into_iter()
            .map(|c| ColumnInfo {
                name: c.name,
                data_type: c.data_type,
                udt: c.native,
                nullable: c.nullable,
                default: c.default.filter(|d| !d.trim().is_empty()),
                auto_increment: c.auto_increment,
                length: c.length.and_then(|n| i32::try_from(n).ok()),
            })
            .collect());
    }
    let rows: Vec<(String, String, String, String, Option<String>, String, Option<i32>)> = db::table("information_schema.columns")
        .select(["column_name", "data_type", "udt_name", "is_nullable", "column_default", "is_identity", "character_maximum_length"])
        .filter(col("table_schema").eq("public") & col("table_name").eq(table.to_owned()))
        .order_by(col("ordinal_position").asc())
        .get::<(String, String, String, String, Option<String>, String, Option<i32>)>()
        .await?;
    Ok(rows
        .into_iter()
        .map(|(name, data_type, udt, nullable, default, identity, length)| {
            let auto_increment = identity == "YES" || default.as_deref().is_some_and(|d| d.starts_with("nextval("));
            ColumnInfo { name, data_type, udt, nullable: nullable == "YES", default: default.filter(|d| !d.trim().is_empty()), auto_increment, length }
        })
        .collect())
}

/// As chaves estrangeiras de uma tabela: (coluna, tabela referenciada, coluna referenciada).
pub(crate) async fn foreign_keys(table: &str) -> laravel::Result<Vec<(String, String, String)>> {
    if !crate::catalog::is_plain(table) {
        return Ok(Vec::new());
    }
    let table = table.to_owned();
    if crate::dialect::mysql() {
        return db::query!(
            "SELECT column_name, referenced_table_name, referenced_column_name FROM information_schema.key_column_usage \
             WHERE table_schema = DATABASE() AND table_name = {table} AND referenced_table_name IS NOT NULL ORDER BY ordinal_position"
        )
        .select_as::<(String, String, String)>()
        .await;
    }
    let rows = db::query!(
        "SELECT kcu.column_name AS column_name, ccu.table_name AS ref_table, ccu.column_name AS ref_column
         FROM information_schema.table_constraints tc
         JOIN information_schema.key_column_usage kcu ON kcu.constraint_name = tc.constraint_name AND kcu.table_schema = tc.table_schema
         JOIN information_schema.constraint_column_usage ccu ON ccu.constraint_name = tc.constraint_name AND ccu.table_schema = tc.table_schema
         WHERE tc.constraint_type = 'FOREIGN KEY' AND tc.table_schema = 'public' AND tc.table_name = {table}
         ORDER BY kcu.ordinal_position"
    )
    .select_as::<JsonRow>()
    .await?;
    let text = |r: &Map<String, Value>, k: &str| r.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
    Ok(rows.into_iter().map(|JsonRow(r)| (text(&r, "column_name"), text(&r, "ref_table"), text(&r, "ref_column"))).collect())
}

/// As telas registradas no provider que leem esta tabela (a chave da config no Rust e a tabela).
pub(crate) fn screens_for(table: &str) -> Vec<Screen> {
    crate::screens::all().into_iter().filter(|s| s.table == table).collect()
}

/// O `--as`: um id inteiro vira numero (a chave `bigint` do `users`), o resto texto (uuid).
pub(crate) fn user_value(text: &str) -> Value {
    let text = text.trim();
    text.parse::<i64>().map_or_else(|_| json!(text), |n| json!(n))
}

/// O usuario existe na tabela do `AuthUser` do app (`users` sem o provider saber o tipo).
pub(crate) async fn user_exists(id: &Value) -> laravel::Result<bool> {
    let (table, key) = crate::auth::store::users_table();
    let mut catalog = crate::catalog::Catalog::default();
    if !catalog.has_table(table).await? {
        return Ok(false);
    }
    Ok(db::table(table).filter(col(key).eq(crate::auth::store::db_key(id))).count().await? > 0)
}

/// A empresa ativa de um usuario fora de uma requisicao (o `initSession` do PHP numa sessao
/// vazia): a padrao das que ele pode usar, senao a primeira; de todas para quem nao tem papel.
pub(crate) async fn default_company(user: Option<&Value>) -> laravel::Result<Option<i64>> {
    if !crate::modules::current().company_on() || !crate::catalog::Catalog::default().has_table("ptah_companies").await? {
        return Ok(None);
    }
    let switchable = crate::company::switchable(crate::permission::service::int_id(user)).await?;
    let pool = if switchable.is_empty() { crate::company::all_active().await? } else { switchable };
    let id = |c: &Map<String, Value>| c.get("id").and_then(Value::as_i64);
    Ok(pool.iter().find(|c| matches!(c.get("is_default"), Some(Value::Bool(true)))).or_else(|| pool.first()).and_then(id))
}

/// Este usuario pode LER a tela (o `authorizeCrudAction('read')`)? None: o driver `gate`, que
/// so responde dentro de uma requisicao (o `Gate` do app recebe o `Request`).
pub(crate) async fn can_read(table: &str, user: Option<&Value>, company: Option<i64>) -> laravel::Result<Option<bool>> {
    let settings = crate::modules::current();
    if !settings.enforced() {
        return Ok(Some(true));
    }
    let Some(key) = crate::permission::identifier(table).await? else { return Ok(Some(true)) };
    let Some(user) = crate::permission::service::int_id(user) else { return Ok(Some(false)) };
    if settings.gate_driver() {
        return Ok(None);
    }
    let origin = crate::permission::service::Origin { ip: None, user_agent: Some("ptah-cli".into()), uri: None, method: None, impersonator: None };
    Ok(Some(crate::permission::service::check(Some(user), &key, "read", company, &origin).await?))
}

/// O SQL de uma consulta com os valores no lugar dos `$n` (o `Str::replaceArray('?', ...)`).
pub(crate) fn sql_of(query: &db::Builder) -> String {
    let Ok(sql) = query.to_sql() else { return String::new() };
    let mut text = sql.text().to_owned();
    // Do maior para o menor: `$12` antes de `$1`.
    for (i, binding) in sql.bindings().iter().enumerate().rev() {
        text = text.replace(&format!("${}", i + 1), &binding_text(binding));
    }
    one_line(&text, 400)
}

fn binding_text(value: &db::Value<'_>) -> String {
    use db::Value as V;
    let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
    match value {
        V::Boolean(Some(b)) => if *b { "true".into() } else { "false".into() },
        V::SmallInteger(Some(n)) => n.to_string(),
        V::Integer(Some(n)) => n.to_string(),
        V::BigInteger(Some(n)) => n.to_string(),
        V::UnsignedInteger(Some(n)) => n.to_string(),
        V::Real(Some(n)) => n.to_string(),
        V::Double(Some(n)) => n.to_string(),
        V::Text(Some(s)) => quote(s),
        V::Date(Some(d)) => quote(&d.to_string()),
        V::DateTime(Some(d)) => quote(&d.to_string()),
        V::Timestamp(Some(t)) => quote(&t.to_string()),
        V::Decimal(Some(d)) => d.to_string(),
        V::Boolean(None)
        | V::SmallInteger(None)
        | V::Integer(None)
        | V::BigInteger(None)
        | V::UnsignedInteger(None)
        | V::Real(None)
        | V::Double(None)
        | V::Text(None)
        | V::Date(None)
        | V::DateTime(None)
        | V::Timestamp(None)
        | V::Decimal(None) => "NULL".into(),
        other => quote(&format!("{other:?}")),
    }
}

/// `var_export` de um escalar (o `pairs` do WhyEmptyInspector): texto entre aspas simples.
pub(crate) fn export_scalar(value: &Value) -> String {
    match value {
        Value::String(s) => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")),
        Value::Bool(b) => if *b { "true".into() } else { "false".into() },
        Value::Null => "NULL".into(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// `k=v, k=v` (escalares com `var_export`, o resto em JSON).
pub(crate) fn pairs(values: &Map<String, Value>) -> String {
    values.iter().map(|(k, v)| format!("{k}={}", if v.is_array() || v.is_object() { v.to_string() } else { export_scalar(v) })).collect::<Vec<_>>().join(", ")
}

/// JSON compacto sem escapar `/` nem acentos (o `JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE`
/// do PHP: o `serde_json` ja nao escapa nenhum dos dois).
pub(crate) fn json_line(value: &Value) -> String {
    value.to_string()
}

/// A raiz do app (onde o comando roda: o `base_path()`).
pub(crate) fn base_path() -> std::path::PathBuf {
    std::env::current_dir().unwrap_or_default()
}

/// `caminho` relativo a raiz, com `/`.
pub(crate) fn relative(path: &std::path::Path, base: &std::path::Path) -> String {
    path.strip_prefix(base).unwrap_or(path).display().to_string().replace('\\', "/")
}

/// Os arquivos `.ext` sob uma pasta, recursivo, em ordem (sem `target`, `node_modules` e `.git`).
pub(crate) fn files_under(dir: &std::path::Path, ext: &str) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if path.is_dir() {
            if !matches!(name.as_str(), "target" | "node_modules" | ".git") {
                out.extend(files_under(&path, ext));
            }
        } else if path.extension().is_some_and(|e| e == ext) {
            out.push(path);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utilitarios() {
        assert_eq!(one_line("a\n  b\tc", 10), "a b c");
        assert_eq!(one_line("abcdef", 3), "abc…");
        assert_eq!(user_value("12"), json!(12));
        assert_eq!(user_value("abc-1"), json!("abc-1"));
        assert_eq!(export_scalar(&json!("it's")), "'it\\'s'");
        let mut m = Map::new();
        m.insert("status".into(), json!("a"));
        m.insert("ids".into(), json!([1, 2]));
        assert_eq!(pairs(&m), "status='a', ids=[1,2]");
    }

    #[test]
    fn sql_com_os_valores() {
        use laravel::config::database::{ConnectionConfig, Database};
        use laravel::db::DatabaseManager;
        let conn = DatabaseManager::new(&Database::default(), std::env::temp_dir()).connect(ConnectionConfig::new("postgres://ptah:ptah@127.0.0.1:1/ptah")).expect("conexao preguicosa");
        let q = conn.table("orders").filter(col("status").eq("o'k") & col("id").gt(10_i64));
        let sql = sql_of(&q);
        assert!(sql.contains("'o''k'") && sql.contains("> 10"), "{sql}");
    }
}
