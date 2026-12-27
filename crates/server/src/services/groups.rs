use agentroom_shared::{
    CreateGroupRequest, DEFAULT_MAX_AGENT_TURNS, GroupDto, GroupMode, MAX_GROUP_MEMBERS, PageMeta,
    PageQuery, UpdateGroupRequest,
};
use futures::TryStreamExt;
use mongodb::{
    Collection, Database,
    bson::{DateTime, Document, doc, oid::ObjectId},
    options::ReturnDocument,
};

use crate::{
    error::{AppError, AppResult},
    ids,
    models::{enum_bson, group::Group},
    services::{agents, pagination},
};

pub fn groups(db: &Database) -> Collection<Group> {
    db.collection(Group::COLLECTION)
}

/// Loads a group and checks ownership: missing → 404, someone else's → 403.
pub async fn load_owned(db: &Database, owner: ObjectId, id: ObjectId) -> AppResult<Group> {
    let group = groups(db)
        .find_one(doc! { "_id": id })
        .await?
        .ok_or(AppError::NotFound("group"))?;
    if group.owner_id != owner {
        return Err(AppError::Forbidden);
    }
    Ok(group)
}

pub async fn create(
    db: &Database,
    owner: ObjectId,
    input: CreateGroupRequest,
) -> AppResult<GroupDto> {
    if input.mode == GroupMode::LeadReview {
        // A new group has no members yet, so it cannot have a lead.
        return Err(AppError::Unprocessable(
            "create the group in mention_only mode, add agents, then switch to lead_review".into(),
        ));
    }
    let group = Group {
        id: ObjectId::new(),
        owner_id: owner,
        name: input.name.trim().to_string(),
        mode: input.mode,
        lead_agent_id: None,
        max_agent_turns: input.max_agent_turns.unwrap_or(DEFAULT_MAX_AGENT_TURNS),
        agent_turns_since_human: 0,
        paused: false,
        last_seq: 0,
        members: Vec::new(),
        created_at: DateTime::now(),
    };
    groups(db).insert_one(&group).await?;
    Ok(group.to_dto())
}

pub async fn list(
    db: &Database,
    owner: ObjectId,
    q: PageQuery,
) -> AppResult<(Vec<GroupDto>, PageMeta)> {
    let filter = doc! { "owner_id": owner };
    let total = groups(db).count_documents(filter.clone()).await?;
    let items: Vec<Group> = groups(db)
        .find(filter)
        .sort(doc! { "created_at": -1 })
        .skip(pagination::skip(&q))
        .limit(q.limit as i64)
        .await?
        .try_collect()
        .await?;
    Ok((
        items.iter().map(Group::to_dto).collect(),
        pagination::meta(&q, total),
    ))
}

pub async fn get(db: &Database, owner: ObjectId, id: ObjectId) -> AppResult<GroupDto> {
    Ok(load_owned(db, owner, id).await?.to_dto())
}

pub async fn update(
    db: &Database,
    owner: ObjectId,
    id: ObjectId,
    input: UpdateGroupRequest,
) -> AppResult<GroupDto> {
    let current = load_owned(db, owner, id).await?;

    let lead = match &input.lead_agent_id {
        Some(raw) => Some(ids::parse(raw, "lead_agent_id")?),
        None => current.lead_agent_id,
    };
    let mode = input.mode.unwrap_or(current.mode);

    if let Some(lead_id) = lead
        && input.lead_agent_id.is_some()
        && !current.members.contains(&lead_id)
    {
        return Err(AppError::Unprocessable(
            "the lead must be a member of the group".into(),
        ));
    }
    if mode == GroupMode::LeadReview && lead.is_none() {
        return Err(AppError::Unprocessable(
            "lead_review mode needs a lead_agent_id".into(),
        ));
    }

    let mut set = Document::new();
    if let Some(name) = input.name {
        set.insert("name", name.trim());
    }
    if input.mode.is_some() {
        set.insert("mode", enum_bson(mode));
    }
    if let Some(lead_id) = input.lead_agent_id.as_ref().and(lead) {
        set.insert("lead_agent_id", lead_id);
    }
    if let Some(max) = input.max_agent_turns {
        set.insert("max_agent_turns", max as i64);
    }
    if set.is_empty() {
        return Ok(current.to_dto());
    }

    let updated = groups(db)
        .find_one_and_update(doc! { "_id": id }, doc! { "$set": set })
        .return_document(ReturnDocument::After)
        .await?
        .ok_or(AppError::NotFound("group"))?;
    Ok(updated.to_dto())
}

pub async fn add_member(
    db: &Database,
    owner: ObjectId,
    group_id: ObjectId,
    agent_id: ObjectId,
) -> AppResult<GroupDto> {
    load_owned(db, owner, group_id).await?;
    // Users can only add their own agents (and therefore their own API keys).
    agents::load_owned(db, owner, agent_id).await?;

    // One conditional update: not already a member and still under the limit.
    // Checking first and pushing second would let two parallel requests both pass.
    let full_key = format!("members.{}", MAX_GROUP_MEMBERS - 1);
    let updated = groups(db)
        .find_one_and_update(
            doc! { "_id": group_id, "members": { "$ne": agent_id }, full_key: { "$exists": false } },
            doc! { "$push": { "members": agent_id } },
        )
        .return_document(ReturnDocument::After)
        .await?;

    match updated {
        Some(group) => Ok(group.to_dto()),
        None => {
            let group = load_owned(db, owner, group_id).await?;
            if group.members.contains(&agent_id) {
                Err(AppError::Conflict("agent is already a member".into()))
            } else {
                Err(AppError::Unprocessable(format!(
                    "a group can have at most {MAX_GROUP_MEMBERS} agents"
                )))
            }
        }
    }
}

pub async fn remove_member(
    db: &Database,
    owner: ObjectId,
    group_id: ObjectId,
    agent_id: ObjectId,
) -> AppResult<()> {
    let group = load_owned(db, owner, group_id).await?;
    if !group.members.contains(&agent_id) {
        return Err(AppError::NotFound("member"));
    }
    if group.mode == GroupMode::LeadReview && group.lead_agent_id == Some(agent_id) {
        return Err(AppError::Unprocessable(
            "this agent is the lead; pick another lead or switch to mention_only first".into(),
        ));
    }
    let mut update = doc! { "$pull": { "members": agent_id } };
    if group.lead_agent_id == Some(agent_id) {
        update.insert("$set", doc! { "lead_agent_id": null });
    }
    groups(db)
        .update_one(doc! { "_id": group_id }, update)
        .await?;
    Ok(())
}

pub async fn set_paused(
    db: &Database,
    owner: ObjectId,
    id: ObjectId,
    paused: bool,
) -> AppResult<GroupDto> {
    load_owned(db, owner, id).await?;
    let updated = groups(db)
        .find_one_and_update(doc! { "_id": id }, doc! { "$set": { "paused": paused } })
        .return_document(ReturnDocument::After)
        .await?
        .ok_or(AppError::NotFound("group"))?;
    Ok(updated.to_dto())
}
