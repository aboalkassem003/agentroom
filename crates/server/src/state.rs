use std::sync::Arc;

use mongodb::Database;

use crate::{config::Config, services::events::EventBus};

/// Shared by every request. Cheap to clone: every field is a reference-counted handle.
#[derive(Clone)]
pub struct AppState {
    pub db: Database,
    pub config: Arc<Config>,
    /// Fan-out of group events to SSE subscribers (see `handlers::events`).
    pub events: EventBus,
}
