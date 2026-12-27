//! Test harness: each test gets the real app wired to its own throwaway database.
//! Needs MongoDB: `docker compose up -d` (or set TEST_MONGODB_URI).

#![allow(dead_code)]

pub mod fake_llm;

use std::sync::Arc;
use std::time::Duration;

use agentroom_server::{
    app::build_app,
    config::{AppEnv, Config, RateLimits, Secret},
    db,
    services::events::EventBus,
    state::AppState,
};
use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use futures::StreamExt;
use http_body_util::BodyExt;
use mongodb::Database;
use serde_json::{Value, json};
use tower::ServiceExt;

pub const JWT_SECRET: &str = "test-secret-test-secret-test-secret-1234";

pub struct TestApp {
    pub app: Router,
    pub db: Database,
    pub config: Arc<Config>,
}

#[derive(Debug)]
pub struct TestResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

impl TestResponse {
    /// The `ar_session=...` pair from Set-Cookie, ready to send back in a Cookie header.
    pub fn session_cookie(&self) -> Option<String> {
        self.headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find(|v| v.starts_with("ar_session="))
            .map(|v| v.split(';').next().unwrap().to_string())
    }

    pub fn set_cookie_header(&self) -> String {
        self.headers
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string()
    }
}

impl TestApp {
    pub async fn spawn() -> Self {
        Self::spawn_with(|_| {}).await
    }

    /// Like `spawn`, with a hook to adjust the config (e.g. tight rate limits).
    pub async fn spawn_with(adjust: impl FnOnce(&mut Config)) -> Self {
        let uri = std::env::var("TEST_MONGODB_URI")
            .unwrap_or_else(|_| "mongodb://localhost:27027".into());
        let db_name = format!("test_{}", uuid::Uuid::new_v4().simple());

        let mut config = Config {
            mongodb_uri: uri.clone(),
            mongodb_db: db_name.clone(),
            jwt_secret: Secret::new(JWT_SECRET.into()),
            jwt_ttl_secs: 3600,
            encryption_key: Secret::new([7u8; 32]),
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            app_env: AppEnv::Development,
            trust_proxy: false,
            // Generous by default so ordinary tests never hit a limit.
            rate_limits: RateLimits {
                auth_burst: 10_000,
                auth_every_ms: 1,
                messages_burst: 10_000,
                messages_every_ms: 1,
            },
            // Tests exercise the API only.
            web_dir: "does-not-exist".into(),
            // Hermetic by default: no test calls an LLM unless it opts in.
            agents_enabled: false,
        };
        adjust(&mut config);
        let config = Arc::new(config);

        let db = db::connect(&uri, &db_name)
            .await
            .expect("MongoDB not reachable: run `docker compose up -d`");
        db::ensure_indexes(&db).await.unwrap();

        let app = build_app(AppState {
            db: db.clone(),
            config: config.clone(),
            events: EventBus::new(),
        });
        Self { app, db, config }
    }

    pub async fn request(
        &self,
        method: Method,
        uri: &str,
        body: Option<Value>,
        cookie: Option<&str>,
    ) -> TestResponse {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(c) = cookie {
            builder = builder.header(header::COOKIE, c);
        }
        let req = match body {
            Some(json) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json.to_string())),
            None => builder.body(Body::empty()),
        }
        .unwrap();

        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        TestResponse {
            status,
            headers,
            body,
        }
    }

    pub async fn post(&self, uri: &str, body: Value) -> TestResponse {
        self.request(Method::POST, uri, Some(body), None).await
    }

    pub async fn get(&self, uri: &str, cookie: Option<&str>) -> TestResponse {
        self.request(Method::GET, uri, None, cookie).await
    }

    /// Registers and logs in a user; returns their session cookie.
    pub async fn signup(&self, email: &str) -> String {
        let body =
            serde_json::json!({ "email": email, "password": "correct-horse", "name": "Tester" });
        let res = self.post("/api/auth/register", body).await;
        assert_eq!(res.status, StatusCode::CREATED, "{:?}", res.body);
        let login = serde_json::json!({ "email": email, "password": "correct-horse" });
        let res = self.post("/api/auth/login", login).await;
        res.session_cookie().expect("session cookie")
    }

    pub async fn send(
        &self,
        method: Method,
        uri: &str,
        body: Option<Value>,
        cookie: &str,
    ) -> TestResponse {
        self.request(method, uri, body, Some(cookie)).await
    }

    /// Spawns with agents enabled (orchestrator tests point connections at a local
    /// fake provider server, never at a real one).
    pub async fn spawn_with_agents() -> Self {
        Self::spawn_with(|cfg| cfg.agents_enabled = true).await
    }

    pub async fn create_connection(
        &self,
        cookie: &str,
        provider: &str,
        base_url: Option<&str>,
        api_key: &str,
        default_model: Option<&str>,
    ) -> String {
        let mut body = serde_json::json!({
            "provider": provider,
            "label": "test connection",
            "api_key": api_key,
        });
        if let Some(url) = base_url {
            body["base_url"] = json!(url);
        }
        if let Some(model) = default_model {
            body["default_model"] = json!(model);
        }
        let res = self
            .send(Method::POST, "/api/connections", Some(body), cookie)
            .await;
        assert_eq!(
            res.status,
            StatusCode::CREATED,
            "create connection: {:?}",
            res.body
        );
        res.body["data"]["id"]
            .as_str()
            .expect("connection id")
            .to_string()
    }

    pub async fn create_agent(
        &self,
        cookie: &str,
        connection_id: &str,
        name: &str,
        model: &str,
    ) -> String {
        let body = serde_json::json!({
            "connection_id": connection_id,
            "name": name,
            "role": "custom",
            "model": model,
            "system_prompt": "",
        });
        let res = self
            .send(Method::POST, "/api/agents", Some(body), cookie)
            .await;
        assert_eq!(
            res.status,
            StatusCode::CREATED,
            "create agent: {:?}",
            res.body
        );
        res.body["data"]["id"]
            .as_str()
            .expect("agent id")
            .to_string()
    }

    pub async fn create_group(
        &self,
        cookie: &str,
        name: &str,
        mode: &str,
        max_agent_turns: Option<u32>,
    ) -> String {
        let mut body = serde_json::json!({ "name": name, "mode": mode });
        if let Some(turns) = max_agent_turns {
            body["max_agent_turns"] = json!(turns);
        }
        let res = self
            .send(Method::POST, "/api/groups", Some(body), cookie)
            .await;
        assert_eq!(
            res.status,
            StatusCode::CREATED,
            "create group: {:?}",
            res.body
        );
        res.body["data"]["id"]
            .as_str()
            .expect("group id")
            .to_string()
    }

    /// Creates a lead-review group through the API's required path: start in
    /// `mention_only`, add the members, then switch the mode and set the lead.
    pub async fn create_lead_review_group(
        &self,
        cookie: &str,
        name: &str,
        max_agent_turns: Option<u32>,
        lead_id: &str,
        member_ids: &[&str],
    ) -> String {
        let group = self
            .create_group(cookie, name, "mention_only", max_agent_turns)
            .await;
        for member in member_ids {
            self.add_member(cookie, &group, member).await;
        }
        let patched = self
            .patch(
                cookie,
                &format!("/api/groups/{group}"),
                serde_json::json!({ "mode": "lead_review", "lead_agent_id": lead_id }),
            )
            .await;
        assert_eq!(
            patched.status,
            StatusCode::OK,
            "switch to lead_review: {:?}",
            patched.body
        );
        group
    }

    pub async fn add_member(&self, cookie: &str, group_id: &str, agent_id: &str) {
        let res = self
            .send(
                Method::POST,
                &format!("/api/groups/{group_id}/members"),
                Some(serde_json::json!({ "agent_id": agent_id })),
                cookie,
            )
            .await;
        assert_eq!(
            res.status,
            StatusCode::CREATED,
            "add member: {:?}",
            res.body
        );
    }

    /// PATCH with merge-patch semantics, as the API defines it.
    pub async fn patch(&self, cookie: &str, uri: &str, body: Value) -> TestResponse {
        self.send(Method::PATCH, uri, Some(body), cookie).await
    }

    pub async fn post_message(&self, cookie: &str, group_id: &str, content: &str) -> TestResponse {
        self.send(
            Method::POST,
            &format!("/api/groups/{group_id}/messages"),
            Some(serde_json::json!({ "content": content })),
            cookie,
        )
        .await
    }

    /// The group's stored messages, oldest first.
    pub async fn messages(&self, cookie: &str, group_id: &str) -> Vec<Value> {
        let res = self
            .get(
                &format!("/api/groups/{group_id}/messages?limit=100"),
                Some(cookie),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "list messages: {:?}", res.body);
        res.body["data"].as_array().cloned().unwrap_or_default()
    }

    /// Polls until `check` accepts the message list (agents run in the background).
    pub async fn wait_for_messages(
        &self,
        cookie: &str,
        group_id: &str,
        timeout: Duration,
        check: impl Fn(&[Value]) -> bool,
    ) -> Vec<Value> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let msgs = self.messages(cookie, group_id).await;
            if check(&msgs) {
                return msgs;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for messages; last state: {msgs:#?}"
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    /// Opens `GET /api/groups/{id}/events` on the in-process app. Returns the error
    /// response when the status is not 200, so tests can assert 4xx before a stream.
    #[allow(clippy::result_large_err)] // tests want the plain error response, not a Box.
    pub async fn open_sse(
        &self,
        uri: &str,
        cookie: &str,
        last_event_id: Option<&str>,
    ) -> Result<SseStream, TestResponse> {
        let mut builder = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .header(header::COOKIE, cookie)
            .header(header::ACCEPT, "text/event-stream");
        if let Some(id) = last_event_id {
            builder = builder.header("last-event-id", id);
        }
        let req = builder.body(Body::empty()).unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        if status != StatusCode::OK {
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            return Err(TestResponse {
                status,
                headers,
                body,
            });
        }
        assert!(
            headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("text/event-stream")),
            "SSE content-type: {headers:?}"
        );
        Ok(SseStream {
            body: res.into_body().into_data_stream(),
            buf: String::new(),
        })
    }

    pub async fn cleanup(self) {
        let _ = self.db.drop().await;
    }
}

/// One parsed Server-Sent Events frame from the app under test.
#[derive(Debug, Clone)]
pub struct SseFrame {
    pub event: Option<String>,
    pub id: Option<String>,
    pub data: String,
}

impl SseFrame {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.data).expect("event data is JSON")
    }

    pub fn kind(&self) -> &str {
        self.event.as_deref().unwrap_or("message")
    }
}

pub struct SseStream {
    body: axum::body::BodyDataStream,
    buf: String,
}

impl SseStream {
    /// Next frame, or `None` when nothing arrives within `timeout` or the stream ends.
    /// Comment-only frames (keep-alive) are skipped.
    pub async fn next_frame(&mut self, timeout: Duration) -> Option<SseFrame> {
        loop {
            if let Some(frame) = self.take_frame() {
                return Some(frame);
            }
            match tokio::time::timeout(timeout, self.body.next()).await {
                Err(_) | Ok(None) => return None,
                Ok(Some(Err(_))) => return None,
                Ok(Some(Ok(bytes))) => self.buf.push_str(&String::from_utf8_lossy(&bytes)),
            }
        }
    }

    /// Reads frames until `done` accepts one (or `timeout` elapses) and returns all of
    /// them, including the one that matched.
    pub async fn read_until(
        &mut self,
        timeout: Duration,
        mut done: impl FnMut(&SseFrame) -> bool,
    ) -> Vec<SseFrame> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut frames = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                panic!(
                    "timed out reading SSE; got {} frames so far: {frames:#?}",
                    frames.len()
                );
            }
            let Some(frame) = self.next_frame(left).await else {
                panic!("SSE ended before the expected frame; got: {frames:#?}");
            };
            let stop = done(&frame);
            frames.push(frame);
            if stop {
                return frames;
            }
        }
    }

    fn take_frame(&mut self) -> Option<SseFrame> {
        while let Some(pos) = self.buf.find("\n\n") {
            let raw: String = self.buf.drain(..pos + 2).take(pos).collect();
            let mut event = None;
            let mut id = None;
            let mut data = String::new();
            for line in raw.lines() {
                let line = line.strip_suffix('\r').unwrap_or(line);
                if let Some(v) = line.strip_prefix("event:") {
                    event = Some(v.trim().to_string());
                } else if let Some(v) = line.strip_prefix("id:") {
                    id = Some(v.trim().to_string());
                } else if let Some(v) = line.strip_prefix("data:") {
                    data.push_str(v.strip_prefix(' ').unwrap_or(v));
                }
            }
            if event.is_none() && id.is_none() && data.is_empty() {
                continue; // keep-alive comment
            }
            return Some(SseFrame { event, id, data });
        }
        None
    }
}
