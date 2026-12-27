//! URL → handler wiring only.

use axum::{
    Router,
    routing::{any, delete, get, post},
};
use tower_http::services::{ServeDir, ServeFile};

use std::time::Duration;

use crate::{config::Config, error::AppError, handlers, middleware::rate_limit, state::AppState};

pub fn router(config: &Config) -> Router<AppState> {
    let limits = config.rate_limits;

    // Password guessing is the main threat here, so login/register get a strict limit.
    let auth_limited = rate_limit::limit(
        Router::new()
            .route("/register", post(handlers::auth::register))
            .route("/login", post(handlers::auth::login)),
        config.trust_proxy,
        limits.auth_burst,
        Duration::from_millis(limits.auth_every_ms),
    );
    let auth = auth_limited
        .route("/logout", post(handlers::auth::logout))
        .route("/me", get(handlers::auth::me));

    // Posting is what will trigger paid LLM calls in Phase 3, so cap it too.
    let post_message = rate_limit::limit(
        Router::new().route("/{id}/messages", post(handlers::messages::post)),
        config.trust_proxy,
        limits.messages_burst,
        Duration::from_millis(limits.messages_every_ms),
    );

    let connections = Router::new()
        .route(
            "/",
            post(handlers::connections::create).get(handlers::connections::list),
        )
        .route("/{id}", delete(handlers::connections::delete))
        .route("/{id}/test", post(handlers::connections::test));

    let agents = Router::new()
        .route(
            "/",
            post(handlers::agents::create).get(handlers::agents::list),
        )
        .route(
            "/{id}",
            get(handlers::agents::get)
                .patch(handlers::agents::update)
                .delete(handlers::agents::delete),
        );

    let groups = Router::new()
        .route(
            "/",
            post(handlers::groups::create).get(handlers::groups::list),
        )
        .route(
            "/{id}",
            get(handlers::groups::get).patch(handlers::groups::update),
        )
        .route("/{id}/members", post(handlers::groups::add_member))
        .route(
            "/{id}/members/{agent_id}",
            delete(handlers::groups::remove_member),
        )
        .route("/{id}/pause", post(handlers::groups::pause))
        .route("/{id}/resume", post(handlers::groups::resume))
        .route("/{id}/messages", get(handlers::messages::list))
        .route("/{id}/events", get(handlers::events::stream))
        .merge(post_message);

    let api = Router::new()
        .route("/health", get(handlers::health::health))
        .nest("/api/auth", auth)
        .nest("/api/connections", connections)
        .nest("/api/agents", agents)
        .nest("/api/groups", groups)
        // Unknown API paths stay JSON 404s; they must never fall through to the web app.
        .route(
            "/api/{*rest}",
            any(|| async { AppError::NotFound("route") }),
        );

    // Everything else is the web app. Unknown paths get index.html so client-side
    // routes like /groups/123 work on refresh.
    let index = config.web_dir.join("index.html");
    if index.exists() {
        api.fallback_service(ServeDir::new(&config.web_dir).fallback(ServeFile::new(index)))
    } else {
        api.fallback(|| async { AppError::NotFound("route") })
    }
}
