use agentroom_shared::{AuthorKind, MessageDto, MessageStatus, MessagesQuery, PostMessageRequest};
use futures::TryStreamExt;
use mongodb::{
    Collection, Database,
    bson::{DateTime, doc, oid::ObjectId},
    options::ReturnDocument,
};

use crate::{
    db::is_duplicate_key,
    error::{AppError, AppResult},
    models::{agent::Agent, enum_bson, group::Group, message::Message},
    services::groups,
};

fn messages(db: &Database) -> Collection<Message> {
    db.collection(Message::COLLECTION)
}

/// Outcome of a post: `created` is false when an `op_key` replay returned an earlier message.
pub struct Posted {
    pub message: MessageDto,
    pub created: bool,
}

/// Lowercased names after `@`. An `@` counts only at the start or after a non-name
/// character, so `bob@example.com` is not a mention of `example`.
pub fn parse_mentions(content: &str) -> Vec<String> {
    let is_name_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let chars: Vec<char> = content.chars().collect();
    let mut names = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let starts_mention = chars[i] == '@' && (i == 0 || !is_name_char(chars[i - 1]));
        if starts_mention {
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && is_name_char(chars[end]) {
                end += 1;
            }
            if end > start && end - start <= 32 {
                let name: String = chars[start..end].iter().collect::<String>().to_lowercase();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            i = end.max(i + 1);
        } else {
            i += 1;
        }
    }
    names
}

async fn find_by_op_key(
    db: &Database,
    group_id: ObjectId,
    author_id: ObjectId,
    op_key: &str,
) -> AppResult<Option<Message>> {
    Ok(messages(db)
        .find_one(doc! { "group_id": group_id, "author_id": author_id, "op_key": op_key })
        .await?)
}

/// A message from the group's owner. Resets the agent turn counter (a human spoke).
pub async fn post_user_message(
    db: &Database,
    owner: ObjectId,
    group_id: ObjectId,
    input: PostMessageRequest,
) -> AppResult<Posted> {
    let group = groups::load_owned(db, owner, group_id).await?;

    // Fast path for a retry: the message already exists, return it unchanged.
    if let Some(key) = &input.op_key
        && let Some(existing) = find_by_op_key(db, group_id, owner, key).await?
    {
        return Ok(Posted {
            message: existing.to_dto(),
            created: false,
        });
    }

    // Mentions resolve only to agents that are members of this group.
    let names = parse_mentions(&input.content);
    let mentions: Vec<ObjectId> = if names.is_empty() || group.members.is_empty() {
        Vec::new()
    } else {
        db.collection::<Agent>(Agent::COLLECTION)
            .find(doc! { "_id": { "$in": &group.members }, "name_key": { "$in": &names } })
            .await?
            .try_collect::<Vec<Agent>>()
            .await?
            .into_iter()
            .map(|a| a.id)
            .collect()
    };

    // Atomic counter: Mongo applies `$inc` on one document as a single operation, so
    // parallel posts each get a different seq. Read-then-write would hand out duplicates.
    let group = groups::groups(db)
        .find_one_and_update(
            doc! { "_id": group_id },
            doc! { "$inc": { "last_seq": 1_i64 }, "$set": { "agent_turns_since_human": 0_i64 } },
        )
        .return_document(ReturnDocument::After)
        .await?
        .ok_or(AppError::NotFound("group"))?;

    let message = Message {
        id: ObjectId::new(),
        group_id,
        seq: group.last_seq,
        author_kind: AuthorKind::User,
        author_id: owner,
        content: input.content,
        mentions,
        reply_to_seq: None,
        status: MessageStatus::Done,
        error: None,
        op_key: input.op_key.clone(),
        created_at: DateTime::now(),
    };

    match messages(db).insert_one(&message).await {
        Ok(_) => Ok(Posted {
            message: message.to_dto(),
            created: true,
        }),
        // Two retries raced past the fast path; the unique index kept one. Return it.
        // The seq this request reserved stays unused: gaps are fine, order is what matters.
        Err(e) if is_duplicate_key(&e) && input.op_key.is_some() => {
            let key = input.op_key.as_deref().unwrap_or_default();
            let existing = find_by_op_key(db, group_id, owner, key)
                .await?
                .ok_or_else(|| AppError::Internal("op_key conflict without a message".into()))?;
            Ok(Posted {
                message: existing.to_dto(),
                created: false,
            })
        }
        Err(e) => Err(e.into()),
    }
}

pub async fn list(
    db: &Database,
    owner: ObjectId,
    group_id: ObjectId,
    q: MessagesQuery,
) -> AppResult<Vec<MessageDto>> {
    groups::load_owned(db, owner, group_id).await?;
    let items: Vec<Message> = messages(db)
        .find(doc! { "group_id": group_id, "seq": { "$gt": q.after_seq } })
        .sort(doc! { "seq": 1 })
        .limit(q.limit as i64)
        .await?
        .try_collect()
        .await?;
    Ok(items.iter().map(Message::to_dto).collect())
}

// ---------------------------------------------------------------------------
// Agent turns (used by the orchestrator)
// ---------------------------------------------------------------------------

/// Resolves lowercased `@names` in `content` to agent ids among `members`, in the
/// order the names appear in the text.
pub async fn resolve_mentions(
    db: &Database,
    members: &[ObjectId],
    content: &str,
) -> AppResult<Vec<ObjectId>> {
    let names = parse_mentions(content);
    if names.is_empty() || members.is_empty() {
        return Ok(Vec::new());
    }
    let agents: Vec<Agent> = db
        .collection::<Agent>(Agent::COLLECTION)
        .find(doc! { "_id": { "$in": members }, "name_key": { "$in": &names } })
        .await?
        .try_collect()
        .await?;
    let mut out = Vec::new();
    for name in &names {
        for agent in &agents {
            if &agent.name_key == name && !out.contains(&agent.id) {
                out.push(agent.id);
            }
        }
    }
    Ok(out)
}

/// Why a turn reservation was refused, from the group's stored counters. The
/// orchestrator maps `GroupPaused`/`TurnLimitReached` to `409 GROUP_PAUSED` /
/// `409 TURN_LIMIT_REACHED`.
pub fn turn_refusal(group: &Group) -> AppError {
    if group.paused {
        AppError::GroupPaused
    } else if group.agent_turns_since_human >= group.max_agent_turns {
        AppError::TurnLimitReached
    } else {
        AppError::Conflict("the agent turn could not be reserved".into())
    }
}

/// Starts an agent reply. In ONE atomic update it checks that the group is not
/// paused and still has turns left, then increments the turn counter and `last_seq`
/// together; the new `streaming` message takes that seq. If the check fails nothing
/// is written and `turn_refusal` says why.
///
/// `op_key` makes it idempotent: a second call for the same (agent, op_key) returns
/// the existing row with `created: false` and reserves nothing.
pub async fn start_agent_message(
    db: &Database,
    group_id: ObjectId,
    agent_id: ObjectId,
    reply_to_seq: i64,
    op_key: &str,
) -> AppResult<Posted> {
    if let Some(existing) = find_by_op_key(db, group_id, agent_id, op_key).await? {
        return Ok(Posted {
            message: existing.to_dto(),
            created: false,
        });
    }

    // `$expr` lets the filter compare two fields of the same document, and
    // findAndModify applies filter + update atomically on one document.
    let reserved = groups::groups(db)
        .find_one_and_update(
            doc! {
                "_id": group_id,
                "$expr": { "$and": [
                    { "$ne": ["$paused", true] },
                    { "$lt": ["$agent_turns_since_human", "$max_agent_turns"] },
                ] },
            },
            doc! { "$inc": { "agent_turns_since_human": 1_i64, "last_seq": 1_i64 } },
        )
        .return_document(ReturnDocument::After)
        .await?;
    let Some(group) = reserved else {
        // Nothing was written; the current document explains the refusal.
        let group = groups::groups(db)
            .find_one(doc! { "_id": group_id })
            .await?
            .ok_or(AppError::NotFound("group"))?;
        return Err(turn_refusal(&group));
    };

    let message = Message {
        id: ObjectId::new(),
        group_id,
        seq: group.last_seq,
        author_kind: AuthorKind::Agent,
        author_id: agent_id,
        content: String::new(),
        mentions: Vec::new(),
        reply_to_seq: Some(reply_to_seq),
        status: MessageStatus::Streaming,
        error: None,
        op_key: Some(op_key.to_string()),
        created_at: DateTime::now(),
    };
    match messages(db).insert_one(&message).await {
        Ok(_) => Ok(Posted {
            message: message.to_dto(),
            created: true,
        }),
        // Replayed after a crash between reserving and finishing: the unique
        // (group, author, op_key) index kept the first row. The reserved seq stays
        // unused, which is fine (gaps do not break ordering).
        Err(e) if is_duplicate_key(&e) => {
            let existing = find_by_op_key(db, group_id, agent_id, op_key)
                .await?
                .ok_or_else(|| {
                    AppError::Internal("agent op_key conflict without a message".into())
                })?;
            Ok(Posted {
                message: existing.to_dto(),
                created: false,
            })
        }
        Err(e) => Err(e.into()),
    }
}

/// Saves partial text of a reply that is still streaming. Never touches a finished row.
pub async fn flush_agent_content(
    db: &Database,
    message_id: ObjectId,
    content: &str,
) -> AppResult<()> {
    messages(db)
        .update_one(
            doc! { "_id": message_id, "status": enum_bson(MessageStatus::Streaming) },
            doc! { "$set": { "content": content } },
        )
        .await?;
    Ok(())
}

/// Stores the final text and status (`done`, or `error` with the reason) of an agent
/// reply and returns the message as stored.
pub async fn finish_agent_message(
    db: &Database,
    group_id: ObjectId,
    message_id: ObjectId,
    content: &str,
    status: MessageStatus,
    error: Option<&str>,
) -> AppResult<MessageDto> {
    let mut set = doc! { "content": content, "status": enum_bson(status) };
    if let Some(reason) = error {
        set.insert("error", reason);
    }
    let updated = messages(db)
        .find_one_and_update(
            doc! { "_id": message_id, "group_id": group_id },
            doc! { "$set": set },
        )
        .return_document(ReturnDocument::After)
        .await?
        .ok_or_else(|| AppError::Internal("agent message vanished before it finished".into()))?;
    Ok(updated.to_dto())
}

/// The last `limit` messages strictly before `before_seq`, oldest first. This is
/// the context an agent sees when it starts replying at `before_seq`.
pub async fn history_before(
    db: &Database,
    group_id: ObjectId,
    before_seq: i64,
    limit: i64,
) -> AppResult<Vec<Message>> {
    let mut items: Vec<Message> = messages(db)
        .find(doc! { "group_id": group_id, "seq": { "$lt": before_seq } })
        .sort(doc! { "seq": -1 })
        .limit(limit)
        .await?
        .try_collect()
        .await?;
    items.reverse();
    Ok(items)
}

/// Messages with `seq >= from_seq`, oldest first. Used by the SSE endpoint to replay
/// what a reconnecting client missed.
pub async fn list_from_seq(
    db: &Database,
    group_id: ObjectId,
    from_seq: i64,
    limit: i64,
) -> AppResult<Vec<MessageDto>> {
    let items: Vec<Message> = messages(db)
        .find(doc! { "group_id": group_id, "seq": { "$gte": from_seq } })
        .sort(doc! { "seq": 1 })
        .limit(limit)
        .await?
        .try_collect()
        .await?;
    Ok(items.iter().map(Message::to_dto).collect())
}

#[cfg(test)]
mod tests {
    use super::parse_mentions;

    #[test]
    fn finds_mentions_case_insensitively_without_duplicates() {
        assert_eq!(
            parse_mentions("@Coder please, then @reviewer. Thanks @coder!"),
            vec!["coder", "reviewer"]
        );
    }

    #[test]
    fn ignores_emails_and_bare_at_signs() {
        assert!(parse_mentions("mail bob@example.com or @ alone").is_empty());
    }

    #[test]
    fn mention_at_start_and_after_punctuation() {
        assert_eq!(parse_mentions("@lead(@qa_bot)"), vec!["lead", "qa_bot"]);
    }
}
