use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use async_trait::async_trait;
use osbx_code_proto::{HarnessCapabilities, PromptOption, PromptRequestKind, TurnEvent, TurnUsage};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::config::AGENT_VERSION;
use crate::harness::{
    ActiveTurnHandle, HarnessAdapter, HarnessProbeResult, PromptAnswer, TurnContext, TurnControl,
    effort_as_str, proxy_url_with_slot, send_sigint,
};

#[derive(Debug, Default)]
pub struct AgyAdapter;

#[async_trait]
impl HarnessAdapter for AgyAdapter {
    fn id(&self) -> &'static str {
        "agy"
    }

    fn display_name(&self) -> &'static str {
        "Antigravity (agy)"
    }

    fn protocol(&self) -> &'static str {
        "acp"
    }

    async fn probe(&self, binary: &Path) -> Result<HarnessProbeResult> {
        let version = match tokio::time::timeout(
            Duration::from_secs(5),
            Command::new(binary).arg("--version").output(),
        )
        .await
        {
            Ok(Ok(out)) if out.status.success() => {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if s.is_empty() { None } else { Some(s) }
            }
            _ => None,
        };

        Ok(HarnessProbeResult {
            version,
            capabilities: HarnessCapabilities {
                supports_streaming: true,
                supports_thinking: true,
                supports_resume: true,
                supports_steering: true,
                supports_permissions: true,
                supports_mcp: true,
                models: vec![
                    "gemini-2.5-pro".to_owned(),
                    "gemini-2.5-flash".to_owned(),
                    "claude-sonnet-4-6".to_owned(),
                ],
            },
        })
    }

    async fn start_turn(
        &self,
        ctx: TurnContext,
        events: mpsc::Sender<TurnEvent>,
    ) -> Result<ActiveTurnHandle> {
        let args = build_agy_args(&ctx);
        let mut cmd = Command::new(&ctx.binary_path);
        cmd.args(&args)
            .current_dir(&ctx.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        for (k, v) in &ctx.env {
            cmd.env(k, v);
        }

        if let Some(slot) = &ctx.osbx_account_slot
            && !slot.trim().is_empty()
        {
            let routed = proxy_url_with_slot(ctx.proxy_url.as_deref(), slot.trim());
            cmd.env("HTTPS_PROXY", &routed);
            cmd.env("https_proxy", &routed);
            cmd.env("HTTP_PROXY", &routed);
            cmd.env("http_proxy", &routed);
        }

        let mut child = cmd.spawn().with_context(|| {
            format!(
                "failed to spawn Antigravity (agy) binary at {}",
                ctx.binary_path.display()
            )
        })?;

        let child_pid = child.id();
        let mut stdin = child
            .stdin
            .take()
            .context("failed to capture agy ACP stdin")?;
        let stdout = child
            .stdout
            .take()
            .context("failed to capture agy ACP stdout")?;
        let stderr = child
            .stderr
            .take()
            .context("failed to capture agy ACP stderr")?;

        let (control_tx, mut control_rx) = mpsc::channel::<TurnControl>(32);

        tokio::spawn(async move {
            let stderr_task = tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                let mut lines = Vec::new();
                while let Ok(Some(line)) = reader.next_line().await {
                    debug!(harness = "agy", stderr = %line);
                    if lines.len() < 40 {
                        lines.push(line);
                    }
                }
                lines.join("\n")
            });

            let mut stdout_lines = BufReader::new(stdout).lines();
            let mut parser = AcpMessageParser::new(ctx.native_session_id.clone());
            let mut next_rpc_id: i64 = 1;
            let mut pending_prompt_rpc_id: Option<i64> = None;
            let mut terminal_emitted = false;
            let mut interrupted = false;

            // Step 1: Send ACP `initialize` request (id = 1)
            let init_id = next_rpc_id;
            next_rpc_id += 1;
            let init_req = json!({
                "jsonrpc": "2.0",
                "id": init_id,
                "method": "initialize",
                "params": {
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": { "readTextFile": false, "writeTextFile": false },
                        "terminal": false
                    },
                    "clientInfo": {
                        "name": "osbx-code-agent",
                        "version": AGENT_VERSION
                    }
                }
            });
            if let Err(err) = write_jsonrpc_line(&mut stdin, &init_req).await {
                let _ = events
                    .send(TurnEvent::TurnError {
                        code: "agy_stdin_error".to_owned(),
                        message: format!("failed to send ACP initialize: {err}"),
                        recoverable: false,
                    })
                    .await;
                let _ = child.kill().await;
                return;
            }

            let mut session_create_rpc_id: Option<i64> = None;
            let mut session_ready = false;

            loop {
                tokio::select! {
                    line_res = stdout_lines.next_line() => {
                        match line_res {
                            Ok(Some(line)) => {
                                let trimmed = line.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                                    debug!("ignoring non-JSON ACP line from agy: {trimmed}");
                                    continue;
                                };

                                // Check handshake RPC responses (initialize / session/new / session/load)
                                if let Some(resp_id) = msg.get("id").and_then(Value::as_i64)
                                    && msg.get("method").is_none()
                                {
                                    if resp_id == init_id {
                                        if let Some(err_obj) = msg.get("error") {
                                            let _ = events.send(TurnEvent::TurnError {
                                                code: "acp_initialize_error".to_owned(),
                                                message: format_rpc_error(err_obj),
                                                recoverable: false,
                                            }).await;
                                            terminal_emitted = true;
                                            break;
                                        }
                                        // Step 2: session/load (if resuming) or session/new
                                        let sess_id = next_rpc_id;
                                        next_rpc_id += 1;
                                        session_create_rpc_id = Some(sess_id);
                                        let sess_req = build_session_open_request(sess_id, &ctx);
                                        if let Err(err) = write_jsonrpc_line(&mut stdin, &sess_req).await {
                                            let _ = events.send(TurnEvent::TurnError {
                                                code: "agy_stdin_error".to_owned(),
                                                message: format!("failed to open ACP session: {err}"),
                                                recoverable: false,
                                            }).await;
                                            terminal_emitted = true;
                                            break;
                                        }
                                        continue;
                                    }

                                    if Some(resp_id) == session_create_rpc_id {
                                        if let Some(err_obj) = msg.get("error") {
                                            // If session/load failed, fallback once to session/new
                                            if ctx.native_session_id.is_some() && !session_ready {
                                                debug!("ACP session/load failed ({}), falling back to session/new", format_rpc_error(err_obj));
                                                session_ready = true;
                                                let fallback_id = next_rpc_id;
                                                next_rpc_id += 1;
                                                session_create_rpc_id = Some(fallback_id);
                                                let new_req = build_session_new_request(fallback_id, &ctx);
                                                if write_jsonrpc_line(&mut stdin, &new_req).await.is_ok() {
                                                    continue;
                                                }
                                            }
                                            let _ = events.send(TurnEvent::TurnError {
                                                code: "acp_session_error".to_owned(),
                                                message: format_rpc_error(err_obj),
                                                recoverable: false,
                                            }).await;
                                            terminal_emitted = true;
                                            break;
                                        }

                                        if let Some(sid) = msg
                                            .get("result")
                                            .and_then(|r| r.get("sessionId").or_else(|| r.get("conversationId")))
                                            .and_then(Value::as_str)
                                        {
                                            parser.set_session_id(sid.to_owned());
                                        }
                                        session_ready = true;

                                        // Step 3: Send `session/prompt`
                                        let prompt_id = next_rpc_id;
                                        next_rpc_id += 1;
                                        pending_prompt_rpc_id = Some(prompt_id);
                                        let prompt_req = build_session_prompt_request(
                                            prompt_id,
                                            parser.session_id().unwrap_or("default"),
                                            &ctx.prompt,
                                            &ctx,
                                        );
                                        if let Err(err) = write_jsonrpc_line(&mut stdin, &prompt_req).await {
                                            let _ = events.send(TurnEvent::TurnError {
                                                code: "agy_stdin_error".to_owned(),
                                                message: format!("failed to send ACP session/prompt: {err}"),
                                                recoverable: false,
                                            }).await;
                                            terminal_emitted = true;
                                            break;
                                        }
                                        continue;
                                    }
                                }

                                // Parse ACP notifications, server-to-client prompt requests, and prompt completion
                                let parsed_events = parser.parse_value(&msg, pending_prompt_rpc_id);
                                for ev in parsed_events {
                                    if matches!(ev, TurnEvent::TurnComplete { .. } | TurnEvent::TurnError { .. }) {
                                        terminal_emitted = true;
                                    }
                                    if events.send(ev).await.is_err() {
                                        let _ = child.kill().await;
                                        return;
                                    }
                                }
                                if terminal_emitted {
                                    let _ = stdin.shutdown().await;
                                    break;
                                }
                            }
                            Ok(None) => break,
                            Err(err) => {
                                warn!("error reading agy ACP stdout: {err}");
                                break;
                            }
                        }
                    }
                    ctrl = control_rx.recv() => {
                        match ctrl {
                            Some(TurnControl::Steer(message)) => {
                                let steer_id = next_rpc_id;
                                next_rpc_id += 1;
                                pending_prompt_rpc_id = Some(steer_id);
                                let req = build_session_prompt_request(
                                    steer_id,
                                    parser.session_id().unwrap_or("default"),
                                    &message,
                                    &ctx,
                                );
                                if let Err(err) = write_jsonrpc_line(&mut stdin, &req).await {
                                    warn!("failed to write ACP steer prompt: {err}");
                                }
                            }
                            Some(TurnControl::AnswerPrompt(ans)) => {
                                let raw_rpc_id = parser
                                    .take_pending_request_id(&ans.request_id)
                                    .unwrap_or_else(|| json!(ans.request_id));
                                let resp = format_acp_prompt_response(raw_rpc_id, &ans);
                                if let Err(err) = write_jsonrpc_line(&mut stdin, &resp).await {
                                    warn!("failed to write ACP prompt response: {err}");
                                }
                            }
                            Some(TurnControl::Interrupt) => {
                                interrupted = true;
                                let cancel = json!({
                                    "jsonrpc": "2.0",
                                    "method": "session/cancel",
                                    "params": {
                                        "sessionId": parser.session_id().unwrap_or("default")
                                    }
                                });
                                let _ = write_jsonrpc_line(&mut stdin, &cancel).await;
                                if let Some(pid) = child_pid {
                                    send_sigint(pid);
                                }
                                let _ = stdin.shutdown().await;
                            }
                            None => {}
                        }
                    }
                }
            }

            let exit_status = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
            let stderr_text = stderr_task.await.unwrap_or_default();

            if !terminal_emitted {
                if interrupted {
                    let _ = events
                        .send(TurnEvent::TurnError {
                            code: "interrupted".to_owned(),
                            message: "turn interrupted by user".to_owned(),
                            recoverable: true,
                        })
                        .await;
                } else {
                    match exit_status {
                        Ok(Ok(status)) if status.success() => {
                            let _ = events
                                .send(TurnEvent::TurnComplete {
                                    native_session_id: parser.session_id().map(str::to_owned),
                                    final_text: parser.accumulated_text(),
                                    usage: parser.last_usage().cloned(),
                                })
                                .await;
                        }
                        Ok(Ok(status)) => {
                            let detail = if stderr_text.trim().is_empty() {
                                format!("agy ACP exited with status {status}")
                            } else {
                                format!(
                                    "agy ACP exited with status {status}: {}",
                                    stderr_text.trim()
                                )
                            };
                            let _ = events
                                .send(TurnEvent::TurnError {
                                    code: "agy_process_error".to_owned(),
                                    message: detail,
                                    recoverable: false,
                                })
                                .await;
                        }
                        _ => {
                            let _ = child.kill().await;
                            let _ = events
                                .send(TurnEvent::TurnError {
                                    code: "agy_process_error".to_owned(),
                                    message: "agy ACP process failed to terminate cleanly"
                                        .to_owned(),
                                    recoverable: false,
                                })
                                .await;
                        }
                    }
                }
            }
        });

        Ok(ActiveTurnHandle::new(control_tx))
    }
}

pub fn build_agy_args(ctx: &TurnContext) -> Vec<String> {
    let mut args = vec!["acp".to_owned()];
    if let Some(session_id) = &ctx.native_session_id
        && !session_id.trim().is_empty()
    {
        args.push("--conversation".to_owned());
        args.push(session_id.trim().to_owned());
    }
    if let Some(model) = &ctx.model
        && !model.trim().is_empty()
    {
        args.push("--model".to_owned());
        args.push(model.trim().to_owned());
    }
    args
}

fn build_session_open_request(id: i64, ctx: &TurnContext) -> Value {
    if let Some(session_id) = &ctx.native_session_id
        && !session_id.trim().is_empty()
    {
        return json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/load",
            "params": {
                "sessionId": session_id.trim(),
                "cwd": ctx.cwd.to_string_lossy(),
                "mcpServers": build_acp_mcp_servers(&ctx.mcp_bridge_url)
            }
        });
    }
    build_session_new_request(id, ctx)
}

fn build_session_new_request(id: i64, ctx: &TurnContext) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/new",
        "params": {
            "cwd": ctx.cwd.to_string_lossy(),
            "mcpServers": build_acp_mcp_servers(&ctx.mcp_bridge_url)
        }
    })
}

fn build_acp_mcp_servers(mcp_bridge_url: &str) -> Value {
    json!([
        {
            "name": "osbx-brain",
            "type": "http",
            "url": mcp_bridge_url
        }
    ])
}

fn build_session_prompt_request(
    id: i64,
    session_id: &str,
    prompt: &str,
    ctx: &TurnContext,
) -> Value {
    let mut text = prompt.to_owned();
    if let Some(sys) = &ctx.system_prompt_append
        && !sys.trim().is_empty()
    {
        text = format!("{sys}\n\n{prompt}");
    }

    let mut params = serde_json::Map::new();
    params.insert("sessionId".to_owned(), json!(session_id));
    params.insert(
        "prompt".to_owned(),
        json!([
            {
                "type": "text",
                "text": text
            }
        ]),
    );
    if let Some(model) = &ctx.model {
        params.insert("model".to_owned(), json!(model));
    }
    if let Some(effort) = ctx.effort {
        params.insert("effort".to_owned(), json!(effort_as_str(effort)));
    }
    params.insert(
        "permissionMode".to_owned(),
        json!(ctx.permission_mode.as_str()),
    );

    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/prompt",
        "params": Value::Object(params)
    })
}

pub fn format_acp_prompt_response(rpc_id: Value, ans: &PromptAnswer) -> Value {
    if let Some(payload) = &ans.payload {
        return json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": payload
        });
    }

    if let Some(selected) = ans.selected_options.first() {
        return json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "outcome": {
                    "outcome": "selected",
                    "optionId": selected
                },
                "selectedOptions": ans.selected_options,
                "answer": ans.answer
            }
        });
    }

    if let Some(approved) = ans.approved {
        if approved {
            return json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "result": {
                    "outcome": {
                        "outcome": "selected",
                        "optionId": "allow"
                    }
                }
            });
        }
        return json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "outcome": {
                    "outcome": "cancelled"
                }
            }
        });
    }

    json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "result": {
            "answer": ans.answer.clone().unwrap_or_default()
        }
    })
}

async fn write_jsonrpc_line(stdin: &mut tokio::process::ChildStdin, val: &Value) -> Result<()> {
    let mut line = serde_json::to_string(val)?;
    line.push('\n');
    stdin.write_all(line.as_bytes()).await?;
    stdin.flush().await?;
    Ok(())
}

/// Stateful ACP JSON-RPC 2.0 message parser converting Antigravity (`agy`) session updates,
/// tool calls, reasoning blocks, and interactive permission/question requests into [`TurnEvent`]s.
#[derive(Debug, Default)]
pub struct AcpMessageParser {
    session_id: Option<String>,
    accumulated_text: String,
    tool_names: HashMap<String, String>,
    tool_started_at: HashMap<String, Instant>,
    pending_requests: HashMap<String, Value>,
    last_usage: Option<TurnUsage>,
}

impl AcpMessageParser {
    pub fn new(initial_session_id: Option<String>) -> Self {
        Self {
            session_id: initial_session_id,
            ..Default::default()
        }
    }

    pub fn set_session_id(&mut self, session_id: String) {
        self.session_id = Some(session_id);
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    pub fn accumulated_text(&self) -> Option<String> {
        if self.accumulated_text.is_empty() {
            None
        } else {
            Some(self.accumulated_text.clone())
        }
    }

    pub fn last_usage(&self) -> Option<&TurnUsage> {
        self.last_usage.as_ref()
    }

    pub fn take_pending_request_id(&mut self, request_id: &str) -> Option<Value> {
        self.pending_requests.remove(request_id)
    }

    pub fn parse_line(&mut self, line: &str, prompt_rpc_id: Option<i64>) -> Vec<TurnEvent> {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        self.parse_value(&val, prompt_rpc_id)
    }

    pub fn parse_value(&mut self, msg: &Value, prompt_rpc_id: Option<i64>) -> Vec<TurnEvent> {
        // 1. Server-to-client requests or notifications (have `method`)
        if let Some(method) = msg.get("method").and_then(Value::as_str) {
            let params = msg.get("params").unwrap_or(&Value::Null);
            if let Some(sid) = params
                .get("sessionId")
                .or_else(|| params.get("conversationId"))
                .and_then(Value::as_str)
            {
                self.session_id = Some(sid.to_owned());
            }

            return match method {
                "session/update" => self.parse_session_update(params),
                "session/request_permission" | "request_permission" => {
                    self.parse_permission_request(msg.get("id"), params)
                }
                "session/ask_question" | "user/question" | "prompt/request" => {
                    self.parse_question_request(msg.get("id"), params)
                }
                _ => Vec::new(),
            };
        }

        // 2. JSON-RPC response to `session/prompt`
        if let Some(expected_id) = prompt_rpc_id
            && msg.get("id").and_then(Value::as_i64) == Some(expected_id)
        {
            if let Some(err_obj) = msg.get("error") {
                let code = err_obj
                    .get("code")
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "acp_error".to_owned());
                return vec![TurnEvent::TurnError {
                    code,
                    message: format_rpc_error(err_obj),
                    recoverable: false,
                }];
            }

            let result = msg.get("result").unwrap_or(&Value::Null);
            if let Some(sid) = result
                .get("sessionId")
                .or_else(|| result.get("conversationId"))
                .and_then(Value::as_str)
            {
                self.session_id = Some(sid.to_owned());
            }
            if let Some(usage_val) = result.get("usage")
                && let Some(u) = parse_acp_usage(usage_val)
            {
                self.last_usage = Some(u);
            }
            let final_text = result
                .get("text")
                .or_else(|| result.get("finalText"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| self.accumulated_text());

            return vec![TurnEvent::TurnComplete {
                native_session_id: self.session_id.clone(),
                final_text,
                usage: self.last_usage.clone(),
            }];
        }

        Vec::new()
    }

    fn parse_session_update(&mut self, params: &Value) -> Vec<TurnEvent> {
        let update = params.get("update").unwrap_or(params);
        let update_type = update
            .get("sessionUpdate")
            .or_else(|| update.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");

        match update_type {
            "agent_message_chunk" | "assistant_message_chunk" => {
                if let Some(text) = extract_content_text(update)
                    && !text.is_empty()
                {
                    self.accumulated_text.push_str(&text);
                    return vec![TurnEvent::AssistantDelta { text }];
                }
                Vec::new()
            }
            "agent_thought_chunk" | "reasoning_chunk" | "thinking_chunk" => {
                if let Some(text) = extract_content_text(update)
                    && !text.is_empty()
                {
                    return vec![TurnEvent::ThinkingDelta { text }];
                }
                Vec::new()
            }
            "tool_call" => {
                let tool_call_id = update
                    .get("toolCallId")
                    .or_else(|| update.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("acp-tool")
                    .to_owned();
                let name = update
                    .get("title")
                    .or_else(|| update.get("name"))
                    .or_else(|| update.get("kind"))
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
                    .to_owned();
                let input = update
                    .get("rawInput")
                    .or_else(|| update.get("input"))
                    .or_else(|| update.get("arguments"))
                    .cloned()
                    .unwrap_or_else(|| json!({}));

                self.tool_names.insert(tool_call_id.clone(), name.clone());
                self.tool_started_at
                    .insert(tool_call_id.clone(), Instant::now());

                vec![TurnEvent::ToolStart {
                    tool_call_id,
                    name,
                    input,
                }]
            }
            "tool_call_update" => {
                let tool_call_id = update
                    .get("toolCallId")
                    .or_else(|| update.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("acp-tool")
                    .to_owned();
                let name = update
                    .get("title")
                    .or_else(|| update.get("name"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| self.tool_names.get(&tool_call_id).cloned())
                    .unwrap_or_else(|| "tool".to_owned());

                let status = update.get("status").and_then(Value::as_str).unwrap_or("");

                match status {
                    "completed" | "failed" | "error" | "cancelled" => {
                        let duration_ms = self
                            .tool_started_at
                            .remove(&tool_call_id)
                            .map(|s| s.elapsed().as_millis() as u64);
                        let is_error = matches!(status, "failed" | "error" | "cancelled");
                        let output = update
                            .get("rawOutput")
                            .or_else(|| update.get("content"))
                            .or_else(|| update.get("output"))
                            .cloned();

                        vec![TurnEvent::ToolEnd {
                            tool_call_id,
                            name,
                            output,
                            is_error,
                            duration_ms,
                        }]
                    }
                    _ => {
                        if let Some(text) = extract_content_text(update)
                            && !text.is_empty()
                        {
                            let is_stderr = update
                                .get("isStderr")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            return vec![TurnEvent::ToolOutput {
                                tool_call_id,
                                output: text,
                                is_stderr,
                            }];
                        }
                        Vec::new()
                    }
                }
            }
            "usage_update" | "usage" => {
                let usage_val = update.get("usage").unwrap_or(update);
                if let Some(usage) = parse_acp_usage(usage_val) {
                    self.last_usage = Some(usage.clone());
                    return vec![TurnEvent::Usage { usage }];
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn parse_permission_request(
        &mut self,
        rpc_id: Option<&Value>,
        params: &Value,
    ) -> Vec<TurnEvent> {
        let request_id = rpc_id_to_string(rpc_id);
        if let Some(id_val) = rpc_id {
            self.pending_requests
                .insert(request_id.clone(), id_val.clone());
        }

        let tool_call = params.get("toolCall").unwrap_or(&Value::Null);
        let tool_name = tool_call
            .get("title")
            .or_else(|| tool_call.get("name"))
            .or_else(|| params.get("toolName"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let tool_input = tool_call
            .get("rawInput")
            .or_else(|| tool_call.get("input"))
            .cloned();

        let title = params
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| tool_name.as_ref().map(|n| format!("Approve tool: {n}")))
            .unwrap_or_else(|| "Permission requested".to_owned());

        let message = params
            .get("message")
            .or_else(|| params.get("description"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!(
                    "Antigravity requests permission to execute {}",
                    tool_name.as_deref().unwrap_or("an action")
                )
            });

        let mut options = Vec::new();
        if let Some(arr) = params.get("options").and_then(Value::as_array) {
            for opt in arr {
                let id = opt
                    .get("optionId")
                    .or_else(|| opt.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("allow")
                    .to_owned();
                let label = opt
                    .get("name")
                    .or_else(|| opt.get("label"))
                    .and_then(Value::as_str)
                    .unwrap_or(&id)
                    .to_owned();
                let description = opt
                    .get("description")
                    .or_else(|| opt.get("kind"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                options.push(PromptOption {
                    id,
                    label,
                    description,
                });
            }
        }
        if options.is_empty() {
            options = vec![
                PromptOption {
                    id: "allow".to_owned(),
                    label: "Allow".to_owned(),
                    description: None,
                },
                PromptOption {
                    id: "deny".to_owned(),
                    label: "Deny".to_owned(),
                    description: None,
                },
            ];
        }

        vec![TurnEvent::PromptRequest {
            request_id,
            kind: PromptRequestKind::ToolApproval,
            title,
            message,
            tool_name,
            tool_input,
            options,
        }]
    }

    fn parse_question_request(&mut self, rpc_id: Option<&Value>, params: &Value) -> Vec<TurnEvent> {
        let request_id = rpc_id_to_string(rpc_id);
        if let Some(id_val) = rpc_id {
            self.pending_requests
                .insert(request_id.clone(), id_val.clone());
        }

        let title = params
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Question from Antigravity")
            .to_owned();
        let message = params
            .get("question")
            .or_else(|| params.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();

        let mut options = Vec::new();
        if let Some(arr) = params.get("options").and_then(Value::as_array) {
            for (idx, opt) in arr.iter().enumerate() {
                if let Some(s) = opt.as_str() {
                    options.push(PromptOption {
                        id: s.to_owned(),
                        label: s.to_owned(),
                        description: None,
                    });
                } else {
                    let id = opt
                        .get("id")
                        .or_else(|| opt.get("optionId"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("opt-{idx}"));
                    let label = opt
                        .get("label")
                        .or_else(|| opt.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_owned();
                    let description = opt
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    options.push(PromptOption {
                        id,
                        label,
                        description,
                    });
                }
            }
        }

        vec![TurnEvent::PromptRequest {
            request_id,
            kind: PromptRequestKind::Question,
            title,
            message,
            tool_name: None,
            tool_input: None,
            options,
        }]
    }
}

fn rpc_id_to_string(id: Option<&Value>) -> String {
    match id {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => format!("acp-req-{}", uuid::Uuid::new_v4()),
    }
}

fn extract_content_text(update: &Value) -> Option<String> {
    if let Some(text) = update.get("text").and_then(Value::as_str) {
        return Some(text.to_owned());
    }
    if let Some(content) = update.get("content") {
        if let Some(s) = content.as_str() {
            return Some(s.to_owned());
        }
        if let Some(s) = content.get("text").and_then(Value::as_str) {
            return Some(s.to_owned());
        }
        if let Some(arr) = content.as_array() {
            let joined: String = arr
                .iter()
                .filter_map(|item| {
                    item.get("text")
                        .or_else(|| item.get("content").and_then(|c| c.get("text")))
                        .and_then(Value::as_str)
                })
                .collect();
            if !joined.is_empty() {
                return Some(joined);
            }
        }
    }
    if let Some(output) = update.get("output").and_then(Value::as_str) {
        return Some(output.to_owned());
    }
    None
}

fn parse_acp_usage(val: &Value) -> Option<TurnUsage> {
    let obj = val.as_object()?;
    Some(TurnUsage {
        input_tokens: obj
            .get("inputTokens")
            .or_else(|| obj.get("input_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: obj
            .get("outputTokens")
            .or_else(|| obj.get("output_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_read_tokens: obj
            .get("cacheReadTokens")
            .or_else(|| obj.get("cache_read_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_creation_tokens: obj
            .get("cacheCreationTokens")
            .or_else(|| obj.get("cache_creation_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cost_usd: obj
            .get("costUsd")
            .or_else(|| obj.get("cost_usd"))
            .and_then(Value::as_f64),
        duration_ms: obj
            .get("durationMs")
            .or_else(|| obj.get("duration_ms"))
            .and_then(Value::as_u64),
    })
}

fn format_rpc_error(err: &Value) -> String {
    let msg = err
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("ACP JSON-RPC error");
    match err.get("code") {
        Some(code) => format!("{msg} (code {code})"),
        None => msg.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use osbx_code_proto::PermissionMode;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use uuid::Uuid;

    #[test]
    fn builds_agy_acp_args_with_conversation_resume() {
        let ctx = TurnContext {
            thread_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            prompt: "Summarize architecture".to_owned(),
            binary_path: PathBuf::from("/opt/harnesses/agy/bin/agy"),
            model: Some("gemini-2.5-pro".to_owned()),
            effort: None,
            permission_mode: PermissionMode::Default,
            osbx_account_slot: None,
            proxy_url: None,
            cwd: PathBuf::from("/workspace"),
            native_session_id: Some("conv-987".to_owned()),
            system_prompt_append: None,
            env: BTreeMap::new(),
            mcp_bridge_url: "http://127.0.0.1:7420/mcp".to_owned(),
        };

        let args = build_agy_args(&ctx);
        assert_eq!(args[0], "acp");
        assert!(args.windows(2).any(|w| w == ["--conversation", "conv-987"]));
        assert!(args.windows(2).any(|w| w == ["--model", "gemini-2.5-pro"]));
    }

    #[test]
    fn parses_acp_session_updates_tools_permissions_and_completion() {
        let mut parser = AcpMessageParser::new(None);

        // 1. Reasoning block
        let evs = parser.parse_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"conv-1","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Planning edits..."}}}}"#,
            Some(3),
        );
        assert_eq!(
            evs,
            vec![TurnEvent::ThinkingDelta {
                text: "Planning edits...".to_owned()
            }]
        );
        assert_eq!(parser.session_id(), Some("conv-1"));

        // 2. Assistant text chunk
        let evs = parser.parse_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"conv-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Running cargo check."}}}}"#,
            Some(3),
        );
        assert_eq!(
            evs,
            vec![TurnEvent::AssistantDelta {
                text: "Running cargo check.".to_owned()
            }]
        );

        // 3. Tool call start
        let evs = parser.parse_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"conv-1","update":{"sessionUpdate":"tool_call","toolCallId":"call_1","title":"run_command","rawInput":{"cmd":"cargo check"}}}}"#,
            Some(3),
        );
        assert!(matches!(
            &evs[0],
            TurnEvent::ToolStart { tool_call_id, name, input }
            if tool_call_id == "call_1" && name == "run_command" && input["cmd"] == "cargo check"
        ));

        // 4. Interactive permission request (server -> client JSON-RPC request)
        let evs = parser.parse_line(
            r#"{"jsonrpc":"2.0","id":77,"method":"session/request_permission","params":{"sessionId":"conv-1","toolCall":{"toolCallId":"call_1","title":"run_command","rawInput":{"cmd":"cargo check"}},"options":[{"optionId":"allow_once","name":"Allow once","kind":"allow_once"},{"optionId":"reject_once","name":"Reject","kind":"reject_once"}]}}"#,
            Some(3),
        );
        assert_eq!(evs.len(), 1);
        match &evs[0] {
            TurnEvent::PromptRequest {
                request_id,
                kind,
                tool_name,
                options,
                ..
            } => {
                assert_eq!(request_id, "77");
                assert_eq!(*kind, PromptRequestKind::ToolApproval);
                assert_eq!(tool_name.as_deref(), Some("run_command"));
                assert_eq!(options.len(), 2);
                assert_eq!(options[0].id, "allow_once");
            }
            other => panic!("expected PromptRequest, got {other:?}"),
        }

        // Verify original numeric JSON-RPC id is preserved for replying
        let orig_id = parser.take_pending_request_id("77").unwrap();
        assert_eq!(orig_id, json!(77));
        let rpc_reply = format_acp_prompt_response(
            orig_id,
            &PromptAnswer {
                request_id: "77".to_owned(),
                approved: Some(true),
                answer: None,
                selected_options: vec!["allow_once".to_owned()],
                payload: None,
            },
        );
        assert_eq!(rpc_reply["id"], 77);
        assert_eq!(rpc_reply["result"]["outcome"]["optionId"], "allow_once");

        // 5. Tool call streaming output + completion
        let evs = parser.parse_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"conv-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"call_1","status":"in_progress","content":[{"type":"text","text":"Compiling..."}]}}}"#,
            Some(3),
        );
        assert_eq!(
            evs,
            vec![TurnEvent::ToolOutput {
                tool_call_id: "call_1".to_owned(),
                output: "Compiling...".to_owned(),
                is_stderr: false,
            }]
        );

        let evs = parser.parse_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"conv-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"call_1","status":"completed","rawOutput":{"exitCode":0}}}}"#,
            Some(3),
        );
        assert!(matches!(
            &evs[0],
            TurnEvent::ToolEnd { tool_call_id, name, is_error, .. }
            if tool_call_id == "call_1" && name == "run_command" && !is_error
        ));

        // 6. Usage + final prompt RPC completion
        let evs = parser.parse_line(
            r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"conv-1","update":{"sessionUpdate":"usage_update","inputTokens":310,"outputTokens":88}}}"#,
            Some(3),
        );
        assert!(matches!(
            &evs[0],
            TurnEvent::Usage { usage } if usage.input_tokens == 310 && usage.output_tokens == 88
        ));

        let evs = parser.parse_line(
            r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#,
            Some(3),
        );
        assert_eq!(evs.len(), 1);
        match &evs[0] {
            TurnEvent::TurnComplete {
                native_session_id,
                final_text,
                usage,
            } => {
                assert_eq!(native_session_id.as_deref(), Some("conv-1"));
                assert_eq!(final_text.as_deref(), Some("Running cargo check."));
                assert_eq!(usage.as_ref().unwrap().input_tokens, 310);
            }
            other => panic!("expected TurnComplete, got {other:?}"),
        }
    }
}
