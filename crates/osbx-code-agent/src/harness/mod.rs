pub mod agy;
pub mod claude;
pub mod discovery;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, anyhow};
use async_trait::async_trait;
use osbx_code_proto::{EffortLevel, HarnessCapabilities, PermissionMode, TurnEvent};
use tokio::sync::{RwLock, mpsc};
use url::Url;
use uuid::Uuid;

use crate::config::DEFAULT_PROXY_URL;

#[derive(Debug, Clone)]
pub struct HarnessProbeResult {
    pub version: Option<String>,
    pub capabilities: HarnessCapabilities,
}

#[derive(Debug, Clone)]
pub struct TurnContext {
    pub thread_id: Uuid,
    pub turn_id: Uuid,
    pub prompt: String,
    pub binary_path: PathBuf,
    pub model: Option<String>,
    pub effort: Option<EffortLevel>,
    pub permission_mode: PermissionMode,
    pub osbx_account_slot: Option<String>,
    pub proxy_url: Option<String>,
    pub cwd: PathBuf,
    pub native_session_id: Option<String>,
    pub system_prompt_append: Option<String>,
    pub env: BTreeMap<String, String>,
    pub mcp_bridge_url: String,
}

#[derive(Debug, Clone)]
pub struct PromptAnswer {
    pub request_id: String,
    pub approved: Option<bool>,
    pub answer: Option<String>,
    pub selected_options: Vec<String>,
    pub payload: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
pub enum TurnControl {
    Steer(String),
    Interrupt,
    AnswerPrompt(PromptAnswer),
}

#[derive(Debug, Clone)]
pub struct ActiveTurnHandle {
    control_tx: mpsc::Sender<TurnControl>,
}

impl ActiveTurnHandle {
    pub fn new(control_tx: mpsc::Sender<TurnControl>) -> Self {
        Self { control_tx }
    }

    pub async fn steer(&self, message: String) -> Result<()> {
        self.control_tx
            .send(TurnControl::Steer(message))
            .await
            .map_err(|_| anyhow!("active turn control channel closed"))
    }

    pub async fn interrupt(&self) -> Result<()> {
        self.control_tx
            .send(TurnControl::Interrupt)
            .await
            .map_err(|_| anyhow!("active turn control channel closed"))
    }

    pub async fn answer_prompt(&self, answer: PromptAnswer) -> Result<()> {
        self.control_tx
            .send(TurnControl::AnswerPrompt(answer))
            .await
            .map_err(|_| anyhow!("active turn control channel closed"))
    }
}

#[async_trait]
pub trait HarnessAdapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn protocol(&self) -> &'static str;

    async fn probe(&self, binary: &Path) -> Result<HarnessProbeResult>;

    async fn start_turn(
        &self,
        ctx: TurnContext,
        events: mpsc::Sender<TurnEvent>,
    ) -> Result<ActiveTurnHandle>;
}

/// Registry of available harness adapters (`claude`, `agy`, etc.).
#[derive(Clone)]
pub struct HarnessRegistry {
    adapters: Arc<HashMap<String, Arc<dyn HarnessAdapter>>>,
}

impl Default for HarnessRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl HarnessRegistry {
    pub fn new() -> Self {
        let mut adapters: HashMap<String, Arc<dyn HarnessAdapter>> = HashMap::new();
        let claude = Arc::new(claude::ClaudeAdapter);
        let agy = Arc::new(agy::AgyAdapter);
        adapters.insert(claude.id().to_owned(), claude);
        adapters.insert(agy.id().to_owned(), agy);
        Self {
            adapters: Arc::new(adapters),
        }
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn HarnessAdapter>> {
        self.adapters.get(id).cloned()
    }

    pub fn all(&self) -> Vec<Arc<dyn HarnessAdapter>> {
        self.adapters.values().cloned().collect()
    }
}

/// Manages concurrent active turns across threads, routing `SteerTurn`, `InterruptTurn`,
/// and `AnswerPrompt` commands to the matching turn handle.
#[derive(Debug, Default, Clone)]
pub struct TurnRegistry {
    inner: Arc<RwLock<HashMap<(Uuid, Uuid), ActiveTurnHandle>>>,
}

impl TurnRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn register(&self, thread_id: Uuid, turn_id: Uuid, handle: ActiveTurnHandle) {
        self.inner
            .write()
            .await
            .insert((thread_id, turn_id), handle);
    }

    pub async fn remove(&self, thread_id: Uuid, turn_id: Uuid) {
        self.inner.write().await.remove(&(thread_id, turn_id));
    }

    pub async fn active_count(&self) -> u32 {
        self.inner.read().await.len() as u32
    }

    async fn get(&self, thread_id: Uuid, turn_id: Uuid) -> Option<ActiveTurnHandle> {
        let guard = self.inner.read().await;
        if let Some(h) = guard.get(&(thread_id, turn_id)) {
            return Some(h.clone());
        }
        // Fallback: if turn_id wasn't matched directly, find an active turn on the same thread
        guard
            .iter()
            .find(|((tid, _), _)| *tid == thread_id)
            .map(|(_, h)| h.clone())
    }

    pub async fn steer(&self, thread_id: Uuid, turn_id: Uuid, message: String) -> Result<()> {
        let handle = self
            .get(thread_id, turn_id)
            .await
            .ok_or_else(|| anyhow!("no active turn found for thread {thread_id} turn {turn_id}"))?;
        handle.steer(message).await
    }

    pub async fn interrupt(&self, thread_id: Uuid, turn_id: Uuid) -> Result<()> {
        let handle = self
            .get(thread_id, turn_id)
            .await
            .ok_or_else(|| anyhow!("no active turn found for thread {thread_id} turn {turn_id}"))?;
        handle.interrupt().await
    }

    pub async fn answer_prompt(
        &self,
        thread_id: Uuid,
        turn_id: Uuid,
        answer: PromptAnswer,
    ) -> Result<()> {
        let handle = self
            .get(thread_id, turn_id)
            .await
            .ok_or_else(|| anyhow!("no active turn found for thread {thread_id} turn {turn_id}"))?;
        handle.answer_prompt(answer).await
    }
}

/// Formats `HTTPS_PROXY=http://<slot>@127.0.0.1:3128` for `osbx-proxy` multi-account
/// blind credential injection without ever touching raw secrets.
pub fn proxy_url_with_slot(proxy_url: Option<&str>, slot: &str) -> String {
    let base = proxy_url.unwrap_or(DEFAULT_PROXY_URL);
    let normalized = if base.contains("://") {
        base.to_owned()
    } else {
        format!("http://{base}")
    };

    if let Ok(mut url) = Url::parse(&normalized) {
        let _ = url.set_username(slot);
        let _ = url.set_password(None);
        return url.to_string().trim_end_matches('/').to_owned();
    }

    format!("http://{slot}@127.0.0.1:3128")
}

pub(crate) fn send_sigint(pid: u32) {
    #[cfg(unix)]
    {
        if pid > 0 && pid <= i32::MAX as u32 {
            // SAFETY: sends SIGINT to the spawned child process.
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGINT);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

pub(crate) fn effort_as_str(effort: EffortLevel) -> &'static str {
    match effort {
        EffortLevel::Low => "low",
        EffortLevel::Medium => "medium",
        EffortLevel::High => "high",
        EffortLevel::Max => "max",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_url_with_slot_injects_username_cleanly() {
        assert_eq!(
            proxy_url_with_slot(Some("http://127.0.0.1:3128"), "work"),
            "http://work@127.0.0.1:3128"
        );
        assert_eq!(
            proxy_url_with_slot(None, "personal"),
            "http://personal@127.0.0.1:3128"
        );
        assert_eq!(
            proxy_url_with_slot(Some("http://127.0.0.1:3128"), "anthropic:work"),
            "http://anthropic%3Awork@127.0.0.1:3128"
        );
    }
}
