//! LLM provider layer: one request shape and three wire formats (OpenAI-compatible,
//! Anthropic, Gemini). API keys travel in headers only, never in a URL, and every
//! error string is scrubbed of the key before it is stored, logged or returned.

pub mod anthropic;
pub mod gemini;
pub mod openai;
pub mod sse;

use std::sync::OnceLock;
use std::time::Duration;

use agentroom_shared::ProviderKind;
use async_trait::async_trait;
use futures::stream::{BoxStream, StreamExt};
use reqwest::header::HeaderMap;
use serde_json::Value;

use crate::{config::Secret, models::connection::Connection};

pub use sse::SseEvent;

/// Used when an agent or connection does not set a limit of its own.
pub const DEFAULT_MAX_TOKENS: u32 = 1024;
/// Upstream error text is cut to this many characters before it is shown anywhere.
const MAX_ERROR_CHARS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub model: String,
    pub system: Option<String>,
    pub messages: Vec<ChatMessage>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delta {
    Text(String),
    Done,
}

/// Every provider failure, in one shape. Messages are already safe to show to the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProviderError {
    #[error("{0}")]
    Unauthorized(String),
    #[error("{message}")]
    RateLimited {
        message: String,
        retry_after: Option<u64>,
    },
    #[error("{0}")]
    BadRequest(String),
    #[error("{message}")]
    Upstream { status: u16, message: String },
    #[error("{0}")]
    Network(String),
    #[error("the provider did not respond in time")]
    Timeout,
    #[error("{0}")]
    Protocol(String),
    #[error("{0}")]
    NotConfigured(String),
}

impl ProviderError {
    /// Stable machine-readable code (used in the connection test response).
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unauthorized(_) => "UNAUTHORIZED",
            Self::RateLimited { .. } => "RATE_LIMITED",
            Self::BadRequest(_) => "BAD_REQUEST",
            Self::Upstream { .. } => "UPSTREAM_ERROR",
            Self::Network(_) => "NETWORK_ERROR",
            Self::Timeout => "TIMEOUT",
            Self::Protocol(_) => "PROTOCOL_ERROR",
            Self::NotConfigured(_) => "NOT_CONFIGURED",
        }
    }

    /// Worth another attempt: rate limits, 5xx, timeouts and transport errors.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::RateLimited { .. } | Self::Network(_) | Self::Timeout => true,
            Self::Upstream { status, .. } => *status >= 500,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    /// Total attempts including the first one.
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_delay: Duration::from_millis(300),
            max_delay: Duration::from_secs(5),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ProviderSettings {
    pub retry: RetryPolicy,
    /// Max wait for the response headers of one attempt (connect + first byte).
    pub first_byte_timeout: Duration,
}

impl Default for ProviderSettings {
    fn default() -> Self {
        Self {
            retry: RetryPolicy::default(),
            first_byte_timeout: Duration::from_secs(60),
        }
    }
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    /// Sends one chat request and returns a stream of `Delta`s. Errors before the
    /// stream starts (auth, bad request, retries exhausted) come back as `Err`; a
    /// failure after headers arrives as one `Err` item, after which the stream ends.
    async fn chat_stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<Delta, ProviderError>>, ProviderError>;
}

/// Builds the adapter for a stored connection with default timeouts and retries.
pub fn for_connection(
    conn: &Connection,
    api_key: String,
) -> Result<Box<dyn LlmProvider>, ProviderError> {
    for_connection_with(conn, api_key, ProviderSettings::default())
}

pub fn for_connection_with(
    conn: &Connection,
    api_key: String,
    settings: ProviderSettings,
) -> Result<Box<dyn LlmProvider>, ProviderError> {
    let key = Secret::new(api_key);
    Ok(match conn.provider {
        ProviderKind::OpenaiCompatible => {
            let base = conn
                .base_url
                .clone()
                .filter(|u| !u.trim().is_empty())
                .ok_or_else(|| {
                    ProviderError::NotConfigured("this connection has no base_url".into())
                })?;
            Box::new(openai::OpenAiCompatible::new(base, key, settings))
        }
        ProviderKind::Anthropic => Box::new(anthropic::Anthropic::new(
            conn.base_url.clone(),
            key,
            settings,
        )),
        ProviderKind::Gemini => Box::new(gemini::Gemini::new(conn.base_url.clone(), key, settings)),
    })
}

/// Shared HTTP client. Connection pools are reused across requests.
pub(crate) fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("agentroom/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("TLS backend initialises")
    })
}

pub const REDACTED: &str = "[redacted]";

/// Replaces the API key with `[redacted]`. Keys shorter than 4 characters are left
/// alone: replacing a 1-3 char string would mangle ordinary words, and such a value
/// is rejected long before it reaches a provider.
pub fn redact(text: &str, secret: &str) -> String {
    let clipped: String = text.chars().take(4096).collect();
    if secret.len() < 4 {
        return clipped;
    }
    clipped.replace(secret, REDACTED)
}

/// Pulls the human message out of a provider error body, scrubs the key from it and
/// caps its length, so it can be stored on a message or returned by the test endpoint.
pub(crate) fn error_detail(body: &str, secret: &str) -> String {
    let raw = serde_json::from_str::<Value>(body)
        .ok()
        .map(|v| extract_message(&v))
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| body.trim().to_string());
    let clean = redact(&raw, secret);
    let mut out: String = clean.chars().take(MAX_ERROR_CHARS).collect();
    if clean.chars().count() > MAX_ERROR_CHARS {
        out.push('…');
    }
    out
}

/// Best-effort message from the error shapes OpenAI, Anthropic and Gemini use.
pub(crate) fn extract_message(v: &Value) -> String {
    if let Some(s) = v.as_str() {
        return s.to_string();
    }
    for ptr in ["/error/message", "/message", "/error"] {
        if let Some(s) = v.pointer(ptr).and_then(Value::as_str) {
            return s.to_string();
        }
    }
    v.to_string()
}

/// Parses a JSON payload from an SSE `data:` line without ever echoing raw bytes
/// that might contain the key.
pub(crate) fn parse_event_json(data: &str, secret: &str) -> Result<Value, ProviderError> {
    serde_json::from_str(data).map_err(|_| {
        ProviderError::Protocol(format!(
            "the provider sent a malformed stream chunk: {}",
            error_detail(data, secret)
        ))
    })
}

pub(crate) fn transport_error(err: &reqwest::Error, secret: &str) -> ProviderError {
    if err.is_timeout() {
        return ProviderError::Timeout;
    }
    ProviderError::Network(format!(
        "network error talking to the provider: {}",
        redact(&err.to_string(), secret)
    ))
}

fn parse_retry_after(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
}

/// Sends a request, retrying rate limits, 5xx, timeouts and transport errors with
/// exponential backoff (or the server's `Retry-After`). `build` is called per attempt
/// because a `RequestBuilder` is consumed by `send`.
pub(crate) async fn send_with_retry(
    settings: &ProviderSettings,
    api_key: &Secret<String>,
    mut build: impl FnMut() -> reqwest::RequestBuilder,
) -> Result<reqwest::Response, ProviderError> {
    let policy = settings.retry;
    let max_attempts = policy.max_attempts.max(1);
    let secret = api_key.expose().as_str();
    let mut attempt: u32 = 0;

    loop {
        attempt += 1;
        let sent = tokio::time::timeout(settings.first_byte_timeout, build().send()).await;
        let failure = match sent {
            Err(_) => ProviderError::Timeout,
            Ok(Err(e)) => transport_error(&e, secret),
            Ok(Ok(resp)) => {
                let status = resp.status();
                if status.is_success() {
                    return Ok(resp);
                }
                let retry_after = parse_retry_after(resp.headers());
                // An error body is still network input: a provider that sends headers
                // and then stalls must not hang the request forever.
                let body = match tokio::time::timeout(settings.first_byte_timeout, resp.text())
                    .await
                {
                    Err(_) => ProviderError::Timeout,
                    Ok(Err(e)) => transport_error(&e, secret),
                    Ok(Ok(body)) => {
                        let detail = error_detail(&body, secret);
                        let code = status.as_u16();
                        let message = if detail.is_empty() {
                            format!("provider returned HTTP {code}")
                        } else {
                            format!("provider returned HTTP {code}: {detail}")
                        };
                        match code {
                            401 | 403 => ProviderError::Unauthorized(message),
                            429 => ProviderError::RateLimited {
                                message,
                                retry_after,
                            },
                            400 | 404 | 405 | 409 | 413 | 422 => ProviderError::BadRequest(message),
                            _ => ProviderError::Upstream {
                                status: code,
                                message,
                            },
                        }
                    }
                };
                if !body.is_retryable() {
                    return Err(body);
                }
                body
            }
        };

        if attempt >= max_attempts {
            return Err(failure);
        }
        let delay = match &failure {
            ProviderError::RateLimited {
                retry_after: Some(secs),
                ..
            } => Duration::from_secs(*secs),
            _ => policy
                .base_delay
                .saturating_mul(1u32 << (attempt - 1).min(10)),
        };
        tokio::time::sleep(delay.min(policy.max_delay)).await;
    }
}

/// Reads a non-streaming (plain JSON) body within the response timeout, scrubbing
/// transport errors of the key.
pub(crate) async fn read_plain_body(
    resp: reqwest::Response,
    timeout: Duration,
    secret: &str,
) -> Result<String, ProviderError> {
    match tokio::time::timeout(timeout, resp.text()).await {
        Err(_) => Err(ProviderError::Timeout),
        Ok(Err(e)) => Err(transport_error(&e, secret)),
        Ok(Ok(text)) => Ok(text),
    }
}

/// A stream that yields pre-computed deltas (used for plain-JSON responses).
pub(crate) fn static_deltas(
    deltas: Vec<Delta>,
) -> BoxStream<'static, Result<Delta, ProviderError>> {
    futures::stream::iter(deltas.into_iter().map(Ok)).boxed()
}

/// True when the response body is an SSE stream rather than a single JSON document.
pub(crate) fn is_event_stream(resp: &reqwest::Response) -> bool {
    resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_ascii_lowercase().contains("text/event-stream"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_replaces_the_key_everywhere() {
        let text = "Incorrect API key provided: sk-live-1234567890. Retry with sk-live-1234567890.";
        let clean = redact(text, "sk-live-1234567890");
        assert!(!clean.contains("sk-live-1234567890"));
        assert_eq!(clean.matches(REDACTED).count(), 2);
    }

    #[test]
    fn error_detail_reads_provider_shapes_and_hides_the_key() {
        let key = "sk-test-SECRET-abcdef123456";
        let openai = format!(
            r#"{{"error":{{"message":"Incorrect API key provided: {key}","type":"invalid_request_error"}}}}"#
        );
        let detail = error_detail(&openai, key);
        assert!(
            detail.starts_with("Incorrect API key provided: [redacted]"),
            "{detail}"
        );
        assert!(!detail.contains(key));

        let anthropic = r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
        assert_eq!(error_detail(anthropic, key), "invalid x-api-key");

        let plain = format!("upstream said no ({key})");
        let detail = error_detail(&plain, key);
        assert_eq!(detail, "upstream said no ([redacted])");
    }

    #[test]
    fn error_detail_caps_length_with_ellipsis() {
        let long = "x".repeat(MAX_ERROR_CHARS + 50);
        let detail = error_detail(&long, "sk-whatever-key");
        assert_eq!(detail.chars().count(), MAX_ERROR_CHARS + 1);
        assert!(detail.ends_with('…'));
    }

    #[tokio::test]
    async fn error_body_that_stalls_times_out_instead_of_hanging() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = socket.read(&mut buf).await;
            socket
                .write_all(
                    b"HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n",
                )
                .await
                .unwrap();
            socket.flush().await.unwrap();
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let settings = ProviderSettings {
            retry: RetryPolicy {
                max_attempts: 1,
                base_delay: Duration::from_millis(1),
                max_delay: Duration::from_millis(1),
            },
            first_byte_timeout: Duration::from_millis(150),
        };
        let key = Secret::new("sk-test-timeout-secret".to_string());
        let err = send_with_retry(&settings, &key, || {
            client().post(format!("http://{addr}/error")).body("{}")
        })
        .await
        .unwrap_err();
        assert_eq!(err, ProviderError::Timeout);
        server.abort();
    }
}
