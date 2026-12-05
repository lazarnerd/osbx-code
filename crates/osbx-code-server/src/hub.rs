//! Real-time WebSocket hubs for connected sandbox agents (`AgentHub`) and
//! connected browser clients (`BrowserHub`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use base64::Engine;
use bytes::Bytes;
use chrono::Utc;
use dashmap::DashMap;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use sqlx::Row;
use tokio::sync::{broadcast, mpsc, oneshot};
use uuid::Uuid;

use osbx_code_proto::{
    AgentToServer, AgentWsEnvelope, BrowserEvent, GitDiffResponse, GitLogResponse, GitMetadata,
    GitStatusResponse, GortexHookMode, GortexStatus, HarnessInfo, JsonRpcError, JsonRpcId,
    JsonRpcRequest, JsonRpcResponse, ListTreeResponse, PtyBinaryFrame, PtyFrameKind,
    ReadFileResponse, RpcOutcome, SandboxStatus, SecretAccountSlot, ServerToAgent,
    ServerWsEnvelope, ThreadStatus, TurnEvent, TurnStatus, WorktreeInfo,
};

use crate::auth::SandboxAuth;
use crate::brain::distiller::spawn_distill_turn;
use crate::brain::mcp::{BrainMcpContext, handle_mcp_jsonrpc, handle_protocol_method};
use crate::db::{
    fetch_project_setup_profile, fetch_sandbox, fetch_thread, thread_status_to_db, turn_from_row,
    turn_status_to_db,
};
use crate::error::{AppError, AppResult};
use crate::state::AppState;

const RPC_TIMEOUT: Duration = Duration::from_secs(30);

/// Broadcast hub for browser WebSocket subscribers (`/api/v1/events/ws`).
pub struct BrowserHub {
    events_tx: broadcast::Sender<BrowserEvent>,
    pty_tx: broadcast::Sender<PtyBinaryFrame>,
}

impl Default for BrowserHub {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserHub {
    pub fn new() -> Self {
        let (events_tx, _) = broadcast::channel(1024);
        let (pty_tx, _) = broadcast::channel(1024);
        Self { events_tx, pty_tx }
    }

    pub fn publish(&self, event: BrowserEvent) {
        let _ = self.events_tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BrowserEvent> {
        self.events_tx.subscribe()
    }

    pub fn publish_pty_output(&self, frame: PtyBinaryFrame) {
        let data_base64 = base64::engine::general_purpose::STANDARD.encode(&frame.data);
        let _ = self.pty_tx.send(frame.clone());
        let _ = self.events_tx.send(BrowserEvent::PtyOutput {
            pty_id: frame.pty_id,
            data_base64,
        });
    }

    pub fn subscribe_pty(&self) -> broadcast::Receiver<PtyBinaryFrame> {
        self.pty_tx.subscribe()
    }
}

/// Outbound frame queued to an agent's WebSocket writer task.
#[derive(Debug)]
pub enum OutboundAgentFrame {
    Json(Box<ServerToAgent>),
    Binary(Bytes),
}

#[derive(Debug, Clone)]
pub struct GortexHttpReply {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    pub error: Option<String>,
}

#[derive(Debug)]
pub enum AgentRpcReply {
    CreateWorktree(RpcOutcome<WorktreeInfo>),
    RemoveWorktree(RpcOutcome<()>),
    ListWorktrees(RpcOutcome<Vec<WorktreeInfo>>),
    GitStatus(RpcOutcome<GitStatusResponse>),
    GitDiff(RpcOutcome<GitDiffResponse>),
    GitLog(RpcOutcome<GitLogResponse>),
    ReadFile(RpcOutcome<ReadFileResponse>),
    ListTree(RpcOutcome<ListTreeResponse>),
    GortexHttp(GortexHttpReply),
    GortexCommand {
        status: GortexStatus,
        error: Option<String>,
    },
}

/// Mutable inventory snapshot updated in place on `Hello`, `InventoryUpdated`, `Heartbeat`,
/// `GortexStatusUpdate`, and `PATCH /api/v1/sandboxes/{id}` without replacing the `Arc`.
#[derive(Debug, Clone)]
pub struct SandboxInventoryState {
    pub project_id: Option<Uuid>,
    pub workspace_path: String,
    pub git: Option<GitMetadata>,
    pub harnesses: Vec<HarnessInfo>,
    pub secret_slots: Vec<SecretAccountSlot>,
    pub gortex: Option<GortexStatus>,
    pub mcp_bridge_url: Option<String>,
}

/// Live in-memory state of a connected sandbox agent.
pub struct ConnectedSandbox {
    pub conn_id: Uuid,
    pub sandbox_id: Uuid,
    pub inventory: RwLock<SandboxInventoryState>,
    pub outbound_tx: mpsc::Sender<OutboundAgentFrame>,
    pub last_seq_from_agent: AtomicU64,
    pub next_seq_to_agent: AtomicU64,
}

/// Manages all live sandbox agent WebSocket connections, pending RPC calls, and active PTYs.
pub struct AgentHub {
    sandboxes: DashMap<Uuid, Arc<ConnectedSandbox>>,
    pending_rpcs: DashMap<Uuid, oneshot::Sender<AgentRpcReply>>,
    pty_routes: DashMap<Uuid, Uuid>,
    /// Last agent->server sequence number observed per sandbox across reconnects.
    last_agent_seq: DashMap<Uuid, u64>,
    /// Monotonic per-thread `turn_events.seq` counter so `after_seq` works across turns.
    thread_seq_counters: DashMap<Uuid, Arc<AtomicU64>>,
}

impl Default for AgentHub {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentHub {
    pub fn new() -> Self {
        Self {
            sandboxes: DashMap::new(),
            pending_rpcs: DashMap::new(),
            pty_routes: DashMap::new(),
            last_agent_seq: DashMap::new(),
            thread_seq_counters: DashMap::new(),
        }
    }

    pub fn is_online(&self, sandbox_id: Uuid) -> bool {
        self.sandboxes.contains_key(&sandbox_id)
    }

    pub fn get_workspace_path(&self, sandbox_id: Uuid) -> Option<String> {
        self.sandboxes.get(&sandbox_id).and_then(|s| {
            s.inventory
                .read()
                .ok()
                .map(|inv| inv.workspace_path.clone())
        })
    }

    pub fn get_gortex_status(&self, sandbox_id: Uuid) -> Option<GortexStatus> {
        self.sandboxes
            .get(&sandbox_id)
            .and_then(|s| s.inventory.read().ok().and_then(|inv| inv.gortex.clone()))
    }

    pub fn brain_mcp_url_for(&self, sandbox_id: Uuid, default_url: &str) -> String {
        self.sandboxes
            .get(&sandbox_id)
            .and_then(|s| {
                s.inventory
                    .read()
                    .ok()
                    .and_then(|inv| inv.mcp_bridge_url.clone())
            })
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| default_url.to_owned())
    }

    pub fn set_sandbox_project(&self, sandbox_id: Uuid, project_id: Option<Uuid>) {
        if let Some(entry) = self.sandboxes.get(&sandbox_id)
            && let Ok(mut inv) = entry.inventory.write()
        {
            inv.project_id = project_id;
        }
    }

    /// Force-evict a sandbox from the live hub (e.g. on revocation/delete) and close its PTYs.
    pub fn evict_sandbox(&self, sandbox_id: Uuid, reason: &str, browser_hub: &BrowserHub) {
        self.sandboxes.remove(&sandbox_id);
        self.last_agent_seq.remove(&sandbox_id);
        self.close_sandbox_ptys(sandbox_id, reason, browser_hub);
    }

    fn close_sandbox_ptys(&self, sandbox_id: Uuid, reason: &str, browser_hub: &BrowserHub) {
        let orphan_ptys: Vec<Uuid> = self
            .pty_routes
            .iter()
            .filter(|e| *e.value() == sandbox_id)
            .map(|e| *e.key())
            .collect();
        for pty_id in orphan_ptys {
            self.pty_routes.remove(&pty_id);
            browser_hub.publish(BrowserEvent::PtyClosed {
                pty_id,
                exit_code: None,
                reason: Some(reason.to_owned()),
            });
        }
    }

    pub fn find_online_sandbox_for_project(&self, project_id: Uuid) -> Option<Uuid> {
        self.sandboxes
            .iter()
            .find(|entry| {
                entry
                    .value()
                    .inventory
                    .read()
                    .ok()
                    .is_some_and(|inv| inv.project_id == Some(project_id))
            })
            .map(|entry| *entry.key())
    }

    pub fn connected_sandboxes_for_project(&self, project_id: Uuid) -> Vec<Uuid> {
        self.sandboxes
            .iter()
            .filter(|entry| {
                entry
                    .value()
                    .inventory
                    .read()
                    .ok()
                    .is_some_and(|inv| inv.project_id == Some(project_id))
            })
            .map(|entry| *entry.key())
            .collect()
    }

    pub fn register_pty(&self, pty_id: Uuid, sandbox_id: Uuid) {
        self.pty_routes.insert(pty_id, sandbox_id);
    }

    pub fn unregister_pty(&self, pty_id: Uuid) {
        self.pty_routes.remove(&pty_id);
    }

    pub fn pty_sandbox(&self, pty_id: Uuid) -> Option<Uuid> {
        self.pty_routes.get(&pty_id).map(|v| *v)
    }

    pub async fn send_command(&self, sandbox_id: Uuid, msg: ServerToAgent) -> AppResult<()> {
        let tx = self
            .sandboxes
            .get(&sandbox_id)
            .map(|s| s.outbound_tx.clone())
            .ok_or_else(|| {
                AppError::service_unavailable(format!("sandbox {sandbox_id} is offline"))
            })?;

        tx.send(OutboundAgentFrame::Json(Box::new(msg)))
            .await
            .map_err(|_| {
                AppError::service_unavailable(format!("sandbox {sandbox_id} connection closed"))
            })
    }

    pub async fn send_pty_input(&self, pty_id: Uuid, data: Bytes) -> AppResult<()> {
        let sandbox_id = self
            .pty_sandbox(pty_id)
            .ok_or_else(|| AppError::not_found(format!("PTY session {pty_id} not found")))?;
        let tx = self
            .sandboxes
            .get(&sandbox_id)
            .map(|s| s.outbound_tx.clone())
            .ok_or_else(|| {
                AppError::service_unavailable(format!("sandbox {sandbox_id} is offline"))
            })?;

        let frame = PtyBinaryFrame::input(pty_id, data).encode();
        tx.send(OutboundAgentFrame::Binary(frame))
            .await
            .map_err(|_| {
                AppError::service_unavailable(format!("sandbox {sandbox_id} connection closed"))
            })
    }

    fn resolve_rpc(&self, req_id: Uuid, reply: AgentRpcReply) {
        if let Some((_, tx)) = self.pending_rpcs.remove(&req_id) {
            let _ = tx.send(reply);
        }
    }

    async fn call_rpc(
        &self,
        sandbox_id: Uuid,
        req_id: Uuid,
        msg: ServerToAgent,
    ) -> AppResult<AgentRpcReply> {
        let (tx, rx) = oneshot::channel();
        self.pending_rpcs.insert(req_id, tx);

        if let Err(err) = self.send_command(sandbox_id, msg).await {
            self.pending_rpcs.remove(&req_id);
            return Err(err);
        }

        match tokio::time::timeout(RPC_TIMEOUT, rx).await {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(_)) => Err(AppError::bad_gateway(
                "sandbox agent closed before answering RPC",
            )),
            Err(_) => {
                self.pending_rpcs.remove(&req_id);
                Err(AppError::bad_gateway(format!(
                    "sandbox agent RPC {req_id} timed out after {}s",
                    RPC_TIMEOUT.as_secs()
                )))
            }
        }
    }

    pub async fn rpc_create_worktree(
        &self,
        sandbox_id: Uuid,
        thread_id: Uuid,
        branch: String,
        base_ref: Option<String>,
        path: Option<String>,
    ) -> AppResult<WorktreeInfo> {
        let req_id = Uuid::new_v4();
        let reply = self
            .call_rpc(
                sandbox_id,
                req_id,
                ServerToAgent::CreateWorktree {
                    req_id,
                    thread_id,
                    branch,
                    base_ref,
                    path,
                    track_with_gortex: true,
                },
            )
            .await?;
        match reply {
            AgentRpcReply::CreateWorktree(outcome) => outcome.into_result().map_err(|e| {
                AppError::bad_gateway(format!("CreateWorktree failed: {}", e.message))
            }),
            _ => Err(AppError::internal("mismatched RPC response type")),
        }
    }

    pub async fn rpc_remove_worktree(
        &self,
        sandbox_id: Uuid,
        path: String,
        force: bool,
    ) -> AppResult<()> {
        let req_id = Uuid::new_v4();
        let reply = self
            .call_rpc(
                sandbox_id,
                req_id,
                ServerToAgent::RemoveWorktree {
                    req_id,
                    path,
                    force,
                },
            )
            .await?;
        match reply {
            AgentRpcReply::RemoveWorktree(outcome) => outcome.into_result().map_err(|e| {
                AppError::bad_gateway(format!("RemoveWorktree failed: {}", e.message))
            }),
            _ => Err(AppError::internal("mismatched RPC response type")),
        }
    }

    pub async fn rpc_git_status(
        &self,
        sandbox_id: Uuid,
        cwd: String,
    ) -> AppResult<GitStatusResponse> {
        let req_id = Uuid::new_v4();
        let reply = self
            .call_rpc(sandbox_id, req_id, ServerToAgent::GitStatus { req_id, cwd })
            .await?;
        match reply {
            AgentRpcReply::GitStatus(outcome) => outcome
                .into_result()
                .map_err(|e| AppError::bad_gateway(format!("GitStatus failed: {}", e.message))),
            _ => Err(AppError::internal("mismatched RPC response type")),
        }
    }

    pub async fn rpc_git_diff(
        &self,
        sandbox_id: Uuid,
        cwd: String,
        base_ref: Option<String>,
        staged: bool,
        paths: Vec<String>,
        max_bytes: Option<usize>,
    ) -> AppResult<GitDiffResponse> {
        let req_id = Uuid::new_v4();
        let reply = self
            .call_rpc(
                sandbox_id,
                req_id,
                ServerToAgent::GitDiff {
                    req_id,
                    cwd,
                    base_ref,
                    staged,
                    paths,
                    max_bytes,
                },
            )
            .await?;
        match reply {
            AgentRpcReply::GitDiff(outcome) => outcome
                .into_result()
                .map_err(|e| AppError::bad_gateway(format!("GitDiff failed: {}", e.message))),
            _ => Err(AppError::internal("mismatched RPC response type")),
        }
    }

    pub async fn rpc_git_log(
        &self,
        sandbox_id: Uuid,
        cwd: String,
        limit: u32,
        ref_name: Option<String>,
    ) -> AppResult<GitLogResponse> {
        let req_id = Uuid::new_v4();
        let reply = self
            .call_rpc(
                sandbox_id,
                req_id,
                ServerToAgent::GitLog {
                    req_id,
                    cwd,
                    limit,
                    ref_name,
                },
            )
            .await?;
        match reply {
            AgentRpcReply::GitLog(outcome) => outcome
                .into_result()
                .map_err(|e| AppError::bad_gateway(format!("GitLog failed: {}", e.message))),
            _ => Err(AppError::internal("mismatched RPC response type")),
        }
    }

    pub async fn rpc_read_file(
        &self,
        sandbox_id: Uuid,
        cwd: String,
        path: String,
        start_line: Option<u32>,
        end_line: Option<u32>,
        max_bytes: Option<usize>,
    ) -> AppResult<ReadFileResponse> {
        let req_id = Uuid::new_v4();
        let reply = self
            .call_rpc(
                sandbox_id,
                req_id,
                ServerToAgent::ReadFile {
                    req_id,
                    cwd,
                    path,
                    start_line,
                    end_line,
                    max_bytes,
                },
            )
            .await?;
        match reply {
            AgentRpcReply::ReadFile(outcome) => outcome
                .into_result()
                .map_err(|e| AppError::bad_gateway(format!("ReadFile failed: {}", e.message))),
            _ => Err(AppError::internal("mismatched RPC response type")),
        }
    }

    pub async fn rpc_list_tree(
        &self,
        sandbox_id: Uuid,
        cwd: String,
        path: Option<String>,
        max_depth: Option<u32>,
        max_entries: Option<usize>,
        include_hidden: bool,
    ) -> AppResult<ListTreeResponse> {
        let req_id = Uuid::new_v4();
        let reply = self
            .call_rpc(
                sandbox_id,
                req_id,
                ServerToAgent::ListTree {
                    req_id,
                    cwd,
                    path,
                    max_depth,
                    max_entries,
                    include_hidden,
                },
            )
            .await?;
        match reply {
            AgentRpcReply::ListTree(outcome) => outcome
                .into_result()
                .map_err(|e| AppError::bad_gateway(format!("ListTree failed: {}", e.message))),
            _ => Err(AppError::internal("mismatched RPC response type")),
        }
    }

    pub async fn rpc_gortex_http(
        &self,
        sandbox_id: Uuid,
        method: String,
        path: String,
        query: Option<String>,
        headers: BTreeMap<String, String>,
        body: Option<String>,
    ) -> AppResult<GortexHttpReply> {
        let req_id = Uuid::new_v4();
        let reply = self
            .call_rpc(
                sandbox_id,
                req_id,
                ServerToAgent::GortexHttpProxy {
                    req_id,
                    method,
                    path,
                    query,
                    headers,
                    body,
                },
            )
            .await?;
        match reply {
            AgentRpcReply::GortexHttp(resp) => Ok(resp),
            _ => Err(AppError::internal("mismatched RPC response type")),
        }
    }

    pub async fn rpc_gortex_set_hook_mode(
        &self,
        sandbox_id: Uuid,
        mode: GortexHookMode,
    ) -> AppResult<GortexStatus> {
        let req_id = Uuid::new_v4();
        let reply = self
            .call_rpc(
                sandbox_id,
                req_id,
                ServerToAgent::GortexSetHookMode { req_id, mode },
            )
            .await?;
        match reply {
            AgentRpcReply::GortexCommand { status, error } => {
                if let Some(err) = error {
                    return Err(AppError::bad_gateway(format!(
                        "GortexSetHookMode error: {err}"
                    )));
                }
                Ok(status)
            }
            _ => Err(AppError::internal("mismatched RPC response type")),
        }
    }

    pub async fn rpc_gortex_refresh_status(&self, sandbox_id: Uuid) -> AppResult<GortexStatus> {
        let req_id = Uuid::new_v4();
        let reply = self
            .call_rpc(
                sandbox_id,
                req_id,
                ServerToAgent::GortexRefreshStatus { req_id },
            )
            .await?;
        match reply {
            AgentRpcReply::GortexCommand { status, error } => {
                if let Some(err) = error {
                    return Err(AppError::bad_gateway(format!(
                        "GortexRefreshStatus error: {err}"
                    )));
                }
                Ok(status)
            }
            _ => Err(AppError::internal("mismatched RPC response type")),
        }
    }

    async fn next_thread_event_seq(&self, db: &sqlx::PgPool, thread_id: Uuid) -> i64 {
        if let Some(counter) = self.thread_seq_counters.get(&thread_id) {
            return counter.fetch_add(1, Ordering::SeqCst) as i64;
        }
        let max_existing: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(seq), 0) FROM turn_events WHERE thread_id = $1",
        )
        .bind(thread_id)
        .fetch_one(db)
        .await
        .unwrap_or(0);
        let counter = self
            .thread_seq_counters
            .entry(thread_id)
            .or_insert_with(|| Arc::new(AtomicU64::new((max_existing.max(0) as u64) + 1)))
            .clone();
        counter.fetch_add(1, Ordering::SeqCst) as i64
    }
}

/// Compute `HelloAck.replay_from_seq` from the previously recorded agent->server sequence number
/// and the incoming `Hello` envelope's `seq`.
pub fn compute_replay_from_seq(prev_agent_seq: Option<u64>, hello_seq: u64) -> Option<u64> {
    match prev_agent_seq {
        Some(prev) if hello_seq > prev => Some(prev + 1),
        _ => None,
    }
}

/// Main WebSocket handler loop for an authenticated sandbox agent on `/api/v1/agents/ws`.
pub async fn handle_agent_socket(socket: WebSocket, state: AppState, auth: SandboxAuth) {
    let sandbox_id = auth.sandbox_id;
    let conn_id = Uuid::new_v4();
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (outbound_tx, mut outbound_rx) = mpsc::channel::<OutboundAgentFrame>(256);

    let prev_agent_seq_at_connect = state.agent_hub.last_agent_seq.get(&sandbox_id).map(|v| *v);

    let conn = Arc::new(ConnectedSandbox {
        conn_id,
        sandbox_id,
        inventory: RwLock::new(SandboxInventoryState {
            project_id: auth.project_id,
            workspace_path: auth.workspace_path.clone(),
            git: None,
            harnesses: Vec::new(),
            secret_slots: Vec::new(),
            gortex: None,
            mcp_bridge_url: None,
        }),
        outbound_tx: outbound_tx.clone(),
        last_seq_from_agent: AtomicU64::new(prev_agent_seq_at_connect.unwrap_or(0)),
        next_seq_to_agent: AtomicU64::new(1),
    });

    state
        .agent_hub
        .sandboxes
        .insert(sandbox_id, Arc::clone(&conn));

    // Mark sandbox online in Postgres & notify browsers.
    let now = Utc::now();
    let _ = sqlx::query(
        "UPDATE sandboxes SET status = 'online', last_seen_at = $2 WHERE id = $1 AND status <> 'revoked'",
    )
    .bind(sandbox_id)
    .bind(now)
    .execute(&state.db)
    .await;

    state
        .browser_hub
        .publish(BrowserEvent::SandboxStatusChanged {
            sandbox_id,
            status: SandboxStatus::Online,
            last_seen_at: Some(now),
        });

    tracing::info!(%sandbox_id, %conn_id, name = %auth.name, "sandbox agent connected");

    // Outbound writer task: wraps `ServerToAgent` in `ServerWsEnvelope` with seq/ack_seq.
    let conn_writer = Arc::clone(&conn);
    let writer_task = tokio::spawn(async move {
        while let Some(frame) = outbound_rx.recv().await {
            let ws_msg = match frame {
                OutboundAgentFrame::Json(payload) => {
                    let seq = conn_writer.next_seq_to_agent.fetch_add(1, Ordering::SeqCst);
                    let ack_val = conn_writer.last_seq_from_agent.load(Ordering::SeqCst);
                    let ack_seq = (ack_val > 0).then_some(ack_val);
                    let env = ServerWsEnvelope::new(seq, ack_seq, *payload);
                    match serde_json::to_string(&env) {
                        Ok(text) => Message::Text(text.into()),
                        Err(err) => {
                            tracing::error!(error = %err, "failed to serialize ServerWsEnvelope");
                            continue;
                        }
                    }
                }
                OutboundAgentFrame::Binary(bytes) => Message::Binary(bytes),
            };
            if ws_tx.send(ws_msg).await.is_err() {
                break;
            }
        }
    });

    // Inbound reader loop.
    let mut prev_seq_for_hello = prev_agent_seq_at_connect;
    while let Some(Ok(msg)) = ws_rx.next().await {
        match msg {
            Message::Text(text) => match serde_json::from_str::<AgentWsEnvelope>(&text) {
                Ok(env) => {
                    let hello_prev = if matches!(env.payload, AgentToServer::Hello { .. }) {
                        prev_seq_for_hello.take()
                    } else {
                        None
                    };
                    conn.last_seq_from_agent.store(env.seq, Ordering::SeqCst);
                    state.agent_hub.last_agent_seq.insert(sandbox_id, env.seq);
                    handle_agent_message(&state, &auth, &conn, &outbound_tx, env, hello_prev).await;
                }
                Err(err) => {
                    tracing::warn!(%sandbox_id, error = %err, "invalid AgentWsEnvelope JSON");
                }
            },
            Message::Binary(bytes) => match PtyBinaryFrame::decode(&bytes) {
                Ok(frame) => {
                    if frame.kind == PtyFrameKind::Output {
                        state.browser_hub.publish_pty_output(frame);
                    }
                }
                Err(err) => {
                    tracing::warn!(%sandbox_id, error = %err, "invalid binary PTY frame from agent");
                }
            },
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) => {}
        }
    }

    writer_task.abort();

    // Cleanup on disconnect (only if this connection is still the active entry).
    let removed = state
        .agent_hub
        .sandboxes
        .remove_if(&sandbox_id, |_, active| active.conn_id == conn_id)
        .is_some();

    if removed {
        state
            .agent_hub
            .close_sandbox_ptys(sandbox_id, "sandbox disconnected", &state.browser_hub);

        let disconnected_at = Utc::now();
        let _ = sqlx::query(
            "UPDATE sandboxes SET status = 'offline', last_seen_at = $2 WHERE id = $1 AND status <> 'revoked'",
        )
        .bind(sandbox_id)
        .bind(disconnected_at)
        .execute(&state.db)
        .await;

        state
            .browser_hub
            .publish(BrowserEvent::SandboxStatusChanged {
                sandbox_id,
                status: SandboxStatus::Offline,
                last_seen_at: Some(disconnected_at),
            });
    }

    tracing::info!(%sandbox_id, %conn_id, "sandbox agent disconnected");
}

async fn handle_agent_message(
    state: &AppState,
    auth: &SandboxAuth,
    conn: &Arc<ConnectedSandbox>,
    outbound_tx: &mpsc::Sender<OutboundAgentFrame>,
    env: AgentWsEnvelope,
    prev_agent_seq_before_hello: Option<u64>,
) {
    let sandbox_id = auth.sandbox_id;
    let env_seq = env.seq;

    match env.payload {
        AgentToServer::Hello {
            sandbox_name,
            hostname,
            agent_version,
            workspace_path,
            git,
            harnesses,
            secret_slots,
            gortex,
            mcp_bridge_url,
            ..
        } => {
            update_sandbox_inventory(
                state,
                conn,
                Some(&sandbox_name),
                hostname.as_deref(),
                Some(&agent_version),
                &workspace_path,
                git.as_ref(),
                &harnesses,
                &secret_slots,
                gortex.as_ref(),
                mcp_bridge_url.as_deref(),
            )
            .await;

            // Resolve project & bound brain ID for HelloAck.
            let project_id: Option<Uuid> =
                sqlx::query_scalar("SELECT project_id FROM sandboxes WHERE id = $1")
                    .bind(sandbox_id)
                    .fetch_optional(&state.db)
                    .await
                    .ok()
                    .flatten()
                    .flatten();

            let brain_id: Option<Uuid> = if let Some(pid) = project_id {
                sqlx::query_scalar("SELECT brain_id FROM brain_projects WHERE project_id = $1")
                    .bind(pid)
                    .fetch_optional(&state.db)
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };

            let replay_from_seq = compute_replay_from_seq(prev_agent_seq_before_hello, env_seq);

            let _ = outbound_tx
                .send(OutboundAgentFrame::Json(Box::new(
                    ServerToAgent::HelloAck {
                        sandbox_id,
                        project_id,
                        brain_id,
                        server_version: env!("CARGO_PKG_VERSION").to_owned(),
                        replay_from_seq,
                    },
                )))
                .await;

            // Push current Agent Setup Profile on reconnect if project is bound,
            // preserving the sandbox's advertised `mcp_bridge_url` when present.
            if let Some(pid) = project_id
                && let Ok(profile) =
                    fetch_project_setup_profile(&state.db, pid, Some(sandbox_id)).await
            {
                let brain_mcp_url = state
                    .agent_hub
                    .brain_mcp_url_for(sandbox_id, &state.config.brain_mcp_local_url);
                let _ = outbound_tx
                    .send(OutboundAgentFrame::Json(Box::new(
                        ServerToAgent::SyncSetup {
                            profile,
                            brain_mcp_url,
                        },
                    )))
                    .await;
            }
        }
        AgentToServer::Heartbeat { gortex_running, .. } => {
            let now = Utc::now();
            let _ = sqlx::query("UPDATE sandboxes SET last_seen_at = $2 WHERE id = $1")
                .bind(sandbox_id)
                .bind(now)
                .execute(&state.db)
                .await;
            if let Some(running) = gortex_running {
                let updated_gortex = conn.inventory.write().ok().and_then(|mut inv| {
                    let gx = inv.gortex.as_mut()?;
                    if gx.running != running {
                        gx.running = running;
                        Some(gx.clone())
                    } else {
                        None
                    }
                });
                if let Some(gx) = updated_gortex {
                    state
                        .browser_hub
                        .publish(BrowserEvent::GortexStatusUpdated {
                            sandbox_id,
                            status: gx,
                        });
                }
            }
            let _ = outbound_tx
                .send(OutboundAgentFrame::Json(Box::new(
                    ServerToAgent::HeartbeatAck { server_time: now },
                )))
                .await;
        }
        AgentToServer::InventoryUpdated {
            workspace_path,
            git,
            harnesses,
            secret_slots,
            gortex,
        } => {
            update_sandbox_inventory(
                state,
                conn,
                None,
                None,
                None,
                &workspace_path,
                git.as_ref(),
                &harnesses,
                &secret_slots,
                gortex.as_ref(),
                None,
            )
            .await;
        }
        AgentToServer::SetupAck {
            profile_version,
            applied,
            warnings,
            error,
        } => {
            tracing::info!(
                %sandbox_id,
                profile_version,
                applied,
                ?warnings,
                ?error,
                "sandbox agent acknowledged SetupSync"
            );
        }
        AgentToServer::TurnEvent {
            thread_id,
            turn_id,
            event,
        } => {
            handle_turn_event(state, thread_id, turn_id, event).await;
        }
        AgentToServer::CreateWorktreeResponse { req_id, outcome } => {
            state
                .agent_hub
                .resolve_rpc(req_id, AgentRpcReply::CreateWorktree(outcome));
        }
        AgentToServer::RemoveWorktreeResponse { req_id, outcome } => {
            state
                .agent_hub
                .resolve_rpc(req_id, AgentRpcReply::RemoveWorktree(outcome));
        }
        AgentToServer::ListWorktreesResponse { req_id, outcome } => {
            state
                .agent_hub
                .resolve_rpc(req_id, AgentRpcReply::ListWorktrees(outcome));
        }
        AgentToServer::GitStatusResponse { req_id, outcome } => {
            state
                .agent_hub
                .resolve_rpc(req_id, AgentRpcReply::GitStatus(outcome));
        }
        AgentToServer::GitDiffResponse { req_id, outcome } => {
            state
                .agent_hub
                .resolve_rpc(req_id, AgentRpcReply::GitDiff(outcome));
        }
        AgentToServer::GitLogResponse { req_id, outcome } => {
            state
                .agent_hub
                .resolve_rpc(req_id, AgentRpcReply::GitLog(outcome));
        }
        AgentToServer::ReadFileResponse { req_id, outcome } => {
            state
                .agent_hub
                .resolve_rpc(req_id, AgentRpcReply::ReadFile(outcome));
        }
        AgentToServer::ListTreeResponse { req_id, outcome } => {
            state
                .agent_hub
                .resolve_rpc(req_id, AgentRpcReply::ListTree(outcome));
        }
        AgentToServer::PtyOpened { pty_id, .. } => {
            state.agent_hub.register_pty(pty_id, sandbox_id);
        }
        AgentToServer::PtyClosed {
            pty_id,
            exit_code,
            reason,
        } => {
            state.agent_hub.unregister_pty(pty_id);
            state.browser_hub.publish(BrowserEvent::PtyClosed {
                pty_id,
                exit_code,
                reason,
            });
        }
        AgentToServer::McpRequest {
            req_id,
            brain_scope,
            thread_id,
            jsonrpc_payload,
        } => {
            let state_clone = state.clone();
            let tx_clone = outbound_tx.clone();
            tokio::spawn(async move {
                let (resp_val, err_opt) = dispatch_sandbox_mcp(
                    &state_clone,
                    sandbox_id,
                    brain_scope.as_deref(),
                    thread_id,
                    jsonrpc_payload,
                )
                .await;
                let _ = tx_clone
                    .send(OutboundAgentFrame::Json(Box::new(
                        ServerToAgent::McpResponse {
                            req_id,
                            jsonrpc_payload: resp_val,
                            error: err_opt,
                        },
                    )))
                    .await;
            });
        }
        AgentToServer::GortexHttpResponse {
            req_id,
            status,
            headers,
            body,
            error,
        } => {
            state.agent_hub.resolve_rpc(
                req_id,
                AgentRpcReply::GortexHttp(GortexHttpReply {
                    status,
                    headers,
                    body,
                    error,
                }),
            );
        }
        AgentToServer::GortexCommandResponse {
            req_id,
            status,
            error,
        } => {
            persist_gortex_status(state, sandbox_id, &status).await;
            state
                .agent_hub
                .resolve_rpc(req_id, AgentRpcReply::GortexCommand { status, error });
        }
        AgentToServer::GortexStatusUpdate { status } => {
            persist_gortex_status(state, sandbox_id, &status).await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn update_sandbox_inventory(
    state: &AppState,
    conn: &Arc<ConnectedSandbox>,
    name: Option<&str>,
    hostname: Option<&str>,
    agent_version: Option<&str>,
    workspace_path: &str,
    git: Option<&GitMetadata>,
    harnesses: &[HarnessInfo],
    secret_slots: &[SecretAccountSlot],
    gortex: Option<&GortexStatus>,
    mcp_bridge_url: Option<&str>,
) {
    let sandbox_id = conn.sandbox_id;
    let harnesses_json = serde_json::to_value(harnesses).unwrap_or_else(|_| json!([]));
    let slots_json = serde_json::to_value(secret_slots).unwrap_or_else(|_| json!([]));
    let gortex_json = gortex
        .and_then(|g| serde_json::to_value(g).ok())
        .unwrap_or_else(|| json!({}));
    let mcp_json = mcp_bridge_url
        .map(|u| json!({ "bridge_url": u }))
        .unwrap_or_else(|| json!({}));
    let meta_patch = json!({
        "git_dirty": git.map(|g| g.dirty).unwrap_or(false),
        "git_repo_root": git.and_then(|g| g.repo_root.clone()),
    });

    let _ = sqlx::query(
        r#"
        UPDATE sandboxes
        SET name = COALESCE($2, name),
            hostname = COALESCE($3, hostname),
            agent_version = COALESCE($4, agent_version),
            workspace_path = $5,
            git_remote = COALESCE($6, git_remote),
            git_branch = COALESCE($7, git_branch),
            git_head_sha = COALESCE($8, git_head_sha),
            harnesses = $9,
            secret_slots = $10,
            gortex_status = CASE WHEN $11::jsonb = '{}'::jsonb THEN gortex_status ELSE $11::jsonb END,
            mcp_status = CASE WHEN $12::jsonb = '{}'::jsonb THEN mcp_status ELSE $12::jsonb END,
            metadata = metadata || $13::jsonb,
            status = 'online',
            last_seen_at = now()
        WHERE id = $1
        "#,
    )
    .bind(sandbox_id)
    .bind(name)
    .bind(hostname)
    .bind(agent_version)
    .bind(workspace_path)
    .bind(git.and_then(|g| g.remote_url.as_deref()))
    .bind(git.and_then(|g| g.branch.as_deref()))
    .bind(git.and_then(|g| g.head_sha.as_deref()))
    .bind(&harnesses_json)
    .bind(&slots_json)
    .bind(&gortex_json)
    .bind(&mcp_json)
    .bind(&meta_patch)
    .execute(&state.db)
    .await;

    let project_id: Option<Uuid> =
        sqlx::query_scalar("SELECT project_id FROM sandboxes WHERE id = $1")
            .bind(sandbox_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten()
            .flatten();

    if let Ok(mut inv) = conn.inventory.write() {
        inv.project_id = project_id;
        inv.workspace_path = workspace_path.to_owned();
        if let Some(g) = git {
            inv.git = Some(g.clone());
        }
        inv.harnesses = harnesses.to_vec();
        inv.secret_slots = secret_slots.to_vec();
        if let Some(gx) = gortex {
            inv.gortex = Some(gx.clone());
        }
        if let Some(url) = mcp_bridge_url {
            inv.mcp_bridge_url = Some(url.to_owned());
        }
    }

    if let Ok(sandbox) = fetch_sandbox(&state.db, sandbox_id).await {
        state
            .browser_hub
            .publish(BrowserEvent::SandboxUpdated { sandbox });
    }
    if let Some(gx) = gortex {
        state
            .browser_hub
            .publish(BrowserEvent::GortexStatusUpdated {
                sandbox_id,
                status: gx.clone(),
            });
    }
}

async fn persist_gortex_status(state: &AppState, sandbox_id: Uuid, status: &GortexStatus) {
    let val = serde_json::to_value(status).unwrap_or_else(|_| json!({}));
    let _ = sqlx::query("UPDATE sandboxes SET gortex_status = $2 WHERE id = $1")
        .bind(sandbox_id)
        .bind(&val)
        .execute(&state.db)
        .await;

    if let Some(entry) = state.agent_hub.sandboxes.get(&sandbox_id)
        && let Ok(mut inv) = entry.inventory.write()
    {
        inv.gortex = Some(status.clone());
    }

    state
        .browser_hub
        .publish(BrowserEvent::GortexStatusUpdated {
            sandbox_id,
            status: status.clone(),
        });
}

async fn handle_turn_event(state: &AppState, thread_id: Uuid, turn_id: Uuid, event: TurnEvent) {
    let seq = state
        .agent_hub
        .next_thread_event_seq(&state.db, thread_id)
        .await;
    let event_type = event.event_type();
    let payload_val = serde_json::to_value(&event).unwrap_or_else(|_| json!({}));

    let _ = sqlx::query(
        r#"
        INSERT INTO turn_events (turn_id, thread_id, seq, event_type, payload)
        VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT (turn_id, seq) DO NOTHING
        "#,
    )
    .bind(turn_id)
    .bind(thread_id)
    .bind(seq)
    .bind(event_type)
    .bind(&payload_val)
    .execute(&state.db)
    .await;

    state.browser_hub.publish(BrowserEvent::TurnEvent {
        thread_id,
        turn_id,
        seq,
        event: event.clone(),
    });

    match event {
        TurnEvent::PromptRequest { .. } => {
            let _ = sqlx::query("UPDATE turns SET status = $2 WHERE id = $1")
                .bind(turn_id)
                .bind(turn_status_to_db(TurnStatus::WaitingForPrompt))
                .execute(&state.db)
                .await;
            let _ = sqlx::query(
                "UPDATE threads SET status = $2, last_activity_at = now() WHERE id = $1",
            )
            .bind(thread_id)
            .bind(thread_status_to_db(ThreadStatus::WaitingForInput))
            .execute(&state.db)
            .await;
            broadcast_thread_and_turn(state, thread_id, turn_id).await;
        }
        TurnEvent::Usage { usage } => {
            let _ = sqlx::query(
                r#"
                UPDATE turns
                SET input_tokens = $2,
                    output_tokens = $3,
                    cache_read_tokens = $4,
                    cache_write_tokens = $5,
                    cost_usd = COALESCE($6, cost_usd)
                WHERE id = $1
                "#,
            )
            .bind(turn_id)
            .bind(usage.input_tokens as i64)
            .bind(usage.output_tokens as i64)
            .bind(usage.cache_read_tokens as i64)
            .bind(usage.cache_creation_tokens as i64)
            .bind(usage.cost_usd)
            .execute(&state.db)
            .await;
        }
        TurnEvent::TurnComplete {
            native_session_id,
            usage,
            ..
        } => {
            let now = Utc::now();
            if let Some(u) = usage {
                let _ = sqlx::query(
                    r#"
                    UPDATE turns
                    SET status = $2,
                        input_tokens = $3,
                        output_tokens = $4,
                        cache_read_tokens = $5,
                        cache_write_tokens = $6,
                        cost_usd = COALESCE($7, cost_usd),
                        completed_at = $8
                    WHERE id = $1
                    "#,
                )
                .bind(turn_id)
                .bind(turn_status_to_db(TurnStatus::Completed))
                .bind(u.input_tokens as i64)
                .bind(u.output_tokens as i64)
                .bind(u.cache_read_tokens as i64)
                .bind(u.cache_creation_tokens as i64)
                .bind(u.cost_usd)
                .bind(now)
                .execute(&state.db)
                .await;
            } else {
                let _ =
                    sqlx::query("UPDATE turns SET status = $2, completed_at = $3 WHERE id = $1")
                        .bind(turn_id)
                        .bind(turn_status_to_db(TurnStatus::Completed))
                        .bind(now)
                        .execute(&state.db)
                        .await;
            }

            let _ = sqlx::query(
                r#"
                UPDATE threads
                SET status = $2,
                    native_session_id = COALESCE($3, native_session_id),
                    last_activity_at = now()
                WHERE id = $1
                "#,
            )
            .bind(thread_id)
            .bind(thread_status_to_db(ThreadStatus::Idle))
            .bind(native_session_id.as_deref())
            .execute(&state.db)
            .await;

            broadcast_thread_and_turn(state, thread_id, turn_id).await;

            // Trigger async Session Distiller on turn completion!
            spawn_distill_turn(state.clone(), thread_id, turn_id);
        }
        TurnEvent::TurnError {
            message,
            recoverable,
            ..
        } if !recoverable => {
            let now = Utc::now();
            let _ = sqlx::query(
                "UPDATE turns SET status = $2, error_message = $3, completed_at = $4 WHERE id = $1",
            )
            .bind(turn_id)
            .bind(turn_status_to_db(TurnStatus::Failed))
            .bind(&message)
            .bind(now)
            .execute(&state.db)
            .await;
            let _ = sqlx::query(
                "UPDATE threads SET status = $2, last_activity_at = now() WHERE id = $1",
            )
            .bind(thread_id)
            .bind(thread_status_to_db(ThreadStatus::Error))
            .execute(&state.db)
            .await;
            broadcast_thread_and_turn(state, thread_id, turn_id).await;
        }
        _ => {}
    }
}

async fn broadcast_thread_and_turn(state: &AppState, thread_id: Uuid, turn_id: Uuid) {
    if let Ok(thread) = fetch_thread(&state.db, thread_id).await {
        state
            .browser_hub
            .publish(BrowserEvent::ThreadUpdated { thread });
    }
    if let Ok(Some(row)) = sqlx::query(
        r#"
        SELECT id, thread_id, turn_number, prompt, status, harness, model, effort,
               permission_mode, account_slot, input_tokens, output_tokens,
               cache_read_tokens, cache_write_tokens, cost_usd, error_message,
               started_at, completed_at, created_at
        FROM turns
        WHERE id = $1
        "#,
    )
    .bind(turn_id)
    .fetch_optional(&state.db)
    .await
        && let Ok(turn) = turn_from_row(&row)
    {
        state
            .browser_hub
            .publish(BrowserEvent::TurnUpdated { turn });
    }
}

pub async fn dispatch_sandbox_mcp(
    state: &AppState,
    sandbox_id: Uuid,
    brain_scope: Option<&str>,
    thread_id: Option<Uuid>,
    payload: serde_json::Value,
) -> (serde_json::Value, Option<String>) {
    // Handle MCP lifecycle protocol methods (`initialize`, `tools/list`, `ping`,
    // `notifications/initialized`) BEFORE requiring a bound Brain so harnesses
    // never fail MCP startup when a project's Brain is bound later.
    if let Ok(req) = serde_json::from_value::<JsonRpcRequest>(payload.clone())
        && let Some(resp) = handle_protocol_method(&req)
    {
        return (
            serde_json::to_value(resp).unwrap_or_else(|_| json!({})),
            None,
        );
    }

    // Resolve project & bound Brain for this sandbox.
    let row = sqlx::query(
        r#"
        SELECT s.project_id, bp.brain_id, bp.repo_slug
        FROM sandboxes s
        LEFT JOIN brain_projects bp ON bp.project_id = s.project_id
        WHERE s.id = $1
        "#,
    )
    .bind(sandbox_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();

    let project_id: Option<Uuid> = row
        .as_ref()
        .and_then(|r| r.try_get("project_id").ok())
        .flatten();
    let repo_slug: Option<String> = row
        .as_ref()
        .and_then(|r| r.try_get("repo_slug").ok())
        .flatten();
    let mut brain_id: Option<Uuid> = row
        .as_ref()
        .and_then(|r| r.try_get("brain_id").ok())
        .flatten();

    // Allow explicit brain_scope override by UUID or slug.
    if brain_id.is_none()
        && let Some(scope) = brain_scope.filter(|s| !s.trim().is_empty())
    {
        if let Ok(uid) = Uuid::parse_str(scope) {
            brain_id = Some(uid);
        } else {
            brain_id = sqlx::query_scalar("SELECT id FROM brains WHERE slug = $1 LIMIT 1")
                .bind(scope)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten();
        }
    }

    let Some(brain_id) = brain_id else {
        let req_id = payload
            .get("id")
            .and_then(|v| serde_json::from_value::<JsonRpcId>(v.clone()).ok())
            .unwrap_or(JsonRpcId::Null);
        let msg = "No Project Brain is currently bound to this sandbox's project".to_owned();
        let resp = JsonRpcResponse::error(req_id, JsonRpcError::invalid_request(&msg));
        return (
            serde_json::to_value(resp).unwrap_or_else(|_| json!({})),
            Some(msg),
        );
    };

    let ctx = BrainMcpContext {
        brain_id,
        project_id,
        repo_slug,
        thread_id,
        sandbox_id: Some(sandbox_id),
    };

    let resp = handle_mcp_jsonrpc(state, &ctx, payload).await;
    (
        serde_json::to_value(resp).unwrap_or_else(|_| json!({})),
        None,
    )
}
