//! Adapter for the native Anthropic Messages API (`/v1/messages`).
//! Uses `x-api-key` + `anthropic-version` headers and Anthropic's own SSE events.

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

pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
pub const API_VERSION: &str = "2023-06-01";

pub struct Anthropic {
    base_url: String,
    api_key: Secret<String>,
    settings: ProviderSettings,
}

impl Anthropic {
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

    fn endpoint(&self) -> String {
        format!("{}/v1/messages", self.base_url)
    }

    fn payload(&self, req: &ChatRequest) -> Value {
        let messages: Vec<Value> = req
            .messages
            .iter()
            .map(|m| {
                let role = match m.role {
                    Role::User => "user",
                    Role::Assistant => "assistant",
                };
                json!({ "role": role, "content": m.content })
            })
            .collect();
        let mut body = json!({
            "model": req.model,
            "max_tokens": req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
            "stream": true,
            "messages": messages,
        });
        if let Some(system) = &req.system {
            body["system"] = json!(system);
        }
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t);
        }
        body
    }

    fn builder(&self, payload: &Value) -> reqwest::RequestBuilder {
        client()
            .post(self.endpoint())
            .header("x-api-key", self.api_key.expose())
            .header("anthropic-version", API_VERSION)
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .json(payload)
    }
}

#[async_trait]
impl LlmProvider for Anthropic {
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
        let resp =
            send_with_retry(&self.settings, &self.api_key, || self.builder(&payload)).await?;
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
    if v.get("type").and_then(Value::as_str) == Some("error") {
        return Err(ProviderError::BadRequest(format!(
            "provider returned an error: {}",
            error_detail(&v["error"].to_string(), secret)
        )));
    }
    let mut deltas = Vec::new();
    if let Some(blocks) = v.get("content").and_then(Value::as_array) {
        for block in blocks {
            if let Some(t) = block.get("text").and_then(Value::as_str)
                && !t.is_empty()
            {
                deltas.push(Delta::Text(t.to_string()));
            }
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
    let kind = v
        .get("type")
        .and_then(Value::as_str)
        .or(ev.event.as_deref())
        .unwrap_or("");
    match kind {
        "content_block_delta" => {
            let delta = &v["delta"];
            match delta.get("type").and_then(Value::as_str) {
                Some("text_delta") => Ok(delta["text"]
                    .as_str()
                    .filter(|t| !t.is_empty())
                    .map(|t| Delta::Text(t.to_string()))),
                // thinking_delta / input_json_delta carry no reply text.
                _ => Ok(None),
            }
        }
        "content_block_start" => Ok(v
            .pointer("/content_block/text")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(|t| Delta::Text(t.to_string()))),
        "message_stop" => Ok(Some(Delta::Done)),
        "error" => {
            let err = &v["error"];
            let message = format!(
                "provider returned an error mid-stream: {}",
                error_detail(&err.to_string(), secret)
            );
            Err(
                match err.get("type").and_then(Value::as_str).unwrap_or("") {
                    "authentication_error" | "permission_error" => {
                        ProviderError::Unauthorized(message)
                    }
                    "rate_limit_error" => ProviderError::RateLimited {
                        message,
                        retry_after: None,
                    },
                    "invalid_request_error" | "not_found_error" | "request_too_large" => {
                        ProviderError::BadRequest(message)
                    }
                    _ => ProviderError::Upstream {
                        status: 200,
                        message,
                    },
                },
            )
        }
        // message_start, content_block_stop, message_delta, ping: nothing to emit.
        _ => Ok(None),
    }
}
