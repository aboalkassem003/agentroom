//! Adapter for every OpenAI-compatible `/chat/completions` API: OpenAI, OpenRouter,
//! Groq, Mistral, DeepSeek, Together, local Ollama, LM Studio, ...
//! The API key goes in the `Authorization` header; the URL carries no secret.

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

/// The `chat/completions` path is part of the base URL, so `base_url` is e.g.
/// `https://openrouter.ai/api/v1`.
pub struct OpenAiCompatible {
    base_url: String,
    api_key: Secret<String>,
    settings: ProviderSettings,
}

impl OpenAiCompatible {
    pub fn new(
        base_url: impl Into<String>,
        api_key: Secret<String>,
        settings: ProviderSettings,
    ) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key,
            settings,
        }
    }

    fn endpoint(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }

    fn payload(&self, req: &ChatRequest) -> Value {
        let mut messages = Vec::with_capacity(req.messages.len() + 1);
        if let Some(system) = &req.system {
            messages.push(json!({ "role": "system", "content": system }));
        }
        for m in &req.messages {
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            messages.push(json!({ "role": role, "content": m.content }));
        }
        let mut body = json!({
            "model": req.model,
            "stream": true,
            "messages": messages,
            "max_tokens": req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
        });
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t);
        }
        body
    }

    fn builder(&self, payload: &Value) -> reqwest::RequestBuilder {
        client()
            .post(self.endpoint())
            .bearer_auth(self.api_key.expose())
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .json(payload)
    }
}

#[async_trait]
impl LlmProvider for OpenAiCompatible {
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
            // Some gateways ignore `stream: true` and answer with one JSON document.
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
    if let Some(err) = v.get("error") {
        return Err(ProviderError::BadRequest(format!(
            "provider returned an error: {}",
            error_detail(&err.to_string(), secret)
        )));
    }
    let mut deltas = Vec::new();
    let content = v
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !content.is_empty() {
        deltas.push(Delta::Text(content.to_string()));
    }
    deltas.push(Delta::Done);
    Ok(static_deltas(deltas))
}

fn map_event(ev: &SseEvent, secret: &str) -> Result<Option<Delta>, ProviderError> {
    let data = ev.data.trim();
    if data.is_empty() {
        return Ok(None);
    }
    if data == "[DONE]" {
        return Ok(Some(Delta::Done));
    }
    let v = parse_event_json(data, secret)?;
    if let Some(err) = v.get("error") {
        return Err(ProviderError::BadRequest(format!(
            "provider returned an error mid-stream: {}",
            error_detail(&err.to_string(), secret)
        )));
    }
    let choice = &v["choices"][0];
    for ptr in ["/delta/content", "/message/content"] {
        if let Some(text) = choice.pointer(ptr).and_then(Value::as_str)
            && !text.is_empty()
        {
            return Ok(Some(Delta::Text(text.to_string())));
        }
    }
    Ok(None)
}
