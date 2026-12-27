pub mod agents;
pub mod auth;
pub mod connections;
pub mod events;
pub mod groups;
pub mod health;
pub mod messages;

use agentroom_shared::{ApiList, PageMeta};
use axum::Json;

pub(crate) fn list<T>(data: Vec<T>, meta: PageMeta) -> Json<ApiList<T>> {
    Json(ApiList {
        success: true,
        data,
        meta,
    })
}
