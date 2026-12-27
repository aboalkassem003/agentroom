use agentroom_shared::ApiOk;
use axum::{Json, extract::State};
use mongodb::bson::doc;
use serde_json::{Value, json};

use crate::{error::AppResult, state::AppState};

pub async fn health(State(state): State<AppState>) -> AppResult<Json<ApiOk<Value>>> {
    state.db.run_command(doc! { "ping": 1 }).await?;
    Ok(Json(ApiOk::new(json!({ "status": "ok" }))))
}
