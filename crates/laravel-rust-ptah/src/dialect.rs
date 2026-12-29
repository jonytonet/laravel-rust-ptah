//! O que muda entre o PostgreSQL e o MySQL. O query builder do Laravel for Rust ja fala os dois; aqui
//! ficam o catalogo (`information_schema`), a data de agora e o tipo de um JSON com ordem. No
//! PostgreSQL o SQL e o de sempre.

use laravel::db::schema::{Blueprint, ColumnDefinition};
use laravel::db::{self, Driver, Raw};

/// A conexao padrao e MySQL.
#[cfg(not(test))]
pub(crate) fn mysql() -> bool {
    db::default_connection().is_ok_and(|connection| is_mysql(connection.driver()))
}

/// Os testes unitarios nao tem aplicacao, e conferem o SQL do PostgreSQL.
#[cfg(test)]
pub(crate) const fn mysql() -> bool {
    false
}

pub(crate) const fn is_mysql(driver: Driver) -> bool {
    matches!(driver, Driver::MySql | Driver::MariaDb)
}

/// Agora, com os microssegundos que o PostgreSQL sempre tem.
pub(crate) fn now() -> Raw {
    if mysql() { db::raw!("CURRENT_TIMESTAMP(6)") } else { db::raw!("CURRENT_TIMESTAMP") }
}

/// Um JSON cujas chaves tem ordem (os filtros de uma pessoa, as mudancas de um registro). O tipo JSON
/// do MySQL ordena as chaves; la ele e um texto.
pub(crate) fn ordered_json<'a>(table: &'a mut Blueprint, driver: Driver, name: &str) -> &'a mut ColumnDefinition {
    if is_mysql(driver) { table.long_text(name) } else { table.json(name) }
}

/// Uma coluna como o `information_schema` a descreve, com os nomes de tipo do PostgreSQL.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Described {
    pub name: String,
    pub data_type: String,
    /// `udt_name` no PostgreSQL, `column_type` no MySQL.
    pub native: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub auto_increment: bool,
    pub length: Option<i64>,
    pub precision: Option<i64>,
    pub scale: Option<i64>,
}

type Native = (String, String, String, String, Option<String>, String, Option<i64>, Option<i64>, Option<i64>);

/// As colunas de uma tabela do MySQL, na ordem do banco. Vazio: nao existe.
pub(crate) async fn describe(table: &str) -> laravel::Result<Vec<Described>> {
    let table = table.to_owned();
    let rows = db::query!(
        "SELECT column_name, data_type, column_type, is_nullable, column_default, extra, \
         CAST(character_maximum_length AS signed), CAST(numeric_precision AS signed), CAST(numeric_scale AS signed) \
         FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = {table} ORDER BY ordinal_position"
    )
    .select_as::<Native>()
    .await?;
    Ok(rows.into_iter().map(described).collect())
}

fn described((name, kind, native, nullable, default, extra, length, precision, scale): Native) -> Described {
    let extra = extra.to_lowercase();
    let data_type = if native == "tinyint(1)" { "boolean" } else { postgres_type(&kind) }.to_owned();
    let default = default.map(|text| {
        if extra.contains("default_generated") {
            text
        } else if data_type == "boolean" {
            (text == "1").to_string()
        } else if matches!(data_type.as_str(), "character varying" | "character" | "text" | "USER-DEFINED") {
            format!("'{}'", text.replace('\'', "''"))
        } else {
            text
        }
    });
    Described { name, data_type, native, nullable: nullable == "YES", default, auto_increment: extra.contains("auto_increment"), length, precision, scale }
}

/// O nome que o PostgreSQL da a um tipo do MySQL: os que o motor conhece.
fn postgres_type(kind: &str) -> &str {
    match kind {
        "varchar" => "character varying",
        "char" => "character",
        "tinytext" | "mediumtext" | "longtext" | "set" => "text",
        "tinyint" | "year" => "smallint",
        "mediumint" | "int" => "integer",
        "decimal" => "numeric",
        "float" => "real",
        "double" => "double precision",
        "datetime" | "timestamp" => "timestamp without time zone",
        "time" => "time without time zone",
        "enum" => "USER-DEFINED",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native(kind: &str, column_type: &str, default: Option<&str>, extra: &str) -> Described {
        described(("x".into(), kind.into(), column_type.into(), "NO".into(), default.map(Into::into), extra.into(), None, None, None))
    }

    #[test]
    fn as_colunas_do_mysql_com_os_nomes_do_postgres() {
        let flag = native("tinyint", "tinyint(1)", Some("1"), "");
        assert_eq!((flag.data_type.as_str(), flag.default.as_deref()), ("boolean", Some("true")));
        let status = native("varchar", "varchar(20)", Some("it's"), "");
        assert_eq!((status.data_type.as_str(), status.default.as_deref()), ("character varying", Some("'it''s'")));
        let at = native("datetime", "datetime(6)", Some("CURRENT_TIMESTAMP(6)"), "DEFAULT_GENERATED");
        assert_eq!((at.data_type.as_str(), at.default.as_deref()), ("timestamp without time zone", Some("CURRENT_TIMESTAMP(6)")));
        assert!(native("bigint", "bigint unsigned", None, "auto_increment").auto_increment);
        assert_eq!(native("int", "int", Some("0"), "").default.as_deref(), Some("0"));
    }
}
