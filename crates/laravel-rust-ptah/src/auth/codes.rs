//! Os codigos do 2FA que nao sao TOTP: os de recuperacao (uso unico) e o
//! codigo por e-mail (6 digitos, 10 minutos, guardado so como hash). E o
//! envelope dos segredos no banco, legivel pelo ptah PHP.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Validade do codigo por e-mail (o EMAIL_TTL do ptah PHP).
pub const EMAIL_TTL_SECS: u64 = 600;

const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

fn random_bytes<const N: usize>() -> laravel::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|e| laravel::Error::msg(format!("sem aleatoriedade do sistema: {e}")))?;
    Ok(bytes)
}

/// `Str::random(len)`: letras e digitos, sem vies de modulo.
pub fn random_string(len: usize) -> laravel::Result<String> {
    let mut out = String::with_capacity(len);
    while out.len() < len {
        for byte in random_bytes::<64>()? {
            // 248 = 4 * 62: descarta o resto para nao favorecer letra nenhuma.
            if byte < 248 && out.len() < len {
                out.push(ALNUM[(byte % 62) as usize] as char);
            }
        }
    }
    Ok(out)
}

/// Oito codigos `xxxxxxxxxx-xxxxxxxxxx`, como o ptah PHP.
pub fn recovery_codes() -> laravel::Result<Vec<String>> {
    (0..8).map(|_| Ok(format!("{}-{}", random_string(10)?, random_string(10)?))).collect()
}

/// Tira `code` da lista se ele estiver la (uso unico). Compara todos, em tempo constante.
pub fn consume_recovery(codes: &mut Vec<String>, code: &str) -> bool {
    let code = code.trim();
    if code.is_empty() {
        return false;
    }
    let wanted = Sha256::digest(code.as_bytes());
    let mut found = None;
    for (index, candidate) in codes.iter().enumerate() {
        if bool::from(Sha256::digest(candidate.as_bytes()).ct_eq(&wanted)) && found.is_none() {
            found = Some(index);
        }
    }
    match found {
        Some(index) => {
            codes.remove(index);
            true
        }
        None => false,
    }
}

/// O codigo por e-mail como fica no cache: hash com sal e o fim da validade.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmailCode {
    salt: String,
    hash: String,
    expires_at: u64,
}

impl EmailCode {
    /// Um codigo novo de 6 digitos (100000..=999999, como o random_int do PHP) e o que guardar.
    pub fn issue(now: u64) -> laravel::Result<(String, Self)> {
        let code = loop {
            let n = u32::from_le_bytes(random_bytes::<4>()?);
            // Abaixo de 4_294_800_000 (o maior multiplo de 900_000 em 32 bits): sem vies.
            if n < 4_294_800_000 {
                break 100_000 + n % 900_000;
            }
        };
        let code = code.to_string();
        let salt = random_string(16)?;
        let hash = Self::digest(&salt, &code);
        Ok((code, Self { salt, hash, expires_at: now + EMAIL_TTL_SECS }))
    }

    fn digest(salt: &str, code: &str) -> String {
        let digest = Sha256::digest(format!("{salt}|{code}").as_bytes());
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn matches(&self, code: &str, now: u64) -> bool {
        let fresh = now < self.expires_at;
        let same = bool::from(Self::digest(&self.salt, code.trim()).as_bytes().ct_eq(self.hash.as_bytes()));
        fresh && same
    }
}

/// O texto como o `encrypt()` do PHP o serializa (`s:5:"texto";`): o segredo
/// gravado aqui o ptah PHP le com `decrypt()`, e vice-versa.
pub fn php_serialize(text: &str) -> String {
    format!("s:{}:\"{text}\";", text.len())
}

/// O texto de dentro de `s:N:"...";`; outro formato volta como veio.
pub fn php_unserialize(raw: &str) -> String {
    let Some(rest) = raw.strip_prefix("s:") else { return raw.to_owned() };
    let Some((len, body)) = rest.split_once(':') else { return raw.to_owned() };
    let Ok(len) = len.parse::<usize>() else { return raw.to_owned() };
    match body.strip_prefix('"').and_then(|b| b.strip_suffix("\";")) {
        Some(inner) if inner.len() == len => inner.to_owned(),
        _ => raw.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codigos_de_recuperacao_valem_uma_vez() {
        let mut codes = recovery_codes().unwrap();
        assert_eq!(codes.len(), 8);
        assert!(codes.iter().all(|c| c.len() == 21 && c.as_bytes()[10] == b'-'));
        let first = codes[0].clone();
        assert!(consume_recovery(&mut codes, &format!(" {first} ")));
        assert_eq!(codes.len(), 7);
        assert!(!consume_recovery(&mut codes, &first), "segundo uso do mesmo codigo");
        assert!(!consume_recovery(&mut codes, ""));
        assert!(!consume_recovery(&mut codes, "nao-existe"));
        assert_eq!(codes.len(), 7);
    }

    #[test]
    fn codigo_por_email_hash_e_validade() {
        let (code, stored) = EmailCode::issue(1_000).unwrap();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|b| b.is_ascii_digit()));
        let json = serde_json::to_string(&stored).unwrap();
        assert!(!json.contains(&format!("\"{code}\"")), "o codigo nao fica em claro");
        assert!(stored.matches(&code, 1_000));
        assert!(stored.matches(&code, 1_599));
        assert!(!stored.matches(&code, 1_600), "expirou");
        let wrong = if code == "123456" { "654321" } else { "123456" };
        assert!(!stored.matches(wrong, 1_000));
    }

    #[test]
    fn envelope_do_php() {
        assert_eq!(php_serialize("ABC"), "s:3:\"ABC\";");
        assert_eq!(php_unserialize("s:3:\"ABC\";"), "ABC");
        assert_eq!(php_unserialize(&php_serialize("[\"a-b\",\"c\"]")), "[\"a-b\",\"c\"]");
        assert_eq!(php_unserialize("ABC"), "ABC");
        assert_eq!(php_unserialize("s:9:\"ABC\";"), "s:9:\"ABC\";");
        assert_eq!(php_serialize("ção"), "s:5:\"ção\";");
    }

    #[test]
    fn texto_aleatorio() {
        let a = random_string(40).unwrap();
        assert_eq!(a.len(), 40);
        assert!(a.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_ne!(a, random_string(40).unwrap());
    }
}
