//! O pouco do PHP que o motor precisa igual para dizer o mesmo: `(float)`,
//! `is_numeric`, `number_format`, os formatos de data do `Carbon::format` e o
//! `ucfirst`. A saida da listagem (celulas, totais, quebras) depende disso.

use laravel::time::civil::{Date, DateTime, Time};

/// `(float) "12abc"` = 12, `(float) "abc"` = 0: o prefixo numerico, como o PHP.
pub fn float(text: &str) -> f64 {
    let s = text.trim_start();
    let bytes = s.as_bytes();
    let mut end = 0;
    let mut seen_digit = false;
    if end < bytes.len() && (bytes[end] == b'-' || bytes[end] == b'+') {
        end += 1;
    }
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
        seen_digit = true;
    }
    if end < bytes.len() && bytes[end] == b'.' {
        end += 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
            seen_digit = true;
        }
    }
    if seen_digit && end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
        let mut e = end + 1;
        if e < bytes.len() && (bytes[e] == b'-' || bytes[e] == b'+') {
            e += 1;
        }
        if e < bytes.len() && bytes[e].is_ascii_digit() {
            while e < bytes.len() && bytes[e].is_ascii_digit() {
                e += 1;
            }
            end = e;
        }
    }
    if !seen_digit {
        return 0.0;
    }
    s[..end].parse().unwrap_or(0.0)
}

/// `(float) $value` de um valor JSON.
pub fn float_of(value: &serde_json::Value) -> f64 {
    match value {
        serde_json::Value::Number(n) => n.as_f64().unwrap_or(0.0),
        serde_json::Value::String(s) => float(s),
        serde_json::Value::Bool(b) => f64::from(u8::from(*b)),
        _ => 0.0,
    }
}

/// `is_numeric`: espaco a esquerda, sinal, digitos com um ponto, expoente.
pub fn is_numeric(text: &str) -> bool {
    let s = text.trim_start_matches([' ', '\t', '\n', '\r', '\u{b}', '\u{c}']).trim_end_matches([' ', '\t', '\n', '\r', '\u{b}', '\u{c}']);
    if s.is_empty() {
        return false;
    }
    let body = s.strip_prefix(['-', '+']).unwrap_or(s);
    let (mantissa, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |p: &str| p.chars().all(|c| c.is_ascii_digit());
    let mantissa_ok = digits(int) && digits(frac) && !(int.is_empty() && frac.is_empty());
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['-', '+']).unwrap_or(e);
        !e.is_empty() && digits(e)
    });
    mantissa_ok && exponent_ok
}

/// Um valor JSON e "numerico" para o PHP (numero, ou texto numerico).
pub fn value_is_numeric(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Number(_) => true,
        serde_json::Value::String(s) => is_numeric(s),
        _ => false,
    }
}

/// `number_format($n, $decimals, $dec, $thousands)`: arredonda meio para longe do zero.
pub fn number_format(value: f64, decimals: usize, dec: &str, thousands: &str) -> String {
    let factor = 10f64.powi(i32::try_from(decimals).unwrap_or(0));
    let rounded = (value.abs() * factor + 1e-9).round() / factor;
    let negative = value < 0.0 && rounded != 0.0;
    let text = format!("{rounded:.decimals$}");
    let (int, frac) = text.split_once('.').unwrap_or((&text, ""));
    let mut grouped = String::new();
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push_str(thousands);
        }
        grouped.push(ch);
    }
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    out.push_str(&grouped);
    if decimals > 0 {
        out.push_str(dec);
        out.push_str(frac);
    }
    out
}

/// Um float como o `(string)` do PHP: `12.0` → "12", `12.5` → "12.5".
pub fn float_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        let s = format!("{value}");
        s
    }
}

/// `Str::ucfirst`.
pub fn ucfirst(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

// ── Datas (Carbon::parse e format) ──────────────────────────────────────────

/// Um instante lido como o `Carbon::parse` le o que o banco devolve: `2026-12-02`,
/// `2026-12-02 10:30:00`, `2026-12-02T10:30:00Z`, `02/12/2026` (o `dd/mm/aaaa` brasileiro).
/// O fuso: o do app (UTC), como o `config('app.timezone')` padrao.
pub fn parse_datetime(text: &str) -> Option<DateTime> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(ts) = t.parse::<laravel::time::Timestamp>() {
        return Some(ts.to_zoned_datetime(laravel::time::tz::TimeZone::UTC).datetime());
    }
    let normal = t.replacen(' ', "T", 1);
    if let Ok(dt) = normal.parse::<DateTime>() {
        return Some(dt);
    }
    // Com fuso no fim (`+00:00`, `-03`), sem ser um Timestamp valido para o jiff.
    if normal.len() > 19 {
        if let Ok(dt) = normal[..19].parse::<DateTime>() {
            return Some(dt);
        }
    }
    parse_date(t).map(|d| d.to_datetime(Time::midnight()))
}

/// So a data: `2026-12-02`, `02/12/2026`, ou o comeco de um instante.
pub fn parse_date(text: &str) -> Option<Date> {
    let t = text.trim();
    if let Ok(d) = t.parse::<Date>() {
        return Some(d);
    }
    if t.len() >= 10 {
        if let Ok(d) = t[..10].parse::<Date>() {
            return Some(d);
        }
    }
    let mut parts = t.split('/');
    let (d, m, y) = (parts.next()?.trim().parse().ok()?, parts.next()?.trim().parse().ok()?, parts.next()?.trim().parse().ok()?);
    if parts.next().is_some() {
        return None;
    }
    Date::new(y, m, d).ok()
}

/// O `format()` do PHP com os caracteres que as telas usam (d j m n Y y H G h g i s A a D l M F).
/// Um caractere precedido de `\` sai como esta.
pub fn date_format(dt: DateTime, format: &str, lang: crate::lang::Lang) -> String {
    let mut out = String::new();
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        let (y, m, d) = (dt.year(), dt.month(), dt.day());
        let (h, i, s) = (dt.hour(), dt.minute(), dt.second());
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            'd' => out.push_str(&format!("{d:02}")),
            'j' => out.push_str(&d.to_string()),
            'm' => out.push_str(&format!("{m:02}")),
            'n' => out.push_str(&m.to_string()),
            'Y' => out.push_str(&y.to_string()),
            'y' => out.push_str(&format!("{:02}", y.rem_euclid(100))),
            'H' => out.push_str(&format!("{h:02}")),
            'G' => out.push_str(&h.to_string()),
            'h' => out.push_str(&format!("{:02}", if h % 12 == 0 { 12 } else { h % 12 })),
            'g' => out.push_str(&(if h % 12 == 0 { 12 } else { h % 12 }).to_string()),
            'i' => out.push_str(&format!("{i:02}")),
            's' => out.push_str(&format!("{s:02}")),
            'A' => out.push_str(if h < 12 { "AM" } else { "PM" }),
            'a' => out.push_str(if h < 12 { "am" } else { "pm" }),
            // O `format` do PHP (nao o `translatedFormat`) escreve os nomes em ingles.
            'F' => out.push_str(month_name(m, crate::lang::Lang::En)),
            'M' => out.push_str(&month_name(m, crate::lang::Lang::En)[..3]),
            'l' => out.push_str(weekday_name(dt.date().weekday())),
            'D' => out.push_str(&weekday_name(dt.date().weekday())[..3]),
            other => out.push(other),
        }
    }
    let _ = lang;
    out
}

/// O nome do mes no idioma (o `translatedFormat('F')` do Carbon).
pub fn month_name(month: i8, lang: crate::lang::Lang) -> &'static str {
    const EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    const PT: [&str; 12] = ["janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro", "novembro", "dezembro"];
    let idx = usize::try_from(month.clamp(1, 12) - 1).unwrap_or(0);
    match lang {
        crate::lang::Lang::PtBr => PT[idx],
        crate::lang::Lang::En => EN[idx],
    }
}

fn weekday_name(day: laravel::time::Weekday) -> &'static str {
    use laravel::time::Weekday as W;
    match day {
        W::Monday => "Monday",
        W::Tuesday => "Tuesday",
        W::Wednesday => "Wednesday",
        W::Thursday => "Thursday",
        W::Friday => "Friday",
        W::Saturday => "Saturday",
        W::Sunday => "Sunday",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn como_o_php() {
        assert_eq!(float("12abc"), 12.0);
        assert_eq!(float("abc"), 0.0);
        assert_eq!(float(" -3.5e2x"), -350.0);
        assert!(is_numeric("12"));
        assert!(is_numeric(" 1.5"));
        assert!(is_numeric("-.5"));
        assert!(is_numeric("1e3"));
        assert!(!is_numeric("1,5"));
        assert!(!is_numeric("abc"));
        assert!(!is_numeric(""));
        assert_eq!(number_format(1234.5, 2, ",", "."), "1.234,50");
        assert_eq!(number_format(1234567.891, 2, ".", ","), "1,234,567.89");
        assert_eq!(number_format(0.125, 2, ",", "."), "0,13");
        assert_eq!(number_format(-2.5, 0, ",", "."), "-3");
        assert_eq!(number_format(999.0, 0, ",", "."), "999");
        assert_eq!(float_text(12.0), "12");
        assert_eq!(float_text(12.5), "12.5");
        assert_eq!(ucfirst("dezembro 2026"), "Dezembro 2026");
    }

    #[test]
    fn datas() {
        let dt = parse_datetime("2026-12-02T10:05:09Z").unwrap();
        assert_eq!(date_format(dt, "d/m/Y H:i", crate::lang::Lang::PtBr), "02/12/2026 10:05");
        assert_eq!(parse_date("02/12/2026").unwrap().to_string(), "2026-12-02");
        assert_eq!(parse_datetime("2026-12-02 08:00:00").unwrap().hour(), 8);
        assert_eq!(parse_datetime("2026-12-02").unwrap().hour(), 0);
        assert!(parse_datetime("abc").is_none());
        assert_eq!(date_format(dt, "\\D\\i\\a j", crate::lang::Lang::En), "Dia 2");
    }
}
