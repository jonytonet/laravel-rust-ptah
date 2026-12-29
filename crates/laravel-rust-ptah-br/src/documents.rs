//! CPF, CNPJ, telefone e chave Pix: as mesmas regras do plugin `br` do laravel-go-ptah.

use std::sync::LazyLock;

use regex::Regex;

macro_rules! shape {
    ($name:ident, $pattern:literal) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).expect("um padrao valido"));
    };
}

shape!(CPF, r"^[0-9]{3}\.?[0-9]{3}\.?[0-9]{3}-?[0-9]{2}$");
shape!(CNPJ, r"^[0-9A-Z]{12}[0-9]{2}$");
shape!(UUID, r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$");
shape!(EMAIL, r"^[^@\s]+@[^@\s.]+(\.[^@\s.]+)+$");
shape!(PHONE, r"^\+?[0-9\s().-]+$");

const AREA_CODES: &str = " 11 12 13 14 15 16 17 18 19 21 22 24 27 28 31 32 33 34 35 37 38 41 42 43 44 45 46 47 48 49 51 53 54 55 61 62 63 64 65 66 67 68 69 71 73 74 75 77 79 81 82 83 84 85 86 87 88 89 91 92 93 94 95 96 97 98 99 ";

pub(crate) fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// O resto de 11 sobre os pesos; um resto menor que 2 e 0.
fn check_digit(text: &[u8], weights: &[u32]) -> u8 {
    let sum: u32 = text.iter().zip(weights).map(|(c, w)| u32::from(c - b'0') * w).sum();
    match sum % 11 {
        0 | 1 => b'0',
        rest => b'0' + (11 - rest) as u8,
    }
}

fn repeated(text: &[u8]) -> bool {
    text.iter().all(|c| *c == text[0])
}

pub(crate) fn is_cpf(text: &str) -> bool {
    if !CPF.is_match(text.trim()) {
        return false;
    }
    let d = digits(text);
    let d = d.as_bytes();
    !repeated(d) && d[9] == check_digit(d, &[10, 9, 8, 7, 6, 5, 4, 3, 2]) && d[10] == check_digit(d, &[11, 10, 9, 8, 7, 6, 5, 4, 3, 2])
}

/// So os 14 caracteres, em maiusculas.
pub(crate) fn bare_cnpj(text: &str) -> String {
    text.to_uppercase().chars().filter(|c| !matches!(c, '.' | '/' | '-' | ' ')).collect()
}

/// Aceita letras, que valem o codigo ASCII menos 48.
pub(crate) fn is_cnpj(text: &str) -> bool {
    const WEIGHTS: [u32; 13] = [6, 5, 4, 3, 2, 9, 8, 7, 6, 5, 4, 3, 2];
    let d = bare_cnpj(text);
    let d = d.as_bytes();
    CNPJ.is_match(&bare_cnpj(text)) && !repeated(d) && d[12] == check_digit(d, &WEIGHTS[1..]) && d[13] == check_digit(d, &WEIGHTS)
}

/// 10 digitos, ou 11 com um 9 depois do DDD.
pub(crate) fn is_phone(text: &str) -> bool {
    let d = digits(text);
    if !PHONE.is_match(text.trim()) || !matches!(d.len(), 10 | 11) {
        return false;
    }
    let third = d.as_bytes()[2];
    AREA_CODES.contains(&format!(" {} ", &d[..2])) && if d.len() == 10 { (b'2'..=b'5').contains(&third) } else { third == b'9' }
}

/// O tipo da chave e como os bancos a escrevem, ou None. Onze digitos que sao um CPF e um telefone
/// ao mesmo tempo sao um CPF, a nao ser com o + do pais.
pub(crate) fn pix_key(text: &str) -> Option<(&'static str, String)> {
    let text = text.trim();
    let lower = text.to_lowercase();
    let all = digits(text);
    if UUID.is_match(&lower) {
        return Some(("random", lower));
    }
    if text.contains('@') {
        return (EMAIL.is_match(text) && text.len() <= 77).then_some(("email", lower));
    }
    if text.starts_with('+') {
        return all.strip_prefix("55").filter(|local| is_phone(local)).map(|local| ("phone", format!("+55{local}")));
    }
    if is_cpf(text) {
        return Some(("cpf", all));
    }
    if is_cnpj(text) {
        return Some(("cnpj", bare_cnpj(text)));
    }
    is_phone(text).then(|| ("phone", format!("+55{all}")))
}

/// Uma chave gravada, com a pontuacao e o tipo.
pub(crate) fn show_pix(stored: &str) -> String {
    match pix_key(stored) {
        Some(("cpf", k)) => format!("{}.{}.{}-{} (CPF)", &k[..3], &k[3..6], &k[6..9], &k[9..]),
        Some(("cnpj", k)) => format!("{}.{}.{}/{}-{} (CNPJ)", &k[..2], &k[2..5], &k[5..8], &k[8..12], &k[12..]),
        Some(("phone", k)) => {
            let n = &k[3..];
            format!("({}) {}-{}", &n[..2], &n[2..n.len() - 4], &n[n.len() - 4..])
        }
        _ => stored.to_owned(),
    }
}
