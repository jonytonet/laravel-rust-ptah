//! Uma linha qualquer como JSON: o motor do ptah le telas configuradas em
//! tempo de execucao, entao nao ha struct tipada para cada tabela.

use laravel::db::sqlx::{Column as _, Row as _, TypeInfo as _, ValueRef as _};
use laravel::db::{AnyRow, FromRow};
use laravel::numeric::Decimal;
use laravel::time::Timestamp;
use laravel::time::civil::{Date, DateTime, Time};
use serde::Serialize;
use serde_json::{Map, Value};

/// As colunas da linha, na ordem da consulta, com o valor em JSON.
#[derive(Debug, Clone, Serialize)]
#[serde(transparent)]
pub struct JsonRow(pub Map<String, Value>);

impl FromRow for JsonRow {
    fn from_row(row: &AnyRow) -> laravel::Result<Self> {
        let mut map = Map::new();

        match row {
            #[cfg(feature = "postgres")]
            AnyRow::Postgres(pg) => {
                for (index, column) in pg.columns().iter().enumerate() {
                    let raw = pg.try_get_raw(index).map_err(laravel::db::sqlx::Error::from)?;
                    let value = if raw.is_null() {
                        Value::Null
                    } else {
                        postgres_value(row, index, column.type_info().name())?
                    };
                    map.insert(column.name().to_owned(), value);
                }
            }
            #[allow(unreachable_patterns)]
            _ => {
                for name in row.column_names() {
                    let value = row.try_get::<Option<String>>(name).ok().flatten().map_or(Value::Null, Value::String);
                    map.insert(name.to_owned(), value);
                }
            }
        }

        Ok(Self(map))
    }
}

/// O valor de uma coluna do PostgreSQL pelo tipo que o banco informa. Um tipo
/// que o ptah ainda nao conhece vai como texto, ou null se nao decodificar.
#[cfg(feature = "postgres")]
fn postgres_value(row: &AnyRow, index: usize, kind: &str) -> laravel::Result<Value> {
    Ok(match kind {
        "BOOL" => Value::Bool(row.try_get::<bool>(index)?),
        "INT2" | "INT4" | "INT8" => Value::from(row.try_get::<i64>(index)?),
        "FLOAT4" | "FLOAT8" => Value::from(row.try_get::<f64>(index)?),
        // Dinheiro e decimal vao como texto: um f64 perderia centavos.
        "NUMERIC" => Value::String(row.try_get::<Decimal>(index)?.to_string()),
        "TIMESTAMPTZ" => Value::String(row.try_get::<Timestamp>(index)?.to_string()),
        "TIMESTAMP" => Value::String(row.try_get::<DateTime>(index)?.to_string()),
        "DATE" => Value::String(row.try_get::<Date>(index)?.to_string()),
        "TIME" => Value::String(row.try_get::<Time>(index)?.to_string()),
        "JSON" | "JSONB" => row.try_get::<Value>(index)?,
        _ => row.try_get::<String>(index).map_or(Value::Null, Value::String),
    })
}
