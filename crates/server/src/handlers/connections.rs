use agentroom_shared::{
    ApiList, ApiOk, ConnectionDto, ConnectionTestDto, CreateConnectionRequest, PageQuery,
    TestConnectionRequest,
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
    ValidJson(input): ValidJson<CreateConnectionRequest>,
) -> AppResult<(StatusCode, Json<ApiOk<ConnectionDto>>)> {
    let conn = services::connections::create(
        &state.db,
        state.config.encryption_key.expose(),
        user.id,
        input,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(ApiOk::new(conn))))
}

pub async fn list(
    State(state): State<AppState>,
    user: AuthUser,
    ValidQuery(q): ValidQuery<PageQuery>,
) -> AppResult<Json<ApiList<ConnectionDto>>> {
    let (items, meta) = services::connections::list(&state.db, user.id, q).await?;
    Ok(super::list(items, meta))
}

/// `POST /api/connections/{id}/test`: live probe against the provider.
pub async fn test(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    ValidJson(input): ValidJson<TestConnectionRequest>,
) -> AppResult<Json<ApiOk<ConnectionTestDto>>> {
    let result = services::connections::test(
        &state.db,
        state.config.encryption_key.expose(),
        user.id,
        ids::parse(&id, "id")?,
        input,
    )
    .await?;
    Ok(Json(ApiOk::new(result)))
}

pub async fn delete(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    services::connections::delete(&state.db, user.id, ids::parse(&id, "id")?).await?;
    Ok(StatusCode::NO_CONTENT)
}
