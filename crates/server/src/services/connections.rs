use std::time::{Duration, Instant};

use agentroom_shared::{
    ConnectionDto, ConnectionTestDto, ConnectionTestError, CreateConnectionRequest, PageMeta,
    PageQuery, ProviderKind, TestConnectionRequest,
};
use futures::StreamExt;
use futures::TryStreamExt;
use mongodb::{
    Collection, Database,
    bson::{DateTime, doc, oid::ObjectId},
    options::ReturnDocument,
};

use crate::{
    error::{AppError, AppResult},
    models::{agent::Agent, connection::Connection},
    services::{
        crypto, pagination,
        providers::{self, ChatMessage, ChatRequest, Delta, ProviderSettings, RetryPolicy, Role},
    },
};

fn connections(db: &Database) -> Collection<Connection> {
    db.collection(Connection::COLLECTION)
}

/// Loads a connection and checks ownership: missing → 404, someone else's → 403.
pub async fn load_owned(db: &Database, owner: ObjectId, id: ObjectId) -> AppResult<Connection> {
    let conn = connections(db)
        .find_one(doc! { "_id": id })
        .await?
        .ok_or(AppError::NotFound("connection"))?;
    if conn.owner_id != owner {
        return Err(AppError::Forbidden);
    }
    Ok(conn)
}

pub async fn create(
    db: &Database,
    encryption_key: &[u8; 32],
    owner: ObjectId,
    input: CreateConnectionRequest,
) -> AppResult<ConnectionDto> {
    if input.provider == ProviderKind::OpenaiCompatible && input.base_url.is_none() {
        return Err(AppError::validation(
            "base_url is required for openai_compatible providers",
        ));
    }
    let api_key = input.api_key.trim();

    let conn = Connection {
        id: ObjectId::new(),
        owner_id: owner,
        provider: input.provider,
        label: input.label.trim().to_string(),
        base_url: input.base_url.map(|u| u.trim_end_matches('/').to_string()),
        api_key_enc: crypto::encrypt(encryption_key, api_key)?,
        api_key_hint: crypto::hint(api_key),
        default_model: input.default_model,
        created_at: DateTime::now(),
        test_lock_until: None,
    };
    connections(db).insert_one(&conn).await?;
    Ok(conn.to_dto())
}

pub async fn list(
    db: &Database,
    owner: ObjectId,
    q: PageQuery,
) -> AppResult<(Vec<ConnectionDto>, PageMeta)> {
    let filter = doc! { "owner_id": owner };
    let total = connections(db).count_documents(filter.clone()).await?;
    let items: Vec<Connection> = connections(db)
        .find(filter)
        .sort(doc! { "created_at": -1 })
        .skip(pagination::skip(&q))
        .limit(q.limit as i64)
        .await?
        .try_collect()
        .await?;
    Ok((
        items.iter().map(Connection::to_dto).collect(),
        pagination::meta(&q, total),
    ))
}

pub async fn delete(db: &Database, owner: ObjectId, id: ObjectId) -> AppResult<()> {
    load_owned(db, owner, id).await?;
    let in_use = db
        .collection::<Agent>(Agent::COLLECTION)
        .count_documents(doc! { "connection_id": id })
        .await?;
    if in_use > 0 {
        return Err(AppError::Conflict(format!(
            "connection is used by {in_use} agent(s); move or delete them first"
        )));
    }
    connections(db).delete_one(doc! { "_id": id }).await?;
    Ok(())
}

/// How long the `POST /connections/:id/test` probe may take in total.
const TEST_BUDGET: Duration = Duration::from_secs(30);
/// One quick retry on 429/5xx; a connection test should feel snappy.
const TEST_SETTINGS: ProviderSettings = ProviderSettings {
    retry: RetryPolicy {
        max_attempts: 2,
        base_delay: Duration::from_millis(200),
        max_delay: Duration::from_secs(2),
    },
    first_byte_timeout: Duration::from_secs(20),
};
const TEST_MAX_TOKENS: u32 = 16;
/// Minimum gap between two live probes of the same connection. Each probe spends
/// tokens at the provider (and can hit its rate limit), so this is per connection
/// rather than per user/IP.
const TEST_COOLDOWN: Duration = Duration::from_secs(5);

/// Claims the per-connection test slot atomically. Missing → 404, someone else's →
/// 403; an already-claimed slot → 429 with the remaining seconds.
async fn reserve_test_slot(db: &Database, owner: ObjectId, id: ObjectId) -> AppResult<Connection> {
    let now = DateTime::now();
    let now_ms = now.timestamp_millis();
    // Held for the whole probe budget while it runs, so a slow provider cannot be
    // probed twice at once; `release_test_slot` shortens it to the cooldown after.
    let until = DateTime::from_millis(now_ms + (TEST_BUDGET + TEST_COOLDOWN).as_millis() as i64);
    let claimed = connections(db)
        .find_one_and_update(
            doc! {
                "_id": id,
                "owner_id": owner,
                "$or": [
                    { "test_lock_until": { "$exists": false } },
                    { "test_lock_until": { "$lte": now } },
                ],
            },
            doc! { "$set": { "test_lock_until": until } },
        )
        .return_document(ReturnDocument::Before)
        .await?;
    if let Some(conn) = claimed {
        return Ok(conn);
    }
    // Nothing was claimed: load_owned tells apart 404/403 from a live cooldown.
    let conn = load_owned(db, owner, id).await?;
    let remaining_ms = conn
        .test_lock_until
        .map(|lock| (lock.timestamp_millis() - now_ms).max(0))
        .unwrap_or(0);
    let seconds = ((remaining_ms + 999) / 1000).max(1) as u64;
    Err(AppError::RateLimited(seconds))
}

/// Probe finished (or timed out): keep the short cooldown, drop the in-flight hold.
async fn release_test_slot(db: &Database, id: ObjectId) {
    let now_ms = DateTime::now().timestamp_millis();
    let until = DateTime::from_millis(now_ms + TEST_COOLDOWN.as_millis() as i64);
    if let Err(err) = connections(db)
        .update_one(
            doc! { "_id": id },
            doc! { "$set": { "test_lock_until": until } },
        )
        .await
    {
        tracing::warn!(error = %err, connection = %id, "could not release connection test slot");
    }
}

/// Sends one tiny live prompt through the provider and reports whether it answered.
/// A provider that refuses (bad key, unknown model, ...) is a normal outcome here:
/// the probe ran, so the result is `Ok(ConnectionTestDto { ok: false, .. })`. Only a
/// missing/undecryptable connection is an error. The reply text and error message
/// come from the provider layer already scrubbed of the API key.
pub async fn test(
    db: &Database,
    encryption_key: &[u8; 32],
    owner: ObjectId,
    id: ObjectId,
    input: TestConnectionRequest,
) -> AppResult<ConnectionTestDto> {
    let conn = load_owned(db, owner, id).await?;
    let model = input
        .model
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .or_else(|| conn.default_model.clone())
        .filter(|m| !m.trim().is_empty())
        .ok_or_else(|| {
            AppError::validation(
                "this connection has no default model, so `model` is required to test it",
            )
        })?;

    let api_key = crypto::decrypt(encryption_key, &conn.api_key_enc).map_err(|e| {
        tracing::error!(error = %e, connection = %conn.id, "stored api key cannot be decrypted");
        AppError::Internal("stored api key cannot be decrypted".into())
    })?;
    let provider = providers::for_connection_with(&conn, api_key.clone(), TEST_SETTINGS)
        .map_err(|e| AppError::validation(e.to_string()))?;

    let request = ChatRequest {
        model: model.clone(),
        system: Some("You are a connection test. Reply with the single word: ok".into()),
        messages: vec![ChatMessage {
            role: Role::User,
            content: "ping".into(),
        }],
        temperature: Some(0.0),
        max_tokens: Some(TEST_MAX_TOKENS),
    };

    // Only a fully valid probe claims the slot: a missing model or an unreadable
    // key must not lock the connection for the next attempt.
    reserve_test_slot(db, owner, id).await?;

    let started = Instant::now();
    let outcome = tokio::time::timeout(TEST_BUDGET, probe(provider.as_ref(), request)).await;
    let latency_ms = started.elapsed().as_millis() as u64;
    release_test_slot(db, id).await;

    Ok(match outcome {
        Err(_) => ConnectionTestDto {
            ok: false,
            model,
            latency_ms,
            reply: None,
            error: Some(ConnectionTestError {
                code: "TIMEOUT".into(),
                message: format!(
                    "the provider did not finish within {}s",
                    TEST_BUDGET.as_secs()
                ),
            }),
        },
        Ok(Err(err)) => ConnectionTestDto {
            ok: false,
            model,
            latency_ms,
            reply: None,
            error: Some(ConnectionTestError {
                code: err.code().to_string(),
                message: providers::redact(&err.to_string(), &api_key),
            }),
        },
        Ok(Ok(reply)) => ConnectionTestDto {
            ok: true,
            model,
            latency_ms,
            reply: Some(reply),
            error: None,
        },
    })
}

/// Reads at most the first few deltas: enough to prove the provider answers, without
/// waiting for (or paying for) a full reply.
async fn probe(
    provider: &dyn providers::LlmProvider,
    request: ChatRequest,
) -> Result<String, providers::ProviderError> {
    let mut stream = provider.chat_stream(request).await?;
    let mut reply = String::new();
    while let Some(item) = stream.next().await {
        match item? {
            Delta::Text(text) => {
                reply.push_str(&text);
                if reply.chars().count() > 200 {
                    break;
                }
            }
            Delta::Done => break,
        }
    }
    let reply: String = reply.trim().chars().take(200).collect();
    Ok(reply)
}
