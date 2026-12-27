use std::{net::SocketAddr, process::ExitCode, sync::Arc};

use agentroom_server::{
    app::build_app, config::Config, db, services::events::EventBus, state::AppState,
};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    // A missing .env is fine (production sets real env vars).
    let _ = dotenvy::dotenv();

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,agentroom_server=debug")),
        )
        .init();

    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("config error: {e}");
            return ExitCode::FAILURE;
        }
    };

    let db = match db::connect(&config.mongodb_uri, &config.mongodb_db).await {
        Ok(db) => db,
        Err(e) => {
            tracing::error!("cannot connect to MongoDB: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = db::ensure_indexes(&db).await {
        tracing::error!("cannot create indexes: {e}");
        return ExitCode::FAILURE;
    }

    let addr = config.bind_addr;
    if !config.agents_enabled {
        tracing::warn!("AGENTS_ENABLED=false: agents will not reply to messages");
    }
    let app = build_app(AppState {
        db,
        config: Arc::new(config),
        events: EventBus::new(),
    });

    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("cannot bind {addr}: {e}");
            return ExitCode::FAILURE;
        }
    };
    tracing::info!("listening on http://{addr}");

    // Connect info gives handlers and the rate limiter the client's TCP address.
    if let Err(e) = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    {
        tracing::error!("server error: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
