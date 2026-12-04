//! TOTP (RFC 6238): SHA1, 6 digitos, passo de 30 s, janela de ±1 passo — o
//! mesmo que o Google2FA do ptah PHP aceita. O segredo vai em base32 (o que
//! os apps autenticadores leem) e o QR do `otpauth://` sai em SVG.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit, Mac};
use qrcode::QrCode;
use qrcode::render::svg;
use sha1::Sha1;
use subtle::ConstantTimeEq;

const STEP: u64 = 30;
const DIGITS: u32 = 6;
const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Um segredo novo: 20 bytes aleatorios (160 bits, o que a RFC 4226 recomenda), em base32.
pub fn generate_secret() -> laravel::Result<String> {
    let mut bytes = [0u8; 20];
    getrandom::fill(&mut bytes).map_err(|e| laravel::Error::msg(format!("sem aleatoriedade do sistema: {e}")))?;
    Ok(base32_encode(&bytes))
}

pub fn base32_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// Base32 sem diferenciar maiusculas, ignorando espacos e `=`. None: caractere invalido.
pub fn base32_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 5 / 8);
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for ch in text.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let value = ALPHABET.iter().position(|&a| a as char == ch.to_ascii_uppercase())? as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

/// O codigo HOTP (RFC 4226) do contador, com 6 digitos.
pub fn hotp(key: &[u8], counter: u64) -> String {
    let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(key).expect("HMAC aceita chave de qualquer tamanho");
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[digest.len() - 1] & 0x0f) as usize;
    let binary = (u32::from(digest[offset]) & 0x7f) << 24
        | u32::from(digest[offset + 1]) << 16
        | u32::from(digest[offset + 2]) << 8
        | u32::from(digest[offset + 3]);
    format!("{:0width$}", binary % 10u32.pow(DIGITS), width = DIGITS as usize)
}

/// O codigo do instante (segundos desde 1970).
#[cfg(test)]
pub fn code_at(secret: &str, unix: u64) -> Option<String> {
    Some(hotp(&base32_decode(secret)?, unix / STEP))
}

/// O passo de tempo em que `code` confere (janela de ±1 passo), comparando em tempo constante.
pub fn verify(secret: &str, code: &str, unix: u64) -> Option<u64> {
    let key = base32_decode(secret).filter(|k| !k.is_empty())?;
    let code = code.trim();
    if code.len() != DIGITS as usize || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let now = unix / STEP;
    let mut found = None;
    // Os tres passos sempre: o tempo nao conta qual deles conferiu.
    for step in [now.saturating_sub(1), now, now + 1] {
        if bool::from(hotp(&key, step).as_bytes().ct_eq(code.as_bytes())) && found.is_none() {
            found = Some(step);
        }
    }
    found
}

/// A URI que o app autenticador le (o mesmo formato do Google2FA).
pub fn otpauth_uri(issuer: &str, account: &str, secret: &str) -> String {
    format!(
        "otpauth://totp/{}:{}?secret={secret}&issuer={}&algorithm=SHA1&digits={DIGITS}&period={STEP}",
        url_encode(issuer),
        url_encode(account),
        url_encode(issuer)
    )
}

/// O QR da URI como `data:image/svg+xml;base64,...` (o `src` de um `<img>`), como o ptah PHP.
pub fn qr_data_uri(uri: &str) -> String {
    let Ok(code) = QrCode::new(uri.as_bytes()) else { return String::new() };
    let image = code.render::<svg::Color<'_>>().min_dimensions(200, 200).quiet_zone(true).build();
    format!("data:image/svg+xml;base64,{}", STANDARD.encode(image))
}

/// rawurlencode: so letras, digitos e `-_.~` passam.
pub fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 6238, apendice B (SHA1, segredo ASCII "12345678901234567890"), nos 6 ultimos digitos.
    const RFC_SECRET: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    #[test]
    fn vetores_da_rfc_6238() {
        assert_eq!(base32_encode(b"12345678901234567890"), RFC_SECRET);
        assert_eq!(code_at(RFC_SECRET, 59).unwrap(), "287082");
        assert_eq!(code_at(RFC_SECRET, 1_111_111_109).unwrap(), "081804");
        assert_eq!(code_at(RFC_SECRET, 1_234_567_890).unwrap(), "005924");
        assert_eq!(code_at(RFC_SECRET, 2_000_000_000).unwrap(), "279037");
    }

    #[test]
    fn base32_ida_e_volta() {
        for bytes in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar"] {
            assert_eq!(base32_decode(&base32_encode(bytes)).unwrap(), bytes);
        }
        assert_eq!(base32_decode("mzxw6ytb oi======").unwrap(), b"foobar");
        assert!(base32_decode("1890").is_none());
        let secret = generate_secret().unwrap();
        assert_eq!(secret.len(), 32);
        assert_eq!(base32_decode(&secret).unwrap().len(), 20);
    }

    #[test]
    fn janela_de_um_passo() {
        let now = 1_700_000_000;
        let code = code_at(RFC_SECRET, now).unwrap();
        assert_eq!(verify(RFC_SECRET, &code, now), Some(now / 30));
        assert_eq!(verify(RFC_SECRET, &code, now + 30), Some(now / 30));
        assert_eq!(verify(RFC_SECRET, &code, now - 30), Some(now / 30));
        assert_eq!(verify(RFC_SECRET, &code, now + 90), None);
        assert_eq!(verify(RFC_SECRET, &format!(" {code} "), now), Some(now / 30));
        assert_eq!(verify(RFC_SECRET, "12345", now), None);
        assert_eq!(verify(RFC_SECRET, "abcdef", now), None);
        assert_eq!(verify("", &code, now), None);
    }

    #[test]
    fn uri_e_qr() {
        let uri = otpauth_uri("Meu App", "ana@x.test", "ABC");
        assert_eq!(uri, "otpauth://totp/Meu%20App:ana%40x.test?secret=ABC&issuer=Meu%20App&algorithm=SHA1&digits=6&period=30");
        let qr = qr_data_uri(&uri);
        assert!(qr.starts_with("data:image/svg+xml;base64,"));
        let svg = String::from_utf8(STANDARD.decode(&qr["data:image/svg+xml;base64,".len()..]).unwrap()).unwrap();
        assert!(svg.contains("<svg"));
    }
}
