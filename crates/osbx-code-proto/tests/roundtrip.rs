use std::collections::BTreeMap;
use std::fmt::Debug;
use std::str::FromStr;

use bytes::Bytes;
use chrono::{TimeZone, Utc};
use osbx_code_proto::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

fn assert_json_roundtrip<T>(value: &T) -> serde_json::Value
where
    T: Serialize + for<'de> Deserialize<'de> + PartialEq + Debug,
{
    let serialized = serde_json::to_string(value).expect("serialize");
    let decoded: T = serde_json::from_str(&serialized).expect("deserialize");
    assert_eq!(
        &decoded, value,
        "round-trip mismatch for JSON: {serialized}"
    );
    serde_json::from_str(&serialized).expect("parse json value")
}

fn fixed_time() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 5, 21, 0, 0).unwrap()
}

fn sample_harness() -> HarnessInfo {
    HarnessInfo {
        id: "claude".into(),
        name: "Claude Code".into(),
        version: Some("1.0.42".into()),
        binary_path: "/opt/harnesses/claude/bin/claude".into(),
        protocol: "stream-json".into(),
        available: true,
        capabilities: HarnessCapabilities {
            supports_streaming: true,
            supports_thinking: true,
            supports_resume: true,
            supports_steering: true,
            supports_permissions: true,
            supports_mcp: true,
            models: vec!["claude-sonnet-4-5".into(), "claude-opus-4-1".into()],
        },
    }
}

fn sample_secret_slot() -> SecretAccountSlot {
    SecretAccountSlot {
        slot: "anthropic:work".into(),
        provider: "anthropic".into(),
        account_name: "work".into(),
        proxy_username: "anthropic-work".into(),
        is_default: true,
    }
}

fn sample_gortex_status() -> GortexStatus {
    GortexStatus {
        available: true,
        running: true,
        version: Some("0.4.1".into()),
        endpoint: "http://127.0.0.1:7411".into(),
        hook_mode: GortexHookMode::ConsultUnlock,
        tracked_paths: vec![
            "/workspace".into(),
            "/home/agent/.osbx-code/worktrees/t1".into(),
        ],
        error: None,
    }
}

fn sample_git_metadata() -> GitMetadata {
    GitMetadata {
        is_git_repo: true,
        repo_root: Some("/workspace".into()),
        remote_url: Some("https://github.com/lazarnerd/osbx-code.git".into()),
        branch: Some("main".into()),
        head_sha: Some("abcdef1234567890".into()),
        dirty: false,
    }
}

fn sample_usage() -> TurnUsage {
    TurnUsage {
        input_tokens: 1200,
        output_tokens: 450,
        cache_read_tokens: 800,
        cache_creation_tokens: 100,
        cost_usd: Some(0.0125),
        duration_ms: Some(2350),
    }
}

fn sample_setup_profile(project_id: Uuid, sandbox_id: Option<Uuid>) -> AgentSetupProfile {
    AgentSetupProfile {
        id: Uuid::new_v4(),
        project_id,
        sandbox_id,
        version: 3,
        mcp_servers: vec![
            McpServerConfig {
                name: "brain".into(),
                transport: McpTransport::Http,
                url: Some("http://127.0.0.1:7420/mcp".into()),
                command: None,
                args: vec![],
                env: BTreeMap::new(),
                headers: BTreeMap::from([("X-Client".into(), "osbx-code".into())]),
                enabled: true,
                managed: true,
            },
            McpServerConfig {
                name: "local-tool".into(),
                transport: McpTransport::Stdio,
                url: None,
                command: Some("/usr/local/bin/tool".into()),
                args: vec!["--stdio".into()],
                env: BTreeMap::from([("RUST_LOG".into(), "info".into())]),
                headers: BTreeMap::new(),
                enabled: true,
                managed: false,
            },
        ],
        instructions: vec![InstructionBlock {
            id: "inst-1".into(),
            title: "Rust style".into(),
            target: "all".into(),
            content: "Prefer strongly typed structs.".into(),
            enabled: true,
        }],
        skills: vec![SkillBundle {
            name: "brain-orient".into(),
            description: "Orient with the project brain".into(),
            content: "# Skill\nCall orient first.".into(),
            enabled: true,
        }],
        default_harness: Some("claude".into()),
        harness_presets: vec![HarnessPreset {
            harness_id: "claude".into(),
            model: Some("claude-sonnet-4-5".into()),
            effort: Some(EffortLevel::High),
            permission_mode: PermissionMode::AcceptEdits,
            default_account_slot: Some("anthropic:work".into()),
            allowed_account_slots: vec!["anthropic:personal".into(), "anthropic:work".into()],
            extra_args: vec!["--verbose".into()],
        }],
        auto_wire_brain_mcp: true,
        auto_wire_gortex_mcp: true,
        updated_at: fixed_time(),
    }
}

fn sample_graph_node() -> BrainGraphNode {
    let mut properties = serde_json::Map::new();
    properties.insert("port".into(), json!(4100));
    BrainGraphNode {
        id: "svc:osbx-code-server".into(),
        label: "Service".into(),
        name: "osbx-code-server".into(),
        description: Some("Host Axum control plane".into()),
        aliases: vec!["control-plane".into()],
        repo: Some("osbx-code".into()),
        evidence: vec!["crates/osbx-code-server/src/main.rs:1".into()],
        confidence: Some(0.95),
        indexed_sha: Some("deadbeef".into()),
        created_by: Some("indexer".into()),
        updated_at: Some(fixed_time()),
        properties,
    }
}

fn sample_graph_edge() -> BrainGraphEdge {
    BrainGraphEdge {
        id: "edge:1".into(),
        edge_type: "CALLS".into(),
        source: "svc:osbx-code-agent".into(),
        target: "svc:osbx-code-server".into(),
        description: Some("Outbound WS tunnel over CONNECT".into()),
        repo: Some("osbx-code".into()),
        evidence: vec!["docs/DESIGN.md:44".into()],
        confidence: Some(0.98),
        properties: serde_json::Map::new(),
    }
}

// ---------------------------------------------------------------------------
// 1. All TurnEvent Variants
// ---------------------------------------------------------------------------

#[test]
fn turn_event_all_variants_roundtrip() {
    let cases = vec![
        (
            "assistant_delta",
            TurnEvent::AssistantDelta {
                text: "Hello world".into(),
            },
        ),
        (
            "thinking_delta",
            TurnEvent::ThinkingDelta {
                text: "Checking workspace layout...".into(),
            },
        ),
        (
            "tool_start",
            TurnEvent::ToolStart {
                tool_call_id: "call_1".into(),
                name: "read_file".into(),
                input: json!({"path": "Cargo.toml"}),
            },
        ),
        (
            "tool_output",
            TurnEvent::ToolOutput {
                tool_call_id: "call_1".into(),
                output: "[workspace]\n".into(),
                is_stderr: false,
            },
        ),
        (
            "tool_end",
            TurnEvent::ToolEnd {
                tool_call_id: "call_1".into(),
                name: "read_file".into(),
                output: Some(json!({"lines": 20})),
                is_error: false,
                duration_ms: Some(14),
            },
        ),
        (
            "prompt_request",
            TurnEvent::PromptRequest {
                request_id: "req_42".into(),
                kind: PromptRequestKind::ToolApproval,
                title: "Approve command".into(),
                message: "Run cargo test?".into(),
                tool_name: Some("bash".into()),
                tool_input: Some(json!({"cmd": "cargo test"})),
                options: vec![
                    PromptOption {
                        id: "allow".into(),
                        label: "Allow once".into(),
                        description: Some("Run this command".into()),
                    },
                    PromptOption {
                        id: "deny".into(),
                        label: "Deny".into(),
                        description: None,
                    },
                ],
            },
        ),
        (
            "turn_complete",
            TurnEvent::TurnComplete {
                native_session_id: Some("sess_abc".into()),
                final_text: Some("All checks passed.".into()),
                usage: Some(sample_usage()),
            },
        ),
        (
            "turn_error",
            TurnEvent::TurnError {
                code: "harness_exit".into(),
                message: "process exited with status 1".into(),
                recoverable: true,
            },
        ),
        (
            "usage",
            TurnEvent::Usage {
                usage: sample_usage(),
            },
        ),
    ];

    for (expected_type, event) in cases {
        assert_eq!(event.event_type(), expected_type);
        let val = assert_json_roundtrip(&event);
        assert_eq!(val["type"], expected_type);
    }
}

// ---------------------------------------------------------------------------
// 2. All AgentToServer Variants in Sequence-Numbered WsEnvelope
// ---------------------------------------------------------------------------

#[test]
fn agent_to_server_all_variants_roundtrip() {
    let sandbox_id = Uuid::new_v4();
    let thread_id = Uuid::new_v4();
    let turn_id = Uuid::new_v4();
    let req_id = Uuid::new_v4();
    let pty_id = Uuid::new_v4();

    let worktree = WorktreeInfo {
        path: "/home/agent/.osbx-code/worktrees/t1".into(),
        branch: Some("feat/proto".into()),
        head_sha: Some("1234567".into()),
        is_main: false,
        is_bare: false,
        is_detached: false,
        thread_id: Some(thread_id),
    };

    let variants: Vec<AgentToServer> = vec![
        AgentToServer::Hello {
            sandbox_id,
            sandbox_name: "sbx-dev-1".into(),
            hostname: Some("sbx-dev-1.local".into()),
            agent_version: "0.1.0".into(),
            workspace_path: "/workspace".into(),
            git: Some(sample_git_metadata()),
            harnesses: vec![sample_harness()],
            secret_slots: vec![sample_secret_slot()],
            gortex: Some(sample_gortex_status()),
            mcp_bridge_url: Some("http://127.0.0.1:7420/mcp".into()),
            last_received_seq: Some(12),
        },
        AgentToServer::Heartbeat {
            uptime_secs: 3600,
            active_turns: 2,
            active_ptys: 1,
            gortex_running: Some(true),
        },
        AgentToServer::InventoryUpdated {
            workspace_path: "/workspace".into(),
            git: Some(sample_git_metadata()),
            harnesses: vec![sample_harness()],
            secret_slots: vec![sample_secret_slot()],
            gortex: Some(sample_gortex_status()),
        },
        AgentToServer::SetupAck {
            profile_version: 3,
            applied: true,
            warnings: vec!["agy config dir created".into()],
            error: None,
        },
        AgentToServer::TurnEvent {
            thread_id,
            turn_id,
            event: TurnEvent::AssistantDelta {
                text: "streaming...".into(),
            },
        },
        AgentToServer::CreateWorktreeResponse {
            req_id,
            outcome: RpcOutcome::ok(worktree.clone()),
        },
        AgentToServer::RemoveWorktreeResponse {
            req_id,
            outcome: RpcOutcome::ok(()),
        },
        AgentToServer::RemoveWorktreeResponse {
            req_id,
            outcome: RpcOutcome::err("dirty_worktree", "uncommitted changes"),
        },
        AgentToServer::ListWorktreesResponse {
            req_id,
            outcome: RpcOutcome::ok(vec![worktree]),
        },
        AgentToServer::GitStatusResponse {
            req_id,
            outcome: RpcOutcome::ok(GitStatusResponse {
                branch: Some("main".into()),
                head_sha: Some("abc123".into()),
                ahead: 1,
                behind: 0,
                dirty: true,
                files: vec![GitFileStatus {
                    path: "Cargo.toml".into(),
                    old_path: None,
                    index_status: "M".into(),
                    worktree_status: " ".into(),
                    staged: true,
                    unstaged: false,
                    untracked: false,
                    additions: Some(12),
                    deletions: Some(2),
                }],
            }),
        },
        AgentToServer::GitDiffResponse {
            req_id,
            outcome: RpcOutcome::ok(GitDiffResponse {
                unified_diff: "--- a/Cargo.toml\n+++ b/Cargo.toml\n".into(),
                files: vec![GitDiffFile {
                    path: "Cargo.toml".into(),
                    old_path: None,
                    additions: 12,
                    deletions: 2,
                    binary: false,
                    patch: "@@ -1,2 +1,12 @@".into(),
                }],
                truncated: false,
            }),
        },
        AgentToServer::GitLogResponse {
            req_id,
            outcome: RpcOutcome::ok(GitLogResponse {
                commits: vec![GitCommitEntry {
                    sha: "0123456789abcdef".into(),
                    short_sha: "0123456".into(),
                    author_name: "Developer".into(),
                    author_email: "dev@example.com".into(),
                    committed_at: fixed_time(),
                    subject: "feat: initial proto".into(),
                    body: Some("Detailed body".into()),
                }],
            }),
        },
        AgentToServer::ReadFileResponse {
            req_id,
            outcome: RpcOutcome::ok(ReadFileResponse {
                path: "README.md".into(),
                content: "# osbx-code\n".into(),
                size_bytes: 12,
                truncated: false,
                is_binary: false,
                sha256: Some("e3b0c442".into()),
            }),
        },
        AgentToServer::ListTreeResponse {
            req_id,
            outcome: RpcOutcome::ok(ListTreeResponse {
                root: "/workspace".into(),
                entries: vec![
                    TreeEntry {
                        path: "crates".into(),
                        name: "crates".into(),
                        kind: TreeEntryKind::Directory,
                        size_bytes: None,
                    },
                    TreeEntry {
                        path: "Cargo.toml".into(),
                        name: "Cargo.toml".into(),
                        kind: TreeEntryKind::File,
                        size_bytes: Some(640),
                    },
                ],
                truncated: false,
            }),
        },
        AgentToServer::PtyOpened {
            pty_id,
            cols: 120,
            rows: 36,
            cwd: "/workspace".into(),
        },
        AgentToServer::PtyClosed {
            pty_id,
            exit_code: Some(0),
            reason: Some("eof".into()),
        },
        AgentToServer::McpRequest {
            req_id,
            brain_scope: Some("osbx-ecosystem".into()),
            thread_id: Some(thread_id),
            jsonrpc_payload: json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        },
        AgentToServer::GortexHttpResponse {
            req_id,
            status: 200,
            headers: BTreeMap::from([("content-type".into(), "application/json".into())]),
            body: "{\"ok\":true}".into(),
            error: None,
        },
        AgentToServer::GortexCommandResponse {
            req_id,
            status: sample_gortex_status(),
            error: None,
        },
        AgentToServer::GortexStatusUpdate {
            status: sample_gortex_status(),
        },
    ];

    for (idx, payload) in variants.into_iter().enumerate() {
        let env = WsEnvelope {
            protocol_version: PROTOCOL_VERSION,
            seq: (idx as u64) + 1,
            ack_seq: Some(idx as u64),
            timestamp: fixed_time(),
            payload,
        };
        let val = assert_json_roundtrip(&env);
        assert_eq!(val["protocol_version"], PROTOCOL_VERSION);
        assert_eq!(val["seq"], (idx as u64) + 1);
    }
}

// ---------------------------------------------------------------------------
// 3. All ServerToAgent Variants in Sequence-Numbered WsEnvelope
// ---------------------------------------------------------------------------

#[test]
fn server_to_agent_all_variants_roundtrip() {
    let sandbox_id = Uuid::new_v4();
    let project_id = Uuid::new_v4();
    let brain_id = Uuid::new_v4();
    let thread_id = Uuid::new_v4();
    let turn_id = Uuid::new_v4();
    let req_id = Uuid::new_v4();
    let pty_id = Uuid::new_v4();

    let variants: Vec<ServerToAgent> = vec![
        ServerToAgent::HelloAck {
            sandbox_id,
            project_id: Some(project_id),
            brain_id: Some(brain_id),
            server_version: "0.1.0".into(),
            replay_from_seq: Some(5),
        },
        ServerToAgent::HeartbeatAck {
            server_time: fixed_time(),
        },
        ServerToAgent::RequestInventory,
        ServerToAgent::SyncSetup {
            profile: sample_setup_profile(project_id, Some(sandbox_id)),
            brain_mcp_url: "http://127.0.0.1:7420/mcp".into(),
        },
        ServerToAgent::StartTurn {
            thread_id,
            turn_id,
            prompt: "Implement osbx-code-proto".into(),
            harness_id: "claude".into(),
            model: Some("claude-sonnet-4-5".into()),
            effort: Some(EffortLevel::High),
            permission_mode: PermissionMode::AcceptEdits,
            osbx_account_slot: Some("anthropic:work".into()),
            cwd: "/workspace".into(),
            native_session_id: Some("sess_1".into()),
            system_prompt_append: Some("Brain orientation context".into()),
            env: BTreeMap::from([("FOO".into(), "bar".into())]),
        },
        ServerToAgent::SteerTurn {
            thread_id,
            turn_id,
            message: "Also add unit tests".into(),
        },
        ServerToAgent::InterruptTurn { thread_id, turn_id },
        ServerToAgent::AnswerPrompt {
            thread_id,
            turn_id,
            request_id: "req_42".into(),
            approved: Some(true),
            answer: Some("Go ahead".into()),
            selected_options: vec!["allow".into()],
            payload: Some(json!({"remember": true})),
        },
        ServerToAgent::CreateWorktree {
            req_id,
            thread_id,
            branch: "feat/thread-1".into(),
            base_ref: Some("main".into()),
            path: None,
            track_with_gortex: true,
        },
        ServerToAgent::RemoveWorktree {
            req_id,
            path: "/home/agent/.osbx-code/worktrees/t1".into(),
            force: false,
        },
        ServerToAgent::ListWorktrees { req_id },
        ServerToAgent::GitStatus {
            req_id,
            cwd: "/workspace".into(),
        },
        ServerToAgent::GitDiff {
            req_id,
            cwd: "/workspace".into(),
            base_ref: Some("HEAD".into()),
            staged: false,
            paths: vec!["crates/".into()],
            max_bytes: Some(262_144),
        },
        ServerToAgent::GitLog {
            req_id,
            cwd: "/workspace".into(),
            limit: 25,
            ref_name: Some("main".into()),
        },
        ServerToAgent::ReadFile {
            req_id,
            cwd: "/workspace".into(),
            path: "docs/DESIGN.md".into(),
            start_line: Some(1),
            end_line: Some(100),
            max_bytes: Some(65_536),
        },
        ServerToAgent::ListTree {
            req_id,
            cwd: "/workspace".into(),
            path: Some("crates".into()),
            max_depth: Some(4),
            max_entries: Some(500),
            include_hidden: false,
        },
        ServerToAgent::PtyOpen {
            pty_id,
            cwd: "/workspace".into(),
            cols: 120,
            rows: 36,
            shell: Some("/bin/bash".into()),
            env: BTreeMap::from([("TERM".into(), "xterm-256color".into())]),
        },
        ServerToAgent::PtyResize {
            pty_id,
            cols: 140,
            rows: 40,
        },
        ServerToAgent::PtyClose { pty_id },
        ServerToAgent::McpResponse {
            req_id,
            jsonrpc_payload: json!({"jsonrpc": "2.0", "id": 1, "result": {"tools": []}}),
            error: None,
        },
        ServerToAgent::GortexHttpProxy {
            req_id,
            method: "POST".into(),
            path: "/v1/symbols/search".into(),
            query: Some("limit=20".into()),
            headers: BTreeMap::from([("accept".into(), "application/json".into())]),
            body: Some("{\"query\":\"WsEnvelope\"}".into()),
        },
        ServerToAgent::GortexSetHookMode {
            req_id,
            mode: GortexHookMode::Enrich,
        },
        ServerToAgent::GortexTrackPath {
            req_id,
            path: "/home/agent/.osbx-code/worktrees/t1".into(),
        },
        ServerToAgent::GortexRefreshStatus { req_id },
    ];

    for (idx, payload) in variants.into_iter().enumerate() {
        let env = WsEnvelope {
            protocol_version: PROTOCOL_VERSION,
            seq: (idx as u64) + 1,
            ack_seq: None,
            timestamp: fixed_time(),
            payload,
        };
        assert_json_roundtrip(&env);
    }
}

// ---------------------------------------------------------------------------
// 4. Domain & REST API DTOs + BrowserEvent / BrowserCommand
// ---------------------------------------------------------------------------

#[test]
fn domain_models_roundtrip() {
    let owner_id = Uuid::new_v4();
    let project_id = Uuid::new_v4();
    let sandbox_id = Uuid::new_v4();
    let brain_id = Uuid::new_v4();
    let thread_id = Uuid::new_v4();
    let turn_id = Uuid::new_v4();

    assert_json_roundtrip(&Principal {
        id: owner_id,
        username: "admin".into(),
        display_name: "Local Admin".into(),
        email: Some("admin@localhost".into()),
        role: PrincipalRole::Admin,
        created_at: fixed_time(),
    });

    assert_json_roundtrip(&Project {
        id: project_id,
        owner_id,
        slug: "osbx-code".into(),
        name: "osbx-code".into(),
        description: Some("Control plane for osbx sandboxes".into()),
        repo_url: Some("https://github.com/lazarnerd/osbx-code".into()),
        default_branch: Some("main".into()),
        brain_id: Some(brain_id),
        created_at: fixed_time(),
        updated_at: fixed_time(),
    });

    let sandbox = Sandbox {
        id: sandbox_id,
        owner_id,
        project_id: Some(project_id),
        name: "sbx-dev-1".into(),
        hostname: Some("sbx-dev-1".into()),
        status: SandboxStatus::Online,
        agent_version: Some("0.1.0".into()),
        workspace_path: "/workspace".into(),
        git: Some(sample_git_metadata()),
        harnesses: vec![sample_harness()],
        secret_slots: vec![sample_secret_slot()],
        gortex: Some(sample_gortex_status()),
        mcp_bridge_url: Some("http://127.0.0.1:7420/mcp".into()),
        last_seen_at: Some(fixed_time()),
        created_at: fixed_time(),
        updated_at: fixed_time(),
    };
    assert_json_roundtrip(&sandbox);

    assert_json_roundtrip(&EnrollmentToken {
        id: Uuid::new_v4(),
        owner_id,
        project_id: Some(project_id),
        label: "dev-sandboxes".into(),
        token_prefix: "osbx_enr_9a2f".into(),
        reusable: true,
        use_count: 1,
        max_uses: Some(10),
        expires_at: Some(fixed_time()),
        revoked_at: None,
        created_at: fixed_time(),
    });

    assert_json_roundtrip(&EnrollRequest {
        enrollment_token: "osbx_enr_secret".into(),
        sandbox_name: "sbx-dev-1".into(),
        hostname: Some("sbx-dev-1".into()),
        workspace_path: "/workspace".into(),
        project_hint: Some("osbx-code".into()),
        agent_version: "0.1.0".into(),
    });

    assert_json_roundtrip(&EnrollResponse {
        sandbox_id,
        sandbox_token: "osbx_sbx_secret".into(),
        project_id: Some(project_id),
        ws_url: Some("ws://127.0.0.1:4100/api/v1/agents/ws".into()),
    });

    assert_json_roundtrip(&sample_setup_profile(project_id, None));

    // WorktreeMode wire values
    assert_eq!(
        serde_json::to_value(WorktreeMode::WorkspaceRoot).unwrap(),
        json!("workspace_root")
    );
    assert_eq!(
        serde_json::to_value(WorktreeMode::Worktree).unwrap(),
        json!("worktree")
    );

    // PermissionMode wire values (matching Claude Code flags)
    assert_eq!(
        serde_json::to_value(PermissionMode::Default).unwrap(),
        json!("default")
    );
    assert_eq!(
        serde_json::to_value(PermissionMode::AcceptEdits).unwrap(),
        json!("acceptEdits")
    );
    assert_eq!(
        serde_json::to_value(PermissionMode::Plan).unwrap(),
        json!("plan")
    );
    assert_eq!(
        serde_json::to_value(PermissionMode::BypassPermissions).unwrap(),
        json!("bypassPermissions")
    );

    // GortexHookMode wire values & FromStr/Display
    for (mode, expected) in [
        (GortexHookMode::Enrich, "enrich"),
        (GortexHookMode::Deny, "deny"),
        (GortexHookMode::ConsultUnlock, "consult-unlock"),
        (GortexHookMode::Nudge, "nudge"),
        (GortexHookMode::None, "none"),
    ] {
        assert_eq!(mode.to_string(), expected);
        assert_eq!(GortexHookMode::from_str(expected).unwrap(), mode);
        assert_eq!(serde_json::to_value(mode).unwrap(), json!(expected));
        assert_json_roundtrip(&mode);
    }
    assert!(GortexHookMode::from_str("bogus").is_err());

    let thread = Thread {
        id: thread_id,
        project_id,
        sandbox_id: Some(sandbox_id),
        owner_id,
        title: "Build protocol crate".into(),
        harness_id: "claude".into(),
        model: Some("claude-sonnet-4-5".into()),
        effort: Some(EffortLevel::High),
        permission_mode: PermissionMode::AcceptEdits,
        osbx_account_slot: Some("anthropic:work".into()),
        worktree_mode: WorktreeMode::Worktree,
        worktree_path: Some("/home/agent/.osbx-code/worktrees/t1".into()),
        branch: Some("feat/proto".into()),
        base_ref: Some("main".into()),
        native_session_id: Some("sess_1".into()),
        status: ThreadStatus::Running,
        brain_notes_doc_id: Some(Uuid::new_v4()),
        created_at: fixed_time(),
        updated_at: fixed_time(),
    };
    assert_json_roundtrip(&thread);

    let turn = Turn {
        id: turn_id,
        thread_id,
        turn_number: 1,
        prompt: "Build osbx-code-proto".into(),
        harness_id: "claude".into(),
        model: Some("claude-sonnet-4-5".into()),
        effort: Some(EffortLevel::High),
        permission_mode: PermissionMode::AcceptEdits,
        osbx_account_slot: Some("anthropic:work".into()),
        status: TurnStatus::Completed,
        usage: Some(sample_usage()),
        error: None,
        started_at: Some(fixed_time()),
        completed_at: Some(fixed_time()),
        created_at: fixed_time(),
    };
    assert_json_roundtrip(&turn);

    assert_json_roundtrip(&TurnEventRecord {
        id: Uuid::new_v4(),
        thread_id,
        turn_id,
        seq: 1,
        event_type: "assistant_delta".into(),
        payload: TurnEvent::AssistantDelta {
            text: "Done!".into(),
        },
        created_at: fixed_time(),
    });

    // Brain & LLM configs
    for provider in [
        BrainLlmProvider::OpenAiCompatible,
        BrainLlmProvider::Anthropic,
        BrainLlmProvider::Ollama,
    ] {
        let cfg = BrainLlmConfig {
            provider,
            base_url: Some("http://localhost:11434/v1".into()),
            model: "qwen2.5-coder:32b".into(),
            api_key_ref: Some("BRAIN_LLM_API_KEY".into()),
            api_key: None,
            temperature: Some(0.1),
            max_tokens: Some(4096),
        };
        assert_json_roundtrip(&cfg);
    }

    let binding = BrainProjectBinding {
        brain_id,
        project_id,
        repo_slug: "osbx-code".into(),
        git_url: Some("https://github.com/lazarnerd/osbx-code.git".into()),
        last_indexed_sha: Some("deadbeef".into()),
        last_indexed_at: Some(fixed_time()),
    };
    assert_json_roundtrip(&binding);

    assert_json_roundtrip(&Brain {
        id: brain_id,
        owner_id,
        name: "osbx-ecosystem".into(),
        description: Some("Shared brain for osbx + osbx-code".into()),
        graph_key: format!("brain_{brain_id}"),
        llm_config: Some(BrainLlmConfig {
            provider: BrainLlmProvider::OpenAiCompatible,
            base_url: Some("https://openrouter.ai/api/v1".into()),
            model: "anthropic/claude-3.7-sonnet".into(),
            api_key_ref: Some("OPENROUTER_API_KEY".into()),
            api_key: None,
            temperature: Some(0.0),
            max_tokens: Some(8192),
        }),
        indexing_status: IndexJobState::Idle,
        projects: vec![binding],
        created_at: fixed_time(),
        updated_at: fixed_time(),
    });

    for (kind, expected) in [
        (BrainDocumentKind::Notes, "notes"),
        (BrainDocumentKind::Doc, "doc"),
        (BrainDocumentKind::Skill, "skill"),
        (BrainDocumentKind::Memory, "memory"),
    ] {
        assert_eq!(kind.as_str(), expected);
        let doc = BrainDocument {
            id: Uuid::new_v4(),
            brain_id,
            project_id: Some(project_id),
            thread_id: Some(thread_id),
            kind,
            title: format!("Sample {expected}"),
            content: "Body text".into(),
            metadata: json!({"tags": ["arch"]}),
            status: BrainDocumentStatus::Active,
            created_at: fixed_time(),
            updated_at: fixed_time(),
        };
        let val = assert_json_roundtrip(&doc);
        assert_eq!(val["kind"], expected);
    }

    let subgraph = BrainSubgraph {
        brain_id,
        nodes: vec![sample_graph_node()],
        edges: vec![sample_graph_edge()],
    };
    assert_json_roundtrip(&subgraph);

    assert_json_roundtrip(&BrainSearchHit {
        id: "svc:osbx-code-server".into(),
        kind: BrainSearchHitKind::GraphNode,
        doc_kind: None,
        node_type: Some("Service".into()),
        title: "osbx-code-server".into(),
        snippet: "Host Axum control plane".into(),
        repo: Some("osbx-code".into()),
        evidence: vec!["crates/osbx-code-server/src/main.rs:1".into()],
        score: 0.91,
        lexical_score: Some(0.85),
        vector_score: Some(0.94),
        metadata: json!({}),
    });

    let index_status = IndexJobStatus {
        job_id: Some(Uuid::new_v4()),
        brain_id,
        project_id: Some(project_id),
        state: IndexJobState::Running,
        mode: IndexMode::Incremental,
        files_scanned: 14,
        files_total: 42,
        nodes_upserted: 10,
        edges_upserted: 18,
        used_gortex: true,
        message: Some("Indexing crates/osbx-code-proto".into()),
        error: None,
        started_at: Some(fixed_time()),
        finished_at: None,
    };
    assert_json_roundtrip(&index_status);

    assert_json_roundtrip(&BrainGraphFlag {
        id: Uuid::new_v4(),
        brain_id,
        node_id: Some("svc:osbx-code-server".into()),
        edge_id: None,
        reason: "Port changed to 4100".into(),
        suggested_fix: Some("Update port property".into()),
        evidence: vec!["docker-compose.yml:10".into()],
        status: BrainGraphFlagStatus::Pending,
        created_at: fixed_time(),
        resolved_at: None,
    });

    // BrowserCommand & BrowserEvent all variants
    let pty_id = Uuid::new_v4();
    let browser_cmds = vec![
        BrowserCommand::SubscribeThread {
            thread_id,
            after_seq: Some(10),
        },
        BrowserCommand::UnsubscribeThread { thread_id },
        BrowserCommand::SubscribeBrain { brain_id },
        BrowserCommand::SubscribeSandbox { sandbox_id },
        BrowserCommand::PtyOpen {
            sandbox_id,
            thread_id: Some(thread_id),
            pty_id,
            cols: 80,
            rows: 24,
            cwd: Some("/workspace".into()),
        },
        BrowserCommand::PtyInput {
            pty_id,
            data_base64: "bHMK".into(),
        },
        BrowserCommand::PtyResize {
            pty_id,
            cols: 120,
            rows: 30,
        },
        BrowserCommand::PtyClose { pty_id },
        BrowserCommand::Ping,
    ];
    for cmd in browser_cmds {
        assert_json_roundtrip(&cmd);
    }

    let browser_events = vec![
        BrowserEvent::TurnEvent {
            thread_id,
            turn_id,
            seq: 1,
            event: TurnEvent::AssistantDelta { text: "hi".into() },
        },
        BrowserEvent::ThreadUpdated { thread },
        BrowserEvent::TurnUpdated { turn },
        BrowserEvent::SandboxStatusChanged {
            sandbox_id,
            status: SandboxStatus::Online,
            last_seen_at: Some(fixed_time()),
        },
        BrowserEvent::SandboxUpdated { sandbox },
        BrowserEvent::GortexStatusUpdated {
            sandbox_id,
            status: sample_gortex_status(),
        },
        BrowserEvent::IndexJobUpdated {
            status: index_status,
        },
        BrowserEvent::BrainUpdated { brain_id },
        BrowserEvent::PtyOutput {
            pty_id,
            data_base64: "aGVsbG8K".into(),
        },
        BrowserEvent::PtyClosed {
            pty_id,
            exit_code: Some(0),
            reason: None,
        },
        BrowserEvent::Error {
            code: "unauthorized".into(),
            message: "invalid token".into(),
        },
        BrowserEvent::Pong,
    ];
    for ev in browser_events {
        assert_json_roundtrip(&ev);
    }
}

// ---------------------------------------------------------------------------
// 5. JSON-RPC 2.0 & Brain MCP Tool Types
// ---------------------------------------------------------------------------

#[test]
fn mcp_and_brain_tools_roundtrip() {
    let req = JsonRpcRequest::new(
        Some(JsonRpcId::Number(1)),
        "tools/call",
        Some(json!({"name": "orient", "arguments": {"repo": "osbx-code"}})),
    );
    assert!(!req.is_notification());
    assert_json_roundtrip(&req);

    let notif = JsonRpcRequest::new(None, "notifications/initialized", None);
    assert!(notif.is_notification());
    assert_json_roundtrip(&notif);

    let ok_resp = JsonRpcResponse::success(JsonRpcId::String("req-1".into()), json!({"ok": true}));
    assert_json_roundtrip(&ok_resp);

    let err_resp = JsonRpcResponse::error(
        JsonRpcId::Null,
        JsonRpcError::method_not_found("unknown/method"),
    );
    assert_json_roundtrip(&err_resp);

    let init_params = McpInitializeParams {
        protocol_version: MCP_PROTOCOL_VERSION.into(),
        capabilities: json!({}),
        client_info: Some(McpImplementation {
            name: "claude-code".into(),
            version: "1.0.0".into(),
        }),
    };
    assert_json_roundtrip(&init_params);

    let init_result = McpInitializeResult {
        protocol_version: MCP_PROTOCOL_VERSION.into(),
        capabilities: McpServerCapabilities {
            tools: Some(McpToolsCapability {
                list_changed: Some(false),
            }),
            resources: None,
            prompts: None,
        },
        server_info: McpImplementation {
            name: "osbx-code-brain".into(),
            version: "0.1.0".into(),
        },
        instructions: Some("Call orient first.".into()),
    };
    assert_json_roundtrip(&init_result);

    // Tool definitions cover all 10 tools
    let defs = brain_mcp_tool_definitions();
    assert_eq!(defs.len(), BrainMcpTool::ALL.len());
    assert_eq!(defs.len(), 10);
    for (tool, def) in BrainMcpTool::ALL.iter().zip(defs.iter()) {
        assert_eq!(tool.as_str(), def.name);
        assert_eq!(BrainMcpTool::from_str(&def.name).unwrap(), *tool);
        assert_json_roundtrip(def);
    }
    assert_json_roundtrip(&McpToolsListResult { tools: defs });

    let call_params = McpToolCallParams {
        name: "orient".into(),
        arguments: json!({"repo": "osbx-code"}),
    };
    assert_json_roundtrip(&call_params);

    let tool_res = McpToolCallResult::json(&json!({"status": "ok"})).unwrap();
    assert_json_roundtrip(&tool_res);
    assert_json_roundtrip(&McpToolCallResult::error("read-only query violation"));

    // All 10 Brain MCP tool param & result types
    let brain_id = Uuid::new_v4();
    let doc_id = Uuid::new_v4();
    let doc_summary = BrainDocumentSummary {
        id: doc_id,
        kind: BrainDocumentKind::Notes,
        title: "Thread A Notes".into(),
        project_id: None,
        updated_at: fixed_time(),
    };

    // 1. orient
    assert_json_roundtrip(&OrientParams {
        repo: Some("osbx-code".into()),
        thread_id: Some(Uuid::new_v4()),
    });
    assert_json_roundtrip(&OrientResult {
        brain_id,
        brain_name: "osbx-ecosystem".into(),
        repo: Some("osbx-code".into()),
        repos: vec!["osbx-code".into(), "osbx".into()],
        key_entrypoints: vec![sample_graph_node()],
        current_thread_notes_id: Some(doc_id),
        recent_notes: vec![doc_summary.clone()],
        docs_and_skills: vec![],
        summary: "Repo bearings summary".into(),
    });

    // 2. find_entity
    let fe = FindEntityParams {
        q: Some("websocket".into()),
        qs: vec!["gortex".into()],
        repo: Some("osbx-code".into()),
        label: Some("Service".into()),
        limit: Some(10),
    };
    assert_eq!(fe.queries(), vec!["websocket", "gortex"]);
    assert_json_roundtrip(&fe);
    assert_json_roundtrip(&FindEntityResult { hits: vec![] });

    // 3. get_entity
    let ge = GetEntityParams {
        id: Some("svc:osbx-code-server".into()),
        ids: vec![format!("notes:{doc_id}")],
        include_edges: Some(true),
    };
    assert_eq!(ge.entity_ids().len(), 2);
    assert_json_roundtrip(&ge);
    assert_json_roundtrip(&GetEntityResult {
        entities: vec![
            EntityDetail::GraphNode {
                node: sample_graph_node(),
                incoming: vec![sample_graph_edge()],
                outgoing: vec![],
                anchored_docs: vec![doc_summary],
            },
            EntityDetail::Document {
                document: BrainDocument {
                    id: doc_id,
                    brain_id,
                    project_id: None,
                    thread_id: None,
                    kind: BrainDocumentKind::Memory,
                    title: "Remembered rule".into(),
                    content: "Never commit API keys.".into(),
                    metadata: json!({}),
                    status: BrainDocumentStatus::Active,
                    created_at: fixed_time(),
                    updated_at: fixed_time(),
                },
            },
        ],
        not_found: vec!["missing:1".into()],
    });

    // 4. read_query
    assert_json_roundtrip(&ReadQueryParams {
        cypher: "MATCH (n:Service) RETURN n.name LIMIT 10".into(),
        params: BTreeMap::from([("repo".into(), json!("osbx-code"))]),
        limit: Some(10),
    });
    assert_json_roundtrip(&ReadQueryResult {
        columns: vec!["n.name".into()],
        rows: vec![vec![json!("osbx-code-server")]],
        row_count: 1,
    });

    // 5. list_schema
    assert_json_roundtrip(&ListSchemaParams {});
    assert_json_roundtrip(&ListSchemaResult {
        node_labels: BRAIN_NODE_LABELS.iter().map(|s| (*s).to_owned()).collect(),
        edge_types: BRAIN_EDGE_TYPES.iter().map(|s| (*s).to_owned()).collect(),
        node_counts: BTreeMap::from([("Service".into(), 3)]),
        edge_counts: BTreeMap::from([("CALLS".into(), 5)]),
    });

    // 6. search_knowledge
    let sk = SearchKnowledgeParams {
        q: Some("proxy CONNECT".into()),
        qs: vec!["pty".into()],
        kind: Some(BrainDocumentKind::Doc),
        repo: Some("osbx-code".into()),
        node_id: None,
        limit: Some(15),
    };
    assert_eq!(sk.queries(), vec!["proxy CONNECT", "pty"]);
    assert_json_roundtrip(&sk);
    assert_json_roundtrip(&SearchKnowledgeResult { hits: vec![] });

    // 7. remember
    assert_json_roundtrip(&RememberParams {
        title: Some("Proxy rule".into()),
        content: "Always dial 127.0.0.1:3128 via explicit HTTP CONNECT.".into(),
        kind: Some(BrainDocumentKind::Memory),
        repo: Some("osbx-code".into()),
        related_node_ids: vec!["svc:osbx-code-agent".into()],
        tags: vec!["networking".into()],
    });
    assert_json_roundtrip(&RememberResult {
        document_id: doc_id,
        queued_for_curation: true,
        message: "Saved and queued for curation".into(),
    });

    // 8. correct_graph
    assert_json_roundtrip(&CorrectGraphParams {
        node_id: Some("svc:osbx-code-server".into()),
        edge_id: None,
        reason: "Endpoint moved".into(),
        suggested_fix: Some("Update path to /api/v1/agents/ws".into()),
        evidence: vec!["docs/DESIGN.md:305".into()],
    });
    assert_json_roundtrip(&CorrectGraphResult {
        flag_id: Uuid::new_v4(),
        status: BrainGraphFlagStatus::Pending,
        message: "Flag recorded".into(),
    });

    // 9. source_read
    assert_json_roundtrip(&SourceReadParams {
        repo: "osbx-code".into(),
        path: "Cargo.toml".into(),
        start_line: Some(1),
        end_line: Some(30),
        commit_sha: Some("deadbeef".into()),
    });
    assert_json_roundtrip(&SourceReadResult {
        repo: "osbx-code".into(),
        path: "Cargo.toml".into(),
        commit_sha: Some("deadbeef".into()),
        start_line: 1,
        end_line: 20,
        total_lines: 20,
        content: "[workspace]\n".into(),
        from_live_sandbox: false,
    });

    // 10. source_search
    assert_json_roundtrip(&SourceSearchParams {
        query: "PtyBinaryFrame".into(),
        repo: Some("osbx-code".into()),
        path_prefix: Some("crates/".into()),
        limit: Some(20),
    });
    assert_json_roundtrip(&SourceSearchResult {
        hits: vec![SourceSearchHit {
            repo: "osbx-code".into(),
            path: "crates/osbx-code-proto/src/ws.rs".into(),
            commit_sha: Some("deadbeef".into()),
            line_number: 500,
            line: "pub struct PtyBinaryFrame {".into(),
            score: 1.0,
        }],
        total: 1,
    });
}

// ---------------------------------------------------------------------------
// 6. Binary PTY Frame Encoding & Decoding
// ---------------------------------------------------------------------------

#[test]
fn pty_binary_frame_roundtrip_and_errors() {
    let pty_id = Uuid::new_v4();

    // Output with ANSI escape sequences & arbitrary binary bytes
    let payload = Bytes::from_static(b"\x1b[32mhello\x1b[0m\r\n\x00\xff");
    let out_frame = PtyBinaryFrame::output(pty_id, payload.clone());
    let encoded = out_frame.encode();
    assert_eq!(encoded.len(), PTY_FRAME_HEADER_LEN + payload.len());
    assert_eq!(encoded[0], PTY_FRAME_VERSION);
    assert_eq!(encoded[1], PtyFrameKind::Output as u8);
    assert_eq!(&encoded[2..18], pty_id.as_bytes());
    let decoded = PtyBinaryFrame::decode(&encoded).expect("decode output");
    assert_eq!(decoded, out_frame);

    // Input with empty payload
    let in_frame = PtyBinaryFrame::input(pty_id, Bytes::new());
    let encoded_in = in_frame.encode();
    assert_eq!(encoded_in.len(), PTY_FRAME_HEADER_LEN);
    assert_eq!(encoded_in[1], PtyFrameKind::Input as u8);
    assert_eq!(PtyBinaryFrame::decode(&encoded_in).unwrap(), in_frame);

    // Error: too short
    assert_eq!(
        PtyBinaryFrame::decode(&encoded[..17]),
        Err(PtyFrameError::TooShort { len: 17 })
    );
    assert_eq!(
        PtyBinaryFrame::decode(&[]),
        Err(PtyFrameError::TooShort { len: 0 })
    );

    // Error: unsupported version
    let mut bad_ver = encoded.to_vec();
    bad_ver[0] = 99;
    assert_eq!(
        PtyBinaryFrame::decode(&bad_ver),
        Err(PtyFrameError::UnsupportedVersion(99))
    );

    // Error: invalid kind
    let mut bad_kind = encoded.to_vec();
    bad_kind[1] = 0x7f;
    assert_eq!(
        PtyBinaryFrame::decode(&bad_kind),
        Err(PtyFrameError::InvalidKind(0x7f))
    );
}
