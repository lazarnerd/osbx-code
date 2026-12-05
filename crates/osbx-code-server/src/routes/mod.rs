//! Top-level Axum router combining `/api/v1/*`, `/healthz`, and SPA static serving.

pub mod brains;
pub mod events;
pub mod gortex;
pub mod projects;
pub mod sandboxes;
pub mod threads;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value as JsonValue, json};
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::auth::AuthPrincipal;
use crate::state::AppState;

/// Assemble the complete Axum router with API endpoints, health check, CORS, tracing,
/// and static SPA serving (`web/dist` with `index.html` fallback).
pub fn build_router(state: AppState) -> Router {
    let api_v1 = Router::new()
        .route("/health", get(healthz))
        .route("/me", get(get_me))
        .merge(projects::router())
        .merge(sandboxes::router())
        .merge(threads::router())
        .merge(gortex::router())
        .merge(brains::router())
        .merge(events::router());

    let web_dist = state.config.web_dist_dir.clone();
    let index_html = web_dist.join("index.html");
    let static_service = ServeDir::new(&web_dist).not_found_service(ServeFile::new(index_html));

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
        .route("/healthz", get(healthz))
        .nest("/api/v1", api_v1)
        .fallback_service(static_service)
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn healthz(State(state): State<AppState>) -> (StatusCode, Json<JsonValue>) {
    let pg_ok = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.db)
        .await
        .is_ok();
    let falkor_ok = state.falkor.ping().await;

    let status = if pg_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };

    (
        status,
        Json(json!({
            "status": if pg_ok { "ok" } else { "degraded" },
            "version": env!("CARGO_PKG_VERSION"),
            "postgres": pg_ok,
            "falkordb": falkor_ok,
            "embedder": state.embedder.model_name(),
            "embedding_dim": state.embedder.dim(),
        })),
    )
}

async fn get_me(
    State(state): State<AppState>,
    AuthPrincipal(principal): AuthPrincipal,
) -> Json<JsonValue> {
    Json(json!({
        "principal": principal,
        "auth_mode": state.config.auth_mode,
    }))
}
