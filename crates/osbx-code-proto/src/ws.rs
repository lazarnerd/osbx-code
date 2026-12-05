//! Multiplexed WebSocket control protocol between `osbx-code-agent` and `osbx-code-server`,
//! including sequence-numbered JSON envelopes and binary PTY framing.

use std::collections::BTreeMap;

use bytes::{BufMut, Bytes, BytesMut};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::PROTOCOL_VERSION;
use crate::models::{
    AgentSetupProfile, EffortLevel, GitMetadata, GortexHookMode, GortexStatus, HarnessInfo,
    PermissionMode, SecretAccountSlot, TurnUsage,
};

// ---------------------------------------------------------------------------
// Sequence-Numbered Envelope
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WsEnvelope<T> {
    #[serde(default = "default_protocol_version")]
    pub protocol_version: u32,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ack_seq: Option<u64>,
    pub timestamp: DateTime<Utc>,
    pub payload: T,
}

impl<T> WsEnvelope<T> {
    pub fn new(seq: u64, ack_seq: Option<u64>, payload: T) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            seq,
            ack_seq,
            timestamp: Utc::now(),
            payload,
        }
    }
}

pub type AgentWsEnvelope = WsEnvelope<AgentToServer>;
pub type ServerWsEnvelope = WsEnvelope<ServerToAgent>;

fn default_protocol_version() -> u32 {
    PROTOCOL_VERSION
}

// ---------------------------------------------------------------------------
// Shared RPC Outcome & Turn Events
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: String,
    pub message: String,
}

impl RpcError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RpcOutcome<T> {
    Ok { data: T },
    Error { error: RpcError },
}

impl<T> RpcOutcome<T> {
    pub fn ok(data: T) -> Self {
        Self::Ok { data }
    }

    pub fn err(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Error {
            error: RpcError::new(code, message),
        }
    }

    pub fn into_result(self) -> Result<T, RpcError> {
        match self {
            Self::Ok { data } => Ok(data),
            Self::Error { error } => Err(error),
        }
    }
}

impl<T> From<Result<T, RpcError>> for RpcOutcome<T> {
    fn from(value: Result<T, RpcError>) -> Self {
        match value {
            Ok(data) => Self::Ok { data },
            Err(error) => Self::Error { error },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PromptRequestKind {
    #[default]
    ToolApproval,
    Question,
    Permission,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Canonical harness streaming turn events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TurnEvent {
    AssistantDelta {
        text: String,
    },
    ThinkingDelta {
        text: String,
    },
    ToolStart {
        tool_call_id: String,
        name: String,
        #[serde(default)]
        input: serde_json::Value,
    },
    ToolOutput {
        tool_call_id: String,
        output: String,
        #[serde(default)]
        is_stderr: bool,
    },
    ToolEnd {
        tool_call_id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<serde_json::Value>,
        #[serde(default)]
        is_error: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    PromptRequest {
        request_id: String,
        #[serde(default)]
        kind: PromptRequestKind,
        title: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_input: Option<serde_json::Value>,
        #[serde(default)]
        options: Vec<PromptOption>,
    },
    TurnComplete {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native_session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        final_text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<TurnUsage>,
    },
    TurnError {
        code: String,
        message: String,
        #[serde(default)]
        recoverable: bool,
    },
    Usage {
        usage: TurnUsage,
    },
}

impl TurnEvent {
    pub const fn event_type(&self) -> &'static str {
        match self {
            Self::AssistantDelta { .. } => "assistant_delta",
            Self::ThinkingDelta { .. } => "thinking_delta",
            Self::ToolStart { .. } => "tool_start",
            Self::ToolOutput { .. } => "tool_output",
            Self::ToolEnd { .. } => "tool_end",
            Self::PromptRequest { .. } => "prompt_request",
            Self::TurnComplete { .. } => "turn_complete",
            Self::TurnError { .. } => "turn_error",
            Self::Usage { .. } => "usage",
        }
    }
}

// ---------------------------------------------------------------------------
// Git & Workspace RPC Data Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeInfo {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    #[serde(default)]
    pub is_main: bool,
    #[serde(default)]
    pub is_bare: bool,
    #[serde(default)]
    pub is_detached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitFileStatus {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub index_status: String,
    pub worktree_status: String,
    #[serde(default)]
    pub staged: bool,
    #[serde(default)]
    pub unstaged: bool,
    #[serde(default)]
    pub untracked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GitStatusResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    #[serde(default)]
    pub ahead: u32,
    #[serde(default)]
    pub behind: u32,
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub files: Vec<GitFileStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitDiffFile {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    #[serde(default)]
    pub additions: u32,
    #[serde(default)]
    pub deletions: u32,
    #[serde(default)]
    pub binary: bool,
    pub patch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GitDiffResponse {
    pub unified_diff: String,
    #[serde(default)]
    pub files: Vec<GitDiffFile>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommitEntry {
    pub sha: String,
    pub short_sha: String,
    pub author_name: String,
    pub author_email: String,
    pub committed_at: DateTime<Utc>,
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GitLogResponse {
    #[serde(default)]
    pub commits: Vec<GitCommitEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadFileResponse {
    pub path: String,
    pub content: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub is_binary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeEntryKind {
    File,
    Directory,
    Symlink,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeEntry {
    pub path: String,
    pub name: String,
    pub kind: TreeEntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListTreeResponse {
    pub root: String,
    #[serde(default)]
    pub entries: Vec<TreeEntry>,
    #[serde(default)]
    pub truncated: bool,
}

// ---------------------------------------------------------------------------
// Agent -> Server Messages
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentToServer {
    /// Initial handshake sent immediately after connecting to `/api/v1/agents/ws`.
    Hello {
        sandbox_id: Uuid,
        sandbox_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hostname: Option<String>,
        agent_version: String,
        workspace_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git: Option<GitMetadata>,
        #[serde(default)]
        harnesses: Vec<HarnessInfo>,
        #[serde(default)]
        secret_slots: Vec<SecretAccountSlot>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gortex: Option<GortexStatus>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mcp_bridge_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_received_seq: Option<u64>,
    },
    Heartbeat {
        uptime_secs: u64,
        active_turns: u32,
        active_ptys: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gortex_running: Option<bool>,
    },
    InventoryUpdated {
        workspace_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git: Option<GitMetadata>,
        #[serde(default)]
        harnesses: Vec<HarnessInfo>,
        #[serde(default)]
        secret_slots: Vec<SecretAccountSlot>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gortex: Option<GortexStatus>,
    },
    SetupAck {
        profile_version: u64,
        applied: bool,
        #[serde(default)]
        warnings: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    TurnEvent {
        thread_id: Uuid,
        turn_id: Uuid,
        event: TurnEvent,
    },

    // Git / Worktree / File RPC responses
    CreateWorktreeResponse {
        req_id: Uuid,
        outcome: RpcOutcome<WorktreeInfo>,
    },
    RemoveWorktreeResponse {
        req_id: Uuid,
        outcome: RpcOutcome<()>,
    },
    ListWorktreesResponse {
        req_id: Uuid,
        outcome: RpcOutcome<Vec<WorktreeInfo>>,
    },
    GitStatusResponse {
        req_id: Uuid,
        outcome: RpcOutcome<GitStatusResponse>,
    },
    GitDiffResponse {
        req_id: Uuid,
        outcome: RpcOutcome<GitDiffResponse>,
    },
    GitLogResponse {
        req_id: Uuid,
        outcome: RpcOutcome<GitLogResponse>,
    },
    ReadFileResponse {
        req_id: Uuid,
        outcome: RpcOutcome<ReadFileResponse>,
    },
    ListTreeResponse {
        req_id: Uuid,
        outcome: RpcOutcome<ListTreeResponse>,
    },

    // PTY lifecycle notifications (raw I/O flows over binary WS frames via `PtyBinaryFrame`)
    PtyOpened {
        pty_id: Uuid,
        cols: u16,
        rows: u16,
        cwd: String,
    },
    PtyClosed {
        pty_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },

    // Brain MCP tunnel (sandbox local MCP bridge -> server Brain MCP engine)
    McpRequest {
        req_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        brain_scope: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_id: Option<Uuid>,
        jsonrpc_payload: serde_json::Value,
    },

    // Gortex bridge responses & status pushes
    GortexHttpResponse {
        req_id: Uuid,
        status: u16,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    GortexCommandResponse {
        req_id: Uuid,
        status: GortexStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    GortexStatusUpdate {
        status: GortexStatus,
    },
}

// ---------------------------------------------------------------------------
// Server -> Agent Messages
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerToAgent {
    HelloAck {
        sandbox_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        brain_id: Option<Uuid>,
        server_version: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replay_from_seq: Option<u64>,
    },
    HeartbeatAck {
        server_time: DateTime<Utc>,
    },
    RequestInventory,
    SyncSetup {
        profile: AgentSetupProfile,
        brain_mcp_url: String,
    },

    // Thread & Turn orchestration
    StartTurn {
        thread_id: Uuid,
        turn_id: Uuid,
        prompt: String,
        harness_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<EffortLevel>,
        #[serde(default)]
        permission_mode: PermissionMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        osbx_account_slot: Option<String>,
        cwd: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native_session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        system_prompt_append: Option<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    SteerTurn {
        thread_id: Uuid,
        turn_id: Uuid,
        message: String,
    },
    InterruptTurn {
        thread_id: Uuid,
        turn_id: Uuid,
    },
    AnswerPrompt {
        thread_id: Uuid,
        turn_id: Uuid,
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approved: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
        #[serde(default)]
        selected_options: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<serde_json::Value>,
    },

    // Git / Worktree / File RPC requests
    CreateWorktree {
        req_id: Uuid,
        thread_id: Uuid,
        branch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default = "default_true")]
        track_with_gortex: bool,
    },
    RemoveWorktree {
        req_id: Uuid,
        path: String,
        #[serde(default)]
        force: bool,
    },
    ListWorktrees {
        req_id: Uuid,
    },
    GitStatus {
        req_id: Uuid,
        cwd: String,
    },
    GitDiff {
        req_id: Uuid,
        cwd: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_ref: Option<String>,
        #[serde(default)]
        staged: bool,
        #[serde(default)]
        paths: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<usize>,
    },
    GitLog {
        req_id: Uuid,
        cwd: String,
        #[serde(default = "default_git_log_limit")]
        limit: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ref_name: Option<String>,
    },
    ReadFile {
        req_id: Uuid,
        cwd: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_line: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_line: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<usize>,
    },
    ListTree {
        req_id: Uuid,
        cwd: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_depth: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_entries: Option<usize>,
        #[serde(default)]
        include_hidden: bool,
    },

    // PTY control
    PtyOpen {
        pty_id: Uuid,
        cwd: String,
        cols: u16,
        rows: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shell: Option<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    PtyResize {
        pty_id: Uuid,
        cols: u16,
        rows: u16,
    },
    PtyClose {
        pty_id: Uuid,
    },

    // Brain MCP tunnel response
    McpResponse {
        req_id: Uuid,
        jsonrpc_payload: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },

    // Gortex bridge requests
    GortexHttpProxy {
        req_id: Uuid,
        method: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
    },
    GortexSetHookMode {
        req_id: Uuid,
        mode: GortexHookMode,
    },
    GortexTrackPath {
        req_id: Uuid,
        path: String,
    },
    GortexRefreshStatus {
        req_id: Uuid,
    },
}

fn default_true() -> bool {
    true
}

fn default_git_log_limit() -> u32 {
    50
}

// ---------------------------------------------------------------------------
// Binary PTY Frame Format
// ---------------------------------------------------------------------------

/// Version byte for binary PTY WebSocket frames.
pub const PTY_FRAME_VERSION: u8 = 1;

/// Fixed binary header size: 1 byte version + 1 byte kind + 16 bytes `Uuid`.
pub const PTY_FRAME_HEADER_LEN: usize = 18;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PtyFrameKind {
    /// PTY stdout/stderr bytes flowing from sandbox agent -> server.
    Output = 1,
    /// PTY stdin bytes flowing from server -> sandbox agent.
    Input = 2,
}

impl TryFrom<u8> for PtyFrameKind {
    type Error = PtyFrameError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Output),
            2 => Ok(Self::Input),
            other => Err(PtyFrameError::InvalidKind(other)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PtyFrameError {
    #[error(
        "binary PTY frame too short: expected at least {PTY_FRAME_HEADER_LEN} bytes, got {len}"
    )]
    TooShort { len: usize },
    #[error("unsupported binary PTY frame version: {0}")]
    UnsupportedVersion(u8),
    #[error("invalid binary PTY frame kind: {0}")]
    InvalidKind(u8),
}

/// Binary WebSocket frame carrying raw PTY stream bytes without JSON/base64 overhead.
///
/// Layout:
/// - `[0]`: `PTY_FRAME_VERSION` (`0x01`)
/// - `[1]`: `PtyFrameKind` (`0x01` Output, `0x02` Input)
/// - `[2..18]`: 16-byte `Uuid` (`pty_id`)
/// - `[18..]`: raw PTY payload bytes
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtyBinaryFrame {
    pub kind: PtyFrameKind,
    pub pty_id: Uuid,
    pub data: Bytes,
}

impl PtyBinaryFrame {
    pub fn new(kind: PtyFrameKind, pty_id: Uuid, data: impl Into<Bytes>) -> Self {
        Self {
            kind,
            pty_id,
            data: data.into(),
        }
    }

    pub fn output(pty_id: Uuid, data: impl Into<Bytes>) -> Self {
        Self::new(PtyFrameKind::Output, pty_id, data)
    }

    pub fn input(pty_id: Uuid, data: impl Into<Bytes>) -> Self {
        Self::new(PtyFrameKind::Input, pty_id, data)
    }

    pub fn encode(&self) -> Bytes {
        let mut buf = BytesMut::with_capacity(PTY_FRAME_HEADER_LEN + self.data.len());
        buf.put_u8(PTY_FRAME_VERSION);
        buf.put_u8(self.kind as u8);
        buf.put_slice(self.pty_id.as_bytes());
        buf.put_slice(&self.data);
        buf.freeze()
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, PtyFrameError> {
        if bytes.len() < PTY_FRAME_HEADER_LEN {
            return Err(PtyFrameError::TooShort { len: bytes.len() });
        }
        let version = bytes[0];
        if version != PTY_FRAME_VERSION {
            return Err(PtyFrameError::UnsupportedVersion(version));
        }
        let kind = PtyFrameKind::try_from(bytes[1])?;
        let mut id_bytes = [0u8; 16];
        id_bytes.copy_from_slice(&bytes[2..PTY_FRAME_HEADER_LEN]);
        let pty_id = Uuid::from_bytes(id_bytes);
        let data = Bytes::copy_from_slice(&bytes[PTY_FRAME_HEADER_LEN..]);
        Ok(Self { kind, pty_id, data })
    }
}
