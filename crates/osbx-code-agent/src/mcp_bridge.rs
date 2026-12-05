use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use osbx_code_proto::{
    AgentToServer, JSONRPC_INTERNAL_ERROR, JsonRpcError, JsonRpcId, JsonRpcResponse,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, RwLock, mpsc, oneshot};
use tracing::{debug, info, warn};
use uuid::Uuid;

const DEFAULT_MCP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct McpBridgeResponse {
    pub jsonrpc_payload: Value,
    pub error: Option<String>,
}

/// Shared handle connecting the loopback HTTP MCP server (`127.0.0.1:<port>/mcp`)
/// to the active WebSocket control tunnel.
#[derive(Clone)]
pub struct McpBridgeHandle {
    pending: Arc<Mutex<HashMap<Uuid, oneshot::Sender<McpBridgeResponse>>>>,
    ws_tx: Arc<RwLock<Option<mpsc::Sender<AgentToServer>>>>,
    timeout: Duration,
}

impl Default for McpBridgeHandle {
    fn default() -> Self {
        Self::new(DEFAULT_MCP_TIMEOUT)
    }
}

impl McpBridgeHandle {
    pub fn new(timeout: Duration) -> Self {
        Self {
            pending: Arc::new(Mutex::new(HashMap::new())),
            ws_tx: Arc::new(RwLock::new(None)),
            timeout,
        }
    }

    pub async fn attach_ws(&self, tx: mpsc::Sender<AgentToServer>) {
        *self.ws_tx.write().await = Some(tx);
    }

    pub async fn detach_ws(&self) {
        *self.ws_tx.write().await = None;
        let mut pending = self.pending.lock().await;
        for (_, sender) in pending.drain() {
            let _ = sender.send(McpBridgeResponse {
                jsonrpc_payload: Value::Null,
                error: Some("sandbox agent disconnected from server".to_owned()),
            });
        }
    }

    pub async fn deliver_response(
        &self,
        req_id: Uuid,
        jsonrpc_payload: Value,
        error: Option<String>,
    ) {
        let sender = self.pending.lock().await.remove(&req_id);
        if let Some(tx) = sender {
            let _ = tx.send(McpBridgeResponse {
                jsonrpc_payload,
                error,
            });
        } else {
            debug!(%req_id, "received McpResponse for unknown or timed-out req_id");
        }
    }

    async fn forward_request(
        &self,
        brain_scope: Option<String>,
        thread_id: Option<Uuid>,
        payload: Value,
    ) -> Result<Value, (StatusCode, Box<JsonRpcResponse>)> {
        let rpc_id = extract_rpc_id(&payload);

        let ws_sender = self.ws_tx.read().await.clone();
        let Some(ws_tx) = ws_sender else {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                Box::new(JsonRpcResponse::error(
                    rpc_id,
                    JsonRpcError::internal_error(
                        "sandbox agent is not currently connected to osbx-code-server",
                    ),
                )),
            ));
        };

        let req_id = Uuid::new_v4();
        let (resp_tx, resp_rx) = oneshot::channel();
        self.pending.lock().await.insert(req_id, resp_tx);

        let msg = AgentToServer::McpRequest {
            req_id,
            brain_scope,
            thread_id,
            jsonrpc_payload: payload,
        };

        if ws_tx.send(msg).await.is_err() {
            self.pending.lock().await.remove(&req_id);
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                Box::new(JsonRpcResponse::error(
                    rpc_id,
                    JsonRpcError::internal_error("failed to enqueue MCP request onto WS tunnel"),
                )),
            ));
        }

        match tokio::time::timeout(self.timeout, resp_rx).await {
            Ok(Ok(resp)) => {
                if let Some(err_msg) = resp.error {
                    if resp.jsonrpc_payload.is_object()
                        && resp.jsonrpc_payload.get("jsonrpc").is_some()
                    {
                        return Ok(resp.jsonrpc_payload);
                    }
                    return Err((
                        StatusCode::BAD_GATEWAY,
                        Box::new(JsonRpcResponse::error(
                            rpc_id,
                            JsonRpcError::new(JSONRPC_INTERNAL_ERROR, err_msg),
                        )),
                    ));
                }
                Ok(resp.jsonrpc_payload)
            }
            Ok(Err(_)) => Err((
                StatusCode::BAD_GATEWAY,
                Box::new(JsonRpcResponse::error(
                    rpc_id,
                    JsonRpcError::internal_error("MCP response channel closed unexpectedly"),
                )),
            )),
            Err(_) => {
                self.pending.lock().await.remove(&req_id);
                Err((
                    StatusCode::GATEWAY_TIMEOUT,
                    Box::new(JsonRpcResponse::error(
                        rpc_id,
                        JsonRpcError::internal_error(format!(
                            "Brain MCP request timed out after {}s",
                            self.timeout.as_secs()
                        )),
                    )),
                ))
            }
        }
    }
}

pub fn build_router(handle: McpBridgeHandle) -> Router {
    Router::new()
        .route("/mcp", post(handle_mcp_post))
        .route("/health", get(handle_health))
        .with_state(handle)
}

/// Starts the local Brain MCP bridge strictly bound to `127.0.0.1:<port>`.
pub async fn spawn_mcp_bridge(
    port: u16,
    handle: McpBridgeHandle,
) -> Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    let bind_addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("failed to bind local Brain MCP bridge on {bind_addr}"))?;
    let actual_addr = listener.local_addr()?;
    info!(addr = %actual_addr, "local Brain MCP bridge listening");

    let app = build_router(handle);
    let task = tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, app).await {
            warn!("local Brain MCP bridge exited with error: {err}");
        }
    });

    Ok((actual_addr, task))
}

async fn handle_health(State(handle): State<McpBridgeHandle>) -> impl IntoResponse {
    let connected = handle.ws_tx.read().await.is_some();
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "connected": connected
        })),
    )
}

async fn handle_mcp_post(
    State(handle): State<McpBridgeHandle>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> impl IntoResponse {
    // Handle JSON-RPC notifications (no `id` field) gracefully per MCP Streamable HTTP spec.
    let is_notification = payload.get("id").is_none() && payload.get("method").is_some();
    let brain_scope = headers
        .get("x-osbx-brain-scope")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let thread_id = headers
        .get("x-osbx-thread-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s).ok());

    if is_notification {
        // Still forward notifications if connected, then immediately return 202 Accepted.
        if let Some(ws_tx) = handle.ws_tx.read().await.clone() {
            let _ = ws_tx
                .send(AgentToServer::McpRequest {
                    req_id: Uuid::new_v4(),
                    brain_scope,
                    thread_id,
                    jsonrpc_payload: payload,
                })
                .await;
        }
        return (StatusCode::ACCEPTED, Json(Value::Null)).into_response();
    }

    match handle
        .forward_request(brain_scope, thread_id, payload)
        .await
    {
        Ok(resp_body) => (StatusCode::OK, Json(resp_body)).into_response(),
        Err((status, err_resp)) => (status, Json(*err_resp)).into_response(),
    }
}

fn extract_rpc_id(payload: &Value) -> JsonRpcId {
    match payload.get("id") {
        Some(Value::Number(n)) => n.as_i64().map(JsonRpcId::Number).unwrap_or(JsonRpcId::Null),
        Some(Value::String(s)) => JsonRpcId::String(s.clone()),
        _ => JsonRpcId::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mcp_bridge_tunnels_jsonrpc_and_correlates_by_req_id() {
        let handle = McpBridgeHandle::new(Duration::from_secs(5));
        let (addr, server_task) = spawn_mcp_bridge(0, handle.clone()).await.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = format!("http://{addr}/mcp");

        // 1. Disconnected returns 503 JSON-RPC error
        let disconnected_resp = client
            .post(&url)
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
            .send()
            .await
            .unwrap();
        assert_eq!(disconnected_resp.status(), StatusCode::SERVICE_UNAVAILABLE);

        // 2. Attach WS channel and simulate server Brain MCP response
        let (ws_tx, mut ws_rx) = mpsc::channel(16);
        handle.attach_ws(ws_tx).await;

        let handle_responder = handle.clone();
        let responder = tokio::spawn(async move {
            let msg = ws_rx.recv().await.unwrap();
            match msg {
                AgentToServer::McpRequest {
                    req_id,
                    brain_scope,
                    jsonrpc_payload,
                    ..
                } => {
                    assert_eq!(brain_scope.as_deref(), Some("osbx-eco"));
                    assert_eq!(jsonrpc_payload["method"], "tools/list");
                    handle_responder
                        .deliver_response(
                            req_id,
                            json!({
                                "jsonrpc": "2.0",
                                "id": 42,
                                "result": { "tools": [{"name": "orient"}] }
                            }),
                            None,
                        )
                        .await;
                }
                other => panic!("unexpected ws message: {other:?}"),
            }
        });

        let ok_resp = client
            .post(&url)
            .header("x-osbx-brain-scope", "osbx-eco")
            .json(&json!({"jsonrpc": "2.0", "id": 42, "method": "tools/list"}))
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        let body: Value = ok_resp.json().await.unwrap();
        assert_eq!(body["id"], 42);
        assert_eq!(body["result"]["tools"][0]["name"], "orient");

        responder.await.unwrap();
        server_task.abort();
    }

    #[tokio::test]
    async fn mcp_bridge_times_out_cleanly() {
        let handle = McpBridgeHandle::new(Duration::from_millis(120));
        let (addr, server_task) = spawn_mcp_bridge(0, handle.clone()).await.unwrap();
        let (ws_tx, _ws_rx) = mpsc::channel(16);
        handle.attach_ws(ws_tx).await;

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .post(format!("http://{addr}/mcp"))
            .json(&json!({"jsonrpc": "2.0", "id": "req-timeout", "method": "tools/call"}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::GATEWAY_TIMEOUT);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["id"], "req-timeout");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("timed out")
        );

        server_task.abort();
    }
}
