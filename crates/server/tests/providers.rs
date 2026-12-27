//! Connection tests (`POST /api/connections/{id}/test`) against a real local HTTP
//! server speaking each provider's wire format. Proves: the key travels in a header
//! and never in a URL, streaming SSE is parsed, 429 is retried, and provider errors
//! come back scrubbed of the key.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, fake_llm};
use serde_json::{Value, json};

/// No recorded request may carry the key in its URL.
fn assert_key_never_in_url(fake: &fake_llm::FakeLlm, key: &str) {
    for req in fake.state.requests() {
        assert!(!req.path.contains(key), "key leaked in path: {}", req.path);
        let query = req.query.clone().unwrap_or_default();
        assert!(!query.contains(key), "key leaked in query: {query}");
    }
}

fn test_path(conn_id: &str) -> String {
    format!("/api/connections/{conn_id}/test")
}

#[tokio::test]
async fn openai_compatible_test_streams_sse_with_key_in_authorization_header() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn().await;
    let cookie = app.signup("providers-openai@example.com").await;
    let key = "sk-test-SUPER-SECRET-openai-0001";
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            key,
            Some("ok"),
        )
        .await;

    let res = app
        .send(Method::POST, &test_path(&conn), Some(json!({})), &cookie)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    let data = &res.body["data"];
    assert_eq!(data["ok"], true, "{:?}", res.body);
    assert_eq!(data["model"], "ok");
    assert_eq!(data["reply"], "Hello from fake.");
    assert!(data["error"].is_null());
    assert!(data["latency_ms"].is_u64());

    let reqs = fake.state.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].protocol, "openai");
    assert_eq!(reqs[0].path, "/v1/chat/completions");
    assert_eq!(
        reqs[0].authorization.as_deref(),
        Some(format!("Bearer {key}").as_str())
    );
    assert!(reqs[0].x_api_key.is_none());
    assert_eq!(reqs[0].body["model"], "ok");
    assert_eq!(reqs[0].body["stream"], true);
    assert_key_never_in_url(&fake, key);
}

#[tokio::test]
async fn openai_compatible_test_reports_unauthorized_and_redacts_the_key() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn().await;
    let cookie = app.signup("providers-badkey@example.com").await;
    let key = "sk-test-SUPER-SECRET-badkey-0002";
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            key,
            Some("bad-key"),
        )
        .await;

    let res = app
        .send(Method::POST, &test_path(&conn), Some(json!({})), &cookie)
        .await;
    // A failed probe is still a 200: the test ran, the provider said no.
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    let data = &res.body["data"];
    assert_eq!(data["ok"], false, "{:?}", res.body);
    assert_eq!(data["error"]["code"], "UNAUTHORIZED");
    let message = data["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("Incorrect API key provided: [redacted]"),
        "{message}"
    );
    assert!(!message.contains(key), "key leaked: {message}");
    let whole = res.body.to_string();
    assert!(!whole.contains(key), "key leaked in response: {whole}");
}

#[tokio::test]
async fn connection_test_retries_a_rate_limited_request() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn().await;
    let cookie = app.signup("providers-retry@example.com").await;
    let key = "sk-test-SUPER-SECRET-retry-0003";
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            key,
            Some("flaky"),
        )
        .await;

    let res = app
        .send(Method::POST, &test_path(&conn), Some(json!({})), &cookie)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    assert_eq!(res.body["data"]["ok"], true, "{:?}", res.body);
    assert_eq!(res.body["data"]["reply"], "Hello from fake.");
    // One rejected (429) + one accepted request.
    assert_eq!(fake.state.calls_for("flaky"), 2);
    assert_eq!(fake.state.requests().len(), 2);
}

#[tokio::test]
async fn anthropic_test_uses_messages_api_with_x_api_key_and_version_header() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn().await;
    let cookie = app.signup("providers-anthropic@example.com").await;
    let key = "sk-ant-test-SUPER-SECRET-0004";
    let conn = app
        .create_connection(&cookie, "anthropic", Some(&fake.origin), key, Some("ok"))
        .await;

    let res = app
        .send(Method::POST, &test_path(&conn), Some(json!({})), &cookie)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    assert_eq!(res.body["data"]["ok"], true, "{:?}", res.body);
    assert_eq!(res.body["data"]["reply"], "Hello from fake.");

    let reqs = fake.state.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].protocol, "anthropic");
    assert_eq!(reqs[0].path, "/v1/messages");
    assert_eq!(reqs[0].x_api_key.as_deref(), Some(key));
    assert_eq!(reqs[0].anthropic_version.as_deref(), Some("2023-06-01"));
    assert!(reqs[0].authorization.is_none());
    assert_eq!(reqs[0].body["stream"], true);
    assert!(reqs[0].body["system"].is_string());
    assert_key_never_in_url(&fake, key);
}

#[tokio::test]
async fn anthropic_test_redacts_the_key_from_errors() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn().await;
    let cookie = app.signup("providers-anthropic-bad@example.com").await;
    let key = "sk-ant-test-SUPER-SECRET-0005";
    let conn = app
        .create_connection(
            &cookie,
            "anthropic",
            Some(&fake.origin),
            key,
            Some("bad-key"),
        )
        .await;

    let res = app
        .send(Method::POST, &test_path(&conn), Some(json!({})), &cookie)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    assert_eq!(res.body["data"]["ok"], false);
    assert_eq!(res.body["data"]["error"]["code"], "UNAUTHORIZED");
    assert!(
        !res.body.to_string().contains(key),
        "key leaked: {:?}",
        res.body
    );
}

#[tokio::test]
async fn gemini_test_uses_header_key_and_alt_sse_never_the_key_query_param() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn().await;
    let cookie = app.signup("providers-gemini@example.com").await;
    let key = "AIza-test-SUPER-SECRET-0006";
    let conn = app
        .create_connection(&cookie, "gemini", Some(&fake.origin), key, Some("ok"))
        .await;

    let res = app
        .send(Method::POST, &test_path(&conn), Some(json!({})), &cookie)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    assert_eq!(res.body["data"]["ok"], true, "{:?}", res.body);
    assert_eq!(res.body["data"]["reply"], "Hello from fake.");

    let reqs = fake.state.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].protocol, "gemini");
    assert_eq!(reqs[0].path, "/v1beta/models/ok:streamGenerateContent");
    assert_eq!(reqs[0].query.as_deref(), Some("alt=sse"));
    assert_eq!(reqs[0].x_goog_api_key.as_deref(), Some(key));
    assert_key_never_in_url(&fake, key);
}

#[tokio::test]
async fn gemini_test_rejects_a_wrong_key_with_provider_message() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn().await;
    let cookie = app.signup("providers-gemini-bad@example.com").await;
    let key = "AIza-test-SUPER-SECRET-0007";
    let conn = app
        .create_connection(&cookie, "gemini", Some(&fake.origin), key, Some("bad-key"))
        .await;

    let res = app
        .send(Method::POST, &test_path(&conn), Some(json!({})), &cookie)
        .await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    assert_eq!(res.body["data"]["ok"], false);
    assert_eq!(res.body["data"]["error"]["code"], "UNAUTHORIZED");
    assert!(
        !res.body.to_string().contains(key),
        "key leaked: {:?}",
        res.body
    );
}

#[tokio::test]
async fn test_uses_the_model_override_and_requires_a_model_somewhere() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn().await;
    let cookie = app.signup("providers-model@example.com").await;
    let key = "sk-test-SUPER-SECRET-model-0008";
    // No default model on the connection.
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            key,
            None,
        )
        .await;

    let res = app
        .send(Method::POST, &test_path(&conn), Some(json!({})), &cookie)
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{:?}", res.body);
    assert!(
        fake.state.requests().is_empty(),
        "no provider call without a model"
    );

    let res = app
        .send(
            Method::POST,
            &test_path(&conn),
            Some(json!({ "model": "ok" })),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    assert_eq!(res.body["data"]["ok"], true);
    assert_eq!(res.body["data"]["model"], "ok");
    let reqs = fake.state.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].body["model"], "ok");
}

#[tokio::test]
async fn connection_test_is_rate_limited_per_connection() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn().await;
    let cookie = app.signup("providers-cooldown@example.com").await;
    let key = "sk-test-SUPER-SECRET-cool-0009";
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            key,
            Some("ok"),
        )
        .await;

    let first = app
        .send(Method::POST, &test_path(&conn), Some(json!({})), &cookie)
        .await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    let second = app
        .send(Method::POST, &test_path(&conn), Some(json!({})), &cookie)
        .await;
    assert_eq!(
        second.status,
        StatusCode::TOO_MANY_REQUESTS,
        "{:?}",
        second.body
    );
    assert_eq!(second.body["error"]["code"], "RATE_LIMITED");
    // The second request was refused before reaching the provider.
    assert_eq!(fake.state.requests().len(), 1);
}

#[tokio::test]
async fn another_users_connection_cannot_be_tested() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn().await;
    let owner = app.signup("providers-owner@example.com").await;
    let intruder = app.signup("providers-intruder@example.com").await;
    let key = "sk-test-SUPER-SECRET-owner-0010";
    let conn = app
        .create_connection(
            &owner,
            "openai_compatible",
            Some(&fake.base_url),
            key,
            Some("ok"),
        )
        .await;

    let res = app
        .send(Method::POST, &test_path(&conn), Some(json!({})), &intruder)
        .await;
    // Someone else's connection is a 403 (the shared ownership rule for every resource).
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{:?}", res.body);
    assert_eq!(res.body["error"]["code"], "FORBIDDEN");
    assert!(fake.state.requests().is_empty());

    // A connection that does not exist at all is a 404.
    let missing = app
        .send(
            Method::POST,
            "/api/connections/000000000000000000000000/test",
            Some(json!({})),
            &intruder,
        )
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{:?}", missing.body);
    assert!(fake.state.requests().is_empty());
}

#[tokio::test]
async fn connection_dto_never_exposes_the_key() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn().await;
    let cookie = app.signup("providers-dto@example.com").await;
    let key = "sk-test-SUPER-SECRET-dto-0011";
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            key,
            Some("ok"),
        )
        .await;

    let res = app.get("/api/connections", Some(&cookie)).await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    let list: &Value = &res.body["data"];
    assert!(
        !list.to_string().contains(key),
        "key leaked in list: {list}"
    );
    let item = list
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == conn)
        .expect("connection listed");
    let hint = item["api_key_hint"].as_str().expect("api_key_hint");
    assert!(
        !hint.is_empty() && hint != key,
        "hint should only reveal a suffix: {hint}"
    );
}
