use agentroom_shared::{
    AgentDto, ApiList, ApiOk, CreateAgentRequest, PageQuery, UpdateAgentRequest,
};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};

use crate::{
    error::AppResult,
    ids,
    middleware::{
        auth::AuthUser,
        json::{ValidJson, ValidQuery},
    },
    services,
    state::AppState,
};

pub async fn create(
    State(state): State<AppState>,
    user: AuthUser,
    ValidJson(input): ValidJson<CreateAgentRequest>,
) -> AppResult<(StatusCode, Json<ApiOk<AgentDto>>)> {
    let agent = services::agents::create(&state.db, user.id, input).await?;
    Ok((StatusCode::CREATED, Json(ApiOk::new(agent))))
}

pub async fn list(
    State(state): State<AppState>,
    user: AuthUser,
    ValidQuery(q): ValidQuery<PageQuery>,
) -> AppResult<Json<ApiList<AgentDto>>> {
    let (items, meta) = services::agents::list(&state.db, user.id, q).await?;
    Ok(super::list(items, meta))
}

pub async fn get(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<ApiOk<AgentDto>>> {
    let agent = services::agents::get(&state.db, user.id, ids::parse(&id, "id")?).await?;
    Ok(Json(ApiOk::new(agent)))
}

pub async fn update(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    ValidJson(input): ValidJson<UpdateAgentRequest>,
) -> AppResult<Json<ApiOk<AgentDto>>> {
    let agent = services::agents::update(&state.db, user.id, ids::parse(&id, "id")?, input).await?;
    Ok(Json(ApiOk::new(agent)))
}

pub async fn delete(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    services::agents::delete(&state.db, user.id, ids::parse(&id, "id")?).await?;
    Ok(StatusCode::NO_CONTENT)
}
