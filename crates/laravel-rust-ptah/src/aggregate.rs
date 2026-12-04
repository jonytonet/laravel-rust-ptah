//! Um agregado dos `totalizadores` (sum, count, avg, min, max) calculado linha a linha:
//! o subtotal de cada grupo da quebra (`groupBreak`) e os totais do PDF exportado, que
//! le as linhas em blocos e nao as guarda.
//!
//! As regras sao as do SQL que o total geral usa: `COUNT(coluna)` conta o que nao e
//! nulo, `SUM`/`AVG`/`MIN`/`MAX` ignoram o nulo, e a soma de nada e 0.

use serde_json::Value;

use crate::php;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Sum,
    Count,
    Avg,
    Min,
    Max,
}

#[derive(Debug, Clone)]
pub struct Aggregate {
    pub kind: Kind,
    sum: f64,
    /// Quantos valores nao nulos entraram.
    count: u64,
    /// Quantos deles eram numeros (o divisor da media).
    numbers: u64,
    best: Option<Value>,
}

impl Aggregate {
    /// `sum`, `count`, `avg`, `min`, `max` (o nome do totalizador); outro nome, None.
    pub fn new(name: &str) -> Option<Self> {
        let kind = match name.trim().to_ascii_lowercase().as_str() {
            "sum" => Kind::Sum,
            "count" => Kind::Count,
            "avg" => Kind::Avg,
            "min" => Kind::Min,
            "max" => Kind::Max,
            _ => return None,
        };
        Some(Self { kind, sum: 0.0, count: 0, numbers: 0, best: None })
    }

    pub fn push(&mut self, value: &Value) {
        if value.is_null() || matches!(value, Value::Array(_) | Value::Object(_)) {
            return;
        }
        self.count += 1;
        let numeric = php::value_is_numeric(value);
        if numeric {
            self.numbers += 1;
            self.sum += php::float_of(value);
        }
        if matches!(self.kind, Kind::Min | Kind::Max) {
            let replace = match &self.best {
                None => true,
                Some(best) => {
                    let ordering = if numeric && php::value_is_numeric(best) {
                        php::float_of(value).partial_cmp(&php::float_of(best)).unwrap_or(std::cmp::Ordering::Equal)
                    } else {
                        crate::config::scalar_text(value).cmp(&crate::config::scalar_text(best))
                    };
                    if self.kind == Kind::Min { ordering.is_lt() } else { ordering.is_gt() }
                }
            };
            if replace {
                self.best = Some(value.clone());
            }
        }
    }

    /// O resultado: a soma (0 sem linhas), a contagem, a media com duas casas (como o total
    /// geral) ou o menor/maior valor (null sem nenhum).
    pub fn value(&self) -> Value {
        match self.kind {
            Kind::Sum => number(self.sum),
            Kind::Count => Value::from(self.count),
            Kind::Avg if self.numbers == 0 => Value::Null,
            Kind::Avg => number((self.sum / self.numbers as f64 * 100.0).round() / 100.0),
            Kind::Min | Kind::Max => match &self.best {
                Some(v) if php::value_is_numeric(v) => number(php::float_of(v)),
                other => other.clone().unwrap_or(Value::Null),
            },
        }
    }
}

fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9.0e15 { Value::from(n as i64) } else { serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(kind: &str, values: &[Value]) -> Value {
        let mut agg = Aggregate::new(kind).unwrap();
        for v in values {
            agg.push(v);
        }
        agg.value()
    }

    #[test]
    fn cada_agregado_sobre_as_linhas() {
        let ids = [json!(7), json!(11), json!(15)];
        // O bug: a quebra somava a coluna qualquer que fosse o agregado (os ids, 33).
        assert_eq!(run("count", &ids), json!(3));
        assert_eq!(run("sum", &ids), json!(33));
        assert_eq!(run("avg", &[json!("10.00"), json!("20.50"), Value::Null]), json!(15.25), "o nulo nao entra na media");
        assert_eq!(run("min", &[json!("10.5"), json!(3), json!("2.25")]), json!(2.25));
        assert_eq!(run("max", &[json!(1), json!("12"), Value::Null]), json!(12));
        assert_eq!(run("max", &[json!("2026-01-02"), json!("2026-11-30")]), json!("2026-11-30"), "datas comparam como texto ISO");
        assert_eq!(run("count", &[Value::Null, json!(""), json!(0)]), json!(2), "COUNT(coluna) nao conta o nulo");
        assert_eq!(run("sum", &[]), json!(0));
        assert_eq!(run("avg", &[]), Value::Null);
        assert!(Aggregate::new("median").is_none());
    }
}
