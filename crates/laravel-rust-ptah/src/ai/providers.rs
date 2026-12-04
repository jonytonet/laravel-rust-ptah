//! Os provedores de IA: a mesma lista do PHP (12) mais o `fake` de teste, cada um com o seu
//! cliente HTTP — o PHP usava o Prism; aqui o corpo de cada API e montado e lido no crate.
//!
//! | provedor | API |
//! |---|---|
//! | `openai` | Responses (`/v1/responses`), como o Prism |
//! | `anthropic` | Messages (`/v1/messages`) |
//! | `gemini` | `generateContent` / `streamGenerateContent?alt=sse` |
//! | `ollama` | `/api/chat` (NDJSON no streaming) |
//! | `xai`, `deepseek`, `groq`, `mistral`, `openrouter`, `perplexity`, `z`, `openai_compatible` | `chat/completions` (o cliente compartilhado) |
//! | `fake` | nenhuma: respostas locais, deterministicas (`PTAH_AI_FAKE_PROVIDER=true`) |
//!
//! As chaves vem da config do provedor (cifradas no banco com o `APP_KEY`, como o cast
//! `encrypted` do PHP) — nunca do codigo. Nada aqui grava a chave em log.

use std::collections::BTreeMap;

use laravel::http::client;
use laravel::prelude::*;
use laravel::stream::TryStreamExt;
use serde_json::{Map, Value, json};

use super::failure::ProviderError;
use super::turn::Emitter;

/// Os provedores do formulario (valor, rotulo): o `AiModelConfigList::PROVIDERS` do PHP.
pub const PROVIDERS: [(&str, &str); 12] = [
    ("openai", "OpenAI"),
    ("anthropic", "Anthropic (Claude)"),
    ("gemini", "Google Gemini"),
    ("xai", "xAI (Grok)"),
    ("deepseek", "DeepSeek"),
    ("groq", "Groq"),
    ("mistral", "Mistral"),
    ("openrouter", "OpenRouter"),
    ("perplexity", "Perplexity"),
    ("z", "z.ai (GLM)"),
    ("ollama", "Ollama (Local)"),
    ("openai_compatible", "OpenAI-compatible (custom endpoint)"),
];

/// O provedor de teste (so com `PTAH_AI_FAKE_PROVIDER=true`): responde sem chave e sem rede.
pub const FAKE: (&str, &str) = ("fake", "Fake (testes, sem chave)");

/// A lista do formulario: os 12 do PHP e, ligado, o `fake`.
pub fn providers(fake: bool) -> Vec<(&'static str, &'static str)> {
    let mut out = PROVIDERS.to_vec();
    if fake {
        out.push(FAKE);
    }
    out
}

pub fn label(provider: &str) -> String {
    if provider == FAKE.0 {
        return super::t("ai_provider_fake");
    }
    PROVIDERS.iter().chain(std::iter::once(&FAKE)).find(|(v, _)| *v == provider).map_or_else(|| provider.to_owned(), |(_, l)| (*l).to_owned())
}

/// O formato de API de cada provedor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    Responses,
    Chat,
    Anthropic,
    Gemini,
    Ollama,
    Fake,
}

pub fn wire(provider: &str) -> Wire {
    match provider.trim().to_ascii_lowercase().as_str() {
        "openai" => Wire::Responses,
        "anthropic" => Wire::Anthropic,
        "gemini" => Wire::Gemini,
        "ollama" => Wire::Ollama,
        "fake" => Wire::Fake,
        _ => Wire::Chat,
    }
}

/// O endereco padrao de cada provedor (o `url` do config do Prism). O `openai_compatible` nao tem:
/// o endpoint e obrigatorio para ele.
pub fn default_base(provider: &str) -> String {
    match provider {
        "openai" => "https://api.openai.com/v1".into(),
        "anthropic" => "https://api.anthropic.com/v1".into(),
        "gemini" => "https://generativelanguage.googleapis.com/v1beta".into(),
        "xai" => "https://api.x.ai/v1".into(),
        "deepseek" => "https://api.deepseek.com/v1".into(),
        "groq" => "https://api.groq.com/openai/v1".into(),
        "mistral" => "https://api.mistral.ai/v1".into(),
        "openrouter" => "https://openrouter.ai/api/v1".into(),
        "perplexity" => "https://api.perplexity.ai".into(),
        "z" => "https://api.z.ai/api/paas/v4".into(),
        // Sem o `/api`: o caminho `api/chat` vai por cima (o PHP corrigiu o `/api/api/chat`).
        "ollama" => std::env::var("OLLAMA_URL").ok().filter(|u| !u.trim().is_empty()).unwrap_or_else(|| "http://localhost:11434".into()),
        _ => String::new(),
    }
}

/// O provedor sabe responder em streaming (`supportsStreaming`): hoje so o `z` nao.
pub fn supports_streaming(provider: &str) -> bool {
    provider.trim().to_ascii_lowercase() != "z"
}

/// Os provedores que recebem documento nativo (`AiAttachmentService::DOCUMENT_PROVIDERS`).
pub const DOCUMENT_PROVIDERS: [&str; 7] = ["anthropic", "gemini", "mistral", "openai", "openrouter", "perplexity", "z"];

// ── O modelo neutro da conversa ─────────────────────────────────────────────────

/// Uma parte extra da mensagem do usuario (os anexos).
#[derive(Debug, Clone)]
pub enum Part {
    Text(String),
    Image { mime: String, data: Vec<u8> },
    Document { mime: String, data: Vec<u8>, name: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone)]
pub enum Msg {
    User { text: String, parts: Vec<Part> },
    Assistant { text: String, calls: Vec<ToolCall> },
    Tool { call_id: String, name: String, output: String },
}

impl Msg {
    pub fn user(text: impl Into<String>) -> Self {
        Self::User { text: text.into(), parts: Vec::new() }
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self::Assistant { text: text.into(), calls: Vec::new() }
    }
}

#[derive(Debug, Clone)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// O que vai para o provedor num passo.
pub struct Ask<'a> {
    pub system: &'a str,
    pub messages: &'a [Msg],
    pub tools: &'a [ToolSpec],
}

/// O que um passo devolveu.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StepOut {
    pub text: String,
    pub calls: Vec<ToolCall>,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// Para onde e como mandar.
#[derive(Debug, Clone)]
pub struct Target {
    pub provider: String,
    pub model: String,
    pub key: String,
    pub endpoint: String,
    pub max_tokens: i64,
    pub temperature: f64,
    /// Segundos (o `PRISM_REQUEST_TIMEOUT` do PHP: `PTAH_AI_REQUEST_TIMEOUT`).
    pub timeout: u64,
}

impl Target {
    pub fn base(&self) -> String {
        let endpoint = self.endpoint.trim().trim_end_matches('/');
        if endpoint.is_empty() { default_base(&self.provider) } else { endpoint.to_owned() }
    }
}

// ── Uma chamada ─────────────────────────────────────────────────────────────────

/// Um passo do modelo: o texto (no streaming, passado ao `emitter` pedaco a pedaco) e as chamadas
/// de ferramenta que ele pediu.
pub async fn step(target: &Target, ask: &Ask<'_>, stream: bool, emitter: &Emitter) -> Result<StepOut, ProviderError> {
    let wire = wire(&target.provider);
    if wire == Wire::Fake {
        return super::fake::step(ask, stream, emitter).await;
    }
    let (url, body) = request_of(target, ask, stream);
    let request = authorize(client::post(url).json(body).timeout((target.timeout.max(1) as i64).seconds()), wire, target);
    if !stream {
        let response = request.await.map_err(client_error)?;
        let text = response.text().into_owned();
        if !response.successful() {
            return Err(ProviderError::status(response.status().as_u16(), &text));
        }
        let value: Value = serde_json::from_str(&text).map_err(|e| ProviderError::other(format!("resposta que nao e JSON: {e}")))?;
        if let Some(error) = embedded_error(&value) {
            return Err(error);
        }
        let out = parse(wire, &value);
        if !out.text.is_empty() {
            emitter.push(&out.text).await;
        }
        return Ok(out);
    }

    let response = request.stream().await.map_err(client_error)?;
    if !response.successful() {
        let status = response.status().as_u16();
        let text = response.into_response().await.map(|r| r.text().into_owned()).unwrap_or_default();
        return Err(ProviderError::status(status, &text));
    }
    let mut acc = Accumulator::new(wire);
    if wire == Wire::Ollama {
        // NDJSON: um objeto por linha.
        let mut chunks = response.chunks();
        let mut buffer = String::new();
        while let Some(chunk) = chunks.try_next().await.map_err(client_error)? {
            buffer.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(at) = buffer.find('\n') {
                let line = buffer[..at].trim().to_owned();
                buffer.drain(..=at);
                for delta in acc.feed(&line)? {
                    emitter.push(&delta).await;
                }
            }
        }
        for delta in acc.feed(buffer.trim())? {
            emitter.push(&delta).await;
        }
    } else {
        let mut events = response.events();
        while let Some(event) = events.try_next().await.map_err(client_error)? {
            for delta in acc.feed(event.data())? {
                emitter.push(&delta).await;
            }
        }
    }
    Ok(acc.finish())
}

/// Um passo sem ferramentas e sem streaming (o `composeFromToolResults` e o `complete`).
pub async fn once(target: &Target, ask: &Ask<'_>) -> Result<StepOut, ProviderError> {
    step(target, ask, false, &Emitter::silent()).await
}

fn authorize(request: client::PendingRequest, wire: Wire, target: &Target) -> client::PendingRequest {
    let key = target.key.trim();
    match wire {
        Wire::Anthropic => request.header("x-api-key", key.to_owned()).header("anthropic-version", "2023-06-01"),
        Wire::Gemini => request.header("x-goog-api-key", key.to_owned()),
        _ if key.is_empty() => request,
        _ => request.token(key),
    }
}

fn client_error(error: client::Error) -> ProviderError {
    match error {
        client::Error::Status(response) => ProviderError::status(response.status().as_u16(), &response.text()),
        client::Error::Connection(e) => ProviderError::connection(e.to_string()),
        other => ProviderError::other(other.to_string()),
    }
}

/// Um erro que veio com status 200 (o `error` do Anthropic/Gemini num corpo de sucesso).
fn embedded_error(value: &Value) -> Option<ProviderError> {
    let error = value.get("error")?;
    if error.is_null() {
        return None;
    }
    Some(ProviderError { status: error.get("code").and_then(Value::as_u64).map(|c| c as u16), body: Some(value.to_string()), message: error.get("message").and_then(Value::as_str).unwrap_or("error").to_owned(), connection: false })
}

// ── Os corpos de cada API ──────────────────────────────────────────────────────

/// A URL e o corpo do pedido.
pub fn request_of(target: &Target, ask: &Ask<'_>, stream: bool) -> (String, Value) {
    let base = target.base();
    match wire(&target.provider) {
        Wire::Responses => (format!("{base}/responses"), responses_body(target, ask, stream)),
        Wire::Anthropic => (format!("{base}/messages"), anthropic_body(target, ask, stream)),
        Wire::Gemini => {
            let action = if stream { "streamGenerateContent?alt=sse" } else { "generateContent" };
            (format!("{base}/models/{}:{action}", target.model.trim()), gemini_body(target, ask))
        }
        Wire::Ollama => (format!("{base}/api/chat"), ollama_body(target, ask, stream)),
        Wire::Chat | Wire::Fake => (format!("{base}/chat/completions"), chat_body(target, ask, stream)),
    }
}

fn base64(data: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(data)
}

fn data_url(mime: &str, data: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64(data))
}

/// `chat/completions` (xai, deepseek, groq, mistral, openrouter, perplexity, z, openai_compatible).
pub fn chat_body(target: &Target, ask: &Ask<'_>, stream: bool) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": ask.system })];
    for msg in ask.messages {
        match msg {
            Msg::User { text, parts } if parts.is_empty() => messages.push(json!({ "role": "user", "content": text })),
            Msg::User { text, parts } => {
                let mut content = vec![json!({ "type": "text", "text": text })];
                for part in parts {
                    content.push(match part {
                        Part::Text(t) => json!({ "type": "text", "text": t }),
                        Part::Image { mime, data } => json!({ "type": "image_url", "image_url": { "url": data_url(mime, data) } }),
                        // Mistral le `document_url`; os outros compativeis, o `file` da OpenAI.
                        Part::Document { mime, data, name } if target.provider == "mistral" => json!({ "type": "document_url", "document_url": data_url(mime, data), "document_name": name }),
                        Part::Document { mime, data, name } => json!({ "type": "file", "file": { "filename": name, "file_data": data_url(mime, data) } }),
                    });
                }
                messages.push(json!({ "role": "user", "content": content }));
            }
            Msg::Assistant { text, calls } if calls.is_empty() => messages.push(json!({ "role": "assistant", "content": text })),
            Msg::Assistant { text, calls } => messages.push(json!({
                "role": "assistant",
                "content": if text.is_empty() { Value::Null } else { Value::String(text.clone()) },
                "tool_calls": calls.iter().map(|c| json!({ "id": c.id, "type": "function", "function": { "name": c.name, "arguments": c.arguments.to_string() } })).collect::<Vec<_>>(),
            })),
            Msg::Tool { call_id, output, .. } => messages.push(json!({ "role": "tool", "tool_call_id": call_id, "content": output })),
        }
    }
    let mut body = json!({
        "model": target.model.trim(),
        "messages": messages,
        "max_tokens": target.max_tokens,
        "temperature": target.temperature,
    });
    if !ask.tools.is_empty() {
        body["tools"] = Value::Array(ask.tools.iter().map(|t| json!({ "type": "function", "function": { "name": t.name, "description": t.description, "parameters": t.parameters } })).collect());
        body["tool_choice"] = json!("auto");
    }
    if stream {
        body["stream"] = json!(true);
    }
    body
}

/// A Responses API da OpenAI (o provedor `openai` do Prism).
pub fn responses_body(target: &Target, ask: &Ask<'_>, stream: bool) -> Value {
    let mut input = Vec::new();
    for msg in ask.messages {
        match msg {
            Msg::User { text, parts } => {
                let mut content = vec![json!({ "type": "input_text", "text": text })];
                for part in parts {
                    content.push(match part {
                        Part::Text(t) => json!({ "type": "input_text", "text": t }),
                        Part::Image { mime, data } => json!({ "type": "input_image", "image_url": data_url(mime, data) }),
                        Part::Document { mime, data, name } => json!({ "type": "input_file", "filename": name, "file_data": data_url(mime, data) }),
                    });
                }
                input.push(json!({ "role": "user", "content": content }));
            }
            Msg::Assistant { text, calls } => {
                if !text.is_empty() {
                    input.push(json!({ "role": "assistant", "content": text }));
                }
                for c in calls {
                    input.push(json!({ "type": "function_call", "call_id": c.id, "name": c.name, "arguments": c.arguments.to_string() }));
                }
            }
            Msg::Tool { call_id, output, .. } => input.push(json!({ "type": "function_call_output", "call_id": call_id, "output": output })),
        }
    }
    let mut body = json!({
        "model": target.model.trim(),
        "instructions": ask.system,
        "input": input,
        "max_output_tokens": target.max_tokens,
        "temperature": target.temperature,
    });
    if !ask.tools.is_empty() {
        body["tools"] = Value::Array(ask.tools.iter().map(|t| json!({ "type": "function", "name": t.name, "description": t.description, "parameters": t.parameters })).collect());
    }
    if stream {
        body["stream"] = json!(true);
    }
    body
}

/// Junta mensagens seguidas do mesmo papel (Anthropic e Gemini querem papeis alternados) e tira as
/// do assistente antes da primeira do usuario.
fn alternate(blocks: Vec<(String, Vec<Value>)>) -> Vec<(String, Vec<Value>)> {
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    for (role, content) in blocks {
        if content.is_empty() {
            continue;
        }
        if out.is_empty() && role != "user" {
            continue;
        }
        match out.last_mut() {
            Some((last, items)) if *last == role => items.extend(content),
            _ => out.push((role, content)),
        }
    }
    out
}

pub fn anthropic_body(target: &Target, ask: &Ask<'_>, stream: bool) -> Value {
    let mut blocks: Vec<(String, Vec<Value>)> = Vec::new();
    for msg in ask.messages {
        match msg {
            Msg::User { text, parts } => {
                let mut content = Vec::new();
                if !text.is_empty() {
                    content.push(json!({ "type": "text", "text": text }));
                }
                for part in parts {
                    content.push(match part {
                        Part::Text(t) => json!({ "type": "text", "text": t }),
                        Part::Image { mime, data } => json!({ "type": "image", "source": { "type": "base64", "media_type": mime, "data": base64(data) } }),
                        Part::Document { mime, data, .. } => json!({ "type": "document", "source": { "type": "base64", "media_type": mime, "data": base64(data) } }),
                    });
                }
                blocks.push(("user".into(), content));
            }
            Msg::Assistant { text, calls } => {
                let mut content = Vec::new();
                if !text.is_empty() {
                    content.push(json!({ "type": "text", "text": text }));
                }
                for c in calls {
                    content.push(json!({ "type": "tool_use", "id": c.id, "name": c.name, "input": object_or_empty(&c.arguments) }));
                }
                blocks.push(("assistant".into(), content));
            }
            Msg::Tool { call_id, output, .. } => blocks.push(("user".into(), vec![json!({ "type": "tool_result", "tool_use_id": call_id, "content": output })])),
        }
    }
    let messages: Vec<Value> = alternate(blocks).into_iter().map(|(role, content)| json!({ "role": role, "content": content })).collect();
    let mut body = json!({
        "model": target.model.trim(),
        "system": ask.system,
        "messages": messages,
        "max_tokens": target.max_tokens,
        "temperature": target.temperature,
    });
    if !ask.tools.is_empty() {
        body["tools"] = Value::Array(ask.tools.iter().map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.parameters })).collect());
    }
    if stream {
        body["stream"] = json!(true);
    }
    body
}

pub fn gemini_body(target: &Target, ask: &Ask<'_>) -> Value {
    let mut blocks: Vec<(String, Vec<Value>)> = Vec::new();
    for msg in ask.messages {
        match msg {
            Msg::User { text, parts } => {
                let mut content = Vec::new();
                if !text.is_empty() {
                    content.push(json!({ "text": text }));
                }
                for part in parts {
                    content.push(match part {
                        Part::Text(t) => json!({ "text": t }),
                        Part::Image { mime, data } | Part::Document { mime, data, .. } => json!({ "inlineData": { "mimeType": mime, "data": base64(data) } }),
                    });
                }
                blocks.push(("user".into(), content));
            }
            Msg::Assistant { text, calls } => {
                let mut content = Vec::new();
                if !text.is_empty() {
                    content.push(json!({ "text": text }));
                }
                for c in calls {
                    content.push(json!({ "functionCall": { "name": c.name, "args": object_or_empty(&c.arguments) } }));
                }
                blocks.push(("model".into(), content));
            }
            Msg::Tool { name, output, .. } => {
                let response = serde_json::from_str::<Value>(output).ok().filter(Value::is_object).unwrap_or_else(|| json!({ "result": output }));
                blocks.push(("user".into(), vec![json!({ "functionResponse": { "name": name, "response": response } })]));
            }
        }
    }
    let contents: Vec<Value> = alternate(blocks).into_iter().map(|(role, parts)| json!({ "role": role, "parts": parts })).collect();
    let mut body = json!({
        "systemInstruction": { "parts": [{ "text": ask.system }] },
        "contents": contents,
        "generationConfig": { "maxOutputTokens": target.max_tokens, "temperature": target.temperature },
    });
    if !ask.tools.is_empty() {
        let declarations: Vec<Value> = ask
            .tools
            .iter()
            .map(|t| {
                // O Gemini recusa um objeto sem propriedades: sem parametros, sem `parameters`.
                let empty = t.parameters.get("properties").and_then(Value::as_object).is_none_or(Map::is_empty);
                if empty { json!({ "name": t.name, "description": t.description }) } else { json!({ "name": t.name, "description": t.description, "parameters": t.parameters }) }
            })
            .collect();
        body["tools"] = json!([{ "functionDeclarations": declarations }]);
    }
    body
}

pub fn ollama_body(target: &Target, ask: &Ask<'_>, stream: bool) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": ask.system })];
    for msg in ask.messages {
        match msg {
            Msg::User { text, parts } => {
                let mut content = text.clone();
                let mut images = Vec::new();
                for part in parts {
                    match part {
                        Part::Text(t) => {
                            content.push_str("\n\n");
                            content.push_str(t);
                        }
                        Part::Image { data, .. } => images.push(Value::String(base64(data))),
                        // Ollama nao recebe documento (a lista ja o recusou antes).
                        Part::Document { .. } => {}
                    }
                }
                let mut m = json!({ "role": "user", "content": content });
                if !images.is_empty() {
                    m["images"] = Value::Array(images);
                }
                messages.push(m);
            }
            Msg::Assistant { text, calls } => {
                let mut m = json!({ "role": "assistant", "content": text });
                if !calls.is_empty() {
                    m["tool_calls"] = Value::Array(calls.iter().map(|c| json!({ "function": { "name": c.name, "arguments": object_or_empty(&c.arguments) } })).collect());
                }
                messages.push(m);
            }
            Msg::Tool { name, output, .. } => messages.push(json!({ "role": "tool", "content": output, "tool_name": name })),
        }
    }
    let mut body = json!({
        "model": target.model.trim(),
        "messages": messages,
        "stream": stream,
        "options": { "num_predict": target.max_tokens, "temperature": target.temperature },
    });
    if !ask.tools.is_empty() {
        body["tools"] = Value::Array(ask.tools.iter().map(|t| json!({ "type": "function", "function": { "name": t.name, "description": t.description, "parameters": t.parameters } })).collect());
    }
    body
}

fn object_or_empty(value: &Value) -> Value {
    if value.is_object() { value.clone() } else { Value::Object(Map::new()) }
}

/// Os argumentos de uma chamada: o texto JSON que o modelo mandou (um objeto vazio se vazio ou
/// invalido).
pub fn arguments_of(raw: &str) -> Value {
    if raw.trim().is_empty() {
        return Value::Object(Map::new());
    }
    serde_json::from_str::<Value>(raw).ok().filter(Value::is_object).unwrap_or_else(|| Value::Object(Map::new()))
}

fn u(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

// ── As respostas inteiras ──────────────────────────────────────────────────────

pub fn parse(wire: Wire, value: &Value) -> StepOut {
    let mut out = StepOut::default();
    match wire {
        Wire::Chat | Wire::Fake => {
            let message = &value["choices"][0]["message"];
            out.text = message["content"].as_str().unwrap_or_default().to_owned();
            for (i, c) in message["tool_calls"].as_array().into_iter().flatten().enumerate() {
                out.calls.push(ToolCall {
                    id: c["id"].as_str().map_or_else(|| format!("call_{i}"), str::to_owned),
                    name: c["function"]["name"].as_str().unwrap_or_default().to_owned(),
                    arguments: arguments_of(c["function"]["arguments"].as_str().unwrap_or_default()),
                });
            }
            out.input_tokens = u(&value["usage"]["prompt_tokens"]);
            out.output_tokens = u(&value["usage"]["completion_tokens"]);
        }
        Wire::Responses => {
            for item in value["output"].as_array().into_iter().flatten() {
                match item["type"].as_str() {
                    Some("message") => {
                        for c in item["content"].as_array().into_iter().flatten() {
                            if let Some(t) = c["text"].as_str() {
                                out.text.push_str(t);
                            }
                        }
                    }
                    Some("function_call") => out.calls.push(ToolCall {
                        id: item["call_id"].as_str().unwrap_or_default().to_owned(),
                        name: item["name"].as_str().unwrap_or_default().to_owned(),
                        arguments: arguments_of(item["arguments"].as_str().unwrap_or_default()),
                    }),
                    _ => {}
                }
            }
            out.input_tokens = u(&value["usage"]["input_tokens"]);
            out.output_tokens = u(&value["usage"]["output_tokens"]);
        }
        Wire::Anthropic => {
            for block in value["content"].as_array().into_iter().flatten() {
                match block["type"].as_str() {
                    Some("text") => out.text.push_str(block["text"].as_str().unwrap_or_default()),
                    Some("tool_use") => out.calls.push(ToolCall {
                        id: block["id"].as_str().unwrap_or_default().to_owned(),
                        name: block["name"].as_str().unwrap_or_default().to_owned(),
                        arguments: object_or_empty(&block["input"]),
                    }),
                    _ => {}
                }
            }
            out.input_tokens = u(&value["usage"]["input_tokens"]);
            out.output_tokens = u(&value["usage"]["output_tokens"]);
        }
        Wire::Gemini => {
            let mut n = 0;
            for part in value["candidates"][0]["content"]["parts"].as_array().into_iter().flatten() {
                if let Some(t) = part["text"].as_str() {
                    out.text.push_str(t);
                }
                if let Some(call) = part.get("functionCall") {
                    out.calls.push(ToolCall { id: format!("gemini_{n}"), name: call["name"].as_str().unwrap_or_default().to_owned(), arguments: object_or_empty(&call["args"]) });
                    n += 1;
                }
            }
            out.input_tokens = u(&value["usageMetadata"]["promptTokenCount"]);
            out.output_tokens = u(&value["usageMetadata"]["candidatesTokenCount"]);
        }
        Wire::Ollama => {
            out.text = value["message"]["content"].as_str().unwrap_or_default().to_owned();
            for (i, c) in value["message"]["tool_calls"].as_array().into_iter().flatten().enumerate() {
                let args = &c["function"]["arguments"];
                out.calls.push(ToolCall {
                    id: format!("ollama_{i}"),
                    name: c["function"]["name"].as_str().unwrap_or_default().to_owned(),
                    arguments: if args.is_string() { arguments_of(args.as_str().unwrap_or_default()) } else { object_or_empty(args) },
                });
            }
            out.input_tokens = u(&value["prompt_eval_count"]);
            out.output_tokens = u(&value["eval_count"]);
        }
    }
    out
}

// ── O streaming ─────────────────────────────────────────────────────────────────

/// Junta os eventos do streaming de cada API: devolve os pedacos de texto conforme chegam e, no
/// fim, o passo inteiro (as chamadas de ferramenta montadas a partir dos fragmentos).
pub struct Accumulator {
    wire: Wire,
    out: StepOut,
    /// Chamadas em montagem: indice -> (id, nome, argumentos em texto).
    partial: BTreeMap<u64, (String, String, String)>,
    gemini_calls: usize,
}

impl Accumulator {
    pub fn new(wire: Wire) -> Self {
        Self { wire, out: StepOut::default(), partial: BTreeMap::new(), gemini_calls: 0 }
    }

    /// Um evento (`data:` do SSE, ou uma linha do NDJSON do Ollama): os pedacos de texto dele.
    pub fn feed(&mut self, data: &str) -> Result<Vec<String>, ProviderError> {
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            return Ok(Vec::new());
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else { return Ok(Vec::new()) };
        let mut deltas = Vec::new();
        match self.wire {
            Wire::Chat | Wire::Fake => {
                if let Some(error) = embedded_error(&value) {
                    return Err(error);
                }
                let delta = &value["choices"][0]["delta"];
                if let Some(t) = delta["content"].as_str().filter(|t| !t.is_empty()) {
                    deltas.push(t.to_owned());
                }
                for c in delta["tool_calls"].as_array().into_iter().flatten() {
                    let index = c["index"].as_u64().unwrap_or(self.partial.len() as u64);
                    let entry = self.partial.entry(index).or_default();
                    if let Some(id) = c["id"].as_str() {
                        entry.0 = id.to_owned();
                    }
                    if let Some(name) = c["function"]["name"].as_str() {
                        entry.1.push_str(name);
                    }
                    if let Some(args) = c["function"]["arguments"].as_str() {
                        entry.2.push_str(args);
                    }
                }
                if value["usage"].is_object() {
                    self.out.input_tokens = u(&value["usage"]["prompt_tokens"]);
                    self.out.output_tokens = u(&value["usage"]["completion_tokens"]);
                }
            }
            Wire::Responses => match value["type"].as_str().unwrap_or_default() {
                "response.output_text.delta" => {
                    if let Some(t) = value["delta"].as_str().filter(|t| !t.is_empty()) {
                        deltas.push(t.to_owned());
                    }
                }
                "response.output_item.done" if value["item"]["type"] == "function_call" => {
                    let item = &value["item"];
                    self.out.calls.push(ToolCall {
                        id: item["call_id"].as_str().unwrap_or_default().to_owned(),
                        name: item["name"].as_str().unwrap_or_default().to_owned(),
                        arguments: arguments_of(item["arguments"].as_str().unwrap_or_default()),
                    });
                }
                "response.completed" => {
                    self.out.input_tokens = u(&value["response"]["usage"]["input_tokens"]);
                    self.out.output_tokens = u(&value["response"]["usage"]["output_tokens"]);
                }
                "response.failed" | "error" => {
                    let error = if value["response"]["error"].is_object() { &value["response"]["error"] } else { &value["error"] };
                    return Err(ProviderError { status: None, body: Some(value.to_string()), message: error["message"].as_str().or(value["message"].as_str()).unwrap_or("error").to_owned(), connection: false });
                }
                _ => {}
            },
            Wire::Anthropic => match value["type"].as_str().unwrap_or_default() {
                "message_start" => self.out.input_tokens = u(&value["message"]["usage"]["input_tokens"]),
                "content_block_start" if value["content_block"]["type"] == "tool_use" => {
                    let index = u(&value["index"]);
                    let block = &value["content_block"];
                    self.partial.insert(index, (block["id"].as_str().unwrap_or_default().to_owned(), block["name"].as_str().unwrap_or_default().to_owned(), String::new()));
                }
                "content_block_delta" => {
                    let delta = &value["delta"];
                    match delta["type"].as_str().unwrap_or_default() {
                        "text_delta" => {
                            if let Some(t) = delta["text"].as_str().filter(|t| !t.is_empty()) {
                                deltas.push(t.to_owned());
                            }
                        }
                        "input_json_delta" => {
                            if let Some(entry) = self.partial.get_mut(&u(&value["index"])) {
                                entry.2.push_str(delta["partial_json"].as_str().unwrap_or_default());
                            }
                        }
                        _ => {}
                    }
                }
                "message_delta" => self.out.output_tokens = u(&value["usage"]["output_tokens"]),
                "error" => {
                    return Err(ProviderError { status: None, body: Some(value.to_string()), message: value["error"]["message"].as_str().unwrap_or("error").to_owned(), connection: false });
                }
                _ => {}
            },
            Wire::Gemini => {
                if let Some(error) = embedded_error(&value) {
                    return Err(error);
                }
                for part in value["candidates"][0]["content"]["parts"].as_array().into_iter().flatten() {
                    if let Some(t) = part["text"].as_str().filter(|t| !t.is_empty()) {
                        deltas.push(t.to_owned());
                    }
                    if let Some(call) = part.get("functionCall") {
                        self.out.calls.push(ToolCall { id: format!("gemini_{}", self.gemini_calls), name: call["name"].as_str().unwrap_or_default().to_owned(), arguments: object_or_empty(&call["args"]) });
                        self.gemini_calls += 1;
                    }
                }
                if value["usageMetadata"].is_object() {
                    self.out.input_tokens = u(&value["usageMetadata"]["promptTokenCount"]);
                    self.out.output_tokens = u(&value["usageMetadata"]["candidatesTokenCount"]);
                }
            }
            Wire::Ollama => {
                if let Some(message) = value["error"].as_str() {
                    return Err(ProviderError::other(message.to_owned()));
                }
                if let Some(t) = value["message"]["content"].as_str().filter(|t| !t.is_empty()) {
                    deltas.push(t.to_owned());
                }
                let parsed = parse(Wire::Ollama, &json!({ "message": { "tool_calls": value["message"]["tool_calls"].clone() } }));
                for mut call in parsed.calls {
                    call.id = format!("ollama_{}", self.out.calls.len());
                    self.out.calls.push(call);
                }
                if value["done"] == json!(true) {
                    self.out.input_tokens = u(&value["prompt_eval_count"]);
                    self.out.output_tokens = u(&value["eval_count"]);
                }
            }
        }
        for d in &deltas {
            self.out.text.push_str(d);
        }
        Ok(deltas)
    }

    pub fn finish(mut self) -> StepOut {
        for (index, (id, name, args)) in std::mem::take(&mut self.partial) {
            if name.is_empty() {
                continue;
            }
            let id = if id.is_empty() { format!("call_{index}") } else { id };
            self.out.calls.push(ToolCall { id, name, arguments: arguments_of(&args) });
        }
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(provider: &str) -> Target {
        Target { provider: provider.into(), model: " gpt-4o-mini ".into(), key: "sk-x".into(), endpoint: String::new(), max_tokens: 100, temperature: 0.7, timeout: 30 }
    }

    fn conversation() -> Vec<Msg> {
        vec![
            Msg::user("oi"),
            Msg::Assistant { text: String::new(), calls: vec![ToolCall { id: "c1".into(), name: "find_menu".into(), arguments: json!({ "query": "cliente" }) }] },
            Msg::Tool { call_id: "c1".into(), name: "find_menu".into(), output: "{\"found\":1}".into() },
            Msg::User { text: "veja".into(), parts: vec![Part::Image { mime: "image/png".into(), data: vec![1, 2, 3] }, Part::Text("nota".into())] },
        ]
    }

    fn tools() -> Vec<ToolSpec> {
        vec![ToolSpec { name: "find_menu".into(), description: "acha".into(), parameters: json!({ "type": "object", "properties": {} }) }]
    }

    #[test]
    fn doze_provedores_do_php_e_a_api_de_cada_um() {
        assert_eq!(PROVIDERS.len(), 12);
        assert_eq!(PROVIDERS.iter().map(|(v, _)| *v).collect::<Vec<_>>(), ["openai", "anthropic", "gemini", "xai", "deepseek", "groq", "mistral", "openrouter", "perplexity", "z", "ollama", "openai_compatible"]);
        assert_eq!(providers(false).len(), 12);
        assert_eq!(providers(true).last().unwrap().0, "fake");
        assert_eq!(wire("openai"), Wire::Responses, "o openai do Prism vai para a Responses API");
        assert_eq!(wire("openai_compatible"), Wire::Chat);
        assert_eq!(wire("xai"), Wire::Chat);
        assert!(!supports_streaming("z") && supports_streaming("xai") && supports_streaming("fake"));
        assert_eq!(default_base("groq"), "https://api.groq.com/openai/v1");
        assert!(!default_base("ollama").ends_with("/api"), "o /api/api/chat do PHP 1.30");
        let custom = Target { endpoint: "http://localhost:1234/v1/".into(), ..target("openai_compatible") };
        assert_eq!(request_of(&custom, &Ask { system: "s", messages: &[], tools: &[] }, false).0, "http://localhost:1234/v1/chat/completions");
        assert_eq!(label("z"), "z.ai (GLM)");
    }

    #[test]
    fn corpos_de_cada_api() {
        let msgs = conversation();
        let tools = tools();
        let ask = Ask { system: "Voce ajuda.", messages: &msgs, tools: &tools };

        let chat = chat_body(&target("xai"), &ask, true);
        assert_eq!(chat["model"], "gpt-4o-mini", "o modelo sem espacos");
        assert_eq!(chat["messages"][0], json!({ "role": "system", "content": "Voce ajuda." }));
        assert_eq!(chat["messages"][2]["tool_calls"][0]["function"]["arguments"], "{\"query\":\"cliente\"}");
        assert_eq!(chat["messages"][3]["role"], "tool");
        assert_eq!(chat["messages"][4]["content"][1]["image_url"]["url"], "data:image/png;base64,AQID");
        assert_eq!(chat["tools"][0]["function"]["parameters"]["properties"], json!({}), "properties e objeto, nunca []");
        assert_eq!(chat["stream"], true);

        let responses = responses_body(&target("openai"), &ask, false);
        assert_eq!(responses["instructions"], "Voce ajuda.");
        assert_eq!(responses["input"][1]["type"], "function_call");
        assert_eq!(responses["input"][2], json!({ "type": "function_call_output", "call_id": "c1", "output": "{\"found\":1}" }));
        assert_eq!(responses["input"][3]["content"][1]["type"], "input_image");
        assert_eq!(responses["max_output_tokens"], 100);

        let anthropic = anthropic_body(&target("anthropic"), &ask, false);
        // O resultado da ferramenta e a mensagem seguinte do usuario viram um turno so.
        assert_eq!(anthropic["messages"].as_array().unwrap().len(), 3, "{anthropic}");
        assert_eq!(anthropic["messages"][1]["content"][0]["type"], "tool_use");
        assert_eq!(anthropic["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(anthropic["messages"][2]["content"][2]["source"]["data"], "AQID");
        assert_eq!(anthropic["tools"][0]["input_schema"]["type"], "object");

        let gemini = gemini_body(&target("gemini"), &ask);
        assert_eq!(gemini["contents"][1]["role"], "model");
        assert_eq!(gemini["contents"][2]["parts"][0]["functionResponse"]["response"], json!({ "found": 1 }));
        assert!(gemini["tools"][0]["functionDeclarations"][0].get("parameters").is_none(), "sem parametros: sem `parameters`");
        let (url, _) = request_of(&target("gemini"), &ask, true);
        assert!(url.ends_with("/models/gpt-4o-mini:streamGenerateContent?alt=sse"), "{url}");

        let ollama = ollama_body(&target("ollama"), &ask, true);
        assert_eq!(ollama["messages"][4]["images"][0], "AQID");
        assert!(ollama["messages"][4]["content"].as_str().unwrap().contains("nota"));
        assert_eq!(ollama["options"]["num_predict"], 100);
    }

    #[test]
    fn streaming_de_cada_api() {
        // chat/completions: o texto em pedacos e a chamada montada por indice.
        let mut acc = Accumulator::new(Wire::Chat);
        assert_eq!(acc.feed("{\"choices\":[{\"delta\":{\"content\":\"Ol\"}}]}").unwrap(), vec!["Ol"]);
        acc.feed("{\"choices\":[{\"delta\":{\"content\":\"a!\"}}]}").unwrap();
        acc.feed("{\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_9\",\"function\":{\"name\":\"find_menu\",\"arguments\":\"{\\\"que\"}}]}}]}").unwrap();
        acc.feed("{\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"ry\\\":\\\"x\\\"}\"}}]}}]}").unwrap();
        acc.feed("{\"choices\":[],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":7}}").unwrap();
        assert!(acc.feed("[DONE]").unwrap().is_empty());
        let out = acc.finish();
        assert_eq!(out.text, "Ola!");
        assert_eq!(out.calls, vec![ToolCall { id: "call_9".into(), name: "find_menu".into(), arguments: json!({ "query": "x" }) }]);
        assert_eq!((out.input_tokens, out.output_tokens), (5, 7));

        let mut acc = Accumulator::new(Wire::Responses);
        acc.feed("{\"type\":\"response.output_text.delta\",\"delta\":\"Oi\"}").unwrap();
        acc.feed("{\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"call_id\":\"c\",\"name\":\"t\",\"arguments\":\"{}\"}}").unwrap();
        acc.feed("{\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":3,\"output_tokens\":4}}}").unwrap();
        let out = acc.finish();
        assert_eq!((out.text.as_str(), out.calls.len(), out.output_tokens), ("Oi", 1, 4));
        assert!(Accumulator::new(Wire::Responses).feed("{\"type\":\"error\",\"message\":\"boom\"}").is_err());

        let mut acc = Accumulator::new(Wire::Anthropic);
        acc.feed("{\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":11}}}").unwrap();
        acc.feed("{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Vou ver\"}}").unwrap();
        acc.feed("{\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"find_menu\"}}").unwrap();
        acc.feed("{\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"query\\\": \\\"a\\\"}\"}}").unwrap();
        acc.feed("{\"type\":\"message_delta\",\"usage\":{\"output_tokens\":9}}").unwrap();
        let out = acc.finish();
        assert_eq!(out.text, "Vou ver");
        assert_eq!(out.calls[0].arguments, json!({ "query": "a" }));
        assert_eq!((out.input_tokens, out.output_tokens), (11, 9));

        let mut acc = Accumulator::new(Wire::Gemini);
        acc.feed("{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"A\"},{\"functionCall\":{\"name\":\"getCurrentDateTime\",\"args\":{}}}]}}],\"usageMetadata\":{\"promptTokenCount\":2,\"candidatesTokenCount\":1}}").unwrap();
        let out = acc.finish();
        assert_eq!((out.text.as_str(), out.calls[0].name.as_str(), out.input_tokens), ("A", "getCurrentDateTime", 2));

        let mut acc = Accumulator::new(Wire::Ollama);
        acc.feed("{\"message\":{\"content\":\"x\"},\"done\":false}").unwrap();
        acc.feed("{\"message\":{\"content\":\"\",\"tool_calls\":[{\"function\":{\"name\":\"t\",\"arguments\":{\"a\":1}}}]},\"done\":true,\"prompt_eval_count\":4,\"eval_count\":2}").unwrap();
        let out = acc.finish();
        assert_eq!((out.text.as_str(), out.calls[0].arguments.clone(), out.output_tokens), ("x", json!({ "a": 1 }), 2));
    }

    #[test]
    fn respostas_inteiras() {
        let chat = parse(Wire::Chat, &json!({ "choices": [{ "message": { "content": "oi", "tool_calls": [{ "id": "a", "function": { "name": "t", "arguments": "{\"k\":1}" } }] } }], "usage": { "prompt_tokens": 1, "completion_tokens": 2 } }));
        assert_eq!((chat.text.as_str(), chat.calls[0].arguments.clone(), chat.output_tokens), ("oi", json!({ "k": 1 }), 2));
        let r = parse(Wire::Responses, &json!({ "output": [{ "type": "message", "content": [{ "type": "output_text", "text": "ok" }] }], "usage": { "input_tokens": 1, "output_tokens": 1 } }));
        assert_eq!(r.text, "ok");
        let a = parse(Wire::Anthropic, &json!({ "content": [{ "type": "text", "text": "x" }, { "type": "tool_use", "id": "u", "name": "n", "input": { "q": 1 } }] }));
        assert_eq!((a.text.as_str(), a.calls.len()), ("x", 1));
        assert_eq!(arguments_of("nao e json"), json!({}));
        assert!(embedded_error(&json!({ "error": { "message": "x", "code": 400 } })).is_some());
        assert!(embedded_error(&json!({ "error": null })).is_none());
    }
}
