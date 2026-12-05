use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use osbx_code_proto::{
    AgentToServer, AgentWsEnvelope, EnrollRequest, EnrollResponse, GitMetadata, GortexStatus,
    HarnessInfo, PtyBinaryFrame, PtyFrameKind, RpcOutcome, SecretAccountSlot, ServerToAgent,
    ServerWsEnvelope, TurnEvent,
};
use tokio::sync::{Mutex, RwLock, mpsc};
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, error, info, warn};

use crate::config::{AGENT_VERSION, AgentConfig, Credentials, write_pid_file};
use crate::git::GitManager;
use crate::gortex::GortexBridge;
use crate::harness::discovery::{DiscoveryConfig, discover_harnesses, discover_secret_slots};
use crate::harness::{HarnessRegistry, PromptAnswer, TurnContext, TurnRegistry};
use crate::mcp_bridge::{McpBridgeHandle, spawn_mcp_bridge};
use crate::proxy::{build_enroll_url, build_ws_url, connect_websocket, http_post_json};
use crate::pty::PtyManager;
use crate::setup::SetupManager;

const EVENT_RING_CAPACITY: usize = 512;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(20);
const INVENTORY_POLL_INTERVAL: Duration = Duration::from_secs(60);
const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Bounded ring buffer retaining recent sequence-numbered `TurnEvent` envelopes so brief
/// WebSocket disconnects can replay missed events cleanly upon `HelloAck { replay_from_seq }`.
#[derive(Debug)]
pub struct EventRingBuffer {
    capacity: usize,
    entries: VecDeque<AgentWsEnvelope>,
}

impl EventRingBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: VecDeque::with_capacity(capacity.max(1)),
        }
    }

    pub fn push(&mut self, envelope: AgentWsEnvelope) {
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(envelope);
    }

    pub fn replay_from(&self, from_seq: u64) -> Vec<AgentWsEnvelope> {
        self.entries
            .iter()
            .filter(|e| e.seq >= from_seq)
            .cloned()
            .collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventorySnapshot {
    pub workspace_path: String,
    pub git: Option<GitMetadata>,
    pub harnesses: Vec<HarnessInfo>,
    pub secret_slots: Vec<SecretAccountSlot>,
    pub gortex: Option<GortexStatus>,
}

/// Ensures this sandbox is enrolled and persists `credentials.json` (`0600`).
pub async fn ensure_enrolled(config: &AgentConfig, force: bool) -> Result<Credentials> {
    let creds_path = config.credentials_path();
    if !force && let Some(existing) = Credentials::load(&creds_path)? {
        return Ok(existing);
    }

    let server_url = config.require_server_url(None)?;
    let enroll_token = config.enroll_token.clone().ok_or_else(|| {
        anyhow!(
            "sandbox is not enrolled and no enrollment token was provided; \
             set OSBX_CODE_ENROLL_TOKEN or pass --enroll-token"
        )
    })?;

    let enroll_url = build_enroll_url(&server_url)?;
    let req = EnrollRequest {
        enrollment_token: enroll_token,
        sandbox_name: config.sandbox_name.clone(),
        hostname: config.hostname.clone(),
        workspace_path: config.workspace_dir.to_string_lossy().to_string(),
        project_hint: config.project_hint.clone(),
        agent_version: AGENT_VERSION.to_owned(),
    };

    info!(
        url = %enroll_url,
        proxy = ?config.proxy_url,
        sandbox_name = %config.sandbox_name,
        "enrolling sandbox with osbx-code-server"
    );

    let resp = http_post_json(&enroll_url, &req, None, config.proxy_url.as_deref())
        .await
        .context("enrollment HTTP request failed")?;

    if !(200..300).contains(&resp.status) {
        let body_text = String::from_utf8_lossy(&resp.body);
        bail!(
            "enrollment rejected by server (HTTP {}): {}",
            resp.status,
            body_text.trim()
        );
    }

    let enrolled: EnrollResponse = serde_json::from_slice(&resp.body)
        .context("failed to parse EnrollResponse JSON from server")?;

    let creds = Credentials {
        sandbox_id: enrolled.sandbox_id,
        sandbox_token: enrolled.sandbox_token,
        server_url,
        project_id: enrolled.project_id,
        ws_url: enrolled.ws_url,
        enrolled_at: Utc::now(),
    };

    creds.save(&creds_path)?;
    info!(
        sandbox_id = %creds.sandbox_id,
        path = %creds_path.display(),
        "saved sandbox credentials"
    );

    Ok(creds)
}

struct AgentRuntime {
    config: AgentConfig,
    creds: Credentials,
    started_at: Instant,
    gortex: GortexBridge,
    git: GitManager,
    harness_registry: HarnessRegistry,
    turn_registry: TurnRegistry,
    pty_manager: PtyManager,
    setup_manager: SetupManager,
    mcp_bridge: McpBridgeHandle,
    discovery_cfg: DiscoveryConfig,
    discovered_harnesses: RwLock<HashMap<String, PathBuf>>,
    discovered_slots: RwLock<Vec<SecretAccountSlot>>,
    last_inventory: Mutex<Option<InventorySnapshot>>,
    outbound_seq: AtomicU64,
    last_received_seq: AtomicU64,
    event_ring: Mutex<EventRingBuffer>,
}

impl AgentRuntime {
    async fn collect_inventory(&self) -> InventorySnapshot {
        let git = self.git.collect_git_metadata().await;
        let harnesses = discover_harnesses(&self.discovery_cfg, &self.harness_registry).await;
        let secret_slots = discover_secret_slots(&self.discovery_cfg);
        let gortex = Some(self.gortex.probe_status().await);

        {
            let mut map = self.discovered_harnesses.write().await;
            map.clear();
            for h in &harnesses {
                map.insert(h.id.clone(), PathBuf::from(&h.binary_path));
            }
        }
        *self.discovered_slots.write().await = secret_slots.clone();

        InventorySnapshot {
            workspace_path: self.config.workspace_dir.to_string_lossy().to_string(),
            git,
            harnesses,
            secret_slots,
            gortex,
        }
    }

    fn next_seq(&self) -> u64 {
        self.outbound_seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn last_rx_seq_opt(&self) -> Option<u64> {
        let v = self.last_received_seq.load(Ordering::SeqCst);
        if v == 0 { None } else { Some(v) }
    }

    fn record_rx_seq(&self, seq: u64) {
        self.last_received_seq.fetch_max(seq, Ordering::SeqCst);
    }

    async fn resolve_account_slot(&self, requested: Option<String>) -> Option<String> {
        let slot_str = requested?;
        let trimmed = slot_str.trim();
        if trimmed.is_empty() {
            return None;
        }
        let slots = self.discovered_slots.read().await;
        if let Some(found) = slots
            .iter()
            .find(|s| s.slot == trimmed || s.account_name == trimmed || s.proxy_username == trimmed)
        {
            return Some(found.proxy_username.clone());
        }
        Some(trimmed.to_owned())
    }
}

/// Runs the persistent `osbx-code-agent daemon` loop with local Brain MCP bridge,
/// automatic enrollment, exponential backoff WS reconnect, and full subsystem dispatch.
pub async fn run_daemon(config: AgentConfig) -> Result<()> {
    let creds = ensure_enrolled(&config, false).await?;
    let server_url = config.require_server_url(Some(&creds))?;
    let ws_url = build_ws_url(&server_url, creds.ws_url.as_deref())?;

    if let Err(err) = write_pid_file(&config.pid_path()) {
        warn!("failed to write daemon pid file: {err}");
    }

    let mcp_bridge = McpBridgeHandle::default();
    let (_mcp_addr, mcp_task) = spawn_mcp_bridge(config.mcp_port, mcp_bridge.clone()).await?;

    let gortex = GortexBridge::new(&config.gortex_url)?;
    let git = GitManager::new(
        config.workspace_dir.clone(),
        config.worktrees_dir(),
        Some(gortex.clone()),
    );
    let setup_manager = SetupManager::new(
        config.home_dir.clone(),
        config.state_dir.clone(),
        config.mcp_bridge_url(),
        &config.gortex_url,
    );
    let pty_manager = PtyManager::new(config.workspace_dir.clone());

    let runtime = Arc::new(AgentRuntime {
        config: config.clone(),
        creds: creds.clone(),
        started_at: Instant::now(),
        gortex,
        git,
        harness_registry: HarnessRegistry::new(),
        turn_registry: TurnRegistry::new(),
        pty_manager,
        setup_manager,
        mcp_bridge,
        discovery_cfg: DiscoveryConfig::default(),
        discovered_harnesses: RwLock::new(HashMap::new()),
        discovered_slots: RwLock::new(Vec::new()),
        last_inventory: Mutex::new(None),
        outbound_seq: AtomicU64::new(0),
        last_received_seq: AtomicU64::new(0),
        event_ring: Mutex::new(EventRingBuffer::new(EVENT_RING_CAPACITY)),
    });

    let mut backoff = INITIAL_BACKOFF;

    loop {
        info!(
            ws_url = %ws_url,
            proxy = ?runtime.config.proxy_url,
            sandbox_id = %runtime.creds.sandbox_id,
            "connecting to osbx-code-server WebSocket"
        );

        let connect_res = connect_websocket(
            &ws_url,
            &runtime.creds.sandbox_token,
            runtime.config.proxy_url.as_deref(),
        )
        .await;

        match connect_res {
            Ok(ws_stream) => {
                info!("WebSocket connected to osbx-code-server");
                let session_ok = run_ws_session(Arc::clone(&runtime), ws_stream).await;
                runtime.mcp_bridge.detach_ws().await;

                if session_ok {
                    backoff = INITIAL_BACKOFF;
                }
            }
            Err(err) => {
                error!("WebSocket connection failed: {err:#}");
            }
        }

        info!(
            retry_in_secs = backoff.as_secs(),
            "waiting before reconnecting to osbx-code-server"
        );

        tokio::select! {
            _ = tokio::time::sleep(backoff) => {
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
            _ = shutdown_signal() => {
                info!("received shutdown signal, stopping osbx-code-agent daemon");
                break;
            }
        }
    }

    runtime.pty_manager.close_all().await;
    mcp_task.abort();
    let _ = std::fs::remove_file(config.pid_path());
    Ok(())
}

/// Runs a single connected WebSocket session until disconnect or shutdown signal.
/// Returns `true` if `HelloAck` was received (allowing reconnect backoff to reset).
async fn run_ws_session(
    runtime: Arc<AgentRuntime>,
    ws_stream: tokio_tungstenite::WebSocketStream<crate::proxy::ProxyStream>,
) -> bool {
    let (mut ws_sink, mut ws_rx) = ws_stream.split();
    let (json_tx, mut json_rx) = mpsc::channel::<AgentToServer>(256);
    let (replay_tx, mut replay_rx) = mpsc::channel::<AgentWsEnvelope>(256);
    let (bin_tx, mut bin_rx) = mpsc::channel::<PtyBinaryFrame>(256);

    runtime.mcp_bridge.attach_ws(json_tx.clone()).await;

    // Collect initial inventory and enqueue `Hello`
    let inv = runtime.collect_inventory().await;
    *runtime.last_inventory.lock().await = Some(inv.clone());

    let hello = AgentToServer::Hello {
        sandbox_id: runtime.creds.sandbox_id,
        sandbox_name: runtime.config.sandbox_name.clone(),
        hostname: runtime.config.hostname.clone(),
        agent_version: AGENT_VERSION.to_owned(),
        workspace_path: inv.workspace_path,
        git: inv.git,
        harnesses: inv.harnesses,
        secret_slots: inv.secret_slots,
        gortex: inv.gortex,
        mcp_bridge_url: Some(runtime.config.mcp_bridge_url()),
        last_received_seq: runtime.last_rx_seq_opt(),
    };
    let _ = json_tx.send(hello).await;

    let mut heartbeat_tick = tokio::time::interval(HEARTBEAT_INTERVAL);
    heartbeat_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    heartbeat_tick.tick().await; // consume immediate tick

    let mut inventory_tick = tokio::time::interval(INVENTORY_POLL_INTERVAL);
    inventory_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    inventory_tick.tick().await; // consume immediate tick

    let mut hello_acked = false;

    loop {
        tokio::select! {
            // 1. Outbound replay envelopes (preserve original sequence numbers)
            Some(replay_env) = replay_rx.recv() => {
                match serde_json::to_string(&replay_env) {
                    Ok(text) => {
                        if let Err(err) = ws_sink.send(Message::Text(text.into())).await {
                            warn!("WS send error during event replay: {err}");
                            break;
                        }
                    }
                    Err(err) => warn!("failed to serialize replay envelope: {err}"),
                }
            }

            // 2. Outbound JSON control/event frames
            Some(payload) = json_rx.recv() => {
                let is_turn_event = matches!(payload, AgentToServer::TurnEvent { .. });
                let env = AgentWsEnvelope::new(
                    runtime.next_seq(),
                    runtime.last_rx_seq_opt(),
                    payload,
                );
                if is_turn_event {
                    runtime.event_ring.lock().await.push(env.clone());
                }
                match serde_json::to_string(&env) {
                    Ok(text) => {
                        if let Err(err) = ws_sink.send(Message::Text(text.into())).await {
                            warn!("WS send error (JSON frame): {err}");
                            break;
                        }
                    }
                    Err(err) => warn!("failed to serialize AgentWsEnvelope: {err}"),
                }
            }

            // 3. Outbound binary PTY frames
            Some(pty_frame) = bin_rx.recv() => {
                let encoded = pty_frame.encode();
                if let Err(err) = ws_sink.send(Message::Binary(encoded)).await {
                    warn!("WS send error (binary PTY frame): {err}");
                    break;
                }
            }

            // 4. Periodic Heartbeat
            _ = heartbeat_tick.tick() => {
                let active_turns = runtime.turn_registry.active_count().await;
                let active_ptys = runtime.pty_manager.active_count().await;
                let gortex_running = runtime
                    .last_inventory
                    .lock()
                    .await
                    .as_ref()
                    .and_then(|i| i.gortex.as_ref())
                    .map(|g| g.running);
                let hb = AgentToServer::Heartbeat {
                    uptime_secs: runtime.started_at.elapsed().as_secs(),
                    active_turns,
                    active_ptys,
                    gortex_running,
                };
                let _ = json_tx.try_send(hb);
            }

            // 5. Periodic Inventory Refresh (emit InventoryUpdated only when changed)
            _ = inventory_tick.tick() => {
                let rt = Arc::clone(&runtime);
                let tx = json_tx.clone();
                tokio::spawn(async move {
                    let fresh = rt.collect_inventory().await;
                    let mut guard = rt.last_inventory.lock().await;
                    if guard.as_ref() != Some(&fresh) {
                        *guard = Some(fresh.clone());
                        let _ = tx.send(AgentToServer::InventoryUpdated {
                            workspace_path: fresh.workspace_path,
                            git: fresh.git,
                            harnesses: fresh.harnesses,
                            secret_slots: fresh.secret_slots,
                            gortex: fresh.gortex,
                        }).await;
                    }
                });
            }

            // 6. Inbound WS frames from osbx-code-server
            incoming = ws_rx.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        match serde_json::from_str::<ServerWsEnvelope>(&text) {
                            Ok(env) => {
                                runtime.record_rx_seq(env.seq);
                                if let ServerToAgent::HelloAck { replay_from_seq, .. } = &env.payload {
                                    hello_acked = true;
                                    info!(?replay_from_seq, "received HelloAck from server");
                                    if let Some(from_seq) = replay_from_seq {
                                        let to_replay = runtime.event_ring.lock().await.replay_from(*from_seq);
                                        if !to_replay.is_empty() {
                                            info!(count = to_replay.len(), from_seq, "replaying buffered TurnEvents");
                                            for item in to_replay {
                                                let _ = replay_tx.send(item).await;
                                            }
                                        }
                                    }
                                    continue;
                                }

                                dispatch_server_message(
                                    Arc::clone(&runtime),
                                    env.payload,
                                    json_tx.clone(),
                                    bin_tx.clone(),
                                );
                            }
                            Err(err) => {
                                warn!("failed to parse ServerWsEnvelope JSON: {err}");
                            }
                        }
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        match PtyBinaryFrame::decode(&bytes) {
                            Ok(frame) => {
                                if frame.kind == PtyFrameKind::Input {
                                    let pty_mgr = runtime.pty_manager.clone();
                                    tokio::spawn(async move {
                                        if let Err(err) = pty_mgr.write_input(frame.pty_id, frame.data).await {
                                            debug!(pty_id = %frame.pty_id, "PTY input write failed: {err}");
                                        }
                                    });
                                }
                            }
                            Err(err) => warn!("invalid binary PTY frame from server: {err}"),
                        }
                    }
                    Some(Ok(Message::Ping(data))) => {
                        if let Err(err) = ws_sink.send(Message::Pong(data)).await {
                            warn!("failed to send WS pong: {err}");
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Close(frame))) => {
                        info!(?frame, "server closed WebSocket connection");
                        break;
                    }
                    Some(Ok(Message::Frame(_))) => {}
                    Some(Err(err)) => {
                        warn!("WebSocket receive error: {err}");
                        break;
                    }
                    None => {
                        info!("WebSocket stream ended");
                        break;
                    }
                }
            }

            // 7. OS Shutdown signal
            _ = shutdown_signal() => {
                let _ = ws_sink.close().await;
                break;
            }
        }
    }

    hello_acked
}

fn dispatch_server_message(
    runtime: Arc<AgentRuntime>,
    msg: ServerToAgent,
    json_tx: mpsc::Sender<AgentToServer>,
    bin_tx: mpsc::Sender<PtyBinaryFrame>,
) {
    match msg {
        ServerToAgent::HelloAck { .. } => {}
        ServerToAgent::HeartbeatAck { server_time } => {
            debug!(%server_time, "received HeartbeatAck");
        }
        ServerToAgent::RequestInventory => {
            tokio::spawn(async move {
                let fresh = runtime.collect_inventory().await;
                *runtime.last_inventory.lock().await = Some(fresh.clone());
                let _ = json_tx
                    .send(AgentToServer::InventoryUpdated {
                        workspace_path: fresh.workspace_path,
                        git: fresh.git,
                        harnesses: fresh.harnesses,
                        secret_slots: fresh.secret_slots,
                        gortex: fresh.gortex,
                    })
                    .await;
            });
        }
        ServerToAgent::SyncSetup {
            profile,
            brain_mcp_url,
        } => {
            tokio::spawn(async move {
                let gortex_avail = runtime
                    .last_inventory
                    .lock()
                    .await
                    .as_ref()
                    .and_then(|i| i.gortex.as_ref())
                    .is_some_and(|g| g.available);
                let ack =
                    runtime
                        .setup_manager
                        .apply_setup(&profile, Some(&brain_mcp_url), gortex_avail);
                let _ = json_tx.send(ack).await;
            });
        }
        ServerToAgent::StartTurn {
            thread_id,
            turn_id,
            prompt,
            harness_id,
            model,
            effort,
            permission_mode,
            osbx_account_slot,
            cwd,
            native_session_id,
            system_prompt_append,
            env,
        } => {
            tokio::spawn(async move {
                let Some(adapter) = runtime.harness_registry.get(&harness_id) else {
                    let _ = json_tx
                        .send(AgentToServer::TurnEvent {
                            thread_id,
                            turn_id,
                            event: TurnEvent::TurnError {
                                code: "unknown_harness".to_owned(),
                                message: format!("harness '{harness_id}' is not supported"),
                                recoverable: false,
                            },
                        })
                        .await;
                    return;
                };

                let binary_path = {
                    let cached = runtime
                        .discovered_harnesses
                        .read()
                        .await
                        .get(&harness_id)
                        .cloned();
                    match cached {
                        Some(p) => p,
                        None => {
                            let inv = runtime.collect_inventory().await;
                            inv.harnesses
                                .into_iter()
                                .find(|h| h.id == harness_id)
                                .map(|h| PathBuf::from(h.binary_path))
                                .unwrap_or_else(|| PathBuf::from(&harness_id))
                        }
                    }
                };

                let resolved_cwd = match runtime.git.validate_cwd(&cwd) {
                    Ok(p) => p,
                    Err(err) => {
                        let _ = json_tx
                            .send(AgentToServer::TurnEvent {
                                thread_id,
                                turn_id,
                                event: TurnEvent::TurnError {
                                    code: err.code,
                                    message: err.message,
                                    recoverable: false,
                                },
                            })
                            .await;
                        return;
                    }
                };

                let resolved_slot = runtime.resolve_account_slot(osbx_account_slot).await;

                let ctx = TurnContext {
                    thread_id,
                    turn_id,
                    prompt,
                    binary_path,
                    model,
                    effort,
                    permission_mode,
                    osbx_account_slot: resolved_slot,
                    proxy_url: runtime.config.proxy_url.clone(),
                    cwd: resolved_cwd,
                    native_session_id,
                    system_prompt_append,
                    env,
                    mcp_bridge_url: runtime.config.mcp_bridge_url(),
                };

                let (ev_tx, mut ev_rx) = mpsc::channel::<TurnEvent>(128);
                match adapter.start_turn(ctx, ev_tx).await {
                    Ok(handle) => {
                        runtime
                            .turn_registry
                            .register(thread_id, turn_id, handle)
                            .await;
                        let turn_reg = runtime.turn_registry.clone();
                        tokio::spawn(async move {
                            while let Some(event) = ev_rx.recv().await {
                                let is_done = matches!(
                                    event,
                                    TurnEvent::TurnComplete { .. } | TurnEvent::TurnError { .. }
                                );
                                let _ = json_tx
                                    .send(AgentToServer::TurnEvent {
                                        thread_id,
                                        turn_id,
                                        event,
                                    })
                                    .await;
                                if is_done {
                                    break;
                                }
                            }
                            turn_reg.remove(thread_id, turn_id).await;
                        });
                    }
                    Err(err) => {
                        let _ = json_tx
                            .send(AgentToServer::TurnEvent {
                                thread_id,
                                turn_id,
                                event: TurnEvent::TurnError {
                                    code: "harness_start_failed".to_owned(),
                                    message: err.to_string(),
                                    recoverable: false,
                                },
                            })
                            .await;
                    }
                }
            });
        }
        ServerToAgent::SteerTurn {
            thread_id,
            turn_id,
            message,
        } => {
            tokio::spawn(async move {
                if let Err(err) = runtime
                    .turn_registry
                    .steer(thread_id, turn_id, message)
                    .await
                {
                    warn!(%thread_id, %turn_id, "SteerTurn failed: {err}");
                }
            });
        }
        ServerToAgent::InterruptTurn { thread_id, turn_id } => {
            tokio::spawn(async move {
                if let Err(err) = runtime.turn_registry.interrupt(thread_id, turn_id).await {
                    warn!(%thread_id, %turn_id, "InterruptTurn failed: {err}");
                }
            });
        }
        ServerToAgent::AnswerPrompt {
            thread_id,
            turn_id,
            request_id,
            approved,
            answer,
            selected_options,
            payload,
        } => {
            tokio::spawn(async move {
                let ans = PromptAnswer {
                    request_id,
                    approved,
                    answer,
                    selected_options,
                    payload,
                };
                if let Err(err) = runtime
                    .turn_registry
                    .answer_prompt(thread_id, turn_id, ans)
                    .await
                {
                    warn!(%thread_id, %turn_id, "AnswerPrompt failed: {err}");
                }
            });
        }
        ServerToAgent::CreateWorktree {
            req_id,
            thread_id,
            branch,
            base_ref,
            path,
            track_with_gortex,
        } => {
            tokio::spawn(async move {
                let res = runtime
                    .git
                    .create_worktree(
                        thread_id,
                        &branch,
                        base_ref.as_deref(),
                        path.as_deref(),
                        track_with_gortex,
                    )
                    .await;
                let _ = json_tx
                    .send(AgentToServer::CreateWorktreeResponse {
                        req_id,
                        outcome: RpcOutcome::from(res),
                    })
                    .await;
            });
        }
        ServerToAgent::RemoveWorktree {
            req_id,
            path,
            force,
        } => {
            tokio::spawn(async move {
                let res = runtime.git.remove_worktree(&path, force).await;
                let _ = json_tx
                    .send(AgentToServer::RemoveWorktreeResponse {
                        req_id,
                        outcome: RpcOutcome::from(res),
                    })
                    .await;
            });
        }
        ServerToAgent::ListWorktrees { req_id } => {
            tokio::spawn(async move {
                let res = runtime.git.list_worktrees().await;
                let _ = json_tx
                    .send(AgentToServer::ListWorktreesResponse {
                        req_id,
                        outcome: RpcOutcome::from(res),
                    })
                    .await;
            });
        }
        ServerToAgent::GitStatus { req_id, cwd } => {
            tokio::spawn(async move {
                let res = runtime.git.git_status(&cwd).await;
                let _ = json_tx
                    .send(AgentToServer::GitStatusResponse {
                        req_id,
                        outcome: RpcOutcome::from(res),
                    })
                    .await;
            });
        }
        ServerToAgent::GitDiff {
            req_id,
            cwd,
            base_ref,
            staged,
            paths,
            max_bytes,
        } => {
            tokio::spawn(async move {
                let res = runtime
                    .git
                    .git_diff(&cwd, base_ref.as_deref(), staged, &paths, max_bytes)
                    .await;
                let _ = json_tx
                    .send(AgentToServer::GitDiffResponse {
                        req_id,
                        outcome: RpcOutcome::from(res),
                    })
                    .await;
            });
        }
        ServerToAgent::GitLog {
            req_id,
            cwd,
            limit,
            ref_name,
        } => {
            tokio::spawn(async move {
                let res = runtime.git.git_log(&cwd, limit, ref_name.as_deref()).await;
                let _ = json_tx
                    .send(AgentToServer::GitLogResponse {
                        req_id,
                        outcome: RpcOutcome::from(res),
                    })
                    .await;
            });
        }
        ServerToAgent::ReadFile {
            req_id,
            cwd,
            path,
            start_line,
            end_line,
            max_bytes,
        } => {
            tokio::spawn(async move {
                let res = runtime
                    .git
                    .read_file(&cwd, &path, start_line, end_line, max_bytes)
                    .await;
                let _ = json_tx
                    .send(AgentToServer::ReadFileResponse {
                        req_id,
                        outcome: RpcOutcome::from(res),
                    })
                    .await;
            });
        }
        ServerToAgent::ListTree {
            req_id,
            cwd,
            path,
            max_depth,
            max_entries,
            include_hidden,
        } => {
            tokio::spawn(async move {
                let res = runtime
                    .git
                    .list_tree(
                        &cwd,
                        path.as_deref(),
                        max_depth,
                        max_entries,
                        include_hidden,
                    )
                    .await;
                let _ = json_tx
                    .send(AgentToServer::ListTreeResponse {
                        req_id,
                        outcome: RpcOutcome::from(res),
                    })
                    .await;
            });
        }
        ServerToAgent::PtyOpen {
            pty_id,
            cwd,
            cols,
            rows,
            shell,
            env,
        } => {
            tokio::spawn(async move {
                if let Err(err) = runtime
                    .pty_manager
                    .open(
                        pty_id,
                        &cwd,
                        cols,
                        rows,
                        shell.as_deref(),
                        &env,
                        json_tx.clone(),
                        bin_tx,
                    )
                    .await
                {
                    let _ = json_tx
                        .send(AgentToServer::PtyClosed {
                            pty_id,
                            exit_code: None,
                            reason: Some(err.to_string()),
                        })
                        .await;
                }
            });
        }
        ServerToAgent::PtyResize { pty_id, cols, rows } => {
            tokio::spawn(async move {
                if let Err(err) = runtime.pty_manager.resize(pty_id, cols, rows).await {
                    debug!(%pty_id, "PtyResize failed: {err}");
                }
            });
        }
        ServerToAgent::PtyClose { pty_id } => {
            tokio::spawn(async move {
                runtime.pty_manager.close(pty_id).await;
            });
        }
        ServerToAgent::McpResponse {
            req_id,
            jsonrpc_payload,
            error,
        } => {
            tokio::spawn(async move {
                runtime
                    .mcp_bridge
                    .deliver_response(req_id, jsonrpc_payload, error)
                    .await;
            });
        }
        ServerToAgent::GortexHttpProxy {
            req_id,
            method,
            path,
            query,
            headers,
            body,
        } => {
            tokio::spawn(async move {
                let resp = runtime
                    .gortex
                    .handle_http_proxy(
                        req_id,
                        &method,
                        &path,
                        query.as_deref(),
                        &headers,
                        body.as_deref(),
                    )
                    .await;
                let _ = json_tx.send(resp).await;
            });
        }
        ServerToAgent::GortexSetHookMode { req_id, mode } => {
            tokio::spawn(async move {
                let (status, error) = runtime.gortex.set_hook_mode(mode).await;
                let _ = json_tx
                    .send(AgentToServer::GortexCommandResponse {
                        req_id,
                        status: status.clone(),
                        error,
                    })
                    .await;
                let _ = json_tx
                    .send(AgentToServer::GortexStatusUpdate { status })
                    .await;
            });
        }
        ServerToAgent::GortexTrackPath { req_id, path } => {
            tokio::spawn(async move {
                let (status, error) = match runtime.git.validate_cwd(&path) {
                    Ok(valid_path) => runtime.gortex.track_path(&valid_path).await,
                    Err(rpc_err) => {
                        let mut st = runtime.gortex.probe_status().await;
                        st.error = Some(rpc_err.message.clone());
                        (st, Some(rpc_err.message))
                    }
                };
                let _ = json_tx
                    .send(AgentToServer::GortexCommandResponse {
                        req_id,
                        status: status.clone(),
                        error,
                    })
                    .await;
                let _ = json_tx
                    .send(AgentToServer::GortexStatusUpdate { status })
                    .await;
            });
        }
        ServerToAgent::GortexRefreshStatus { req_id } => {
            tokio::spawn(async move {
                let status = runtime.gortex.probe_status().await;
                let _ = json_tx
                    .send(AgentToServer::GortexCommandResponse {
                        req_id,
                        status: status.clone(),
                        error: status.error.clone(),
                    })
                    .await;
                let _ = json_tx
                    .send(AgentToServer::GortexStatusUpdate { status })
                    .await;
            });
        }
    }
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
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn event_ring_buffer_bounds_capacity_and_replays_from_seq() {
        let mut ring = EventRingBuffer::new(3);
        let tid = Uuid::new_v4();
        let turn_id = Uuid::new_v4();

        for seq in 1..=5 {
            ring.push(AgentWsEnvelope::new(
                seq,
                None,
                AgentToServer::TurnEvent {
                    thread_id: tid,
                    turn_id,
                    event: TurnEvent::AssistantDelta {
                        text: format!("chunk-{seq}"),
                    },
                },
            ));
        }

        assert_eq!(ring.len(), 3);
        let replayed = ring.replay_from(4);
        assert_eq!(replayed.len(), 2);
        assert_eq!(replayed[0].seq, 4);
        assert_eq!(replayed[1].seq, 5);

        let all = ring.replay_from(1);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].seq, 3);
    }
}
