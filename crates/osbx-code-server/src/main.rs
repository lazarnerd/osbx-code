//! `osbx-code-server` — Axum host control plane, sandbox WS hub, Project Brains engine,
//! and Gortex integration proxy.

use std::sync::Arc;
use std::time::Duration;

use sqlx::postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;

use osbx_code_server::brain::embedder::create_embedder;
use osbx_code_server::brain::falkor::FalkorClient;
use osbx_code_server::brain::llm::LlmClient;
use osbx_code_server::build_router;
use osbx_code_server::config::ServerConfig;
use osbx_code_server::hub::{AgentHub, BrowserHub};
use osbx_code_server::state::AppState;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,osbx_code_server=info")),
        )
        .init();

    let config = Arc::new(ServerConfig::from_env()?);

    tracing::info!(
        bind = %config.bind_addr,
        auth_mode = ?config.auth_mode,
        web_dist = %config.web_dist_dir.display(),
        "starting osbx-code-server"
    );

    // Connect to PostgreSQL and apply embedded SQL migrations at startup.
    let db = PgPoolOptions::new()
        .max_connections(20)
        .acquire_timeout(Duration::from_secs(10))
        .connect(&config.database_url)
        .await?;

    MIGRATOR.run(&db).await?;
    tracing::info!("PostgreSQL migrations applied successfully");

    // Connect to FalkorDB (resilient: logs warning if temporarily unavailable).
    let falkor = FalkorClient::connect(&config.falkordb_url).await;

    // Initialize local 384-dim embedder (FastEmbed with automatic deterministic offline fallback).
    let embedder = create_embedder(
        &config.embedder_mode,
        &config.embedding_model,
        config.fastembed_cache_dir.clone(),
    );

    let llm = Arc::new(LlmClient::new(config.default_llm.clone()));
    let agent_hub = Arc::new(AgentHub::new());
    let browser_hub = Arc::new(BrowserHub::new());

    let state = AppState {
        config: Arc::clone(&config),
        db,
        falkor,
        embedder,
        llm,
        agent_hub,
        browser_hub,
    };

    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(config.bind_addr).await?;
    tracing::info!(addr = %listener.local_addr()?, "osbx-code-server listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received, draining connections");
}
