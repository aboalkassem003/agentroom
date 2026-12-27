mod common;

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use common::TestApp;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn login_from(t: &TestApp, ip: &str) -> (StatusCode, Option<String>, Value) {
    let req = Request::post("/api/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", ip)
        .body(Body::from(
            json!({ "email": "a@x.dev", "password": "wrong-pass" }).to_string(),
        ))
        .unwrap();
    let res = t.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let retry = res
        .headers()
        .get(header::RETRY_AFTER)
        .map(|v| v.to_str().unwrap().to_string());
    let bytes = http_body_util::BodyExt::collect(res.into_body())
        .await
        .unwrap()
        .to_bytes();
    (status, retry, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn login_is_rate_limited_per_client_ip() {
    let t = TestApp::spawn_with(|c| {
        c.trust_proxy = true;
        c.rate_limits.auth_burst = 3;
        c.rate_limits.auth_every_ms = 60_000;
    })
    .await;

    for _ in 0..3 {
        let (status, _, _) = login_from(&t, "203.0.113.7").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, retry, body) = login_from(&t, "203.0.113.7").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "RATE_LIMITED");
    assert!(retry.is_some(), "Retry-After header is set");

    // Another client is not affected.
    let (status, _, _) = login_from(&t, "198.51.100.20").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Read-only auth routes are outside the strict limit.
    assert_eq!(
        t.get("/api/auth/me", None).await.status,
        StatusCode::UNAUTHORIZED
    );
    t.cleanup().await;
}

#[tokio::test]
async fn forwarded_header_is_ignored_unless_proxy_is_trusted() {
    let t = TestApp::spawn_with(|c| {
        c.trust_proxy = false;
        c.rate_limits.auth_burst = 2;
        c.rate_limits.auth_every_ms = 60_000;
    })
    .await;

    // Changing X-Forwarded-For must not buy a fresh bucket.
    login_from(&t, "10.0.0.1").await;
    login_from(&t, "10.0.0.2").await;
    let (status, _, _) = login_from(&t, "10.0.0.3").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    t.cleanup().await;
}
