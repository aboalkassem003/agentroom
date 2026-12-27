use agentroom_shared::{ApiOk, GroupEvent, MessageDto, MessagesQuery, PostMessageRequest};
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

/// 201 for a new message; 200 when an `op_key` retry returns the existing one.
pub async fn post(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    ValidJson(input): ValidJson<PostMessageRequest>,
) -> AppResult<(StatusCode, Json<ApiOk<MessageDto>>)> {
    let group_id = ids::parse(&id, "id")?;
    let posted = services::messages::post_user_message(&state.db, user.id, group_id, input).await?;
    let status = if posted.created {
        // A replayed op_key (200) is the same message: no new event and no new agent turns.
        state.events.publish(
            group_id,
            GroupEvent::MessageCreated {
                message: posted.message.clone(),
            },
        );
        services::orchestrator::spawn_for_message(state.clone(), group_id, posted.message.clone());
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(ApiOk::new(posted.message))))
}

pub async fn list(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    ValidQuery(q): ValidQuery<MessagesQuery>,
) -> AppResult<Json<ApiOk<Vec<MessageDto>>>> {
    let items = services::messages::list(&state.db, user.id, ids::parse(&id, "id")?, q).await?;
    Ok(Json(ApiOk::new(items)))
}
