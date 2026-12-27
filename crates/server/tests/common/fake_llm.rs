//! A real HTTP server (axum on 127.0.0.1, random port) that speaks the three provider
//! wire formats: OpenAI-compatible SSE, Anthropic Messages SSE and Gemini
//! `streamGenerateContent?alt=sse`. Nothing here is a mock of our code: the provider
//! layer talks HTTP to it exactly as it would to a real vendor.
//!
//! The scenario is chosen by the request's `model` field:
//! - `ok`       → streams "Hello" + " from fake."
//! - `slow`     → same, with a pause between chunks (lets tests observe `streaming`)
//! - `flaky`    → first call 429 (Retry-After: 0), then like `ok`
//! - `bad-key`  → 401 whose message contains the key it received (tests redaction)
//! - `lead`     → call 1: "Let me ask @Coder to help."; later calls: "All done."
//! - `ping`     → "Passing to @Pong"
//! - `pong`     → "Back to @Ping"

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
pub struct Recorded {
    /// "openai" | "anthropic" | "gemini"
    pub protocol: &'static str,
    pub path: String,
    pub query: Option<String>,
    pub authorization: Option<String>,
    pub x_api_key: Option<String>,
    pub x_goog_api_key: Option<String>,
    pub anthropic_version: Option<String>,
    pub model: String,
    pub body: Value,
}

#[derive(Default)]
pub struct FakeState {
    pub recorded: Mutex<Vec<Recorded>>,
    calls: Mutex<HashMap<String, u32>>,
    pub chunk_delay: Mutex<Duration>,
}

impl FakeState {
    pub fn requests(&self) -> Vec<Recorded> {
        self.recorded.lock().unwrap().clone()
    }

    pub fn calls_for(&self, model: &str) -> u32 {
        *self.calls.lock().unwrap().get(model).unwrap_or(&0)
    }

    fn next_call(&self, model: &str) -> u32 {
        let mut calls = self.calls.lock().unwrap();
        let n = calls.entry(model.to_string()).or_insert(0);
        *n += 1;
        *n
    }

    pub fn set_chunk_delay(&self, delay: Duration) {
        *self.chunk_delay.lock().unwrap() = delay;
    }
}

pub struct FakeLlm {
    /// `http://127.0.0.1:{port}`, for providers that append their own version path.
    pub origin: String,
    /// Base URL including the OpenAI-style `/v1` prefix.
    pub base_url: String,
    pub state: Arc<FakeState>,
}

enum Behavior {
    Stream(Vec<&'static str>),
    Fail {
        status: u16,
        body: String,
        retry_after: Option<&'static str>,
    },
}

fn header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

async fn record(
    state: &FakeState,
    protocol: &'static str,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Value,
) -> (String, u32) {
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    state.recorded.lock().unwrap().push(Recorded {
        protocol,
        path: uri.path().to_string(),
        query: uri.query().map(str::to_string),
        authorization: header_value(headers, "authorization"),
        x_api_key: header_value(headers, "x-api-key"),
        x_goog_api_key: header_value(headers, "x-goog-api-key"),
        anthropic_version: header_value(headers, "anthropic-version"),
        model: model.clone(),
        body: body.clone(),
    });
    let n = state.next_call(&model);
    (model, n)
}

fn behavior(model: &str, call: u32, key: &str) -> Behavior {
    match model {
        "ok" => Behavior::Stream(vec!["Hello", " from fake."]),
        "slow" => Behavior::Stream(vec!["Hello", " from fake."]),
        "flaky" if call == 1 => Behavior::Fail {
            status: 429,
            body: r#"{"error":{"message":"rate limit reached, slow down"}}"#.into(),
            retry_after: Some("0"),
        },
        "flaky" => Behavior::Stream(vec!["Hello", " from fake."]),
        "bad-key" => Behavior::Fail {
            status: 401,
            body: format!(
                r#"{{"error":{{"message":"Incorrect API key provided: {key}","type":"invalid_request_error"}}}}"#
            ),
            retry_after: None,
        },
        "lead" if call == 1 => Behavior::Stream(vec!["Let me ask @Coder to help."]),
        "lead" => Behavior::Stream(vec!["All done."]),
        "ping" => Behavior::Stream(vec!["Passing to @Pong"]),
        "pong" => Behavior::Stream(vec!["Back to @Ping"]),
        _ => Behavior::Stream(vec!["unrecognized model"]),
    }
}

async fn openai(
    State(state): State<Arc<FakeState>>,
    uri: Uri,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let key = header_value(&headers, "authorization")
        .map(|v| v.trim_start_matches("Bearer ").to_string())
        .unwrap_or_default();
    let (model, call) = record(&state, "openai", &uri, &headers, &body).await;
    match behavior(&model, call, &key) {
        Behavior::Fail {
            status,
            body,
            retry_after,
        } => {
            let mut resp = (StatusCode::from_u16(status).unwrap(), body).into_response();
            if let Some(ra) = retry_after {
                resp.headers_mut()
                    .insert("retry-after", ra.parse().unwrap());
            }
            resp
        }
        Behavior::Stream(pieces) => {
            let delay = *state.chunk_delay.lock().unwrap();
            let frames: Vec<String> = pieces
                .iter()
                .map(|piece| {
                    format!(
                        "data: {}\n\n",
                        json!({
                            "id": "chatcmpl-fake",
                            "object": "chat.completion.chunk",
                            "choices": [{"index": 0, "delta": {"content": piece}, "finish_reason": null}]
                        })
                    )
                })
                .chain(std::iter::once("data: [DONE]\n\n".to_string()))
                .collect();
            sse_response(frames, delay)
        }
    }
}

async fn anthropic(
    State(state): State<Arc<FakeState>>,
    uri: Uri,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let key = header_value(&headers, "x-api-key").unwrap_or_default();
    let (model, call) = record(&state, "anthropic", &uri, &headers, &body).await;
    match behavior(&model, call, &key) {
        Behavior::Fail {
            status,
            body,
            retry_after,
        } => {
            let mut resp = (StatusCode::from_u16(status).unwrap(), body).into_response();
            if let Some(ra) = retry_after {
                resp.headers_mut()
                    .insert("retry-after", ra.parse().unwrap());
            }
            resp
        }
        Behavior::Stream(pieces) => {
            let delay = *state.chunk_delay.lock().unwrap();
            let mut frames = vec![
                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_fake\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n".to_string(),
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n".to_string(),
            ];
            for piece in pieces {
                frames.push(format!(
                    "event: content_block_delta\ndata: {}\n\n",
                    json!({
                        "type": "content_block_delta",
                        "index": 0,
                        "delta": {"type": "text_delta", "text": piece}
                    })
                ));
            }
            frames.push("event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n".into());
            frames.push("event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n".into());
            frames.push("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".into());
            sse_response(frames, delay)
        }
    }
}

async fn gemini(
    State(state): State<Arc<FakeState>>,
    Path(model_action): Path<String>,
    uri: Uri,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let key = header_value(&headers, "x-goog-api-key").unwrap_or_default();
    // Path is "models/{model}:streamGenerateContent"; the body has no model field.
    let model = model_action
        .split(':')
        .next()
        .unwrap_or("")
        .trim_start_matches("models/")
        .to_string();
    let mut body = body.clone();
    body["model"] = json!(model);
    let (model, call) = record(&state, "gemini", &uri, &headers, &body).await;
    match behavior(&model, call, &key) {
        Behavior::Fail {
            status,
            body,
            retry_after,
        } => {
            let mut resp = (StatusCode::from_u16(status).unwrap(), body).into_response();
            if let Some(ra) = retry_after {
                resp.headers_mut()
                    .insert("retry-after", ra.parse().unwrap());
            }
            resp
        }
        Behavior::Stream(pieces) => {
            let delay = *state.chunk_delay.lock().unwrap();
            let frames: Vec<String> = pieces
                .iter()
                .map(|piece| {
                    format!(
                        "data: {}\n\n",
                        json!({"candidates": [{"content": {"parts": [{"text": piece}], "role": "model"}}]})
                    )
                })
                .collect();
            sse_response(frames, delay)
        }
    }
}

/// Streams the frames as `text/event-stream`, pausing `delay` between them.
fn sse_response(frames: Vec<String>, delay: Duration) -> Response {
    let body_stream = futures::stream::unfold(
        (frames.into_iter(), delay),
        |(mut frames, delay)| async move {
            let frame = frames.next()?;
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            Some((Ok::<_, std::convert::Infallible>(frame), (frames, delay)))
        },
    );
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(body_stream))
        .unwrap()
}

/// Starts the fake provider on a free loopback port.
pub async fn spawn() -> FakeLlm {
    let state = Arc::new(FakeState::default());
    let app = Router::new()
        .route("/v1/chat/completions", post(openai))
        .route("/v1/messages", post(anthropic))
        .route("/v1beta/models/{model_action}", post(gemini))
        .with_state(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake LLM");
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let origin = format!("http://{addr}");
    FakeLlm {
        base_url: format!("{origin}/v1"),
        origin,
        state,
    }
}
