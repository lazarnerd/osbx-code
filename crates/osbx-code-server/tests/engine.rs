//! Integration & unit tests for `osbx-code-server` router wiring, Brain engine,
//! Cypher guard, embeddings, RRF search, Gortex proxy validation, and MCP dispatch.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

use osbx_code_proto::{
    AuthMode, BrainDocumentKind, BrainSearchHit, BrainSearchHitKind, JSONRPC_METHOD_NOT_FOUND,
    JSONRPC_PARSE_ERROR, JsonRpcId, MCP_PROTOCOL_VERSION,
};
use osbx_code_server::brain::embedder::{
    EMBEDDING_DIM, cosine_similarity, create_embedder, format_pgvector,
};
use osbx_code_server::brain::falkor::validate_read_only_cypher;
use osbx_code_server::brain::mcp::{BrainMcpContext, handle_mcp_jsonrpc};
use osbx_code_server::brain::search::{SAME_REPO_BOOST, parse_search_query, rrf_fuse};
use osbx_code_server::build_router;
use osbx_code_server::config::ServerConfig;
use osbx_code_server::hub::{AgentHub, BrowserHub, compute_replay_from_seq, dispatch_sandbox_mcp};
use osbx_code_server::routes::gortex::{split_gortex_path_and_query, validate_gortex_proxy_path};
use osbx_code_server::state::AppState;

async fn test_app_state() -> AppState {
    let config = Arc::new(ServerConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        database_url: "postgres://osbx:osbx@127.0.0.1:5432/osbx_test".to_owned(),
        falkordb_url: "redis://127.0.0.1:6399".to_owned(),
        auth_mode: AuthMode::Local,
        auth_token: None,
        web_dist_dir: PathBuf::from("./web/dist"),
        fastembed_cache_dir: PathBuf::from("/tmp/osbx-fastembed-test"),
        embedder_mode: "mock".to_owned(),
        embedding_model: "BAAI/bge-small-en-v1.5".to_owned(),
        default_llm: None,
        brain_mcp_local_url: "http://127.0.0.1:7420/mcp".to_owned(),
    });

    let db = PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_millis(50))
        .connect_lazy(&config.database_url)
        .expect("lazy PgPool");
    let falkor = osbx_code_server::brain::falkor::FalkorClient::disconnected(&config.falkordb_url);
    let embedder = create_embedder(
        "mock",
        &config.embedding_model,
        config.fastembed_cache_dir.clone(),
    );
    let llm = Arc::new(osbx_code_server::brain::llm::LlmClient::new(None));
    let agent_hub = Arc::new(AgentHub::new());
    let browser_hub = Arc::new(BrowserHub::new());

    AppState {
        config,
        db,
        falkor,
        embedder,
        llm,
        agent_hub,
        browser_hub,
    }
}

#[tokio::test]
async fn router_mounts_all_routes_without_axum_syntax_panics() {
    let state = test_app_state().await;
    let app = build_router(state);

    // Hit `/api/v1/me` in local mode — proves router & AuthPrincipal work cleanly.
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/me")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn mcp_jsonrpc_dispatch_lifecycle_and_errors() {
    let state = test_app_state().await;
    let ctx = BrainMcpContext {
        brain_id: Uuid::new_v4(),
        project_id: None,
        repo_slug: Some("osbx-code".to_owned()),
        thread_id: None,
        sandbox_id: None,
    };

    // 1. initialize
    let init = handle_mcp_jsonrpc(
        &state,
        &ctx,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": MCP_PROTOCOL_VERSION }
        }),
    )
    .await;
    assert_eq!(init.id, JsonRpcId::Number(1));
    assert!(init.error.is_none());
    assert_eq!(
        init.result.unwrap()["serverInfo"]["name"],
        json!("osbx-code-brain")
    );

    // 2. tools/list
    let tools = handle_mcp_jsonrpc(
        &state,
        &ctx,
        json!({
            "jsonrpc": "2.0",
            "id": "list-1",
            "method": "tools/list"
        }),
    )
    .await;
    assert!(tools.error.is_none());
    let tool_arr = tools.result.unwrap()["tools"].as_array().unwrap().clone();
    assert_eq!(tool_arr.len(), 10);

    // 3. unknown tool returns invalid_params
    let bad_tool = handle_mcp_jsonrpc(
        &state,
        &ctx,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "drop_database", "arguments": {} }
        }),
    )
    .await;
    assert!(bad_tool.error.is_some());

    // 4. unknown method returns -32601
    let bad_method = handle_mcp_jsonrpc(
        &state,
        &ctx,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "unknown/method"
        }),
    )
    .await;
    assert_eq!(bad_method.error.unwrap().code, JSONRPC_METHOD_NOT_FOUND);

    // 5. malformed payload returns -32700
    let malformed = handle_mcp_jsonrpc(&state, &ctx, json!({ "not_jsonrpc": true })).await;
    assert_eq!(malformed.error.unwrap().code, JSONRPC_PARSE_ERROR);
}

#[test]
fn cypher_guard_and_gortex_path_guard_enforce_safety() {
    assert!(validate_read_only_cypher("MATCH (n:Service) RETURN n.name LIMIT 10").is_ok());
    assert!(validate_read_only_cypher("CREATE (n:Service {id: 'bad'})").is_err());
    assert!(validate_read_only_cypher("MATCH (n) DETACH DELETE n").is_err());
    assert!(validate_read_only_cypher("CALL dbms.killQuery('1')").is_err());

    assert!(validate_gortex_proxy_path("GET", "/v1/status").is_ok());
    assert!(validate_gortex_proxy_path("POST", "/v1/impact").is_ok());
    assert!(validate_gortex_proxy_path("GET", "/v2/admin").is_err());
    assert!(validate_gortex_proxy_path("GET", "/v1/../../etc/passwd").is_err());
}

#[tokio::test]
async fn embedder_and_hybrid_rrf_pipeline() {
    let embedder = create_embedder("mock", "BAAI/bge-small-en-v1.5", PathBuf::from("/tmp"));
    let v1 = embedder.embed_one("hybrid pgvector search").await.unwrap();
    let v2 = embedder
        .embed_one("hybrid pgvector vector search")
        .await
        .unwrap();
    assert_eq!(v1.len(), EMBEDDING_DIM);
    assert!(cosine_similarity(&v1, &v2) > 0.7);
    assert!(format_pgvector(&v1).starts_with('['));

    let parsed = parse_search_query("type:doc repo:osbx-code node:n1 architecture");
    assert_eq!(parsed.doc_kind, Some(BrainDocumentKind::Doc));
    assert_eq!(parsed.repo_filter.as_deref(), Some("osbx-code"));
    assert_eq!(parsed.node_id_filter.as_deref(), Some("n1"));
    assert_eq!(parsed.text, "architecture");

    let hit = |id: &str, repo: &str| BrainSearchHit {
        id: id.to_owned(),
        kind: BrainSearchHitKind::Document,
        doc_kind: Some(BrainDocumentKind::Doc),
        node_type: None,
        title: id.to_owned(),
        snippet: String::new(),
        repo: Some(repo.to_owned()),
        evidence: Vec::new(),
        score: 0.5,
        lexical_score: None,
        vector_score: None,
        metadata: json!({}),
    };

    let fused = rrf_fuse(
        vec![hit("doc-1", "other"), hit("doc-2", "osbx-code")],
        vec![hit("doc-2", "osbx-code"), hit("doc-1", "other")],
        Some("osbx-code"),
        5,
    );
    assert_eq!(fused[0].id, "doc-2");
    assert!(fused[0].score > fused[1].score * (SAME_REPO_BOOST - 0.05));
}

#[tokio::test]
async fn sandbox_mcp_lifecycle_works_without_bound_brain() {
    let state = test_app_state().await;
    let sandbox_id = Uuid::new_v4();

    // `initialize` and `tools/list` must succeed even when DB has no bound Brain yet.
    let (init_val, init_err) = dispatch_sandbox_mcp(
        &state,
        sandbox_id,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": MCP_PROTOCOL_VERSION }
        }),
    )
    .await;
    assert!(init_err.is_none());
    assert_eq!(init_val["result"]["serverInfo"]["name"], "osbx-code-brain");

    let (list_val, list_err) = dispatch_sandbox_mcp(
        &state,
        sandbox_id,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }),
    )
    .await;
    assert!(list_err.is_none());
    assert_eq!(list_val["result"]["tools"].as_array().unwrap().len(), 10);
}

#[test]
fn replay_seq_and_hub_eviction_and_gortex_split() {
    assert_eq!(compute_replay_from_seq(None, 1), None);
    assert_eq!(compute_replay_from_seq(Some(5), 6), Some(6));
    assert_eq!(compute_replay_from_seq(Some(5), 10), Some(6));
    assert_eq!(compute_replay_from_seq(Some(5), 1), None);

    let agent_hub = AgentHub::new();
    let browser_hub = BrowserHub::new();
    let mut rx = browser_hub.subscribe();
    let sandbox_id = Uuid::new_v4();
    let pty_id = Uuid::new_v4();
    agent_hub.register_pty(pty_id, sandbox_id);
    assert_eq!(agent_hub.pty_sandbox(pty_id), Some(sandbox_id));

    agent_hub.evict_sandbox(sandbox_id, "sandbox revoked", &browser_hub);
    assert_eq!(agent_hub.pty_sandbox(pty_id), None);
    let ev = rx.try_recv().expect("expected PtyClosed event");
    assert!(matches!(
        ev,
        osbx_code_proto::BrowserEvent::PtyClosed { pty_id: id, .. } if id == pty_id
    ));

    let (path, query) = split_gortex_path_and_query("/v1/symbols?q=foo", None);
    assert_eq!(path, "/v1/symbols");
    assert_eq!(query.as_deref(), Some("q=foo"));
    assert!(validate_gortex_proxy_path("GET", &path).is_ok());
}
