//! Browser realtime WebSocket endpoint (`/api/v1/events/ws`) with thread event replay
//! and interactive PTY multiplexing (both JSON base64 and raw binary `PtyBinaryFrame`).

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use axum::routing::get;
use base64::Engine;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{RwLock, mpsc};
use uuid::Uuid;

use osbx_code_proto::{
    BrowserCommand, BrowserEvent, PtyBinaryFrame, PtyFrameKind, ServerToAgent, WorktreeMode,
};

use crate::auth::AuthPrincipal;
use crate::db::{fetch_thread, turn_event_from_row};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new().route("/events/ws", get(browser_ws_upgrade))
}

async fn browser_ws_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
) -> Response {
    ws.on_upgrade(move |socket| handle_browser_socket(socket, state))
}

#[derive(Default)]
struct ClientSubscriptions {
    threads: HashSet<Uuid>,
    brains: HashSet<Uuid>,
    sandboxes: HashSet<Uuid>,
    ptys: HashSet<Uuid>,
}

async fn handle_browser_socket(socket: WebSocket, state: AppState) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (direct_tx, mut direct_rx) = mpsc::channel::<Message>(256);
    let subs = Arc::new(RwLock::new(ClientSubscriptions::default()));

    let mut broadcast_rx = state.browser_hub.subscribe();
    let subs_writer = Arc::clone(&subs);

    // Outbound task: delivers direct replies/replays and filtered broadcast events.
    let writer_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                Some(msg) = direct_rx.recv() => {
                    if ws_tx.send(msg).await.is_err() {
                        break;
                    }
                }
                recv = broadcast_rx.recv() => {
                    match recv {
                        Ok(event) => {
                            if should_deliver(&subs_writer, &event).await
                                && let Ok(text) = serde_json::to_string(&event)
                                && ws_tx.send(Message::Text(text.into())).await.is_err()
                            {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    // Inbound loop from browser client.
    while let Some(Ok(msg)) = ws_rx.next().await {
        match msg {
            Message::Text(text) => match serde_json::from_str::<BrowserCommand>(&text) {
                Ok(cmd) => {
                    handle_browser_command(&state, &subs, &direct_tx, cmd).await;
                }
                Err(err) => {
                    send_browser_error(&direct_tx, "invalid_command", err.to_string()).await;
                }
            },
            Message::Binary(bytes) => match PtyBinaryFrame::decode(&bytes) {
                Ok(frame) if frame.kind == PtyFrameKind::Input => {
                    if let Err(err) = state
                        .agent_hub
                        .send_pty_input(frame.pty_id, frame.data)
                        .await
                    {
                        send_browser_error(&direct_tx, "pty_input_error", err.to_string()).await;
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    send_browser_error(&direct_tx, "invalid_pty_frame", err.to_string()).await;
                }
            },
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) => {}
        }
    }

    writer_task.abort();

    // Clean up any PTYs opened by this browser client when it disconnects.
    let owned_ptys: Vec<Uuid> = subs.read().await.ptys.iter().copied().collect();
    for pty_id in owned_ptys {
        if let Some(sandbox_id) = state.agent_hub.pty_sandbox(pty_id) {
            let _ = state
                .agent_hub
                .send_command(sandbox_id, ServerToAgent::PtyClose { pty_id })
                .await;
            state.agent_hub.unregister_pty(pty_id);
        }
    }
}

async fn handle_browser_command(
    state: &AppState,
    subs: &Arc<RwLock<ClientSubscriptions>>,
    direct_tx: &mpsc::Sender<Message>,
    cmd: BrowserCommand,
) {
    match cmd {
        BrowserCommand::SubscribeThread {
            thread_id,
            after_seq,
        } => {
            subs.write().await.threads.insert(thread_id);
            // Replay missed turn events if `after_seq` was provided.
            if let Some(seq) = after_seq {
                let rows = sqlx::query(
                    r#"
                    SELECT id, turn_id, thread_id, seq, event_type, payload, created_at
                    FROM turn_events
                    WHERE thread_id = $1 AND seq > $2
                    ORDER BY seq ASC
                    LIMIT 500
                    "#,
                )
                .bind(thread_id)
                .bind(seq)
                .fetch_all(&state.db)
                .await
                .unwrap_or_default();

                for row in &rows {
                    if let Ok(rec) = turn_event_from_row(row) {
                        let ev = BrowserEvent::TurnEvent {
                            thread_id: rec.thread_id,
                            turn_id: rec.turn_id,
                            seq: rec.seq,
                            event: rec.payload,
                        };
                        if let Ok(text) = serde_json::to_string(&ev) {
                            let _ = direct_tx.send(Message::Text(text.into())).await;
                        }
                    }
                }
            }
        }
        BrowserCommand::UnsubscribeThread { thread_id } => {
            subs.write().await.threads.remove(&thread_id);
        }
        BrowserCommand::SubscribeBrain { brain_id } => {
            subs.write().await.brains.insert(brain_id);
        }
        BrowserCommand::SubscribeSandbox { sandbox_id } => {
            subs.write().await.sandboxes.insert(sandbox_id);
        }
        BrowserCommand::PtyOpen {
            sandbox_id,
            thread_id,
            pty_id,
            cols,
            rows,
            cwd,
        } => {
            let resolved_cwd = match cwd {
                Some(c) if !c.trim().is_empty() => c,
                _ => {
                    if let Some(tid) = thread_id
                        && let Ok(thread) = fetch_thread(&state.db, tid).await
                        && thread.worktree_mode == WorktreeMode::Worktree
                        && let Some(wt) = thread.worktree_path
                    {
                        wt
                    } else {
                        state
                            .agent_hub
                            .get_workspace_path(sandbox_id)
                            .unwrap_or_else(|| "/workspace".to_owned())
                    }
                }
            };

            state.agent_hub.register_pty(pty_id, sandbox_id);
            subs.write().await.ptys.insert(pty_id);

            if let Err(err) = state
                .agent_hub
                .send_command(
                    sandbox_id,
                    ServerToAgent::PtyOpen {
                        pty_id,
                        cwd: resolved_cwd,
                        cols,
                        rows,
                        shell: None,
                        env: BTreeMap::new(),
                    },
                )
                .await
            {
                state.agent_hub.unregister_pty(pty_id);
                subs.write().await.ptys.remove(&pty_id);
                send_browser_error(direct_tx, "pty_open_failed", err.to_string()).await;
            }
        }
        BrowserCommand::PtyInput {
            pty_id,
            data_base64,
        } => match base64::engine::general_purpose::STANDARD.decode(&data_base64) {
            Ok(decoded) => {
                if let Err(err) = state
                    .agent_hub
                    .send_pty_input(pty_id, Bytes::from(decoded))
                    .await
                {
                    send_browser_error(direct_tx, "pty_input_failed", err.to_string()).await;
                }
            }
            Err(err) => {
                send_browser_error(
                    direct_tx,
                    "invalid_base64",
                    format!("invalid PTY base64 payload: {err}"),
                )
                .await;
            }
        },
        BrowserCommand::PtyResize { pty_id, cols, rows } => {
            if let Some(sandbox_id) = state.agent_hub.pty_sandbox(pty_id) {
                let _ = state
                    .agent_hub
                    .send_command(sandbox_id, ServerToAgent::PtyResize { pty_id, cols, rows })
                    .await;
            }
        }
        BrowserCommand::PtyClose { pty_id } => {
            subs.write().await.ptys.remove(&pty_id);
            if let Some(sandbox_id) = state.agent_hub.pty_sandbox(pty_id) {
                let _ = state
                    .agent_hub
                    .send_command(sandbox_id, ServerToAgent::PtyClose { pty_id })
                    .await;
                state.agent_hub.unregister_pty(pty_id);
            }
        }
        BrowserCommand::Ping => {
            if let Ok(text) = serde_json::to_string(&BrowserEvent::Pong) {
                let _ = direct_tx.send(Message::Text(text.into())).await;
            }
        }
    }
}

async fn should_deliver(subs: &Arc<RwLock<ClientSubscriptions>>, event: &BrowserEvent) -> bool {
    let guard = subs.read().await;
    match event {
        // PTY events are strictly scoped to clients that opened/subscribed to that PTY.
        BrowserEvent::PtyOutput { pty_id, .. } | BrowserEvent::PtyClosed { pty_id, .. } => {
            guard.ptys.contains(pty_id)
        }
        // TurnEvent streams are delivered if client subscribed to the thread (or has no thread filter yet).
        BrowserEvent::TurnEvent { thread_id, .. } => {
            guard.threads.is_empty() || guard.threads.contains(thread_id)
        }
        // Global workspace updates (sandbox status, thread updates, brain indexing, gortex) are always useful to the UI.
        BrowserEvent::ThreadUpdated { .. }
        | BrowserEvent::TurnUpdated { .. }
        | BrowserEvent::SandboxStatusChanged { .. }
        | BrowserEvent::SandboxUpdated { .. }
        | BrowserEvent::GortexStatusUpdated { .. }
        | BrowserEvent::IndexJobUpdated { .. }
        | BrowserEvent::BrainUpdated { .. }
        | BrowserEvent::Error { .. }
        | BrowserEvent::Pong => true,
    }
}

async fn send_browser_error(tx: &mpsc::Sender<Message>, code: &str, message: String) {
    let ev = BrowserEvent::Error {
        code: code.to_owned(),
        message,
    };
    if let Ok(text) = serde_json::to_string(&ev) {
        let _ = tx.send(Message::Text(text.into())).await;
    }
}
