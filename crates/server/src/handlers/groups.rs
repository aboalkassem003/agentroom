use agentroom_shared::{
    AddMemberRequest, ApiList, ApiOk, CreateGroupRequest, GroupDto, GroupEvent, PageQuery,
    UpdateGroupRequest,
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

/// Tells SSE subscribers that a group's settings or membership changed.
fn publish(state: &AppState, group: &GroupDto) {
    if let Ok(id) = mongodb::bson::oid::ObjectId::parse_str(&group.id) {
        state.events.publish(
            id,
            GroupEvent::GroupUpdated {
                group: group.clone(),
            },
        );
    }
}

pub async fn create(
    State(state): State<AppState>,
    user: AuthUser,
    ValidJson(input): ValidJson<CreateGroupRequest>,
) -> AppResult<(StatusCode, Json<ApiOk<GroupDto>>)> {
    let group = services::groups::create(&state.db, user.id, input).await?;
    Ok((StatusCode::CREATED, Json(ApiOk::new(group))))
}

pub async fn list(
    State(state): State<AppState>,
    user: AuthUser,
    ValidQuery(q): ValidQuery<PageQuery>,
) -> AppResult<Json<ApiList<GroupDto>>> {
    let (items, meta) = services::groups::list(&state.db, user.id, q).await?;
    Ok(super::list(items, meta))
}

pub async fn get(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<ApiOk<GroupDto>>> {
    let group = services::groups::get(&state.db, user.id, ids::parse(&id, "id")?).await?;
    Ok(Json(ApiOk::new(group)))
}

pub async fn update(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    ValidJson(input): ValidJson<UpdateGroupRequest>,
) -> AppResult<Json<ApiOk<GroupDto>>> {
    let group = services::groups::update(&state.db, user.id, ids::parse(&id, "id")?, input).await?;
    publish(&state, &group);
    Ok(Json(ApiOk::new(group)))
}

pub async fn add_member(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    ValidJson(input): ValidJson<AddMemberRequest>,
) -> AppResult<(StatusCode, Json<ApiOk<GroupDto>>)> {
    let group = services::groups::add_member(
        &state.db,
        user.id,
        ids::parse(&id, "id")?,
        ids::parse(&input.agent_id, "agent_id")?,
    )
    .await?;
    publish(&state, &group);
    Ok((StatusCode::CREATED, Json(ApiOk::new(group))))
}

pub async fn remove_member(
    State(state): State<AppState>,
    user: AuthUser,
    Path((id, agent_id)): Path<(String, String)>,
) -> AppResult<StatusCode> {
    let group_id = ids::parse(&id, "id")?;
    services::groups::remove_member(
        &state.db,
        user.id,
        group_id,
        ids::parse(&agent_id, "agent_id")?,
    )
    .await?;
    // remove_member returns no body, so re-read the group for the event.
    let group = services::groups::get(&state.db, user.id, group_id).await?;
    publish(&state, &group);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn pause(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<ApiOk<GroupDto>>> {
    let group =
        services::groups::set_paused(&state.db, user.id, ids::parse(&id, "id")?, true).await?;
    publish(&state, &group);
    Ok(Json(ApiOk::new(group)))
}

pub async fn resume(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<ApiOk<GroupDto>>> {
    let group =
        services::groups::set_paused(&state.db, user.id, ids::parse(&id, "id")?, false).await?;
    publish(&state, &group);
    Ok(Json(ApiOk::new(group)))
}
