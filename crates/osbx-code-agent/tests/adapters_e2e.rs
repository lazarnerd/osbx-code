use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use osbx_code_agent::harness::agy::AgyAdapter;
use osbx_code_agent::harness::claude::ClaudeAdapter;
use osbx_code_agent::harness::{HarnessAdapter, PromptAnswer, TurnContext};
use osbx_code_proto::{PermissionMode, PromptRequestKind, TurnEvent};
use tempfile::TempDir;
use tokio::sync::mpsc;
use uuid::Uuid;

fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[tokio::test]
async fn claude_adapter_executes_bidirectional_stream_json_and_prompt_approval() {
    let dir = TempDir::new().unwrap();
    let fake_claude = dir.path().join("fake-claude.sh");

    // Reads initial user JSON line, verifies HTTPS_PROXY slot routing, emits init + delta +
    // control_request, reads control_response from stdin, and emits final result.
    write_executable(
        &fake_claude,
        r#"#!/bin/sh
IFS= read -r first_line
echo '{"type":"system","subtype":"init","session_id":"claude-e2e-1"}'
echo "{\"type\":\"stream_event\",\"event\":{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"proxy=${HTTPS_PROXY}\"}}}"
echo '{"type":"control_request","request_id":"req-approve-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}'
IFS= read -r ctrl_resp
case "$ctrl_resp" in
  *'"behavior":"allow"'*)
    echo '{"type":"result","subtype":"success","is_error":false,"session_id":"claude-e2e-1","result":"approved-and-done","duration_ms":55,"total_cost_usd":0.001,"usage":{"input_tokens":10,"output_tokens":5}}'
    ;;
  *)
    echo '{"type":"result","subtype":"error","is_error":true,"result":"unexpected control response"}'
    ;;
esac
"#,
    );

    let ctx = TurnContext {
        thread_id: Uuid::new_v4(),
        turn_id: Uuid::new_v4(),
        prompt: "Run ls".to_owned(),
        binary_path: fake_claude,
        model: Some("claude-sonnet-4-6".to_owned()),
        effort: None,
        permission_mode: PermissionMode::Default,
        osbx_account_slot: Some("work".to_owned()),
        proxy_url: Some("http://127.0.0.1:3128".to_owned()),
        cwd: dir.path().to_path_buf(),
        native_session_id: None,
        system_prompt_append: None,
        env: BTreeMap::new(),
        mcp_bridge_url: "http://127.0.0.1:7420/mcp".to_owned(),
    };

    let (tx, mut rx) = mpsc::channel(32);
    let handle = ClaudeAdapter.start_turn(ctx, tx).await.unwrap();

    let ev1 = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        ev1,
        TurnEvent::AssistantDelta {
            text: "proxy=http://work@127.0.0.1:3128".to_owned()
        }
    );

    let ev2 = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        ev2,
        TurnEvent::PromptRequest {
            ref request_id,
            kind: PromptRequestKind::ToolApproval,
            ..
        } if request_id == "req-approve-1"
    ));

    handle
        .answer_prompt(PromptAnswer {
            request_id: "req-approve-1".to_owned(),
            approved: Some(true),
            answer: None,
            selected_options: vec!["allow".to_owned()],
            payload: None,
        })
        .await
        .unwrap();

    let ev3 = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    match ev3 {
        TurnEvent::TurnComplete {
            native_session_id,
            final_text,
            usage,
        } => {
            assert_eq!(native_session_id.as_deref(), Some("claude-e2e-1"));
            assert_eq!(final_text.as_deref(), Some("approved-and-done"));
            assert_eq!(usage.unwrap().input_tokens, 10);
        }
        other => panic!("expected TurnComplete, got {other:?}"),
    }
}

#[tokio::test]
async fn agy_adapter_executes_acp_handshake_updates_and_completion() {
    let dir = TempDir::new().unwrap();
    let fake_agy = dir.path().join("fake-agy.sh");

    write_executable(
        &fake_agy,
        r#"#!/bin/sh
IFS= read -r init_line
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
IFS= read -r sess_line
echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"agy-conv-77"}}'
IFS= read -r prompt_line
echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"agy-conv-77","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Thinking via ACP"}}}}'
echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"agy-conv-77","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello from agy"}}}}'
echo '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
"#,
    );

    let ctx = TurnContext {
        thread_id: Uuid::new_v4(),
        turn_id: Uuid::new_v4(),
        prompt: "Say hello".to_owned(),
        binary_path: fake_agy,
        model: None,
        effort: None,
        permission_mode: PermissionMode::Default,
        osbx_account_slot: None,
        proxy_url: None,
        cwd: dir.path().to_path_buf(),
        native_session_id: None,
        system_prompt_append: None,
        env: BTreeMap::new(),
        mcp_bridge_url: "http://127.0.0.1:7420/mcp".to_owned(),
    };

    let (tx, mut rx) = mpsc::channel(32);
    let _handle = AgyAdapter.start_turn(ctx, tx).await.unwrap();

    let ev1 = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        ev1,
        TurnEvent::ThinkingDelta {
            text: "Thinking via ACP".to_owned()
        }
    );

    let ev2 = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        ev2,
        TurnEvent::AssistantDelta {
            text: "Hello from agy".to_owned()
        }
    );

    let ev3 = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    match ev3 {
        TurnEvent::TurnComplete {
            native_session_id,
            final_text,
            ..
        } => {
            assert_eq!(native_session_id.as_deref(), Some("agy-conv-77"));
            assert_eq!(final_text.as_deref(), Some("Hello from agy"));
        }
        other => panic!("expected TurnComplete, got {other:?}"),
    }
}
