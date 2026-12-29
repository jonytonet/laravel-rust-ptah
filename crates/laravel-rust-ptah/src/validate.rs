//! Validacao do formulario: as regras de `colsValidations` e `colsRequired`
//! do ptah PHP (FormValidatorService), com as mesmas mensagens (`crate::lang`). Uma regra que
//! o ptah-rs ainda nao conhece e ignorada, como no PHP.
//!
//! Regras: email, url, integer, numeric, alpha, alphaNum, min, max, between, minLength,
//! maxLength, digits, digitsBetween, regex, in, notIn, after/before (data ou `today`),
//! confirmed, unique (tabela ou model, ignora o registro editado), dateFormat, cpf, cnpj,
//! phone, ncm. `unique` consulta o banco: vem depois, em `unique_errors`.

use serde_json::{Map, Value};

use crate::config::Col;

/// O primeiro erro de cada campo, por nome de campo.
pub fn form<'a>(cols: impl Iterator<Item = &'a Col>, data: &Map<String, Value>) -> Map<String, Value> {
    let mut errors = Map::new();

    for col in cols {
        let value = data.get(&col.field).unwrap_or(&Value::Null);
        let text = as_text(value);
        let empty = text.is_empty();

        if empty {
            if col.required {
                errors.insert(col.field.clone(), msg_label("validation_required", &col.label));
            }
            continue;
        }

        // Um select so aceita uma das suas opcoes, com a mensagem do PHP (o save() do HasCrudForm
        // grava `sd_value_not_allowed` por cima de qualquer outra; paridade 1.67.6).
        if let Some(options) = &col.options {
            if !options.iter().any(|(_, v)| *v == text) {
                errors.insert(col.field.clone(), Value::String(crate::lang::t("sd_value_not_allowed").to_owned()));
                continue;
            }
        }

        if let Some(error) = col.rules.iter().find_map(|rule| rule_error(rule, &text, &col.label, data)) {
            errors.insert(col.field.clone(), Value::String(error));
        } else if let Some(error) = crate::plugin::problem(col, &text) {
            errors.insert(col.field.clone(), Value::String(error));
        }
    }

    errors
}

fn rule_error(rule: &str, value: &str, label: &str, data: &Map<String, Value>) -> Option<String> {
    let (name, param) = rule.split_once(':').map_or((rule, ""), |(n, p)| (n, p));
    let number = || crate::coerce::decimal_text(value.trim()).parse::<f64>().ok();
    let fail = |key: &str| Some(fill(key, label, param));
    let pair = || param.split_once(',').map(|(a, b)| (a.trim().to_owned(), b.trim().to_owned()));

    match name.to_ascii_lowercase().as_str() {
        "required" => None,
        "min" => match (number(), param.parse::<f64>()) {
            (Some(v), Ok(p)) if v < p => fail("validation_min"),
            _ => None,
        },
        "max" => match (number(), param.parse::<f64>()) {
            (Some(v), Ok(p)) if v > p => fail("validation_max"),
            _ => None,
        },
        "between" => {
            let (min, max) = pair()?;
            let (lo, hi) = (crate::php::float(&min), crate::php::float(&max));
            let v = number().unwrap_or_else(|| crate::php::float(value));
            (v < lo || v > hi).then(|| crate::lang::tr("validation_between", &[("label", label), ("min", &php_number(lo)), ("max", &php_number(hi))]))
        }
        "minlength" => (value.chars().count() < param.parse().unwrap_or(0)).then(|| fill("validation_minlength", label, param)),
        "maxlength" => (value.chars().count() > param.parse().unwrap_or(usize::MAX)).then(|| fill("validation_maxlength", label, param)),
        "digits" => (!value.bytes().all(|b| b.is_ascii_digit()) || value.len() != param.parse().unwrap_or(0))
            .then(|| fill("validation_digits", label, param)),
        "digitsbetween" => {
            let (min, max) = pair()?;
            let (lo, hi) = (min.parse::<usize>().unwrap_or(0), max.parse::<usize>().unwrap_or(0));
            let len = value.chars().filter(char::is_ascii_digit).count();
            (len < lo || len > hi).then(|| crate::lang::tr("validation_digits_between", &[("label", label), ("min", &lo.to_string()), ("max", &hi.to_string())]))
        }
        "regex" => (!regex_matches(param, value)).then(|| fill("validation_regex", label, param)),
        "in" => (!param.split(',').map(str::trim).any(|o| o == value)).then(|| fill("validation_in", label, param)),
        "notin" => param.split(',').map(str::trim).any(|o| o == value).then(|| fill("validation_not_in", label, param)),
        "after" | "before" => {
            let after = name.eq_ignore_ascii_case("after");
            match (moment(value), reference(param)) {
                (Some(v), Some(r)) if (after && v <= r) || (!after && v >= r) => {
                    Some(crate::lang::tr(if after { "validation_after" } else { "validation_before" }, &[("label", label), ("ref", param)]))
                }
                (Some(_), Some(_)) => None,
                _ => Some(fill("validation_date_invalid", label, param)),
            }
        }
        // `confirmed:campo`: o mesmo texto do outro campo.
        "confirmed" => (data.get(param).map(as_text).unwrap_or_default() != value).then(|| fill("validation_confirmed", label, param)),
        "dateformat" => (!date_format_ok(param, value)).then(|| crate::lang::tr("validation_date_format", &[("label", label), ("format", param)])),
        // Fica para `unique_errors` (consulta o banco).
        "unique" => None,
        "email" => (!is_email(value)).then(|| fill("validation_email", label, param)),
        "url" => (!(value.starts_with("http://") || value.starts_with("https://")) || value.contains(' '))
            .then(|| fill("validation_url", label, param)),
        "integer" => (!value.trim_start_matches('-').bytes().all(|b| b.is_ascii_digit()) || value.trim_start_matches('-').is_empty())
            .then(|| fill("validation_integer", label, param)),
        "numeric" => number().is_none().then(|| fill("validation_numeric", label, param)),
        "alpha" => (value.is_empty() || !value.chars().all(char::is_alphabetic)).then(|| fill("validation_alpha", label, param)),
        "alphanum" => (value.is_empty() || !value.chars().all(|c| c.is_alphabetic() || c.is_ascii_digit())).then(|| fill("validation_alpha_num", label, param)),
        "ncm" => (!is_ncm(value)).then(|| fill("validation_ncm", label, param)),
        // O PHP confere os digitos: 10 (fixo) ou 11 (celular) com o DDD.
        "phone" => (!matches!(value.chars().filter(char::is_ascii_digit).count(), 10 | 11)).then(|| fill("validation_phone", label, param)),
        "cpf" => (!is_cpf(value)).then(|| fill("validation_invalid", label, param)),
        "cnpj" => (!is_cnpj(value)).then(|| fill("validation_invalid", label, param)),
        _ => None,
    }
}

/// O float da mensagem do between como o PHP o interpola (1, 2.5).
fn php_number(n: f64) -> String {
    if n.fract() == 0.0 { format!("{}", n as i64) } else { n.to_string() }
}

/// `regex:padrao`: com os delimitadores do PHP (`/^\d+$/i`) ou sem (o PHP poe `/.../`).
/// Um padrao que nao compila reprova, como o `@preg_match` falso do PHP.
fn regex_matches(pattern: &str, value: &str) -> bool {
    let mut body = pattern.to_owned();
    let mut flags = String::new();
    if let Some(delim) = pattern.chars().next().filter(|c| "/~@#%|!".contains(*c)) {
        if let Some(end) = pattern.rfind(delim).filter(|e| *e > 0) {
            body = pattern[1..end].to_owned();
            flags = pattern[end + 1..].chars().filter(|f| "imsx".contains(*f)).collect();
        }
    }
    let source = if flags.is_empty() { body } else { format!("(?{flags}){body}") };
    regex::Regex::new(&source).is_ok_and(|re| re.is_match(value))
}

fn is_ncm(value: &str) -> bool {
    let b = value.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    (b.len() == 8 && digits(0..8)) || (b.len() == 10 && digits(0..4) && b[4] == b'.' && digits(5..7) && b[7] == b'.' && digits(8..10))
}

/// O valor de um campo de data/hora (`2026-12-02`, `2026-12-02T10:30`, `02/12/2026`).
fn moment(text: &str) -> Option<laravel::time::civil::DateTime> {
    use laravel::time::civil::{Date, DateTime, Time};
    use std::str::FromStr;
    let text = text.trim();
    let midnight = |d: Date| d.to_datetime(Time::midnight());
    DateTime::from_str(text)
        .ok()
        .or_else(|| DateTime::from_str(&format!("{text}:00")).ok())
        .or_else(|| DateTime::from_str(&text.replacen(' ', "T", 1)).ok())
        .or_else(|| Date::from_str(text).ok().map(midnight))
        .or_else(|| {
            let mut parts = text.split('/');
            let (d, m, y) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
            Date::new(y, m, d).ok().map(midnight)
        })
}

/// A referencia de after/before: `today`, `tomorrow`, `yesterday` ou uma data.
fn reference(param: &str) -> Option<laravel::time::civil::DateTime> {
    reference_on(param, laravel::time::today)
}

/// `reference` com o "hoje" de fora (so e pedido para as palavras).
fn reference_on(param: &str, today: impl Fn() -> laravel::time::civil::Date) -> Option<laravel::time::civil::DateTime> {
    let day = match param.trim().to_ascii_lowercase().as_str() {
        "today" | "now" => Some(today()),
        "tomorrow" => today().tomorrow().ok(),
        "yesterday" => today().yesterday().ok(),
        _ => None,
    };
    match day {
        Some(d) => Some(d.to_datetime(laravel::time::civil::Time::midnight())),
        None => moment(param),
    }
}

/// `dateFormat:d/m/Y`: o valor escrito exatamente no formato, e uma data que existe.
/// Formatos: d j m n Y y H G i s e os separadores literais.
fn date_format_ok(format: &str, value: &str) -> bool {
    let (mut year, mut month, mut day) = (2000i16, 1i8, 1i8);
    let (mut hour, mut minute, mut second) = (0i64, 0i64, 0i64);
    let mut rest = value;
    fn take(rest: &mut &str, min: usize, max: usize) -> Option<i64> {
        let n = rest.chars().take(max).take_while(char::is_ascii_digit).count();
        if n < min {
            return None;
        }
        let (digits, tail) = rest.split_at(n);
        *rest = tail;
        digits.parse().ok()
    }
    for token in format.chars() {
        let ok = match token {
            'd' => take(&mut rest, 2, 2).map(|v| day = v as i8),
            'j' => take(&mut rest, 1, 2).map(|v| day = v as i8),
            'm' => take(&mut rest, 2, 2).map(|v| month = v as i8),
            'n' => take(&mut rest, 1, 2).map(|v| month = v as i8),
            'Y' => take(&mut rest, 4, 4).map(|v| year = v as i16),
            'y' => take(&mut rest, 2, 2).map(|v| year = 2000 + v as i16),
            'H' => take(&mut rest, 2, 2).map(|v| hour = v),
            'G' => take(&mut rest, 1, 2).map(|v| hour = v),
            'i' => take(&mut rest, 2, 2).map(|v| minute = v),
            's' => take(&mut rest, 2, 2).map(|v| second = v),
            literal => rest.strip_prefix(literal).map(|tail| rest = tail),
        };
        if ok.is_none() {
            return false;
        }
    }
    rest.is_empty() && laravel::time::civil::Date::new(year, month, day).is_ok() && hour < 24 && minute < 60 && second < 60
}

/// A regra `unique:tabela|Model,coluna[,ignorar]` de cada campo ainda sem erro: o valor
/// nao pode existir na tabela; no update, o proprio registro nao conta. Uma tabela ou
/// coluna que nao existe nao barra nada (o PHP so registra no log).
pub async fn unique_errors<'a>(
    cols: impl Iterator<Item = &'a Col>,
    data: &Map<String, Value>,
    editing: Option<&Value>,
    errors: &mut Map<String, Value>,
) -> laravel::Result<()> {
    use laravel::db::{self, col};
    let mut catalog = crate::catalog::Catalog::default();
    for c in cols {
        if errors.contains_key(&c.field) {
            continue;
        }
        let value = data.get(&c.field).unwrap_or(&Value::Null);
        if as_text(value).is_empty() {
            continue;
        }
        let Some(param) = c.rules.iter().find_map(|r| r.split_once(':').filter(|(n, _)| n.eq_ignore_ascii_case("unique")).map(|(_, p)| p.to_owned())) else {
            continue;
        };
        let parts: Vec<&str> = param.split(',').map(str::trim).collect();
        let Some(table) = unique_table(&mut catalog, parts[0]).await? else {
            tracing::warn!(rule = %param, "ptah: unique rule without a table — not applied");
            continue;
        };
        let column = parts.get(1).copied().filter(|c| !c.is_empty()).unwrap_or(c.field.as_str());
        if !crate::catalog::is_plain(column) {
            continue;
        }
        let Some(kind) = catalog.column_type(&table, column).await? else { continue };
        let Some(condition) = crate::filters::text_condition(col(column), &kind, "=", &Value::String(as_text(value))) else { continue };
        let mut query = db::table(table.as_str()).filter(condition);
        let ignore = parts.get(2).map(|s| (*s).to_owned()).filter(|s| !s.is_empty()).or_else(|| editing.map(crate::config::scalar_text));
        if let (Some(ignore), Some(id_kind)) = (ignore, catalog.column_type(&table, "id").await?) {
            if let Some(id) = crate::filters::bind(&id_kind, &ignore) {
                query = query.filter(col("id").ne(id));
            }
        }
        if query.exists().await? {
            errors.insert(c.field.clone(), msg_label("validation_unique", &c.label));
        }
    }
    Ok(())
}

/// O alvo do unique: uma tabela (`products`) ou um model (`Product`, `App\Models\Product`).
async fn unique_table(catalog: &mut crate::catalog::Catalog, target: &str) -> laravel::Result<Option<String>> {
    if crate::catalog::is_plain(target) && catalog.has_table(target).await? {
        return Ok(Some(target.to_owned()));
    }
    let base = target.rsplit(['\\', '/']).next().unwrap_or_default();
    if base.is_empty() {
        return Ok(None);
    }
    let snake = crate::relations::to_snake(base);
    for table in [crate::relations::plural(&snake), snake] {
        if catalog.has_table(&table).await? {
            return Ok(Some(table));
        }
    }
    Ok(None)
}

/// A mensagem de `key` no idioma do ptah, com o rotulo e o parametro.
fn fill(key: &str, label: &str, param: &str) -> String {
    crate::lang::tr(key, &[("label", label), ("param", param)])
}

fn msg(key: &str, label: &str, param: &str) -> Value {
    Value::String(fill(key, label, param))
}

fn msg_label(key: &str, label: &str) -> Value {
    msg(key, label, "")
}

pub fn as_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.trim().to_owned(),
        Value::Bool(b) => if *b { "1".into() } else { "0".into() },
        other => other.to_string(),
    }
}

fn is_email(value: &str) -> bool {
    let Some((user, domain)) = value.split_once('@') else { return false };
    !user.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') && !value.contains(' ')
}

fn digits(value: &str) -> Vec<u32> {
    value.chars().filter_map(|c| c.to_digit(10)).collect()
}

fn is_cpf(value: &str) -> bool {
    let d = digits(value);
    if d.len() != 11 || d.iter().all(|x| *x == d[0]) {
        return false;
    }
    let check = |len: usize| {
        let sum: u32 = (0..len).map(|i| d[i] * (len as u32 + 1 - i as u32)).sum();
        let rest = (sum * 10) % 11;
        if rest == 10 { 0 } else { rest }
    };
    check(9) == d[9] && check(10) == d[10]
}

/// O CNPJ sem a pontuacao, ou `None` sem a forma de um. Desde julho de 2026 as doze primeiras
/// posicoes aceitam letras; as duas do fim, os digitos verificadores, seguem numericas.
pub(crate) fn bare_cnpj(value: &str) -> Option<String> {
    let bare: String = value.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect();
    (bare.len() == 14 && bare[12..].bytes().all(|b| b.is_ascii_digit())).then_some(bare)
}

fn is_cnpj(value: &str) -> bool {
    // Uma letra vale o codigo ASCII menos 48: "0" a "9" mantem o valor.
    let Some(bare) = bare_cnpj(value) else { return false };
    let d: Vec<u32> = bare.bytes().map(|b| u32::from(b - b'0')).collect();
    if d.iter().all(|x| *x == d[0]) {
        return false;
    }
    let check = |weights: &[u32]| {
        let sum: u32 = weights.iter().enumerate().map(|(i, w)| d[i] * w).sum();
        let rest = sum % 11;
        if rest < 2 { 0 } else { 11 - rest }
    };
    check(&[5, 4, 3, 2, 9, 8, 7, 6, 5, 4, 3, 2]) == d[12] && check(&[6, 5, 4, 3, 2, 9, 8, 7, 6, 5, 4, 3, 2]) == d[13]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_fora_das_opcoes_usa_a_mensagem_do_php() {
        let columns = vec![("id".to_owned(), "bigint".to_owned(), "NO".to_owned()), ("status".to_owned(), "character varying".to_owned(), "NO".to_owned())];
        let cfg = crate::config::build(
            &crate::screens::Screen::new("t", "t"),
            &columns,
            serde_json::json!({"cols": [{"colsNomeFisico": "status", "colsNomeLogico": "Situação", "colsTipo": "select", "colsGravar": true, "colsSelect": {"Aberto": "open"}}]}),
        );
        let data: Map<String, Value> = serde_json::from_value(serde_json::json!({"status": "hacked"})).unwrap();
        let errors = form(cfg.cols.iter(), &data);
        assert_eq!(errors["status"], Value::String(crate::lang::t("sd_value_not_allowed").to_owned()));
    }

    #[test]
    fn documentos() {
        assert!(is_cpf("529.982.247-25"));
        assert!(!is_cpf("111.111.111-11"));
        assert!(is_cnpj("11.444.777/0001-61"));
        assert!(!is_cnpj("11.444.777/0001-62"));
        // O CNPJ com letras: o exemplo da Receita Federal.
        assert!(is_cnpj("12.ABC.345/01DE-35"));
        assert!(is_cnpj("12abc34501de35"));
        for bad in ["12.ABC.345/01DE-36", "12ABC34501DEA5", "00000000000000", "12ABC", ""] {
            assert!(!is_cnpj(bad), "{bad}");
        }
    }

    #[test]
    fn regras() {
        let e = Map::new();
        assert!(rule_error("maxLength:3", "abcd", "Nome", &e).is_some());
        assert!(rule_error("min:0", "-1", "Preço", &e).is_some());
        assert!(rule_error("min:0", "0,5", "Preço", &e).is_none());
        assert!(rule_error("numeric", "1.234,56", "Preço", &e).is_none());
        assert!(rule_error("max:1000", "1.234,56", "Preço", &e).is_some());
        assert!(rule_error("email", "a@b.com", "E-mail", &e).is_none());
        assert!(rule_error("email", "ab.com", "E-mail", &e).is_some());
        assert!(rule_error("regra_desconhecida", "x", "X", &e).is_none());
    }

    #[test]
    fn regras_novas() {
        let none = Map::new();
        let r = |rule: &str, v: &str| rule_error(rule, v, "Campo", &none);
        assert!(r(r"regex:^[A-Z]{2}\d{4}$", "AB1234").is_none());
        assert!(r(r"regex:^[A-Z]{2}\d{4}$", "ab1234").is_some());
        assert!(r("regex:/^[a-z]+$/i", "ABC").is_none(), "flags do PHP");
        assert!(r("regex:/(/", "x").is_some(), "padrao invalido reprova");
        assert!(r("between:1,10", "10").is_none());
        assert_eq!(r("between:1,10", "11").unwrap(), crate::lang::tr("validation_between", &[("label", "Campo"), ("min", "1"), ("max", "10")]));
        assert!(r("digitsBetween:10,11", "(11) 3322-4455").is_none());
        assert!(r("digitsBetween:10,11", "1234").is_some());
        assert!(r("alpha", "Ração").is_none());
        assert!(r("alpha", "Ração1").is_some());
        assert!(r("alphaNum", "Ração1").is_none());
        assert!(r("alphaNum", "a b").is_some());
        assert!(r("ncm", "8471.30.19").is_none());
        assert!(r("ncm", "84713019").is_none());
        assert!(r("ncm", "8471.3019").is_some());
        assert!(r("phone", "(11) 98888-7777").is_none());
        assert!(r("phone", "98888-7777").is_some());
        assert!(r("dateFormat:d/m/Y", "02/12/2026").is_none());
        assert!(r("dateFormat:d/m/Y", "2/12/2026").is_some(), "o d pede dois digitos");
        assert!(r("dateFormat:d/m/Y", "31/02/2026").is_some(), "data que nao existe");
        assert!(r("dateFormat:Y-m-d H:i", "2026-12-02 10:30").is_none());
        assert!(r("after:2026-01-01", "2026-01-02").is_none());
        assert!(r("after:2026-01-01", "2026-01-01").is_some(), "o mesmo dia nao e depois");
        assert!(r("before:2026-01-01", "31/12/2025").is_none());
        assert!(r("after:2026-01-01", "x").unwrap().contains("Campo"), "data invalida");
        let day = || laravel::time::civil::date(2026, 12, 2);
        assert_eq!(reference_on("today", day), moment("2026-12-02"));
        assert_eq!(reference_on("Tomorrow", day), moment("2026-12-03"));
        assert_eq!(reference_on("yesterday", day), moment("2026-12-01"));
        assert_eq!(reference_on("2026-05-01", day), moment("2026-05-01"));
        let mut data = Map::new();
        data.insert("password_confirmation".into(), Value::String("abc".into()));
        assert!(rule_error("confirmed:password_confirmation", "abc", "Senha", &data).is_none());
        assert!(rule_error("confirmed:password_confirmation", "abd", "Senha", &data).is_some());
        assert!(r("unique:products,sku", "x").is_none(), "unique fica para unique_errors");
    }
}

