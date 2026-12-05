use std::collections::{HashMap, HashSet};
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

use crate::harness::{
    ActiveTurnHandle, HarnessAdapter, HarnessProbeResult, PromptAnswer, TurnContext, TurnControl,
    effort_as_str, proxy_url_with_slot, send_sigint,
};

#[derive(Debug, Default)]
pub struct ClaudeAdapter;

#[async_trait]
impl HarnessAdapter for ClaudeAdapter {
    fn id(&self) -> &'static str {
        "claude"
    }

    fn display_name(&self) -> &'static str {
        "Claude Code"
    }

    fn protocol(&self) -> &'static str {
        "stream-json"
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
                    "claude-sonnet-4-6".to_owned(),
                    "claude-opus-4-6".to_owned(),
                    "claude-haiku-4-5".to_owned(),
                ],
            },
        })
    }

    async fn start_turn(
        &self,
        ctx: TurnContext,
        events: mpsc::Sender<TurnEvent>,
    ) -> Result<ActiveTurnHandle> {
        let args = build_claude_args(&ctx);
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
                "failed to spawn Claude Code binary at {}",
                ctx.binary_path.display()
            )
        })?;

        let child_pid = child.id();
        let mut stdin = child
            .stdin
            .take()
            .context("failed to capture Claude Code stdin")?;
        let stdout = child
            .stdout
            .take()
            .context("failed to capture Claude Code stdout")?;
        let stderr = child
            .stderr
            .take()
            .context("failed to capture Claude Code stderr")?;

        let (control_tx, mut control_rx) = mpsc::channel::<TurnControl>(32);
        let initial_prompt = ctx.prompt.clone();

        tokio::spawn(async move {
            // Send initial user message in Claude stream-json NDJSON format.
            let initial_payload = format_user_message(&initial_prompt);
            if let Err(err) = write_ndjson_line(&mut stdin, &initial_payload).await {
                let _ = events
                    .send(TurnEvent::TurnError {
                        code: "claude_stdin_error".to_owned(),
                        message: format!("failed to write prompt to claude stdin: {err}"),
                        recoverable: false,
                    })
                    .await;
                let _ = child.kill().await;
                return;
            }

            // Collect stderr concurrently for diagnostics on failure.
            let stderr_task = tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                let mut lines = Vec::new();
                while let Ok(Some(line)) = reader.next_line().await {
                    debug!(harness = "claude", stderr = %line);
                    if lines.len() < 40 {
                        lines.push(line);
                    }
                }
                lines.join("\n")
            });

            let mut stdout_lines = BufReader::new(stdout).lines();
            let mut parser = ClaudeStreamParser::new();
            let mut terminal_emitted = false;
            let mut interrupted = false;

            loop {
                tokio::select! {
                    line_res = stdout_lines.next_line() => {
                        match line_res {
                            Ok(Some(line)) => {
                                let trimmed = line.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                let parsed_events = parser.parse_line(trimmed);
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
                                    // Close stdin so claude exits cleanly after emitting result.
                                    let _ = stdin.shutdown().await;
                                }
                            }
                            Ok(None) => break,
                            Err(err) => {
                                warn!("error reading claude stdout: {err}");
                                break;
                            }
                        }
                    }
                    ctrl = control_rx.recv() => {
                        match ctrl {
                            Some(TurnControl::Steer(msg)) => {
                                let payload = format_user_message(&msg);
                                if let Err(err) = write_ndjson_line(&mut stdin, &payload).await {
                                    warn!("failed to write steer message to claude: {err}");
                                }
                            }
                            Some(TurnControl::AnswerPrompt(ans)) => {
                                let payload = format_control_response(&ans);
                                if let Err(err) = write_ndjson_line(&mut stdin, &payload).await {
                                    warn!("failed to write control_response to claude: {err}");
                                }
                            }
                            Some(TurnControl::Interrupt) => {
                                interrupted = true;
                                let interrupt_msg = json!({
                                    "type": "control_request",
                                    "request_id": format!("interrupt-{}", uuid::Uuid::new_v4()),
                                    "request": { "subtype": "interrupt" }
                                });
                                let _ = write_ndjson_line(&mut stdin, &interrupt_msg).await;
                                if let Some(pid) = child_pid {
                                    send_sigint(pid);
                                }
                                let _ = stdin.shutdown().await;
                            }
                            None => {
                                // Control handle dropped; keep draining stdout until process finishes
                            }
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
                                format!("claude exited with status {status}")
                            } else {
                                format!(
                                    "claude exited with status {status}: {}",
                                    stderr_text.trim()
                                )
                            };
                            let _ = events
                                .send(TurnEvent::TurnError {
                                    code: "claude_process_error".to_owned(),
                                    message: detail,
                                    recoverable: false,
                                })
                                .await;
                        }
                        _ => {
                            let _ = child.kill().await;
                            let _ = events
                                .send(TurnEvent::TurnError {
                                    code: "claude_process_error".to_owned(),
                                    message: "claude process failed to terminate cleanly"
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

pub fn build_claude_args(ctx: &TurnContext) -> Vec<String> {
    let mut args = vec![
        "--input-format".to_owned(),
        "stream-json".to_owned(),
        "--output-format".to_owned(),
        "stream-json".to_owned(),
        "--verbose".to_owned(),
        "--permission-mode".to_owned(),
        ctx.permission_mode.as_str().to_owned(),
    ];

    if let Some(session_id) = &ctx.native_session_id
        && !session_id.trim().is_empty()
    {
        args.push("--resume".to_owned());
        args.push(session_id.trim().to_owned());
    }

    if let Some(model) = &ctx.model
        && !model.trim().is_empty()
    {
        args.push("--model".to_owned());
        args.push(model.trim().to_owned());
    }

    if let Some(effort) = ctx.effort {
        args.push("--effort".to_owned());
        args.push(effort_as_str(effort).to_owned());
    }

    if let Some(sys) = &ctx.system_prompt_append
        && !sys.trim().is_empty()
    {
        args.push("--append-system-prompt".to_owned());
        args.push(sys.clone());
    }

    args
}

pub fn format_user_message(text: &str) -> Value {
    json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": [
                {
                    "type": "text",
                    "text": text
                }
            ]
        }
    })
}

pub fn format_control_response(ans: &PromptAnswer) -> Value {
    let approved = ans.approved.unwrap_or(false);
    if approved {
        let mut resp_obj = serde_json::Map::new();
        resp_obj.insert("behavior".to_owned(), json!("allow"));
        if let Some(payload) = &ans.payload {
            resp_obj.insert("updatedInput".to_owned(), payload.clone());
        }
        if let Some(answer) = &ans.answer {
            resp_obj.insert("message".to_owned(), json!(answer));
        }
        json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": ans.request_id,
                "response": Value::Object(resp_obj)
            }
        })
    } else {
        let message = ans
            .answer
            .clone()
            .unwrap_or_else(|| "Denied by user".to_owned());
        json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": ans.request_id,
                "response": {
                    "behavior": "deny",
                    "message": message
                }
            }
        })
    }
}

async fn write_ndjson_line(stdin: &mut tokio::process::ChildStdin, val: &Value) -> Result<()> {
    let mut line = serde_json::to_string(val)?;
    line.push('\n');
    stdin.write_all(line.as_bytes()).await?;
    stdin.flush().await?;
    Ok(())
}

/// Stateful parser converting Claude Code `--output-format stream-json` NDJSON lines
/// into canonical `osbx-code-proto` [`TurnEvent`]s.
#[derive(Debug, Default)]
pub struct ClaudeStreamParser {
    session_id: Option<String>,
    accumulated_text: String,
    streamed_text_this_message: bool,
    streamed_thinking_this_message: bool,
    emitted_tool_starts: HashSet<String>,
    tool_names: HashMap<String, String>,
    tool_started_at: HashMap<String, Instant>,
    last_usage: Option<TurnUsage>,
}

impl ClaudeStreamParser {
    pub fn new() -> Self {
        Self::default()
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

    pub fn parse_line(&mut self, line: &str) -> Vec<TurnEvent> {
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            debug!("ignoring non-JSON line from claude stdout: {line}");
            return Vec::new();
        };

        if let Some(sid) = val.get("session_id").and_then(Value::as_str)
            && !sid.is_empty()
        {
            self.session_id = Some(sid.to_owned());
        }

        let Some(msg_type) = val.get("type").and_then(Value::as_str) else {
            return Vec::new();
        };

        match msg_type {
            "system" => Vec::new(),
            "stream_event" => self.parse_stream_event(&val),
            "assistant" => self.parse_assistant_message(&val),
            "user" => self.parse_user_message(&val),
            "control_request" => self.parse_control_request(&val),
            "result" => self.parse_result(&val),
            "error" => {
                let message = val
                    .get("error")
                    .and_then(|e| e.get("message").or(Some(e)))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown claude stream error")
                    .to_owned();
                vec![TurnEvent::TurnError {
                    code: "claude_stream_error".to_owned(),
                    message,
                    recoverable: false,
                }]
            }
            _ => Vec::new(),
        }
    }

    fn parse_stream_event(&mut self, val: &Value) -> Vec<TurnEvent> {
        let mut out = Vec::new();
        let Some(event) = val.get("event") else {
            return out;
        };
        let Some(ev_type) = event.get("type").and_then(Value::as_str) else {
            return out;
        };

        match ev_type {
            "message_start" => {
                self.streamed_text_this_message = false;
                self.streamed_thinking_this_message = false;
                if let Some(usage_val) = event.get("message").and_then(|m| m.get("usage"))
                    && let Some(usage) = extract_usage(usage_val, None, None)
                {
                    self.last_usage = Some(usage.clone());
                    out.push(TurnEvent::Usage { usage });
                }
            }
            "content_block_start" => {
                if let Some(cb) = event.get("content_block")
                    && cb.get("type").and_then(Value::as_str) == Some("tool_use")
                    && let Some(id) = cb.get("id").and_then(Value::as_str)
                {
                    let name = cb
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("tool")
                        .to_owned();
                    let input = cb.get("input").cloned().unwrap_or_else(|| json!({}));
                    if self.emitted_tool_starts.insert(id.to_owned()) {
                        self.tool_names.insert(id.to_owned(), name.clone());
                        self.tool_started_at.insert(id.to_owned(), Instant::now());
                        out.push(TurnEvent::ToolStart {
                            tool_call_id: id.to_owned(),
                            name,
                            input,
                        });
                    }
                }
            }
            "content_block_delta" => {
                if let Some(delta) = event.get("delta") {
                    match delta.get("type").and_then(Value::as_str) {
                        Some("text_delta") => {
                            if let Some(text) = delta.get("text").and_then(Value::as_str)
                                && !text.is_empty()
                            {
                                self.streamed_text_this_message = true;
                                self.accumulated_text.push_str(text);
                                out.push(TurnEvent::AssistantDelta {
                                    text: text.to_owned(),
                                });
                            }
                        }
                        Some("thinking_delta") => {
                            if let Some(text) = delta.get("thinking").and_then(Value::as_str)
                                && !text.is_empty()
                            {
                                self.streamed_thinking_this_message = true;
                                out.push(TurnEvent::ThinkingDelta {
                                    text: text.to_owned(),
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            "message_delta" => {
                if let Some(usage_val) = event.get("usage")
                    && let Some(usage) = extract_usage(usage_val, None, None)
                {
                    self.last_usage = Some(usage.clone());
                    out.push(TurnEvent::Usage { usage });
                }
            }
            _ => {}
        }

        out
    }

    fn parse_assistant_message(&mut self, val: &Value) -> Vec<TurnEvent> {
        let mut out = Vec::new();
        let Some(message) = val.get("message") else {
            return out;
        };

        if let Some(blocks) = message.get("content").and_then(Value::as_array) {
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if !self.streamed_text_this_message
                            && let Some(text) = block.get("text").and_then(Value::as_str)
                            && !text.is_empty()
                        {
                            self.accumulated_text.push_str(text);
                            out.push(TurnEvent::AssistantDelta {
                                text: text.to_owned(),
                            });
                        }
                    }
                    Some("thinking") => {
                        if !self.streamed_thinking_this_message
                            && let Some(thinking) = block.get("thinking").and_then(Value::as_str)
                            && !thinking.is_empty()
                        {
                            out.push(TurnEvent::ThinkingDelta {
                                text: thinking.to_owned(),
                            });
                        }
                    }
                    Some("tool_use") => {
                        let id = block
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("tool-unknown")
                            .to_owned();
                        let name = block
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool")
                            .to_owned();
                        let input = block.get("input").cloned().unwrap_or_else(|| json!({}));

                        if self.emitted_tool_starts.insert(id.clone()) {
                            self.tool_names.insert(id.clone(), name.clone());
                            self.tool_started_at.insert(id.clone(), Instant::now());
                            out.push(TurnEvent::ToolStart {
                                tool_call_id: id,
                                name,
                                input,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }

        // Reset partial-stream dedup flags for the next assistant message in a multi-step turn.
        self.streamed_text_this_message = false;
        self.streamed_thinking_this_message = false;

        if let Some(usage_val) = message.get("usage")
            && let Some(usage) = extract_usage(usage_val, None, None)
        {
            self.last_usage = Some(usage.clone());
            out.push(TurnEvent::Usage { usage });
        }

        out
    }

    fn parse_user_message(&mut self, val: &Value) -> Vec<TurnEvent> {
        let mut out = Vec::new();
        let Some(blocks) = val
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            return out;
        };

        for block in blocks {
            if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                let tool_call_id = block
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .unwrap_or("tool-unknown")
                    .to_owned();
                let name = self
                    .tool_names
                    .get(&tool_call_id)
                    .cloned()
                    .unwrap_or_else(|| "tool".to_owned());
                let duration_ms = self
                    .tool_started_at
                    .remove(&tool_call_id)
                    .map(|started| started.elapsed().as_millis() as u64);
                let is_error = block
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let output = block.get("content").cloned();

                out.push(TurnEvent::ToolEnd {
                    tool_call_id,
                    name,
                    output,
                    is_error,
                    duration_ms,
                });
            }
        }

        out
    }

    fn parse_control_request(&self, val: &Value) -> Vec<TurnEvent> {
        let request_id = val
            .get("request_id")
            .and_then(Value::as_str)
            .unwrap_or("req-unknown")
            .to_owned();
        let req = val.get("request").unwrap_or(&Value::Null);
        let subtype = req.get("subtype").and_then(Value::as_str).unwrap_or("");

        let (kind, title, message, tool_name, tool_input, options) = match subtype {
            "can_use_tool" => {
                let tname = req
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let tinput = req.get("input").cloned();
                let title = match &tname {
                    Some(n) => format!("Approve tool: {n}"),
                    None => "Approve tool call".to_owned(),
                };
                let msg = req
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        format!(
                            "Claude Code wants to run {}",
                            tname.as_deref().unwrap_or("a tool")
                        )
                    });
                let opts = vec![
                    PromptOption {
                        id: "allow".to_owned(),
                        label: "Allow".to_owned(),
                        description: Some("Approve this tool execution".to_owned()),
                    },
                    PromptOption {
                        id: "deny".to_owned(),
                        label: "Deny".to_owned(),
                        description: Some("Reject this tool execution".to_owned()),
                    },
                ];
                (
                    PromptRequestKind::ToolApproval,
                    title,
                    msg,
                    tname,
                    tinput,
                    opts,
                )
            }
            _ => {
                let title = req
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Permission required")
                    .to_owned();
                let msg = req
                    .get("message")
                    .or_else(|| req.get("description"))
                    .and_then(Value::as_str)
                    .unwrap_or("Claude Code is requesting confirmation")
                    .to_owned();
                (
                    PromptRequestKind::Permission,
                    title,
                    msg,
                    None,
                    req.get("input").cloned(),
                    vec![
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
                    ],
                )
            }
        };

        vec![TurnEvent::PromptRequest {
            request_id,
            kind,
            title,
            message,
            tool_name,
            tool_input,
            options,
        }]
    }

    fn parse_result(&mut self, val: &Value) -> Vec<TurnEvent> {
        let is_error = val
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let cost_usd = val
            .get("total_cost_usd")
            .or_else(|| val.get("cost_usd"))
            .and_then(Value::as_f64);
        let duration_ms = val.get("duration_ms").and_then(Value::as_u64);

        let usage = val
            .get("usage")
            .and_then(|u| extract_usage(u, cost_usd, duration_ms))
            .or_else(|| {
                if cost_usd.is_some() || duration_ms.is_some() {
                    let mut u = self.last_usage.clone().unwrap_or_default();
                    if cost_usd.is_some() {
                        u.cost_usd = cost_usd;
                    }
                    if duration_ms.is_some() {
                        u.duration_ms = duration_ms;
                    }
                    Some(u)
                } else {
                    self.last_usage.clone()
                }
            });

        if let Some(u) = &usage {
            self.last_usage = Some(u.clone());
        }

        if is_error {
            let msg = val
                .get("result")
                .or_else(|| val.get("error"))
                .and_then(Value::as_str)
                .unwrap_or("Claude Code turn failed")
                .to_owned();
            return vec![TurnEvent::TurnError {
                code: val
                    .get("subtype")
                    .and_then(Value::as_str)
                    .unwrap_or("claude_error")
                    .to_owned(),
                message: msg,
                recoverable: false,
            }];
        }

        let final_text = val
            .get("result")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| self.accumulated_text());

        vec![TurnEvent::TurnComplete {
            native_session_id: self.session_id.clone(),
            final_text,
            usage,
        }]
    }
}

fn extract_usage(
    val: &Value,
    cost_usd: Option<f64>,
    duration_ms: Option<u64>,
) -> Option<TurnUsage> {
    let obj = val.as_object()?;
    let input_tokens = obj.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
    let output_tokens = obj
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_read_tokens = obj
        .get("cache_read_input_tokens")
        .or_else(|| obj.get("cache_read_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_creation_tokens = obj
        .get("cache_creation_input_tokens")
        .or_else(|| obj.get("cache_creation_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);

    Some(TurnUsage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_creation_tokens,
        cost_usd,
        duration_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use osbx_code_proto::{EffortLevel, PermissionMode};
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use uuid::Uuid;

    #[test]
    fn builds_expected_claude_cli_flags() {
        let ctx = TurnContext {
            thread_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            prompt: "Fix tests".to_owned(),
            binary_path: PathBuf::from("/usr/local/bin/claude"),
            model: Some("claude-sonnet-4-6".to_owned()),
            effort: Some(EffortLevel::High),
            permission_mode: PermissionMode::AcceptEdits,
            osbx_account_slot: Some("work".to_owned()),
            proxy_url: Some("http://127.0.0.1:3128".to_owned()),
            cwd: PathBuf::from("/workspace"),
            native_session_id: Some("sess-abc-123".to_owned()),
            system_prompt_append: Some("Use Brain MCP first.".to_owned()),
            env: BTreeMap::new(),
            mcp_bridge_url: "http://127.0.0.1:7420/mcp".to_owned(),
        };

        let args = build_claude_args(&ctx);
        assert!(
            args.windows(2)
                .any(|w| w == ["--input-format", "stream-json"])
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--output-format", "stream-json"])
        );
        assert!(args.contains(&"--verbose".to_owned()));
        assert!(
            args.windows(2)
                .any(|w| w == ["--permission-mode", "acceptEdits"])
        );
        assert!(args.windows(2).any(|w| w == ["--resume", "sess-abc-123"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--model", "claude-sonnet-4-6"])
        );
        assert!(args.windows(2).any(|w| w == ["--effort", "high"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--append-system-prompt", "Use Brain MCP first."])
        );
    }

    #[test]
    fn parses_claude_stream_json_events_end_to_end() {
        let mut parser = ClaudeStreamParser::new();

        // 1. System init
        let evs = parser.parse_line(
            r#"{"type":"system","subtype":"init","session_id":"claude-sess-42","tools":["Bash","Read"]}"#,
        );
        assert!(evs.is_empty());
        assert_eq!(parser.session_id(), Some("claude-sess-42"));

        // 2. Partial streaming thinking & text deltas
        let evs = parser.parse_line(
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Inspecting repo..."}}}"#,
        );
        assert_eq!(
            evs,
            vec![TurnEvent::ThinkingDelta {
                text: "Inspecting repo...".to_owned()
            }]
        );

        let evs = parser.parse_line(
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Checking Cargo.toml"}}}"#,
        );
        assert_eq!(
            evs,
            vec![TurnEvent::AssistantDelta {
                text: "Checking Cargo.toml".to_owned()
            }]
        );

        // 3. Assistant message with already-streamed text (deduplicated) + new tool_use + usage
        let evs = parser.parse_line(
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":"Inspecting repo..."},{"type":"text","text":"Checking Cargo.toml"},{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"cargo test"}}],"usage":{"input_tokens":120,"output_tokens":45,"cache_read_input_tokens":30}}}"#,
        );
        assert_eq!(evs.len(), 2);
        assert!(matches!(
            &evs[0],
            TurnEvent::ToolStart { tool_call_id, name, input }
            if tool_call_id == "toolu_1" && name == "Bash" && input["command"] == "cargo test"
        ));
        assert!(matches!(
            &evs[1],
            TurnEvent::Usage { usage }
            if usage.input_tokens == 120 && usage.output_tokens == 45 && usage.cache_read_tokens == 30
        ));

        // 4. Control request (tool approval prompt)
        let evs = parser.parse_line(
            r#"{"type":"control_request","request_id":"perm-99","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm -rf tmp"},"description":"Run shell command"}}"#,
        );
        assert_eq!(evs.len(), 1);
        assert!(matches!(
            &evs[0],
            TurnEvent::PromptRequest { request_id, kind, tool_name, .. }
            if request_id == "perm-99"
                && *kind == PromptRequestKind::ToolApproval
                && tool_name.as_deref() == Some("Bash")
        ));

        // 5. User message with tool_result
        let evs = parser.parse_line(
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"test result: ok","is_error":false}]}}"#,
        );
        assert_eq!(evs.len(), 1);
        assert!(matches!(
            &evs[0],
            TurnEvent::ToolEnd { tool_call_id, name, is_error, .. }
            if tool_call_id == "toolu_1" && name == "Bash" && !is_error
        ));

        // 6. Final result
        let evs = parser.parse_line(
            r#"{"type":"result","subtype":"success","is_error":false,"session_id":"claude-sess-42","result":"All tests pass!","duration_ms":1420,"total_cost_usd":0.012,"usage":{"input_tokens":200,"output_tokens":90}}"#,
        );
        assert_eq!(evs.len(), 1);
        match &evs[0] {
            TurnEvent::TurnComplete {
                native_session_id,
                final_text,
                usage,
            } => {
                assert_eq!(native_session_id.as_deref(), Some("claude-sess-42"));
                assert_eq!(final_text.as_deref(), Some("All tests pass!"));
                let u = usage.as_ref().unwrap();
                assert_eq!(u.input_tokens, 200);
                assert_eq!(u.output_tokens, 90);
                assert_eq!(u.duration_ms, Some(1420));
                assert_eq!(u.cost_usd, Some(0.012));
            }
            other => panic!("expected TurnComplete, got {other:?}"),
        }
    }

    #[test]
    fn parses_claude_error_result_and_control_response_formatting() {
        let mut parser = ClaudeStreamParser::new();
        let evs = parser.parse_line(
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"API rate limit exceeded"}"#,
        );
        assert_eq!(
            evs,
            vec![TurnEvent::TurnError {
                code: "error_during_execution".to_owned(),
                message: "API rate limit exceeded".to_owned(),
                recoverable: false,
            }]
        );

        let allow = format_control_response(&PromptAnswer {
            request_id: "perm-99".to_owned(),
            approved: Some(true),
            answer: None,
            selected_options: vec!["allow".to_owned()],
            payload: Some(json!({"command": "cargo test"})),
        });
        assert_eq!(allow["type"], "control_response");
        assert_eq!(allow["response"]["request_id"], "perm-99");
        assert_eq!(allow["response"]["response"]["behavior"], "allow");
    }
}
