use agentroom_shared::{
    AgentDto, CreateAgentRequest, GroupMode, PageMeta, PageQuery, UpdateAgentRequest,
};
use futures::TryStreamExt;
use mongodb::{
    Collection, Database,
    bson::{DateTime, Document, doc, oid::ObjectId},
};

use crate::{
    db::is_duplicate_key,
    error::{AppError, AppResult},
    ids,
    models::{agent::Agent, enum_bson, group::Group},
    services::{connections, pagination},
};

fn agents(db: &Database) -> Collection<Agent> {
    db.collection(Agent::COLLECTION)
}

fn name_taken() -> AppError {
    AppError::Conflict("you already have an agent with this name".into())
}

pub async fn load_owned(db: &Database, owner: ObjectId, id: ObjectId) -> AppResult<Agent> {
    let agent = agents(db)
        .find_one(doc! { "_id": id })
        .await?
        .ok_or(AppError::NotFound("agent"))?;
    if agent.owner_id != owner {
        return Err(AppError::Forbidden);
    }
    Ok(agent)
}

pub async fn create(
    db: &Database,
    owner: ObjectId,
    input: CreateAgentRequest,
) -> AppResult<AgentDto> {
    let connection_id = ids::parse(&input.connection_id, "connection_id")?;
    // The agent may only use one of the caller's own connections (their API keys).
    connections::load_owned(db, owner, connection_id).await?;

    let agent = Agent {
        id: ObjectId::new(),
        owner_id: owner,
        connection_id,
        name_key: input.name.to_lowercase(),
        name: input.name,
        role: input.role,
        model: input.model.trim().to_string(),
        system_prompt: input.system_prompt,
        temperature: input.temperature,
        created_at: DateTime::now(),
    };
    match agents(db).insert_one(&agent).await {
        Ok(_) => Ok(agent.to_dto()),
        Err(e) if is_duplicate_key(&e) => Err(name_taken()),
        Err(e) => Err(e.into()),
    }
}

pub async fn list(
    db: &Database,
    owner: ObjectId,
    q: PageQuery,
) -> AppResult<(Vec<AgentDto>, PageMeta)> {
    let filter = doc! { "owner_id": owner };
    let total = agents(db).count_documents(filter.clone()).await?;
    let items: Vec<Agent> = agents(db)
        .find(filter)
        .sort(doc! { "created_at": -1 })
        .skip(pagination::skip(&q))
        .limit(q.limit as i64)
        .await?
        .try_collect()
        .await?;
    Ok((
        items.iter().map(Agent::to_dto).collect(),
        pagination::meta(&q, total),
    ))
}

pub async fn get(db: &Database, owner: ObjectId, id: ObjectId) -> AppResult<AgentDto> {
    Ok(load_owned(db, owner, id).await?.to_dto())
}

pub async fn update(
    db: &Database,
    owner: ObjectId,
    id: ObjectId,
    input: UpdateAgentRequest,
) -> AppResult<AgentDto> {
    load_owned(db, owner, id).await?;

    let mut set = Document::new();
    if let Some(raw) = &input.connection_id {
        let connection_id = ids::parse(raw, "connection_id")?;
        connections::load_owned(db, owner, connection_id).await?;
        set.insert("connection_id", connection_id);
    }
    if let Some(name) = input.name {
        set.insert("name_key", name.to_lowercase());
        set.insert("name", name);
    }
    if let Some(role) = input.role {
        set.insert("role", enum_bson(role));
    }
    if let Some(model) = input.model {
        set.insert("model", model.trim());
    }
    if let Some(prompt) = input.system_prompt {
        set.insert("system_prompt", prompt);
    }
    if let Some(t) = input.temperature {
        set.insert("temperature", t as f64);
    }

    if !set.is_empty() {
        match agents(db)
            .update_one(doc! { "_id": id }, doc! { "$set": set })
            .await
        {
            Ok(_) => {}
            Err(e) if is_duplicate_key(&e) => return Err(name_taken()),
            Err(e) => return Err(e.into()),
        }
    }
    get(db, owner, id).await
}

pub async fn delete(db: &Database, owner: ObjectId, id: ObjectId) -> AppResult<()> {
    load_owned(db, owner, id).await?;
    let groups = db.collection::<Group>(Group::COLLECTION);

    let leads = groups
        .count_documents(doc! { "lead_agent_id": id, "mode": enum_bson(GroupMode::LeadReview) })
        .await?;
    if leads > 0 {
        return Err(AppError::Conflict(
            "agent is the lead of a lead_review group; pick another lead first".into(),
        ));
    }

    groups
        .update_many(doc! { "members": id }, doc! { "$pull": { "members": id } })
        .await?;
    groups
        .update_many(
            doc! { "lead_agent_id": id },
            doc! { "$set": { "lead_agent_id": null } },
        )
        .await?;
    agents(db).delete_one(doc! { "_id": id }).await?;
    Ok(())
}
