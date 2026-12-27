//! Phase 1: connections, agents, groups, members, messages.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use mongodb::bson::{Document, doc};
use serde_json::{Value, json};

const API_KEY: &str = "sk-test-SUPER-SECRET-9f8e7d";

struct Fixture {
    cookie: String,
    connection_id: String,
}

async fn fixture(t: &TestApp, email: &str) -> Fixture {
    let cookie = t.signup(email).await;
    let res = t
        .send(
            Method::POST,
            "/api/connections",
            Some(json!({
                "provider": "openai_compatible",
                "label": "OpenRouter",
                "base_url": "https://openrouter.ai/api/v1/",
                "api_key": API_KEY,
                "default_model": "some/model"
            })),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{:?}", res.body);
    Fixture {
        connection_id: id_of(&res),
        cookie,
    }
}

fn id_of(res: &TestResponse) -> String {
    res.body["data"]["id"]
        .as_str()
        .expect("data.id")
        .to_string()
}

async fn create_agent(t: &TestApp, f: &Fixture, name: &str) -> String {
    let res = t
        .send(
            Method::POST,
            "/api/agents",
            Some(json!({ "connection_id": f.connection_id, "name": name, "role": "coder", "model": "m" })),
            &f.cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{:?}", res.body);
    id_of(&res)
}

async fn create_group(t: &TestApp, cookie: &str) -> String {
    let res = t
        .send(
            Method::POST,
            "/api/groups",
            Some(json!({ "name": "Build a CLI" })),
            cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{:?}", res.body);
    id_of(&res)
}

async fn add_member(t: &TestApp, cookie: &str, group: &str, agent: &str) -> TestResponse {
    t.send(
        Method::POST,
        &format!("/api/groups/{group}/members"),
        Some(json!({ "agent_id": agent })),
        cookie,
    )
    .await
}

async fn post_message(t: &TestApp, cookie: &str, group: &str, body: Value) -> TestResponse {
    t.send(
        Method::POST,
        &format!("/api/groups/{group}/messages"),
        Some(body),
        cookie,
    )
    .await
}

// ---------------------------------------------------------------------------
// Connections
// ---------------------------------------------------------------------------

#[tokio::test]
async fn api_key_is_encrypted_and_never_returned() {
    let t = TestApp::spawn().await;
    let f = fixture(&t, "a@x.dev").await;

    let res = t
        .send(Method::GET, "/api/connections", None, &f.cookie)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let text = res.body.to_string();
    assert!(!text.contains(API_KEY), "API key leaked: {text}");
    assert!(!text.contains("api_key_enc"));
    assert_eq!(res.body["data"][0]["api_key_hint"], "…8e7d");
    assert_eq!(
        res.body["data"][0]["base_url"],
        "https://openrouter.ai/api/v1"
    );
    assert_eq!(res.body["meta"]["total"], 1);

    let stored =
        t.db.collection::<Document>("connections")
            .find_one(doc! {})
            .await
            .unwrap()
            .unwrap();
    assert!(
        !stored.to_string().contains(API_KEY),
        "API key stored in plaintext"
    );
    t.cleanup().await;
}

#[tokio::test]
async fn openai_compatible_requires_base_url() {
    let t = TestApp::spawn().await;
    let cookie = t.signup("a@x.dev").await;
    let res = t
        .send(
            Method::POST,
            "/api/connections",
            Some(json!({ "provider": "openai_compatible", "label": "x", "api_key": "k" })),
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    t.cleanup().await;
}

#[tokio::test]
async fn connection_in_use_cannot_be_deleted() {
    let t = TestApp::spawn().await;
    let f = fixture(&t, "a@x.dev").await;
    let agent = create_agent(&t, &f, "coder").await;
    let uri = format!("/api/connections/{}", f.connection_id);

    let res = t.send(Method::DELETE, &uri, None, &f.cookie).await;
    assert_eq!(res.status, StatusCode::CONFLICT);

    t.send(
        Method::DELETE,
        &format!("/api/agents/{agent}"),
        None,
        &f.cookie,
    )
    .await;
    let res = t.send(Method::DELETE, &uri, None, &f.cookie).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    t.cleanup().await;
}

#[tokio::test]
async fn endpoints_require_login() {
    let t = TestApp::spawn().await;
    for uri in ["/api/connections", "/api/agents", "/api/groups"] {
        assert_eq!(
            t.get(uri, None).await.status,
            StatusCode::UNAUTHORIZED,
            "{uri}"
        );
    }
    t.cleanup().await;
}

// ---------------------------------------------------------------------------
// Agents
// ---------------------------------------------------------------------------

#[tokio::test]
async fn agent_names_are_unique_per_user_case_insensitive() {
    let t = TestApp::spawn().await;
    let f = fixture(&t, "a@x.dev").await;
    create_agent(&t, &f, "Coder").await;

    let res = t
        .send(
            Method::POST,
            "/api/agents",
            Some(json!({ "connection_id": f.connection_id, "name": "coder", "role": "reviewer", "model": "m" })),
            &f.cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);

    // Another user may reuse the name.
    let g = fixture(&t, "b@x.dev").await;
    create_agent(&t, &g, "coder").await;
    t.cleanup().await;
}

#[tokio::test]
async fn agent_name_must_be_mentionable() {
    let t = TestApp::spawn().await;
    let f = fixture(&t, "a@x.dev").await;
    let res = t
        .send(
            Method::POST,
            "/api/agents",
            Some(json!({ "connection_id": f.connection_id, "name": "has space", "role": "coder", "model": "m" })),
            &f.cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    t.cleanup().await;
}

#[tokio::test]
async fn agent_update_and_pagination() {
    let t = TestApp::spawn().await;
    let f = fixture(&t, "a@x.dev").await;
    let id = create_agent(&t, &f, "coder").await;
    for i in 0..4 {
        create_agent(&t, &f, &format!("extra{i}")).await;
    }

    let res = t
        .send(
            Method::PATCH,
            &format!("/api/agents/{id}"),
            Some(json!({ "role": "reviewer", "temperature": 0.5 })),
            &f.cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    assert_eq!(res.body["data"]["role"], "reviewer");

    let res = t
        .send(Method::GET, "/api/agents?page=2&limit=2", None, &f.cookie)
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.body["data"].as_array().unwrap().len(), 2);
    assert_eq!(
        res.body["meta"],
        json!({ "page": 2, "limit": 2, "total": 5, "pages": 3 })
    );

    let res = t
        .send(Method::GET, "/api/agents?limit=500", None, &f.cookie)
        .await;
    assert_eq!(
        res.status,
        StatusCode::BAD_REQUEST,
        "limit is capped at 100"
    );
    let res = t
        .send(Method::GET, "/api/agents?sort[$gt]=1", None, &f.cookie)
        .await;
    assert_eq!(
        res.status,
        StatusCode::BAD_REQUEST,
        "unknown query params are rejected"
    );
    t.cleanup().await;
}

// ---------------------------------------------------------------------------
// Ownership: someone else's resources are 403, missing ones 404, bad ids 400
// ---------------------------------------------------------------------------

#[tokio::test]
async fn non_owner_gets_403_everywhere() {
    let t = TestApp::spawn().await;
    let alice = fixture(&t, "alice@x.dev").await;
    let alice_agent = create_agent(&t, &alice, "coder").await;
    let alice_group = create_group(&t, &alice.cookie).await;

    let bob = fixture(&t, "bob@x.dev").await;
    let bob_group = create_group(&t, &bob.cookie).await;

    let forbidden = [
        t.send(Method::GET, &format!("/api/groups/{alice_group}"), None, &bob.cookie).await,
        t.send(Method::GET, &format!("/api/groups/{alice_group}/messages"), None, &bob.cookie).await,
        post_message(&t, &bob.cookie, &alice_group, json!({ "content": "hi" })).await,
        t.send(Method::POST, &format!("/api/groups/{alice_group}/pause"), None, &bob.cookie).await,
        t.send(Method::GET, &format!("/api/agents/{alice_agent}"), None, &bob.cookie).await,
        // Bob cannot put Alice's agent (and her API key) into his own group.
        add_member(&t, &bob.cookie, &bob_group, &alice_agent).await,
        // Bob cannot build an agent on Alice's connection.
        t.send(
            Method::POST,
            "/api/agents",
            Some(json!({ "connection_id": alice.connection_id, "name": "spy", "role": "coder", "model": "m" })),
            &bob.cookie,
        )
        .await,
        t.send(Method::DELETE, &format!("/api/connections/{}", alice.connection_id), None, &bob.cookie)
            .await,
    ];
    for (i, res) in forbidden.iter().enumerate() {
        assert_eq!(
            res.status,
            StatusCode::FORBIDDEN,
            "case {i}: {:?}",
            res.body
        );
        assert_eq!(res.body["error"]["code"], "FORBIDDEN");
    }

    // Bob's lists never include Alice's things.
    let res = t.send(Method::GET, "/api/groups", None, &bob.cookie).await;
    assert_eq!(res.body["meta"]["total"], 1);
    t.cleanup().await;
}

#[tokio::test]
async fn missing_is_404_and_malformed_id_is_400() {
    let t = TestApp::spawn().await;
    let cookie = t.signup("a@x.dev").await;
    let res = t
        .send(
            Method::GET,
            "/api/groups/650000000000000000000000",
            None,
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = t
        .send(Method::GET, "/api/groups/not-an-id", None, &cookie)
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    t.cleanup().await;
}

// ---------------------------------------------------------------------------
// Groups and members
// ---------------------------------------------------------------------------

#[tokio::test]
async fn members_and_lead_rules() {
    let t = TestApp::spawn().await;
    let f = fixture(&t, "a@x.dev").await;
    let lead = create_agent(&t, &f, "lead").await;
    let coder = create_agent(&t, &f, "coder").await;
    let group = create_group(&t, &f.cookie).await;
    let patch = |body: Value| {
        let uri = format!("/api/groups/{group}");
        let cookie = f.cookie.clone();
        let t = &t;
        async move { t.send(Method::PATCH, &uri, Some(body), &cookie).await }
    };

    assert_eq!(
        add_member(&t, &f.cookie, &group, &lead).await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        add_member(&t, &f.cookie, &group, &lead).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        add_member(&t, &f.cookie, &group, &coder).await.status,
        StatusCode::CREATED
    );

    // lead_review needs a lead, and the lead must be a member.
    let res = patch(json!({ "mode": "lead_review" })).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let outsider = create_agent(&t, &f, "outsider").await;
    let res = patch(json!({ "mode": "lead_review", "lead_agent_id": outsider })).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    let res =
        patch(json!({ "mode": "lead_review", "lead_agent_id": lead, "max_agent_turns": 4 })).await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    assert_eq!(res.body["data"]["mode"], "lead_review");
    assert_eq!(res.body["data"]["max_agent_turns"], 4);

    // The lead cannot be removed while the group depends on it.
    let remove_lead = format!("/api/groups/{group}/members/{lead}");
    let res = t.send(Method::DELETE, &remove_lead, None, &f.cookie).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = t
        .send(
            Method::DELETE,
            &format!("/api/agents/{lead}"),
            None,
            &f.cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);

    let res = t
        .send(
            Method::DELETE,
            &format!("/api/groups/{group}/members/{coder}"),
            None,
            &f.cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let res = t
        .send(
            Method::GET,
            &format!("/api/groups/{group}"),
            None,
            &f.cookie,
        )
        .await;
    assert_eq!(res.body["data"]["members"], json!([lead]));
    t.cleanup().await;
}

#[tokio::test]
async fn group_member_limit_holds_under_parallel_adds() {
    let t = TestApp::spawn().await;
    let f = fixture(&t, "a@x.dev").await;
    let group = create_group(&t, &f.cookie).await;
    let mut agents = Vec::new();
    for i in 0..14 {
        agents.push(create_agent(&t, &f, &format!("a{i}")).await);
    }

    let results =
        futures::future::join_all(agents.iter().map(|a| add_member(&t, &f.cookie, &group, a)))
            .await;
    let added = results
        .iter()
        .filter(|r| r.status == StatusCode::CREATED)
        .count();
    assert_eq!(added, 10);

    let res = t
        .send(
            Method::GET,
            &format!("/api/groups/{group}"),
            None,
            &f.cookie,
        )
        .await;
    assert_eq!(res.body["data"]["members"].as_array().unwrap().len(), 10);
    t.cleanup().await;
}

#[tokio::test]
async fn pause_and_resume() {
    let t = TestApp::spawn().await;
    let cookie = t.signup("a@x.dev").await;
    let group = create_group(&t, &cookie).await;

    let res = t
        .send(
            Method::POST,
            &format!("/api/groups/{group}/pause"),
            None,
            &cookie,
        )
        .await;
    assert_eq!(res.body["data"]["paused"], true);
    // Pause stops agents only; the owner can still write.
    let res = post_message(&t, &cookie, &group, json!({ "content": "still here" })).await;
    assert_eq!(res.status, StatusCode::CREATED);
    let res = t
        .send(
            Method::POST,
            &format!("/api/groups/{group}/resume"),
            None,
            &cookie,
        )
        .await;
    assert_eq!(res.body["data"]["paused"], false);
    t.cleanup().await;
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fifty_parallel_posts_get_seq_1_to_50() {
    let t = TestApp::spawn().await;
    let cookie = t.signup("a@x.dev").await;
    let group = create_group(&t, &cookie).await;

    let results = futures::future::join_all(
        (0..50).map(|i| post_message(&t, &cookie, &group, json!({ "content": format!("m{i}") }))),
    )
    .await;
    assert!(results.iter().all(|r| r.status == StatusCode::CREATED));

    let mut seqs: Vec<i64> = results
        .iter()
        .map(|r| r.body["data"]["seq"].as_i64().unwrap())
        .collect();
    seqs.sort_unstable();
    assert_eq!(seqs, (1..=50).collect::<Vec<_>>());

    let res = t
        .send(Method::GET, &format!("/api/groups/{group}"), None, &cookie)
        .await;
    assert_eq!(res.body["data"]["last_seq"], 50);
    t.cleanup().await;
}

#[tokio::test]
async fn op_key_retry_returns_the_same_message() {
    let t = TestApp::spawn().await;
    let cookie = t.signup("a@x.dev").await;
    let group = create_group(&t, &cookie).await;
    let body = json!({ "content": "hello", "op_key": "client-retry-0001" });

    let first = post_message(&t, &cookie, &group, body.clone()).await;
    let second = post_message(&t, &cookie, &group, body).await;
    assert_eq!(first.status, StatusCode::CREATED);
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(id_of(&first), id_of(&second));

    let count =
        t.db.collection::<Document>("messages")
            .count_documents(doc! {})
            .await
            .unwrap();
    assert_eq!(count, 1);
    t.cleanup().await;
}

#[tokio::test]
async fn parallel_posts_with_same_op_key_create_one_message() {
    let t = TestApp::spawn().await;
    let cookie = t.signup("a@x.dev").await;
    let group = create_group(&t, &cookie).await;
    let body = json!({ "content": "once", "op_key": "same-key-for-all" });

    let results =
        futures::future::join_all((0..10).map(|_| post_message(&t, &cookie, &group, body.clone())))
            .await;
    let created = results
        .iter()
        .filter(|r| r.status == StatusCode::CREATED)
        .count();
    let replayed = results
        .iter()
        .filter(|r| r.status == StatusCode::OK)
        .count();
    assert_eq!((created, replayed), (1, 9));

    let first_id = id_of(&results[0]);
    assert!(results.iter().all(|r| id_of(r) == first_id));
    let count =
        t.db.collection::<Document>("messages")
            .count_documents(doc! {})
            .await
            .unwrap();
    assert_eq!(count, 1);
    t.cleanup().await;
}

#[tokio::test]
async fn mentions_resolve_only_to_group_members() {
    let t = TestApp::spawn().await;
    let f = fixture(&t, "a@x.dev").await;
    let coder = create_agent(&t, &f, "coder").await;
    create_agent(&t, &f, "reviewer").await; // exists, but not in the group
    let group = create_group(&t, &f.cookie).await;
    add_member(&t, &f.cookie, &group, &coder).await;

    let res = post_message(
        &t,
        &f.cookie,
        &group,
        json!({ "content": "@Coder build it, @reviewer check, mail me@x.dev" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED);
    assert_eq!(res.body["data"]["mentions"], json!([coder]));
    assert_eq!(res.body["data"]["author_kind"], "user");
    assert_eq!(res.body["data"]["status"], "done");
    t.cleanup().await;
}

#[tokio::test]
async fn list_messages_after_seq() {
    let t = TestApp::spawn().await;
    let cookie = t.signup("a@x.dev").await;
    let group = create_group(&t, &cookie).await;
    for i in 1..=5 {
        post_message(&t, &cookie, &group, json!({ "content": format!("m{i}") })).await;
    }

    let res = t
        .send(
            Method::GET,
            &format!("/api/groups/{group}/messages?after_seq=2&limit=2"),
            None,
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let seqs: Vec<i64> = res.body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["seq"].as_i64().unwrap())
        .collect();
    assert_eq!(seqs, vec![3, 4]);

    let res = t
        .send(
            Method::GET,
            &format!("/api/groups/{group}/messages?after_seq=-1"),
            None,
            &cookie,
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    t.cleanup().await;
}

#[tokio::test]
async fn message_validation() {
    let t = TestApp::spawn().await;
    let cookie = t.signup("a@x.dev").await;
    let group = create_group(&t, &cookie).await;

    for body in [
        json!({ "content": "" }),
        json!({ "content": "x".repeat(8001) }),
        json!({ "content": "x", "op_key": "short" }),
        json!({ "content": "x", "author_kind": "agent" }),
        json!({ "content": { "$ne": null } }),
    ] {
        let res = post_message(&t, &cookie, &group, body.clone()).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{body}");
    }
    t.cleanup().await;
}
