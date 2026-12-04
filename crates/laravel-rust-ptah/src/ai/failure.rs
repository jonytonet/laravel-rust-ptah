//! A falha de um provedor numa frase que se pode resolver (o `ProviderFailure` do PHP).
//!
//! A frase do chat diz DE QUEM e a culpa e O QUE mudar (a chave, o endpoint, o modelo, esperar);
//! o corpo cru da resposta vai para o log e, na mensagem, so para quem administra os provedores
//! ou com `APP_DEBUG` (um corpo pode carregar detalhe interno).

/// O que deu errado numa chamada ao provedor.
#[derive(Debug, Clone, Default)]
pub struct ProviderError {
    /// O status HTTP, quando houve resposta.
    pub status: Option<u16>,
    /// O corpo cru da resposta (ate 2000 caracteres) — a explicacao do proprio provedor.
    pub body: Option<String>,
    /// A mensagem tecnica (a do cliente HTTP, ou a `error.message` do corpo).
    pub message: String,
    /// Nao houve resposta: DNS, conexao recusada, tempo esgotado.
    pub connection: bool,
}

impl ProviderError {
    pub fn connection(message: impl Into<String>) -> Self {
        Self { message: message.into(), connection: true, ..Self::default() }
    }

    pub fn status(status: u16, body: &str) -> Self {
        let body = clip(body, 2000);
        let message = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| {
                let error = v.get("error").cloned().unwrap_or(v);
                error.get("message").and_then(serde_json::Value::as_str).map(str::to_owned).or_else(|| error.as_str().map(str::to_owned))
            })
            .unwrap_or_else(|| format!("HTTP {status}"));
        Self { status: Some(status), body: (!body.trim().is_empty()).then_some(body), message, connection: false }
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self { message: message.into(), ..Self::default() }
    }

    /// A classe da falha (`ProviderFailure::from`): a ordem importa — as causas especificas antes
    /// dos baldes de status (um 404 que fala de modelo e erro de modelo, nao de endpoint).
    pub fn reason(&self) -> &'static str {
        let haystack = format!("{} {}", self.message, self.body.as_deref().unwrap_or_default()).to_lowercase();
        let status = self.status;
        if self.connection || connection_text(&haystack) {
            "unreachable"
        } else if matches!(status, Some(401 | 403)) {
            "auth"
        } else if mentions_model(&haystack) {
            "model"
        } else if mentions_schema(&haystack) {
            "schema"
        } else if status == Some(404) {
            "endpoint"
        } else if status == Some(429) {
            "rate_limit"
        } else if status.is_some_and(|s| s >= 500) {
            "overloaded"
        } else if status.is_some_and(|s| s >= 400) {
            "rejected"
        } else {
            "generic"
        }
    }

    /// O detalhe tecnico (mensagem + corpo) para o log e para quem administra os provedores.
    pub fn detail(&self) -> String {
        format!("{} {}", self.message, self.body.as_deref().unwrap_or_default()).trim().to_owned()
    }
}

fn connection_text(haystack: &str) -> bool {
    ["could not resolve host", "connection refused", "connection timed out", "failed to connect", "operation timed out", "curl error 6", "curl error 7", "curl error 28"]
        .iter()
        .any(|p| haystack.contains(p))
}

/// Um modelo que o provedor nao serve. "does not exist"/"not found" so contam ao lado de "model".
fn mentions_model(haystack: &str) -> bool {
    if ["model not found", "unknown model", "invalid model", "model_not_found", "no such model"].iter().any(|p| haystack.contains(p)) {
        return true;
    }
    haystack.contains("model") && (haystack.contains("does not exist") || haystack.contains("not found"))
}

/// O formato que o ptah montou foi recusado (nao e culpa de quem opera).
fn mentions_schema(haystack: &str) -> bool {
    ["schema validation", "is not of type", "invalid_request_error", "tools[", "invalid schema"].iter().any(|p| haystack.contains(p))
}

fn clip(text: &str, chars: usize) -> String {
    if text.chars().count() > chars { format!("{}...", text.chars().take(chars).collect::<String>()) } else { text.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifica_como_o_provider_failure() {
        // ProviderFailureTest
        assert_eq!(ProviderError::connection("error sending request: connection refused").reason(), "unreachable");
        assert_eq!(ProviderError::status(401, "{\"error\":{\"message\":\"Incorrect API key\"}}").reason(), "auth");
        assert_eq!(ProviderError::status(403, "").reason(), "auth");
        // 1.56.1: o 404 da OpenAI que fala de modelo e de modelo.
        assert_eq!(ProviderError::status(404, "{\"error\":{\"message\":\"The model `gpt-x` does not exist\"}}").reason(), "model");
        assert_eq!(ProviderError::status(404, "the requested URL does not exist").reason(), "endpoint");
        assert_eq!(ProviderError::status(422, "Schema validation failed: /properties: [] is not of type \"object\"").reason(), "schema");
        assert_eq!(ProviderError::status(429, "slow down").reason(), "rate_limit");
        assert_eq!(ProviderError::status(503, "").reason(), "overloaded");
        assert_eq!(ProviderError::status(400, "bad").reason(), "rejected");
        assert_eq!(ProviderError::other("x").reason(), "generic");
        let e = ProviderError::status(401, "{\"error\":{\"message\":\"Incorrect API key\"}}");
        assert_eq!(e.message, "Incorrect API key");
        assert!(e.detail().contains("Incorrect API key"));
    }
}
