//! As respostas do contrato (AuthApiController::answer/profileAnswer do ptah
//! PHP) e a validacao no formato do Laravel. Os textos estao em `crate::lang`.

use laravel::prelude::*;
use serde_json::{Map, Value, json};

use crate::lang::{t, tr};

/// As chaves dos textos do modulo no catalogo (`crate::lang`), as mesmas do ptah PHP.
pub mod msg {
    pub const TOO_MANY: &str = "auth_too_many_attempts";
    pub const INVALID_CREDENTIALS: &str = "auth_invalid_credentials";
    pub const LINK_SENT: &str = "auth_link_sent";
    pub const RESET_OK: &str = "auth_password_reset_ok";
    pub const RESET_INVALID: &str = "passwords_token";
    pub const CODE_INVALID: &str = "two_fa_code_invalid";
    pub const EMAIL_SENT: &str = "two_fa_email_sent";
    pub const EMAIL_SEND_FAILED: &str = "two_fa_email_send_failed";
    pub const EMAIL_RATE_LIMITED: &str = "two_fa_email_rate_limited";
    pub const PROFILE_UPDATED: &str = "profile_updated";
    pub const PASSWORD_WRONG: &str = "profile_password_wrong";
    pub const PASSWORD_UPDATED: &str = "profile_password_updated";
    pub const TOTP_ENABLED: &str = "profile_totp_enabled";
    pub const TOTP_INVALID: &str = "profile_totp_invalid";
    pub const EMAIL_2FA_SENT: &str = "profile_email_2fa_sent";
    pub const RECOVERY_REGEN: &str = "profile_recovery_regen";
    pub const TWO_FACTOR_DISABLED: &str = "profile_2fa_disabled";
    pub const SESSION_REVOKED: &str = "profile_session_revoked";
    pub const SESSIONS_REVOKED: &str = "profile_sessions_revoked";
    pub const PHOTO_UPDATED: &str = "profile_photo_updated";
    pub const PHOTO_REMOVED: &str = "profile_photo_removed";
    pub const APPEARANCE_UPDATED: &str = "profile_appearance_updated";
    pub const UNKNOWN: &str = "unknown";
}

pub fn too_many(template: &str, seconds: u64) -> String {
    template.replace(":seconds", &seconds.max(1).to_string())
}

/// `{ok, ...}` com 200, ou 422 quando recusado (o `answer` do controller PHP).
pub fn answer(ok: bool, body: Value) -> Response {
    let mut out = Map::new();
    out.insert("ok".into(), Value::Bool(ok));
    if let Value::Object(fields) = body {
        out.extend(fields);
    }
    let status = if ok { StatusCode::OK } else { StatusCode::UNPROCESSABLE_ENTITY };
    (status, Json(Value::Object(out))).into_response()
}

/// O corpo JSON da requisicao; sem corpo (ou nao JSON), vazio.
pub fn body(request: &Request) -> Map<String, Value> {
    request.json::<Value>().ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

/// `$request->input(key, '')` como texto.
pub fn input(body: &Map<String, Value>, key: &str) -> String {
    match body.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => if *b { "1".into() } else { String::new() },
        _ => String::new(),
    }
}

/// `$request->boolean(key)`.
pub fn boolean(body: &Map<String, Value>, key: &str) -> bool {
    match body.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1),
        Some(Value::String(s)) => matches!(s.to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes"),
        _ => false,
    }
}

/// Os erros de campo, no formato do validador do Laravel: 422
/// `{message, errors: {campo: [mensagem]}}` (o api.ts le os dois formatos).
#[derive(Debug, Default)]
pub struct Rules {
    errors: Vec<(String, String)>,
}

/// O nome do campo na mensagem (`attributes` do lang do Laravel).
fn attribute(field: &str) -> String {
    let key = format!("attr_{field}");
    let name = t(&key);
    if name == key { field.replace('_', " ") } else { name.to_owned() }
}

/// Uma mensagem do validador com o campo e o numero.
fn rule(key: &str, field: &str, n: Option<usize>) -> String {
    let n = n.map(|n| n.to_string()).unwrap_or_default();
    tr(key, &[("attribute", &attribute(field)), ("n", &n)])
}

/// O `email` do validador: um `@`, as duas partes, sem espacos.
pub fn looks_like_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else { return false };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && !value.chars().any(char::is_whitespace)
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
}

impl Rules {
    pub fn new() -> Self {
        Self::default()
    }

    fn has(&self, field: &str) -> bool {
        self.errors.iter().any(|(f, _)| f == field)
    }

    pub fn add(&mut self, field: &str, message: impl Into<String>) -> &mut Self {
        if !self.has(field) {
            self.errors.push((field.to_owned(), message.into()));
        }
        self
    }

    pub fn required(&mut self, field: &str, value: &str) -> &mut Self {
        if value.trim().is_empty() {
            self.add(field, rule("v_required", field, None));
        }
        self
    }

    pub fn email(&mut self, field: &str, value: &str) -> &mut Self {
        if !value.trim().is_empty() && !looks_like_email(value) {
            self.add(field, rule("v_email", field, None));
        }
        self
    }

    pub fn min(&mut self, field: &str, value: &str, n: usize) -> &mut Self {
        if !value.is_empty() && value.chars().count() < n {
            self.add(field, rule("v_min", field, Some(n)));
        }
        self
    }

    pub fn max(&mut self, field: &str, value: &str, n: usize) -> &mut Self {
        if value.chars().count() > n {
            self.add(field, rule("v_max", field, Some(n)));
        }
        self
    }

    /// O bcrypt so aceita 72 bytes; acima disso a senha seria cortada.
    pub fn max_bytes(&mut self, field: &str, value: &str, n: usize) -> &mut Self {
        if value.len() > n {
            self.add(field, rule("v_max", field, Some(n)));
        }
        self
    }

    pub fn size(&mut self, field: &str, value: &str, n: usize) -> &mut Self {
        if !value.is_empty() && value.chars().count() != n {
            self.add(field, rule("v_size", field, Some(n)));
        }
        self
    }

    pub fn confirmed(&mut self, field: &str, value: &str, confirmation: &str) -> &mut Self {
        if !value.is_empty() && value != confirmation {
            self.add(field, rule("v_confirmed", field, None));
        }
        self
    }

    pub fn unique(&mut self, field: &str, taken: bool) -> &mut Self {
        if taken {
            self.add(field, rule("v_unique", field, None));
        }
        self
    }

    /// `in` (`O campo mode selecionado é inválido.`).
    pub fn selected(&mut self, field: &str) -> &mut Self {
        self.add(field, rule("v_selected", field, None))
    }

    pub fn image(&mut self, field: &str) -> &mut Self {
        self.add(field, rule("v_image", field, None))
    }

    pub fn max_kilobytes(&mut self, field: &str, n: usize) -> &mut Self {
        self.add(field, rule("v_max_kb", field, Some(n)))
    }

    pub fn passes(&self) -> bool {
        self.errors.is_empty()
    }

    /// O 422 do validador.
    pub fn response(&self) -> Response {
        let first = self.errors.first().map(|(_, m)| m.clone()).unwrap_or_default();
        let message = match self.errors.len() {
            0 | 1 => first,
            2 => format!("{first} {}", t("v_more_one")),
            n => format!("{first} {}", tr("v_more_many", &[("n", &(n - 1).to_string())])),
        };
        let errors: Map<String, Value> = self.errors.iter().map(|(f, m)| (f.clone(), json!([m]))).collect();
        (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "message": message, "errors": errors }))).into_response()
    }
}

/// O resultado de uma acao do perfil: a mensagem de erro, os erros de campo e os toasts.
#[derive(Debug, Default)]
pub struct Outcome {
    pub error: Option<String>,
    pub errors: Map<String, Value>,
    pub messages: Vec<Value>,
}

impl Outcome {
    pub fn toast(&mut self, text: impl Into<String>) {
        self.error = None;
        self.messages.push(json!({ "text": text.into(), "level": "success" }));
    }

    pub fn wrong_password(&mut self) {
        self.errors.insert("current_password".into(), Value::String(t(msg::PASSWORD_WRONG).into()));
    }

    pub fn ok(&self) -> bool {
        self.error.is_none() && self.errors.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regras_no_formato_do_laravel() {
        let mut rules = Rules::new();
        rules.required("email", "").email("email", "").required("password", "x").min("password", "x", 8);
        assert!(!rules.passes());
        assert_eq!(rules.errors.len(), 2);
        assert_eq!(rules.errors[0].1, "O campo e-mail é obrigatório.");
        assert_eq!(rules.errors[1].1, "O campo senha deve ter pelo menos 8 caracteres.");

        assert!(looks_like_email("ana@x.test"));
        assert!(!looks_like_email("ana@"));
        assert!(!looks_like_email("ana x@y.z"));
        assert!(!looks_like_email("semarroba"));
    }

    #[test]
    fn booleano_do_request() {
        let body = json!({ "a": true, "b": "1", "c": "false", "d": 1, "e": "on" });
        let body = body.as_object().unwrap();
        assert!(boolean(body, "a") && boolean(body, "b") && boolean(body, "d") && boolean(body, "e"));
        assert!(!boolean(body, "c") && !boolean(body, "x"));
    }
}
