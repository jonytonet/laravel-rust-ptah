//! Uma linha qualquer como JSON: o motor do ptah le telas configuradas em
//! tempo de execucao, entao nao ha struct tipada para cada tabela.

use laravel::db::{Decode, FromRow, Row};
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
    fn from_row(row: &Row) -> laravel::Result<Self> {
        let mut map = Map::new();

        for (index, name) in row.column_names().into_iter().enumerate() {
            let value = row.try_get::<Option<Cell>>(index)?.map_or(Value::Null, |cell| cell.0);
            map.insert(name.to_owned(), value);
        }

        Ok(Self(map))
    }
}

/// Uma celula nao nula, pelo tipo que o banco informa.
struct Cell(Value);

impl Decode for Cell {
    fn decode(row: &Row, index: usize) -> laravel::Result<Self> {
        postgres_value(row, index, row.raw(index)?.type_name).map(Self)
    }
}

/// O valor de uma coluna do PostgreSQL pelo tipo que o banco informa. Um tipo
/// que o ptah ainda nao conhece vai como texto, ou null se nao decodificar.
fn postgres_value(row: &Row, index: usize, kind: &str) -> laravel::Result<Value> {
    Ok(match kind {
        "bool" => Value::Bool(row.try_get::<bool>(index)?),
        "int2" | "int4" | "int8" => Value::from(row.try_get::<i64>(index)?),
        "float4" | "float8" => Value::from(row.try_get::<f64>(index)?),
        // Dinheiro e decimal vao como texto: um f64 perderia centavos.
        "numeric" => Value::String(row.try_get::<Decimal>(index)?.to_string()),
        "timestamptz" => Value::String(row.try_get::<Timestamp>(index)?.to_string()),
        "timestamp" => Value::String(row.try_get::<DateTime>(index)?.to_string()),
        "date" => Value::String(row.try_get::<Date>(index)?.to_string()),
        "time" => Value::String(row.try_get::<Time>(index)?.to_string()),
        "json" | "jsonb" => row.try_get::<Value>(index)?,
        _ => row.try_get::<String>(index).map_or(Value::Null, Value::String),
    })
}
