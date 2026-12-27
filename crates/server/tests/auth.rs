mod common;

use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::{Method, StatusCode};
use common::{JWT_SECRET, TestApp};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use mongodb::bson::{doc, oid::ObjectId};
use serde_json::{Value, json};

fn alice() -> Value {
    json!({ "email": "Alice@Example.com", "password": "correct-horse", "name": "Alice" })
}

async fn register_and_login(t: &TestApp) -> String {
    assert_eq!(
        t.post("/api/auth/register", alice()).await.status,
        StatusCode::CREATED
    );
    let res = t
        .post(
            "/api/auth/login",
            json!({ "email": "alice@example.com", "password": "correct-horse" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    res.session_cookie().expect("login sets a session cookie")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[tokio::test]
async fn health_is_ok() {
    let t = TestApp::spawn().await;
    let res = t.get("/health", None).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body["data"]["status"], "ok");
    assert!(res.headers.contains_key("x-request-id"));
    t.cleanup().await;
}

#[tokio::test]
async fn register_returns_201_without_password_hash() {
    let t = TestApp::spawn().await;
    let res = t.post("/api/auth/register", alice()).await;

    assert_eq!(res.status, StatusCode::CREATED);
    assert_eq!(res.body["success"], true);
    assert_eq!(res.body["data"]["email"], "alice@example.com");
    let text = res.body.to_string();
    assert!(
        !text.contains("password"),
        "response leaked a password field: {text}"
    );

    // Stored as an Argon2id hash, never as plaintext.
    let stored =
        t.db.collection::<mongodb::bson::Document>("users")
            .find_one(doc! { "email": "alice@example.com" })
            .await
            .unwrap()
            .unwrap();
    let hash = stored.get_str("password_hash").unwrap();
    assert!(hash.starts_with("$argon2id$"));
    assert!(!hash.contains("correct-horse"));
    t.cleanup().await;
}

#[tokio::test]
async fn duplicate_email_is_409_case_insensitive() {
    let t = TestApp::spawn().await;
    t.post("/api/auth/register", alice()).await;
    let mut again = alice();
    again["email"] = json!("ALICE@example.COM");
    let res = t.post("/api/auth/register", again).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.body["error"]["code"], "CONFLICT");
    t.cleanup().await;
}

#[tokio::test]
async fn concurrent_duplicate_registrations_create_one_user() {
    let t = TestApp::spawn().await;
    let attempts = (0..8).map(|_| t.post("/api/auth/register", alice()));
    let results = futures::future::join_all(attempts).await;

    let created = results
        .iter()
        .filter(|r| r.status == StatusCode::CREATED)
        .count();
    let conflicts = results
        .iter()
        .filter(|r| r.status == StatusCode::CONFLICT)
        .count();
    assert_eq!((created, conflicts), (1, 7));
    t.cleanup().await;
}

#[tokio::test]
async fn unknown_fields_and_bad_input_are_400() {
    let t = TestApp::spawn().await;

    let mut extra = alice();
    extra["role"] = json!("admin");
    let res = t.post("/api/auth/register", extra).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.body["error"]["code"], "VALIDATION_ERROR");

    // NoSQL injection attempt: an object where a string is expected.
    let res = t
        .post(
            "/api/auth/login",
            json!({ "email": { "$gt": "" }, "password": "x" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);

    let res = t
        .post(
            "/api/auth/register",
            json!({ "email": "not-an-email", "password": "short", "name": "" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert!(res.body["error"]["details"].is_object());
    t.cleanup().await;
}

#[tokio::test]
async fn login_sets_hardened_cookie() {
    let t = TestApp::spawn().await;
    t.post("/api/auth/register", alice()).await;
    let res = t
        .post(
            "/api/auth/login",
            json!({ "email": "alice@example.com", "password": "correct-horse" }),
        )
        .await;

    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body["data"]["name"], "Alice");
    assert!(
        !res.body.to_string().contains("token"),
        "token must not be in the body"
    );
    let cookie = res.set_cookie_header();
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("SameSite=Strict"), "{cookie}");
    assert!(cookie.contains("Max-Age=3600"), "{cookie}");
    t.cleanup().await;
}

#[tokio::test]
async fn wrong_email_and_wrong_password_look_identical() {
    let t = TestApp::spawn().await;
    t.post("/api/auth/register", alice()).await;

    let wrong_password = t
        .post(
            "/api/auth/login",
            json!({ "email": "alice@example.com", "password": "nope-nope" }),
        )
        .await;
    let wrong_email = t
        .post(
            "/api/auth/login",
            json!({ "email": "bob@example.com", "password": "correct-horse" }),
        )
        .await;

    assert_eq!(wrong_password.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong_email.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong_password.body, wrong_email.body);
    assert_eq!(wrong_email.body["error"]["code"], "INVALID_CREDENTIALS");
    t.cleanup().await;
}

#[tokio::test]
async fn me_requires_a_valid_session() {
    let t = TestApp::spawn().await;
    let cookie = register_and_login(&t).await;

    let res = t.get("/api/auth/me", Some(&cookie)).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body["data"]["email"], "alice@example.com");

    let res = t.get("/api/auth/me", None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.body["error"]["code"], "UNAUTHENTICATED");

    let res = t.get("/api/auth/me", Some("ar_session=garbage")).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    t.cleanup().await;
}

#[tokio::test]
async fn tokens_with_wrong_algorithm_or_expired_are_rejected() {
    let t = TestApp::spawn().await;
    let cookie = register_and_login(&t).await;
    let me = t.get("/api/auth/me", Some(&cookie)).await;
    let sub = me.body["data"]["id"].as_str().unwrap().to_string();

    let sign = |alg: Algorithm, exp: u64| {
        encode(
            &Header::new(alg),
            &json!({ "sub": sub, "iat": now(), "exp": exp }),
            &EncodingKey::from_secret(JWT_SECRET.as_bytes()).unwrap(),
        )
        .unwrap()
    };

    // Same secret, different HMAC algorithm: must not be accepted.
    let hs512 = sign(Algorithm::HS512, now() + 3600);
    let res = t
        .get("/api/auth/me", Some(&format!("ar_session={hs512}")))
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    let expired = sign(Algorithm::HS256, now() - 10);
    let res = t
        .get("/api/auth/me", Some(&format!("ar_session={expired}")))
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    // Unsigned token (alg "none").
    let none = format!(
        "{}.{}.",
        b64(r#"{"alg":"none","typ":"JWT"}"#),
        b64(&json!({ "sub": sub, "exp": now() + 3600 }).to_string())
    );
    let res = t
        .get("/api/auth/me", Some(&format!("ar_session={none}")))
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    // Well-signed token for a user that does not exist.
    let ghost = encode(
        &Header::new(Algorithm::HS256),
        &json!({ "sub": ObjectId::new().to_hex(), "iat": now(), "exp": now() + 3600 }),
        &EncodingKey::from_secret(JWT_SECRET.as_bytes()).unwrap(),
    )
    .unwrap();
    let res = t
        .get("/api/auth/me", Some(&format!("ar_session={ghost}")))
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    t.cleanup().await;
}

#[tokio::test]
async fn logout_clears_the_cookie() {
    let t = TestApp::spawn().await;
    let res = t
        .request(Method::POST, "/api/auth/logout", None, None)
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let cookie = res.set_cookie_header();
    assert!(cookie.starts_with("ar_session="), "{cookie}");
    assert!(cookie.contains("Max-Age=0"), "{cookie}");
    t.cleanup().await;
}

#[tokio::test]
async fn unknown_route_uses_the_error_envelope() {
    let t = TestApp::spawn().await;
    let res = t.get("/api/nope", None).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.body["success"], false);
    assert_eq!(res.body["error"]["code"], "NOT_FOUND");
    t.cleanup().await;
}

// Unpadded base64url, enough to hand-craft an unsigned JWT.

fn b64(s: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let bytes = s.as_bytes();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (*b as u32) << (16 - 8 * i));
        let chars = chunk.len() + 1;
        for i in 0..chars {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}
