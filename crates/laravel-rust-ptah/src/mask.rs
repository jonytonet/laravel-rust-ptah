//! Mascaras (`colsMask`, Support/PtahMask + MaskPresets do PHP) e dinheiro em
//! centavos (Support/MoneyInput).
//!
//! Embutidas, como no PHP: `digits` e `decimal`. O preset `br` (cpf, cnpj,
//! documento, cep, telefone, placa, pis, inscricao_estadual e os nomes em
//! ingles phone, zipcode/zip/postal_code, document, plate) e DESLIGADO por padrao,
//! como no PHP (`'presets' => []` em `config/ptah-masks.php`), e liga de dois jeitos:
//! `PTAH_MASK_PRESETS=br` (o `presets` do arquivo de config) ou, no codigo,
//! `PtahServiceProvider::mask_preset("br")` (o `PtahMask::preset('br')` do provider do
//! PHP). Nao segue o idioma: idioma de interface nao e jurisdicao.
//!
//! As mascaras do app (`PtahServiceProvider::mask`, o `PtahMask::define` / as entradas do
//! `ptah-masks.php`) ganham do preset e das embutidas.

/// Uma mascara: os padroes (o de maior capacidade primeiro) e a regra do que vai ao banco.
#[derive(Debug, Clone, PartialEq)]
pub struct Mask {
    pub patterns: Vec<String>,
    pub store: &'static str,
}

impl Mask {
    /// O `placeholder` do registro do PHP: o primeiro padrao (o de maior capacidade).
    pub fn placeholder(&self) -> Option<String> {
        self.patterns.first().cloned()
    }

    /// O teclado: `digits` numerico, `decimal` decimal; um padrao sem letra, numerico.
    pub fn input_mode(&self) -> &'static str {
        match self.store {
            "digits" if self.patterns.is_empty() => "numeric",
            "decimal" if self.patterns.is_empty() => "decimal",
            _ if self.patterns.is_empty() => "text",
            _ if self.patterns.iter().any(|p| p.contains(['A', '*'])) => "text",
            _ => "numeric",
        }
    }

    /// O maior padrao em caracteres (null sem padrao).
    pub fn max_length(&self) -> Option<usize> {
        self.patterns.iter().map(|p| p.chars().count()).max()
    }
}

/// `colsMaskTransform` (applyMaskTransforms do PHP): o valor do formulario como vai ao banco.
/// Um nome desconhecido deixa o valor como esta.
pub fn transform(name: &str, value: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    let text = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => if *b { "1".into() } else { String::new() },
        _ => String::new(),
    };
    match name {
        "money_to_float" => serde_json::Number::from_f64(money_to_float(&text)).map_or(Value::Null, Value::Number),
        "digits_only" => Value::String(text.chars().filter(char::is_ascii_digit).collect()),
        "plate_clean" => Value::String(text.to_uppercase().chars().filter(|c| c.is_ascii_uppercase() || c.is_ascii_digit()).collect()),
        "date_br_to_iso" => Value::String(match text.split('/').collect::<Vec<_>>()[..] {
            [d, m, y] if d.len() == 2 && m.len() == 2 && y.len() == 4 && text.chars().all(|c| c.is_ascii_digit() || c == '/') => format!("{y}-{m}-{d}"),
            _ => text,
        }),
        "date_iso_to_br" => Value::String(match text.split('-').collect::<Vec<_>>()[..] {
            [y, m, d] if d.len() == 2 && m.len() == 2 && y.len() == 4 && text.chars().all(|c| c.is_ascii_digit() || c == '-') => format!("{d}/{m}/{y}"),
            _ => text,
        }),
        "uppercase" => Value::String(text.to_uppercase()),
        "lowercase" => Value::String(text.to_lowercase()),
        "trim" => Value::String(text.trim().to_owned()),
        _ => value.clone(),
    }
}

/// `money_to_float`: "R$ 1.253,08" -> 1253.08, "25,50" -> 25.5, "1,000" -> 1000.
pub fn money_to_float(text: &str) -> f64 {
    let clean: String = text.trim().chars().filter(|c| c.is_ascii_digit() || matches!(c, '.' | ',')).collect();
    if clean.is_empty() {
        return 0.0;
    }
    let negative = text.trim().starts_with('-');
    let number = match (clean.rfind('.'), clean.rfind(',')) {
        (Some(d), Some(c)) if c > d => crate::php::float(&clean.replace('.', "").replace(',', ".")),
        (Some(_), Some(_)) => crate::php::float(&clean.replace(',', "")),
        (None, Some(c)) if clean.len() - c - 1 <= 2 => crate::php::float(&clean.replace(',', ".")),
        (None, Some(_)) => crate::php::float(&clean.replace(',', "")),
        _ => crate::php::float(&clean),
    };
    if negative { -number } else { number }
}

const BR: &[(&str, &[&str], &str)] = &[
    ("cpf", &["000.000.000-00"], "digits"),
    ("cnpj", &["**.***.***/****-00"], "alnum"),
    ("documento", &["000.000.000-00", "**.***.***/****-00"], "alnum"),
    ("cep", &["00000-000"], "digits"),
    ("telefone", &["(00) 0000-0000", "(00) 00000-0000"], "digits"),
    ("placa", &["AAA-0000", "AAA0A00"], "upper"),
    ("pis", &["000.00000.00-0"], "digits"),
    ("inscricao_estadual", &["000.000.000.000"], "digits"),
];

const BR_ALIASES: &[(&str, &str)] =
    &[("phone", "telefone"), ("zipcode", "cep"), ("zip", "cep"), ("postal_code", "cep"), ("document", "documento"), ("plate", "placa")];

/// As mascaras e presets que o app registrou no provider.
#[derive(Debug, Clone, Default)]
pub(crate) struct Registry {
    pub presets: Vec<String>,
    pub custom: Vec<(String, Mask)>,
}

static REGISTRY: std::sync::OnceLock<Registry> = std::sync::OnceLock::new();

pub(crate) fn set(registry: Registry) {
    let _ = REGISTRY.set(registry);
}

/// O `store` de uma mascara do app (`digits`, `alnum`, `alnum_upper`, `upper`, `lower`, `trim`, `decimal`, `raw`).
pub(crate) fn store_rule(name: &str) -> &'static str {
    match name.trim().to_ascii_lowercase().as_str() {
        "digits" => "digits",
        "alnum" => "alnum",
        "alnum_upper" => "alnum_upper",
        "upper" => "upper",
        "lower" => "lower",
        "trim" => "trim",
        "decimal" => "decimal",
        _ => "raw",
    }
}

/// Uma mascara do app: os padroes do maior para o menor (a regra do `pick`).
pub(crate) fn define(patterns: &[&str], store: &str) -> Mask {
    let mut patterns: Vec<String> = patterns.iter().map(|p| (*p).to_owned()).filter(|p| !p.is_empty()).collect();
    patterns.sort_by_key(|p| std::cmp::Reverse(capacity(p)));
    Mask { patterns, store: store_rule(store) }
}

/// A mascara registrada com esse nome, ou None (um nome que ninguem definiu nao reescreve nada).
pub fn get(name: &str) -> Option<Mask> {
    let key = name.trim().to_ascii_lowercase();
    if let Some((_, mask)) = REGISTRY.get().and_then(|r| r.custom.iter().find(|(n, _)| *n == key)) {
        return Some(mask.clone());
    }
    match key.as_str() {
        "digits" => return Some(Mask { patterns: Vec::new(), store: "digits" }),
        "decimal" => return Some(Mask { patterns: Vec::new(), store: "decimal" }),
        _ => {}
    }
    if !presets().iter().any(|p| p == "br") {
        return None;
    }
    let real = BR_ALIASES.iter().find(|(alias, _)| *alias == key).map_or(key.as_str(), |(_, name)| name);
    BR.iter().find(|(n, _, _)| *n == real).map(|(_, patterns, store)| {
        let mut patterns: Vec<String> = patterns.iter().map(|p| (*p).to_owned()).collect();
        // A ordem e a regra: o de maior capacidade primeiro.
        patterns.sort_by_key(|p| std::cmp::Reverse(capacity(p)));
        Mask { patterns, store }
    })
}

/// `PtahMask::names()`: as mascaras que resolvem — as embutidas (`digits`, `decimal`), as dos
/// presets ligados (com os apelidos), as do app e as legadas (`money_brl`, `uppercase`).
pub fn names() -> Vec<String> {
    let mut out: Vec<String> = vec!["digits".into(), "decimal".into()];
    if presets().iter().any(|p| p == "br") {
        out.extend(BR.iter().map(|(n, _, _)| (*n).to_owned()));
        out.extend(BR_ALIASES.iter().map(|(a, _)| (*a).to_owned()));
    }
    out.extend(REGISTRY.get().into_iter().flat_map(|r| r.custom.iter().map(|(n, _)| n.clone())));
    out.extend(["money_brl".to_owned(), "uppercase".to_owned()]);
    out.dedup();
    out
}

/// Os presets ligados: os do env (`PTAH_MASK_PRESETS`) e os do provider (`mask_preset`).
fn presets() -> Vec<String> {
    let mut out: Vec<String> = crate::settings::current().mask_presets.split(',').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect();
    out.extend(REGISTRY.get().into_iter().flat_map(|r| r.presets.iter().cloned()));
    out
}

/// O que vai ao banco (`PtahMask::store`): so as regras de texto.
pub fn store(mask: &Mask, value: &str) -> String {
    match mask.store {
        "digits" => value.chars().filter(char::is_ascii_digit).collect(),
        "alnum" => value.chars().filter(char::is_ascii_alphanumeric).collect(),
        "alnum_upper" => value.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_uppercase(),
        "upper" => value.trim().to_uppercase(),
        "lower" => value.trim().to_lowercase(),
        "trim" => value.trim().to_owned(),
        "decimal" => to_decimal(value).to_string(),
        _ => value.to_owned(),
    }
}

/// `PtahMask::format`: o valor cru como a mascara mostra (`52998224725` → `529.982.247-25`).
pub fn format(name: &str, value: &str) -> String {
    let Some(mask) = get(name) else { return value.to_owned() };
    if mask.patterns.is_empty() || value.is_empty() {
        return value.to_owned();
    }
    let chars: Vec<char> = value.chars().collect();
    apply_pattern(&pick(&mask.patterns, value), &chars)
}

fn capacity(pattern: &str) -> usize {
    pattern.chars().filter(|c| matches!(c, '0' | 'A' | '*')).count()
}

/// O MENOR padrao que ainda cabe o que foi digitado (a lista vem do maior para o menor).
fn pick(patterns: &[String], raw: &str) -> String {
    let tokens = raw.chars().filter(char::is_ascii_alphanumeric).count();
    let mut chosen = patterns[0].clone();
    for pattern in patterns {
        if capacity(pattern) >= tokens {
            chosen = pattern.clone();
        }
    }
    chosen
}

fn apply_pattern(pattern: &str, chars: &[char]) -> String {
    let mut out = String::new();
    let mut i = 0;
    for token in pattern.chars() {
        if !matches!(token, '0' | 'A' | '*') {
            if i < chars.len() {
                out.push(token);
            }
            continue;
        }
        while i < chars.len() && !fits(token, chars[i]) {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn fits(token: char, c: char) -> bool {
    match token {
        '0' => c.is_ascii_digit(),
        'A' => c.is_ascii_alphabetic(),
        '*' => c.is_ascii_alphanumeric(),
        _ => false,
    }
}

/// `PtahMask::toDecimal`: o ultimo separador e o decimal.
fn to_decimal(value: &str) -> f64 {
    let clean: String = value.chars().filter(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-')).collect();
    if clean.is_empty() || clean == "-" {
        return 0.0;
    }
    let dot = clean.rfind('.');
    let comma = clean.rfind(',');
    let parsed = match (dot, comma) {
        (Some(d), Some(c)) if c > d => clean.replace('.', "").replace(',', "."),
        (Some(_), Some(_)) => clean.replace(',', ""),
        (None, Some(c)) if clean.len() - c - 1 <= 2 => clean.replace(',', "."),
        (None, Some(_)) => clean.replace(',', ""),
        _ => clean,
    };
    crate::php::float(&parsed)
}

// ── Dinheiro em centavos (MoneyInput) ───────────────────────────────────────

/// O que a pessoa digitou em reais, em centavos: `"2.160,00"`, `"2160"`, `"R$ 2.160,00"`,
/// `"1,234.56"` → 216000 / 123456. None quando nao e um valor (o filtro e descartado).
pub fn to_cents(raw: &serde_json::Value, currency: &str) -> Option<i64> {
    match raw {
        serde_json::Value::Number(n) if n.is_i64() => return n.as_i64()?.checked_mul(100),
        serde_json::Value::Number(n) => return to_cents_text(&format!("{:.2}", n.as_f64()?), currency),
        serde_json::Value::String(s) => to_cents_text(s, currency),
        _ => None,
    }
}

pub fn to_cents_text(raw: &str, currency: &str) -> Option<i64> {
    let mut s = raw.replace(['\u{00A0}', ' '], "").replace("R$", "").replace("r$", "");
    if !currency.is_empty() {
        s = s.replace(currency, "");
    }
    let mut s = s.trim().to_owned();
    let negative = s.starts_with('-');
    if negative {
        s.remove(0);
    }
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') || !s.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let comma = s.rfind(',');
    let dot = s.rfind('.');
    let decimal_at = match (comma, dot) {
        (Some(c), Some(d)) => Some(c.max(d)),
        (Some(c), None) => Some(c),
        (None, Some(d)) => {
            let tail = s.len() - d - 1;
            (1..=2).contains(&tail).then_some(d)
        }
        (None, None) => None,
    };
    let (int, frac) = match decimal_at {
        None => (s.replace(['.', ','], ""), String::new()),
        Some(at) => {
            let frac = s[at + 1..].to_owned();
            if frac.is_empty() || !frac.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            (s[..at].replace(['.', ','], ""), frac)
        }
    };
    let int = if int.is_empty() { "0".to_owned() } else { int };
    if !int.chars().all(|c| c.is_ascii_digit()) || int.len() > 15 {
        return None;
    }
    let mut frac = frac;
    while frac.len() < 3 {
        frac.push('0');
    }
    let whole: i64 = int.parse().ok()?;
    let two: i64 = frac[..2].parse().ok()?;
    let round = i64::from(frac.as_bytes()[2] - b'0' >= 5);
    let cents = whole * 100 + two + round;
    Some(if negative { -cents } else { cents })
}

/// Centavos em reais com ponto (`216000` → `"2160.00"`), o que o chip do filtro mostra.
pub fn from_cents(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let c = cents.unsigned_abs();
    format!("{sign}{}.{:02}", c / 100, c % 100)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn centavos_como_o_money_input() {
        assert_eq!(to_cents(&json!("2.160,00"), ""), Some(216000));
        assert_eq!(to_cents(&json!("R$ 2.160,00"), ""), Some(216000));
        assert_eq!(to_cents(&json!("2160"), ""), Some(216000));
        assert_eq!(to_cents(&json!("1,234.56"), ""), Some(123456));
        assert_eq!(to_cents(&json!("1.234"), ""), Some(123400), "tres casas depois do ponto: milhar");
        assert_eq!(to_cents(&json!("12.5"), ""), Some(1250));
        assert_eq!(to_cents(&json!("0,005"), ""), Some(1), "a terceira casa arredonda");
        assert_eq!(to_cents(&json!("-3,10"), ""), Some(-310));
        assert_eq!(to_cents(&json!(25), ""), Some(2500));
        assert_eq!(to_cents(&json!("abc"), ""), None);
        assert_eq!(to_cents(&json!("1,"), ""), None);
        assert_eq!(from_cents(216000), "2160.00");
        assert_eq!(from_cents(-5), "-0.05");
    }

    #[test]
    fn transformacoes_do_formulario() {
        assert_eq!(transform("money_to_float", &json!("R$ 1.253,08")), json!(1253.08));
        assert_eq!(transform("money_to_float", &json!("25,50")), json!(25.5));
        assert_eq!(transform("money_to_float", &json!("1,000")), json!(1000.0));
        assert_eq!(transform("money_to_float", &json!("1,234.56")), json!(1234.56));
        assert_eq!(transform("digits_only", &json!("529.982.247-25")), json!("52998224725"));
        assert_eq!(transform("plate_clean", &json!("abc-1d23")), json!("ABC1D23"));
        assert_eq!(transform("date_br_to_iso", &json!("01/12/2024")), json!("2024-12-01"));
        assert_eq!(transform("date_iso_to_br", &json!("2024-12-01")), json!("01/12/2024"));
        assert_eq!(transform("uppercase", &json!("ração")), json!("RAÇÃO"));
        assert_eq!(transform("nada", &json!("x")), json!("x"));
        let phone = Mask { patterns: vec!["(00) 00000-0000".into(), "(00) 0000-0000".into()], store: "digits" };
        assert_eq!((phone.placeholder().as_deref(), phone.input_mode(), phone.max_length()), (Some("(00) 00000-0000"), "numeric", Some(15)));
        let plate = Mask { patterns: vec!["AAA0A00".into()], store: "upper" };
        assert_eq!(plate.input_mode(), "text");
        assert_eq!(get("digits").unwrap().input_mode(), "numeric");
        assert_eq!(get("decimal").unwrap().input_mode(), "decimal");
        assert_eq!(get("decimal").unwrap().max_length(), None);
    }

    #[test]
    fn padroes_e_store() {
        let phone = Mask { patterns: vec!["(00) 00000-0000".into(), "(00) 0000-0000".into()], store: "digits" };
        assert_eq!(apply_pattern(&pick(&phone.patterns, "1133224455"), &"1133224455".chars().collect::<Vec<_>>()), "(11) 3322-4455");
        assert_eq!(apply_pattern(&pick(&phone.patterns, "11988887777"), &"11988887777".chars().collect::<Vec<_>>()), "(11) 98888-7777");
        assert_eq!(store(&phone, "(11) 98888-7777"), "11988887777");
        let plate = Mask { patterns: vec!["AAA0A00".into()], store: "upper" };
        assert_eq!(store(&plate, " abc1d23 "), "ABC1D23");
        assert_eq!(to_decimal("1.234,56"), 1234.56);
        assert_eq!(to_decimal("1,234.56"), 1234.56);
        assert_eq!(to_decimal("1,000"), 1000.0);
        // Embutidas sempre; o preset so com PTAH_MASK_PRESETS=br (fora de uma requisicao: desligado).
        assert!(get("digits").is_some());
        assert!(get("cpf").is_none());
        // Uma mascara do app: os padroes do maior para o menor, o store pelo nome.
        let zip = define(&["00000", "00000-0000"], "DIGITS");
        assert_eq!(zip.patterns, ["00000-0000", "00000"]);
        assert_eq!(zip.store, "digits");
        assert_eq!(define(&["0"], "qualquer").store, "raw");
    }
}
