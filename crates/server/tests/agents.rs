//! End-to-end tests of the agent loop: routing rules, streaming replies, the turn
//! limit, pause/resume, provider errors, op_key dedupe, and the SSE endpoint
//! (`GET /api/groups/{id}/events`) including `Last-Event-ID` replay.
//!
//! Every "LLM" here is the local axum server in `common::fake_llm`; requests reach
//! it over real TCP with the provider layer's real HTTP/SSE code.

mod common;

use std::time::Duration;

use agentroom_server::error::AppError;
use agentroom_server::services::messages as message_service;
use axum::http::{Method, StatusCode};
use common::{TestApp, fake_llm};
use mongodb::bson::oid::ObjectId;
use serde_json::{Value, json};

const KEY: &str = "sk-test-SUPER-SECRET-agents-0001";
const WAIT: Duration = Duration::from_secs(15);

fn author(msg: &Value) -> &str {
    msg["author_kind"].as_str().unwrap_or("")
}
fn status(msg: &Value) -> &str {
    msg["status"].as_str().unwrap_or("")
}
fn content(msg: &Value) -> &str {
    msg["content"].as_str().unwrap_or("")
}

/// Waits until `check` holds over the group's messages (see `wait_for_messages`).
async fn settled(app: &TestApp, cookie: &str, group: &str, count: usize) -> Vec<Value> {
    app.wait_for_messages(cookie, group, WAIT, |m| {
        m.len() >= count
            && m.iter()
                .take(count)
                .all(|x| status(x) == "done" || status(x) == "error")
    })
    .await
}

#[tokio::test]
async fn mention_only_group_streams_the_reply_over_sse() {
    let fake = fake_llm::spawn().await;
    fake.state.set_chunk_delay(Duration::from_millis(120));
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-stream@example.com").await;
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            KEY,
            None,
        )
        .await;
    let agent = app.create_agent(&cookie, &conn, "Coder", "slow").await;
    let group = app
        .create_group(&cookie, "Dev room", "mention_only", None)
        .await;
    app.add_member(&cookie, &group, &agent).await;

    // Subscribe before posting: the stream must carry the whole exchange.
    let mut sse = app
        .open_sse(&format!("/api/groups/{group}/events"), &cookie, None)
        .await
        .expect("open SSE stream");

    let posted = app
        .post_message(&cookie, &group, "@Coder please help")
        .await;
    assert_eq!(posted.status, StatusCode::CREATED, "{:?}", posted.body);

    let frames = sse
        .read_until(WAIT, |f| {
            f.kind() == "message.done" && f.json()["message"]["author_kind"] == "agent"
        })
        .await;
    sse.next_frame(Duration::from_millis(50)).await;

    // 1. The user's message is announced first.
    assert_eq!(frames[0].kind(), "message.created");
    assert_eq!(frames[0].id.as_deref(), Some("1"));
    let user_msg = &frames[0].json()["message"];
    assert_eq!(author(user_msg), "user");
    assert_eq!(user_msg["seq"], 1);
    assert_eq!(status(user_msg), "done");
    assert_eq!(content(user_msg), "@Coder please help");

    // 2. The agent reply starts as `streaming` with an empty body.
    let created = &frames[1];
    assert_eq!(created.kind(), "message.created");
    assert_eq!(created.id.as_deref(), Some("2"));
    let created_msg = &created.json()["message"];
    assert_eq!(author(created_msg), "agent");
    assert_eq!(created_msg["author_id"], agent.as_str());
    assert_eq!(status(created_msg), "streaming");
    assert_eq!(created_msg["reply_to_seq"], 1);
    let message_id = created_msg["id"].as_str().unwrap().to_string();

    // 3. Deltas carry each fragment, tagged with the message they belong to.
    let deltas: Vec<&str> = frames
        .iter()
        .filter(|f| f.kind() == "message.delta")
        .map(|f| {
            let data = f.json();
            assert_eq!(data["group_id"], group.as_str());
            assert_eq!(data["message_id"], message_id.as_str());
            assert_eq!(data["seq"], 2);
            assert_eq!(f.id.as_deref(), Some("2"));
            data["delta"].as_str().unwrap().to_string().leak() as &str
        })
        .collect();
    assert!(
        deltas.len() >= 2,
        "expected a delta per streamed chunk, got {deltas:?}"
    );
    assert_eq!(deltas.concat(), "Hello from fake.");

    // 4. The final frame is the completed message with the full text.
    let last = frames.last().unwrap();
    assert_eq!(last.kind(), "message.done");
    assert_eq!(last.id.as_deref(), Some("2"));
    let done = &last.json()["message"];
    assert_eq!(done["id"], message_id.as_str());
    assert_eq!(status(done), "done");
    assert_eq!(content(done), "Hello from fake.");
    assert!(done["error"].is_null());

    // And the stored row matches what was streamed.
    let stored = app.messages(&cookie, &group).await;
    assert_eq!(stored.len(), 2, "{stored:#?}");
    assert_eq!(stored[1]["id"], message_id.as_str());
    assert_eq!(status(&stored[1]), "done");
    assert_eq!(content(&stored[1]), "Hello from fake.");

    // The prompt really carried the triggering user message (not just history).
    let requests = fake.state.requests();
    assert_eq!(requests.len(), 1);
    let body = requests[0].body.to_string();
    assert!(
        body.contains("@Coder please help"),
        "the provider request must include the user's trigger message: {body}"
    );
    assert!(
        body.contains("message #1"),
        "the prompt must point at the trigger seq: {body}"
    );
    assert!(
        !body.contains(KEY),
        "the API key must never appear in the request body or URL"
    );

    app.cleanup().await;
}

#[tokio::test]
async fn lead_review_routes_user_to_lead_then_mentioned_member_then_back_to_lead() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-lead@example.com").await;
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            KEY,
            None,
        )
        .await;
    let lead = app.create_agent(&cookie, &conn, "Lead", "lead").await;
    let coder = app.create_agent(&cookie, &conn, "Coder", "ok").await;
    let group = app
        .create_lead_review_group(&cookie, "Review room", Some(10), &lead, &[&lead, &coder])
        .await;

    // The user mentions nobody; the lead is chosen by the routing rule.
    let posted = app
        .post_message(&cookie, &group, "Please build the feature")
        .await;
    assert_eq!(posted.status, StatusCode::CREATED, "{:?}", posted.body);

    let msgs = settled(&app, &cookie, &group, 4).await;
    // Give any (incorrect) extra turn a chance to show up.
    tokio::time::sleep(Duration::from_millis(350)).await;
    let msgs_after = app.messages(&cookie, &group).await;
    assert_eq!(
        msgs_after.len(),
        4,
        "chain should stop after the lead's final answer: {msgs_after:#?}"
    );

    assert_eq!(author(&msgs[0]), "user");
    assert_eq!(content(&msgs[0]), "Please build the feature");

    assert_eq!(author(&msgs[1]), "agent");
    assert_eq!(msgs[1]["author_id"], lead.as_str());
    assert_eq!(content(&msgs[1]), "Let me ask @Coder to help.");
    assert_eq!(msgs[1]["reply_to_seq"], 1);

    assert_eq!(author(&msgs[2]), "agent");
    assert_eq!(msgs[2]["author_id"], coder.as_str());
    assert_eq!(content(&msgs[2]), "Hello from fake.");
    assert_eq!(msgs[2]["reply_to_seq"], 2);

    assert_eq!(author(&msgs[3]), "agent");
    assert_eq!(msgs[3]["author_id"], lead.as_str());
    assert_eq!(content(&msgs[3]), "All done.");
    assert_eq!(msgs[3]["reply_to_seq"], 3);

    // The member's reply went back to the lead, not to the user or the coder.
    assert_eq!(fake.state.calls_for("lead"), 2);
    assert_eq!(fake.state.calls_for("ok"), 1);

    // Bookkeeping: three agent turns, seq 4, all of it visible on the group.
    let detail = app
        .get(&format!("/api/groups/{group}"), Some(&cookie))
        .await;
    assert_eq!(detail.status, StatusCode::OK);
    assert_eq!(detail.body["data"]["agent_turns_since_human"], 3);
    assert_eq!(detail.body["data"]["last_seq"], 4);

    app.cleanup().await;
}

#[tokio::test]
async fn max_agent_turns_caps_the_chain_and_a_new_user_message_resets_it() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-limit@example.com").await;
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            KEY,
            None,
        )
        .await;
    let ping = app.create_agent(&cookie, &conn, "Ping", "ping").await;
    let pong = app.create_agent(&cookie, &conn, "Pong", "pong").await;
    let group = app
        .create_group(&cookie, "Ping pong", "mention_only", Some(3))
        .await;
    app.add_member(&cookie, &group, &ping).await;
    app.add_member(&cookie, &group, &pong).await;

    // Ping and Pong mention each other forever; only the turn cap stops them.
    app.post_message(&cookie, &group, "@Ping start").await;
    let msgs = app
        .wait_for_messages(&cookie, &group, WAIT, |m| m.len() >= 4)
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let msgs_after = app.messages(&cookie, &group).await;
    assert_eq!(msgs.len(), 4);
    assert_eq!(
        msgs_after.len(),
        4,
        "turn limit must stop the loop: {msgs_after:#?}"
    );

    let agents_spoken: Vec<&str> = msgs[1..]
        .iter()
        .map(|m| m["author_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        agents_spoken,
        vec![ping.as_str(), pong.as_str(), ping.as_str()]
    );
    assert_eq!(content(&msgs[1]), "Passing to @Pong");
    assert_eq!(content(&msgs[2]), "Back to @Ping");
    assert_eq!(content(&msgs[3]), "Passing to @Pong");
    assert!(msgs[1..].iter().all(|m| status(m) == "done"));
    assert_eq!(fake.state.calls_for("ping"), 2);
    assert_eq!(fake.state.calls_for("pong"), 1);

    let detail = app
        .get(&format!("/api/groups/{group}"), Some(&cookie))
        .await;
    assert_eq!(detail.body["data"]["agent_turns_since_human"], 3);

    // A new human message resets the counter, so the agents get a fresh budget of
    // three turns: pong → ping → pong. A fourth turn (ping again) must be refused.
    app.post_message(&cookie, &group, "@Pong go").await;
    let msgs = app
        .wait_for_messages(&cookie, &group, WAIT, |m| m.len() >= 8)
        .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let msgs_after = app.messages(&cookie, &group).await;
    assert_eq!(
        msgs_after.len(),
        8,
        "a fresh budget allows exactly three agent turns: {msgs_after:#?}"
    );
    assert_eq!(content(&msgs[4]), "@Pong go");
    assert_eq!(msgs[5]["author_id"], pong.as_str());
    assert_eq!(content(&msgs[5]), "Back to @Ping");
    assert_eq!(msgs[6]["author_id"], ping.as_str());
    assert_eq!(content(&msgs[6]), "Passing to @Pong");
    assert_eq!(msgs[7]["author_id"], pong.as_str());
    assert_eq!(content(&msgs[7]), "Back to @Ping");
    let detail = app
        .get(&format!("/api/groups/{group}"), Some(&cookie))
        .await;
    assert_eq!(detail.body["data"]["agent_turns_since_human"], 3);
    assert_eq!(fake.state.calls_for("pong"), 3);
    assert_eq!(fake.state.calls_for("ping"), 3);

    app.cleanup().await;
}

#[tokio::test]
async fn paused_group_keeps_human_messages_but_runs_no_agents_until_resumed() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-pause@example.com").await;
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            KEY,
            None,
        )
        .await;
    let agent = app.create_agent(&cookie, &conn, "Coder", "ok").await;
    let group = app
        .create_group(&cookie, "Paused room", "mention_only", None)
        .await;
    app.add_member(&cookie, &group, &agent).await;

    let paused = app
        .send(
            Method::POST,
            &format!("/api/groups/{group}/pause"),
            None,
            &cookie,
        )
        .await;
    assert_eq!(paused.status, StatusCode::OK, "{:?}", paused.body);
    assert_eq!(paused.body["data"]["paused"], true);

    let posted = app
        .post_message(&cookie, &group, "@Coder are you there?")
        .await;
    assert_eq!(posted.status, StatusCode::CREATED, "{:?}", posted.body);
    tokio::time::sleep(Duration::from_millis(450)).await;
    let msgs = app.messages(&cookie, &group).await;
    assert_eq!(msgs.len(), 1, "no agent may speak while paused: {msgs:#?}");
    assert!(fake.state.requests().is_empty());

    let resumed = app
        .send(
            Method::POST,
            &format!("/api/groups/{group}/resume"),
            None,
            &cookie,
        )
        .await;
    assert_eq!(resumed.status, StatusCode::OK, "{:?}", resumed.body);
    assert_eq!(resumed.body["data"]["paused"], false);

    app.post_message(&cookie, &group, "@Coder now?").await;
    let msgs = settled(&app, &cookie, &group, 3).await;
    assert_eq!(msgs.len(), 3);
    assert_eq!(content(&msgs[2]), "Hello from fake.");
    assert_eq!(status(&msgs[2]), "done");

    app.cleanup().await;
}

#[tokio::test]
async fn provider_failure_is_stored_as_an_error_message_and_the_chain_stops() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-error@example.com").await;
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            KEY,
            None,
        )
        .await;
    let lead = app.create_agent(&cookie, &conn, "Lead", "lead").await;
    let coder = app.create_agent(&cookie, &conn, "Coder", "bad-key").await;
    let group = app
        .create_lead_review_group(&cookie, "Broken room", Some(10), &lead, &[&lead, &coder])
        .await;

    app.post_message(&cookie, &group, "Build it").await;
    let msgs = app
        .wait_for_messages(&cookie, &group, WAIT, |m| {
            m.len() >= 3 && status(&m[2]) == "error"
        })
        .await;
    tokio::time::sleep(Duration::from_millis(350)).await;
    let msgs = if msgs.len() > 3 {
        app.messages(&cookie, &group).await
    } else {
        msgs
    };

    // The user message and the lead's reply survive; only the coder's turn failed.
    assert_eq!(
        msgs.len(),
        3,
        "a failed member turn must not fall back to the lead: {msgs:#?}"
    );
    assert_eq!(author(&msgs[0]), "user");
    assert_eq!(author(&msgs[1]), "agent");
    assert_eq!(status(&msgs[1]), "done");
    assert_eq!(content(&msgs[1]), "Let me ask @Coder to help.");
    assert_eq!(author(&msgs[2]), "agent");
    assert_eq!(msgs[2]["author_id"], coder.as_str());
    assert_eq!(status(&msgs[2]), "error");

    let error = msgs[2]["error"]
        .as_str()
        .expect("error reason on the message");
    assert!(
        error.contains("Incorrect API key provided: [redacted]"),
        "{error}"
    );
    assert!(
        !error.contains(KEY),
        "key leaked into the stored message: {error}"
    );
    assert!(
        !msgs[2].to_string().contains(KEY),
        "key leaked into the message DTO: {:?}",
        msgs[2]
    );
    // 401 is not retryable: one call only.
    assert_eq!(fake.state.calls_for("lead"), 1);
    assert_eq!(fake.state.requests().len(), 2);

    app.cleanup().await;
}

#[tokio::test]
async fn op_key_retry_returns_the_same_message_and_does_not_rerun_agents() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-opkey@example.com").await;
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            KEY,
            None,
        )
        .await;
    let agent = app.create_agent(&cookie, &conn, "Coder", "ok").await;
    let group = app
        .create_group(&cookie, "Idempotent room", "mention_only", None)
        .await;
    app.add_member(&cookie, &group, &agent).await;

    let body = json!({ "content": "@Coder hello", "op_key": "msg-op-key-0001" });
    let uri = format!("/api/groups/{group}/messages");
    let first = app
        .send(Method::POST, &uri, Some(body.clone()), &cookie)
        .await;
    assert_eq!(first.status, StatusCode::CREATED, "{:?}", first.body);
    settled(&app, &cookie, &group, 2).await;
    let first_id = first.body["data"]["id"].as_str().unwrap().to_string();

    let replay = app.send(Method::POST, &uri, Some(body), &cookie).await;
    assert_eq!(replay.status, StatusCode::OK, "{:?}", replay.body);
    assert_eq!(replay.body["data"]["id"], first_id.as_str());
    tokio::time::sleep(Duration::from_millis(400)).await;

    let msgs = app.messages(&cookie, &group).await;
    assert_eq!(
        msgs.len(),
        2,
        "replayed op_key must not trigger a second reply: {msgs:#?}"
    );
    assert_eq!(fake.state.calls_for("ok"), 1);

    app.cleanup().await;
}

#[tokio::test]
async fn sse_replays_from_last_event_id_and_sends_nothing_without_it() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-replay@example.com").await;
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            KEY,
            None,
        )
        .await;
    let agent = app.create_agent(&cookie, &conn, "Coder", "ok").await;
    let group = app
        .create_group(&cookie, "Replay room", "mention_only", None)
        .await;
    app.add_member(&cookie, &group, &agent).await;

    app.post_message(&cookie, &group, "@Coder first").await;
    let msgs = settled(&app, &cookie, &group, 2).await;
    assert_eq!(msgs.len(), 2);

    let uri = format!("/api/groups/{group}/events");

    // No Last-Event-ID: a fresh connection gets live events only, no history.
    let mut fresh = app.open_sse(&uri, &cookie, None).await.expect("open SSE");
    assert!(
        fresh.next_frame(Duration::from_millis(300)).await.is_none(),
        "a fresh stream must not replay history"
    );
    drop(fresh);

    // Last-Event-ID: 1 → inclusive replay of seq >= 1: both messages, each as
    // `message.created` followed by `message.done`.
    let mut resume = app
        .open_sse(&uri, &cookie, Some("1"))
        .await
        .expect("resume SSE");
    let mut replayed = Vec::new();
    while let Some(frame) = resume.next_frame(Duration::from_millis(400)).await {
        replayed.push(frame);
    }
    let kinds: Vec<&str> = replayed.iter().map(|f| f.kind()).collect();
    assert_eq!(
        kinds,
        vec![
            "message.created",
            "message.done",
            "message.created",
            "message.done"
        ],
        "{replayed:#?}"
    );
    let ids: Vec<&str> = replayed.iter().map(|f| f.id.as_deref().unwrap()).collect();
    assert_eq!(ids, vec!["1", "1", "2", "2"]);
    assert_eq!(replayed[0].json()["message"]["content"], "@Coder first");
    assert_eq!(replayed[1].json()["message"]["content"], "@Coder first");
    assert_eq!(replayed[2].json()["message"]["content"], "Hello from fake.");
    assert_eq!(replayed[3].json()["message"]["content"], "Hello from fake.");
    assert_eq!(replayed[3].json()["message"]["status"], "done");

    // Cursor at seq 2: only the second message is replayed.
    let mut tail = app
        .open_sse(&uri, &cookie, Some("2"))
        .await
        .expect("resume SSE");
    let mut tail_frames = Vec::new();
    while let Some(frame) = tail.next_frame(Duration::from_millis(400)).await {
        tail_frames.push(frame);
    }
    let tail_kinds: Vec<&str> = tail_frames.iter().map(|f| f.kind()).collect();
    assert_eq!(tail_kinds, vec!["message.created", "message.done"]);
    assert!(tail_frames.iter().all(|f| f.id.as_deref() == Some("2")));

    // A malformed cursor is a 400, and someone else's group is a 403.
    let bad = app.open_sse(&uri, &cookie, Some("not-a-number")).await;
    let bad = bad.err().expect("invalid Last-Event-ID must be rejected");
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{:?}", bad.body);

    let other = app.signup("agents-replay-other@example.com").await;
    let denied = app
        .open_sse(&uri, &other, None)
        .await
        .err()
        .expect("other user must be denied");
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{:?}", denied);

    app.cleanup().await;
}

#[tokio::test]
async fn group_updated_events_reach_open_streams() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-group-events@example.com").await;
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            KEY,
            None,
        )
        .await;
    let agent = app.create_agent(&cookie, &conn, "Coder", "ok").await;
    let group = app
        .create_group(&cookie, "Events room", "mention_only", None)
        .await;

    let mut sse = app
        .open_sse(&format!("/api/groups/{group}/events"), &cookie, None)
        .await
        .expect("open SSE");

    app.add_member(&cookie, &group, &agent).await;
    let added = sse
        .next_frame(Duration::from_secs(5))
        .await
        .expect("member event");
    assert_eq!(added.kind(), "group.updated");
    assert_eq!(
        added.json()["group"]["members"].as_array().unwrap().len(),
        1
    );

    let paused = app
        .send(
            Method::POST,
            &format!("/api/groups/{group}/pause"),
            None,
            &cookie,
        )
        .await;
    assert_eq!(paused.status, StatusCode::OK);
    let event = sse
        .next_frame(Duration::from_secs(5))
        .await
        .expect("pause event");
    assert_eq!(event.kind(), "group.updated");
    assert_eq!(event.json()["group"]["paused"], true);

    let patched = app
        .patch(
            &cookie,
            &format!("/api/groups/{group}"),
            json!({ "name": "Renamed room", "max_agent_turns": 4 }),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{:?}", patched.body);
    let event = sse
        .next_frame(Duration::from_secs(5))
        .await
        .expect("update event");
    assert_eq!(event.kind(), "group.updated");
    assert_eq!(event.json()["group"]["name"], "Renamed room");
    assert_eq!(event.json()["group"]["max_agent_turns"], 4);

    app.cleanup().await;
}

#[tokio::test]
async fn turn_limit_reservation_is_atomic_under_concurrency() {
    let fake = fake_llm::spawn().await;
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-atomic@example.com").await;
    let conn = app
        .create_connection(
            &cookie,
            "openai_compatible",
            Some(&fake.base_url),
            KEY,
            None,
        )
        .await;
    let agent = app.create_agent(&cookie, &conn, "Coder", "ok").await;
    let group = app
        .create_group(&cookie, "Atomic room", "mention_only", Some(3))
        .await;
    app.add_member(&cookie, &group, &agent).await;

    let group_id = ObjectId::parse_str(&group).unwrap();
    let agent_id = ObjectId::parse_str(&agent).unwrap();

    // 24 racing attempts to start an agent turn with distinct op_keys: the atomic
    // `find_one_and_update` on the group must let exactly `max_agent_turns` through.
    let mut handles = Vec::new();
    for i in 0..24u32 {
        let db = app.db.clone();
        handles.push(tokio::spawn(async move {
            let op_key = format!("agent:{group_id}:race-{i:02}");
            message_service::start_agent_message(&db, group_id, agent_id, 1, &op_key).await
        }));
    }
    let mut started = 0;
    let mut refused = 0;
    for handle in handles {
        match handle.await.unwrap() {
            Ok(posted) => {
                assert!(posted.created);
                started += 1;
            }
            Err(AppError::TurnLimitReached) => refused += 1,
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }
    assert_eq!(
        started, 3,
        "exactly max_agent_turns reservations may succeed"
    );
    assert_eq!(refused, 21);

    let detail = app
        .get(&format!("/api/groups/{group}"), Some(&cookie))
        .await;
    assert_eq!(detail.body["data"]["agent_turns_since_human"], 3);

    // The three reserved rows hold distinct, consecutive seqs 1..=3.
    let msgs = app.messages(&cookie, &group).await;
    let mut seqs: Vec<i64> = msgs.iter().map(|m| m["seq"].as_i64().unwrap()).collect();
    seqs.sort();
    assert_eq!(seqs, vec![1, 2, 3], "{msgs:#?}");
    assert!(
        msgs.iter()
            .all(|m| author(m) == "agent" && status(m) == "streaming")
    );
    assert_eq!(detail.body["data"]["last_seq"], 3);

    app.cleanup().await;
}

#[tokio::test]
async fn sse_replay_stops_at_the_limit_and_sends_a_resync_frame() {
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-resync@example.com").await;
    let group = app
        .create_group(&cookie, "Busy room", "mention_only", None)
        .await;

    // 201 plain user messages: no mentions, so no agents run and nothing is produced
    // asynchronously that could interleave with the replay.
    let messages = 201;
    for i in 1..=messages {
        let posted = app
            .post_message(&cookie, &group, &format!("message #{i}"))
            .await;
        assert_eq!(
            posted.status,
            StatusCode::CREATED,
            "#{i}: {:?}",
            posted.body
        );
    }

    let mut sse = app
        .open_sse(&format!("/api/groups/{group}/events"), &cookie, Some("0"))
        .await
        .expect("resume SSE");
    let frames = sse
        .read_until(Duration::from_secs(20), |f| f.kind() == "resync")
        .await;

    // The first 200 messages after the cursor (seq 1..=200), each as
    // `message.created` + `message.done`, and then the warning that the history
    // since the cursor is longer than the replay window.
    assert_eq!(frames.len(), 401, "expected 400 replay frames + resync");
    assert_eq!(frames[0].kind(), "message.created");
    assert_eq!(frames[0].id.as_deref(), Some("1"));
    assert_eq!(frames[0].json()["message"]["content"], "message #1");
    assert_eq!(frames[1].kind(), "message.done");
    assert_eq!(frames[1].id.as_deref(), Some("1"));

    let replayed = &frames[..frames.len() - 1];
    assert!(
        replayed
            .iter()
            .all(|f| f.kind() == "message.created" || f.kind() == "message.done"),
        "unexpected frame kinds before resync"
    );
    assert_eq!(replayed.last().unwrap().id.as_deref(), Some("200"));
    assert_eq!(replayed.last().unwrap().kind(), "message.done");
    assert!(
        replayed
            .iter()
            .all(|f| f.json()["message"]["content"] != "message #201"),
        "the replay window ends at 200 messages; later ones belong to the resync"
    );

    let resync = frames.last().unwrap();
    assert_eq!(resync.event.as_deref(), Some("resync"));
    assert_eq!(
        resync.id, None,
        "a resync marker has no sequence of its own"
    );
    assert!(
        resync.data.contains("more than 200 messages") && resync.data.contains("after_seq=0"),
        "resync frame should tell the client to refetch past its cursor: {}",
        resync.data
    );

    app.cleanup().await;
}

#[tokio::test]
async fn sse_stream_only_forwards_events_of_its_own_group() {
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-isolation@example.com").await;
    let mine = app
        .create_group(&cookie, "Mine", "mention_only", None)
        .await;
    let other = app
        .create_group(&cookie, "Other", "mention_only", None)
        .await;

    let mut sse = app
        .open_sse(&format!("/api/groups/{mine}/events"), &cookie, None)
        .await
        .expect("open SSE");

    // One bus fans out to every subscriber; a message in another group of the same
    // user must not leak onto this stream.
    let posted = app.post_message(&cookie, &other, "elsewhere").await;
    assert_eq!(posted.status, StatusCode::CREATED, "{:?}", posted.body);
    assert!(
        sse.next_frame(Duration::from_millis(450)).await.is_none(),
        "another group's event leaked into this stream"
    );

    // The stream is still open and delivers its own group's events.
    let posted = app.post_message(&cookie, &mine, "here").await;
    assert_eq!(posted.status, StatusCode::CREATED, "{:?}", posted.body);
    let frame = sse
        .next_frame(Duration::from_secs(5))
        .await
        .expect("own group event");
    assert_eq!(frame.kind(), "message.created");
    assert_eq!(frame.json()["message"]["group_id"], mine.as_str());
    assert_eq!(frame.json()["message"]["content"], "here");

    app.cleanup().await;
}

#[tokio::test]
async fn events_endpoint_requires_login_and_a_known_group() {
    let app = TestApp::spawn_with_agents().await;
    let cookie = app.signup("agents-events-auth@example.com").await;
    let missing = "000000000000000000000000";

    let anon = app
        .get(&format!("/api/groups/{missing}/events"), None)
        .await;
    assert_eq!(anon.status, StatusCode::UNAUTHORIZED, "{:?}", anon.body);

    let not_found = app
        .get(&format!("/api/groups/{missing}/events"), Some(&cookie))
        .await;
    assert_eq!(
        not_found.status,
        StatusCode::NOT_FOUND,
        "{:?}",
        not_found.body
    );

    let malformed = app.get("/api/groups/not-an-id/events", Some(&cookie)).await;
    assert_eq!(
        malformed.status,
        StatusCode::BAD_REQUEST,
        "{:?}",
        malformed.body
    );

    app.cleanup().await;
}
