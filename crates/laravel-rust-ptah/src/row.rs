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
        let mysql = crate::dialect::mysql();

        for (index, name) in row.column_names().into_iter().enumerate() {
            let value = if mysql {
                row.try_get::<Option<MySqlCell>>(index)?.map_or(Value::Null, |cell| cell.0)
            } else {
                row.try_get::<Option<Cell>>(index)?.map_or(Value::Null, |cell| cell.0)
            };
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

/// Uma celula nao nula do MySQL.
struct MySqlCell(Value);

impl Decode for MySqlCell {
    fn decode(row: &Row, index: usize) -> laravel::Result<Self> {
        mysql_value(row, index).map(Self)
    }
}

/// O valor de uma coluna do MySQL. O framework so diz o tipo do que chega em bytes; o de um numero ou
/// de uma data vem no erro que ele da ao le-los assim (`MYSQL_TYPE_DATE`). Sem esse nome, vale o
/// primeiro tipo que ler o valor, e uma data sai com a hora zero.
fn mysql_value(row: &Row, index: usize) -> laravel::Result<Value> {
    let kind = match row.raw(index) {
        Ok(column) => {
            return Ok(match column.type_name {
                "decimal" => Value::String(row.try_get::<Decimal>(index)?.to_string()),
                "json" => row.try_get::<Value>(index)?,
                _ => row.try_get::<String>(index).map_or(Value::Null, Value::String),
            });
        }
        Err(error) => error.to_string(),
    };
    let is = |name: &str| kind.contains(&format!("MYSQL_TYPE_{name}`"));
    if is("DATE") {
        return Ok(Value::String(row.try_get::<Date>(index)?.to_string()));
    }
    if let Ok(number) = row.try_get::<i64>(index) {
        // O MySQL guarda um booleano num tinyint.
        return Ok(if is("TINY") && matches!(number, 0 | 1) { Value::Bool(number == 1) } else { Value::from(number) });
    }
    if let Ok(number) = row.try_get::<f64>(index) {
        return Ok(Value::from(number));
    }
    if let Ok(at) = row.try_get::<DateTime>(index) {
        return Ok(Value::String(at.to_string()));
    }
    Ok(row.try_get::<Time>(index).map_or(Value::Null, |time| Value::String(time.to_string())))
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
