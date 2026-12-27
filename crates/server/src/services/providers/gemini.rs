//! Adapter for Google Gemini's native API (`:streamGenerateContent?alt=sse`).
//! The key goes in the `x-goog-api-key` header, never in `?key=`.

use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::BoxStream;
use serde_json::{Value, json};

use super::sse::{SseEvent, delta_stream};
use super::{
    ChatRequest, DEFAULT_MAX_TOKENS, Delta, LlmProvider, ProviderError, ProviderSettings, Role,
    client, error_detail, is_event_stream, parse_event_json, read_plain_body, send_with_retry,
    static_deltas,
};
use crate::config::Secret;

pub const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com";

pub struct Gemini {
    base_url: String,
    api_key: Secret<String>,
    settings: ProviderSettings,
}

impl Gemini {
    pub fn new(
        base_url: Option<String>,
        api_key: Secret<String>,
        settings: ProviderSettings,
    ) -> Self {
        let base = base_url
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        Self {
            base_url: base.trim_end_matches('/').to_string(),
            api_key,
            settings,
        }
    }

    /// `model` may be `gemini-2.5-flash` or `models/gemini-2.5-flash`; tuned models can
    /// contain a slash, so every path segment is escaped separately.
    fn endpoint(&self, model: &str) -> String {
        let model = model.trim().trim_start_matches("models/");
        let encoded: Vec<String> = model.split('/').map(encode_segment).collect();
        format!(
            "{}/v1beta/models/{}:streamGenerateContent?alt=sse",
            self.base_url,
            encoded.join("/")
        )
    }

    fn payload(&self, req: &ChatRequest) -> Value {
        let contents: Vec<Value> = req
            .messages
            .iter()
            .map(|m| {
                let role = match m.role {
                    Role::User => "user",
                    Role::Assistant => "model",
                };
                json!({ "role": role, "parts": [{ "text": m.content }] })
            })
            .collect();
        let mut generation = serde_json::Map::new();
        generation.insert(
            "maxOutputTokens".to_string(),
            json!(req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS)),
        );
        if let Some(t) = req.temperature {
            generation.insert("temperature".to_string(), json!(t));
        }
        let mut body = json!({
            "contents": contents,
            "generationConfig": Value::Object(generation),
        });
        if let Some(system) = &req.system {
            body["systemInstruction"] = json!({ "parts": [{ "text": system }] });
        }
        body
    }

    fn builder(&self, model: &str, payload: &Value) -> reqwest::RequestBuilder {
        client()
            .post(self.endpoint(model))
            .header("x-goog-api-key", self.api_key.expose())
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .json(payload)
    }
}

fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[async_trait]
impl LlmProvider for Gemini {
    async fn chat_stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<Delta, ProviderError>>, ProviderError> {
        if req.model.trim().is_empty() {
            return Err(ProviderError::NotConfigured(
                "no model set for this agent".into(),
            ));
        }
        let payload = self.payload(&req);
        let resp = send_with_retry(&self.settings, &self.api_key, || {
            self.builder(&req.model, &payload)
        })
        .await?;
        let secret: Arc<str> = Arc::from(self.api_key.expose().as_str());

        if !is_event_stream(&resp) {
            let text = read_plain_body(resp, self.settings.first_byte_timeout, &secret).await?;
            return plain_json_deltas(&text, &secret);
        }
        let map_secret = secret.clone();
        Ok(delta_stream(resp, secret, move |ev| {
            map_event(ev, &map_secret)
        }))
    }
}

fn extract_text(v: &Value) -> String {
    let mut text = String::new();
    if let Some(parts) = v
        .pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)
    {
        for part in parts {
            if let Some(t) = part.get("text").and_then(Value::as_str) {
                text.push_str(t);
            }
        }
    }
    text
}

fn plain_json_deltas(
    text: &str,
    secret: &str,
) -> Result<BoxStream<'static, Result<Delta, ProviderError>>, ProviderError> {
    let v: Value = serde_json::from_str(text).map_err(|_| {
        ProviderError::Protocol(format!(
            "the provider sent invalid JSON: {}",
            error_detail(text, secret)
        ))
    })?;
    let chunks: Vec<Value> = match v {
        Value::Array(items) => items,
        other => vec![other],
    };
    let mut deltas = Vec::new();
    for chunk in &chunks {
        if let Some(err) = chunk.get("error") {
            return Err(ProviderError::BadRequest(format!(
                "provider returned an error: {}",
                error_detail(&err.to_string(), secret)
            )));
        }
        let piece = extract_text(chunk);
        if !piece.is_empty() {
            deltas.push(Delta::Text(piece));
        }
    }
    deltas.push(Delta::Done);
    Ok(static_deltas(deltas))
}

fn map_event(ev: &SseEvent, secret: &str) -> Result<Option<Delta>, ProviderError> {
    if ev.data.trim().is_empty() {
        return Ok(None);
    }
    let v = parse_event_json(&ev.data, secret)?;
    if let Some(err) = v.get("error") {
        let message = format!(
            "provider returned an error: {}",
            error_detail(&err.to_string(), secret)
        );
        let status = err.get("status").and_then(Value::as_str).unwrap_or("");
        return Err(match status {
            "UNAUTHENTICATED" | "PERMISSION_DENIED" => ProviderError::Unauthorized(message),
            "RESOURCE_EXHAUSTED" => ProviderError::RateLimited {
                message,
                retry_after: None,
            },
            "INVALID_ARGUMENT" | "NOT_FOUND" | "FAILED_PRECONDITION" => {
                ProviderError::BadRequest(message)
            }
            _ => ProviderError::Upstream {
                status: 200,
                message,
            },
        });
    }
    if let Some(reason) = v
        .pointer("/promptFeedback/blockReason")
        .and_then(Value::as_str)
    {
        return Err(ProviderError::BadRequest(format!(
            "the provider blocked the prompt ({reason})"
        )));
    }
    let piece = extract_text(&v);
    if !piece.is_empty() {
        return Ok(Some(Delta::Text(piece)));
    }
    if let Some(reason) = v
        .pointer("/candidates/0/finishReason")
        .and_then(Value::as_str)
        && reason != "STOP"
        && reason != "MAX_TOKENS"
    {
        return Err(ProviderError::BadRequest(format!(
            "the provider stopped the reply ({reason})"
        )));
    }
    Ok(None)
}
