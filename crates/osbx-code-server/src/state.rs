//! Shared application state injected into Axum handlers and background tasks.

use std::sync::Arc;

use sqlx::PgPool;

use crate::brain::embedder::Embedder;
use crate::brain::falkor::FalkorClient;
use crate::brain::llm::LlmClient;
use crate::config::ServerConfig;
use crate::hub::{AgentHub, BrowserHub};

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<ServerConfig>,
    pub db: PgPool,
    pub falkor: FalkorClient,
    pub embedder: Arc<dyn Embedder>,
    pub llm: Arc<LlmClient>,
    pub agent_hub: Arc<AgentHub>,
    pub browser_hub: Arc<BrowserHub>,
}
