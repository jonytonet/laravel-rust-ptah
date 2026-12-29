//! Do JSON do formulario para o tipo da coluna no banco. O PostgreSQL nao
//! aceita texto numa coluna numeric, entao cada valor vai no tipo certo.

use std::borrow::Cow;
use std::str::FromStr;

use laravel::db::Value as Db;
use laravel::numeric::Decimal;
use laravel::time::Timestamp;
use laravel::time::civil::{Date, DateTime, Time};
use serde_json::Value;

use crate::validate::as_text;

/// `Err` traz a mensagem do campo (o valor nao serve para a coluna).
pub fn to_db(value: &Value, data_type: &str, nullable: bool, label: &str) -> Result<Db<'static>, String> {
    let text = as_text(value);
    if text.is_empty() {
        return Ok(match data_type {
            // Coluna de texto NOT NULL: o vazio vai como "" e nao quebra a constraint.
            "text" | "character varying" | "character" | "citext" if !nullable => Db::Text(Some(String::new().into())),
            // NULL no tipo da coluna: um NULL de texto o PostgreSQL recusa num numeric/date.
            "smallint" | "integer" | "bigint" => Db::BigInteger(None),
            "numeric" | "real" | "double precision" => Db::Decimal(None),
            "boolean" => Db::Boolean(None),
            "date" => Db::Date(None),
            "time without time zone" => Db::Time(None),
            "timestamp without time zone" => Db::DateTime(None),
            "timestamp with time zone" => Db::Timestamp(None),
            "json" | "jsonb" => Db::Json(None),
            _ => Db::Text(None),
        });
    }
    let bad = |key: &str| crate::lang::tr(key, &[("label", label)]);

    Ok(match data_type {
        "smallint" | "integer" | "bigint" => Db::BigInteger(Some(text.parse::<i64>().map_err(|_| bad("validation_integer"))?)),
        "numeric" | "real" | "double precision" => {
            let decimal: Decimal = Decimal::from_str(&decimal_text(&text)).map_err(|_| bad("validation_numeric"))?;
            Db::Decimal(Some(Cow::Owned(decimal)))
        }
        "boolean" => Db::Boolean(Some(matches!(text.as_str(), "1" | "true" | "S" | "s" | "on" | "sim" | "Sim"))),
        "date" => Db::Date(Some(parse_date(&text).ok_or_else(|| bad("validation_date_invalid"))?)),
        "time without time zone" => Db::Time(Some(Time::from_str(&text).map_err(|_| bad("coerce_time"))?)),
        "timestamp without time zone" => Db::DateTime(Some(parse_datetime(&text).ok_or_else(|| bad("validation_date_invalid"))?)),
        "timestamp with time zone" => Db::Timestamp(Some(
            Timestamp::from_str(&text)
                // Sem fuso (o input datetime-local): UTC, por enquanto (o fuso do usuario vem na F2).
                .or_else(|_| Timestamp::from_str(&format!("{text}Z")))
                .or_else(|_| Timestamp::from_str(&format!("{text}:00Z")))
                .ok()
                .ok_or_else(|| bad("validation_date_invalid"))?,
        )),
        "json" | "jsonb" => Db::json(value.clone()),
        _ => Db::Text(Some(text.into())),
    })
}

/// `1.234,56` (como se digita no Brasil) ou `1234.56`.
pub(crate) fn decimal_text(text: &str) -> String {
    if text.contains(',') { text.replace('.', "").replace(',', ".") } else { text.to_owned() }
}

/// `2026-12-02` ou `02/12/2026`.
fn parse_date(text: &str) -> Option<Date> {
    Date::from_str(text).ok().or_else(|| {
        let mut parts = text.split('/');
        let (d, m, y) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        Date::new(y, m, d).ok()
    })
}

/// `2026-12-02T10:30` (input datetime-local), com ou sem segundos.
fn parse_datetime(text: &str) -> Option<DateTime> {
    DateTime::from_str(text).ok().or_else(|| DateTime::from_str(&format!("{text}:00")).ok())
}
