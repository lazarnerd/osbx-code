//! Streamable HTTP MCP JSON-RPC 2.0 server for Project Brains.
//!
//! Exposes all 10 Brain MCP tools (`orient`, `find_entity`, `get_entity`, `read_query`,
//! `list_schema`, `search_knowledge`, `remember`, `correct_graph`, `source_read`, `source_search`),
//! callable both directly via `POST /api/v1/brains/{id}/mcp` and through the sandbox agent
//! WebSocket tunnel (`AgentToServer::McpRequest`).

use serde_json::{Value as JsonValue, json};
use sqlx::Row;
use std::str::FromStr;
use uuid::Uuid;

use osbx_code_proto::{
    BrainDocumentKind, BrainDocumentSummary, BrainGraphFlagStatus, BrainMcpTool, BrainSearchHit,
    CorrectGraphParams, CorrectGraphResult, EntityDetail, FindEntityParams, FindEntityResult,
    GetEntityParams, GetEntityResult, JsonRpcError, JsonRpcId, JsonRpcRequest, JsonRpcResponse,
    MCP_PROTOCOL_VERSION, McpImplementation, McpInitializeResult, McpServerCapabilities,
    McpToolCallParams, McpToolCallResult, McpToolsCapability, McpToolsListResult, OrientParams,
    OrientResult, ReadQueryParams, ReadQueryResult, RememberParams, RememberResult,
    SearchKnowledgeParams, SearchKnowledgeResult, SourceReadParams, SourceReadResult,
    SourceSearchHit, SourceSearchParams, SourceSearchResult, brain_mcp_tool_definitions,
};

use crate::brain::distiller::{spawn_curate_memory, spawn_verify_flag};
use crate::brain::embedder::format_pgvector;
use crate::brain::search::{search_documents, search_graph_nodes};
use crate::db::{brain_document_from_row, brain_document_summary_from_row, fetch_brain};
use crate::error::AppResult;
use crate::state::AppState;

/// Scope passed into every Brain MCP invocation.
#[derive(Debug, Clone)]
pub struct BrainMcpContext {
    pub brain_id: Uuid,
    pub project_id: Option<Uuid>,
    pub repo_slug: Option<String>,
    pub thread_id: Option<Uuid>,
    pub sandbox_id: Option<Uuid>,
}

/// Dispatch a raw JSON-RPC 2.0 payload into the Brain MCP engine.
/// Handles protocol lifecycle methods (`initialize`, `notifications/initialized`, `ping`,
/// `tools/list`) synchronously without requiring database access, and dispatches `tools/call`
/// to the corresponding Brain tool handler.
pub async fn handle_mcp_jsonrpc(
    state: &AppState,
    ctx: &BrainMcpContext,
    payload: JsonValue,
) -> JsonRpcResponse {
    let req: JsonRpcRequest = match serde_json::from_value(payload) {
        Ok(r) => r,
        Err(err) => {
            return JsonRpcResponse::error(
                JsonRpcId::Null,
                JsonRpcError::parse_error(format!("invalid JSON-RPC request: {err}")),
            );
        }
    };

    if let Some(resp) = handle_protocol_method(&req) {
        return resp;
    }

    let id = req.id.clone().unwrap_or(JsonRpcId::Null);

    match req.method.as_str() {
        "tools/call" => {
            let params_val = req.params.unwrap_or_else(|| json!({}));
            let call: McpToolCallParams = match serde_json::from_value(params_val) {
                Ok(p) => p,
                Err(err) => {
                    return JsonRpcResponse::error(
                        id,
                        JsonRpcError::invalid_params(format!("invalid tools/call params: {err}")),
                    );
                }
            };

            let tool = match BrainMcpTool::from_str(&call.name) {
                Ok(t) => t,
                Err(_) => {
                    return JsonRpcResponse::error(
                        id,
                        JsonRpcError::invalid_params(format!("unknown tool: {}", call.name)),
                    );
                }
            };

            let result = execute_brain_tool(state, ctx, tool, call.arguments).await;
            match serde_json::to_value(result) {
                Ok(val) => JsonRpcResponse::success(id, val),
                Err(err) => JsonRpcResponse::error(
                    id,
                    JsonRpcError::internal_error(format!("serialization error: {err}")),
                ),
            }
        }
        other => JsonRpcResponse::error(id, JsonRpcError::method_not_found(other)),
    }
}

/// Pure, DB-free handler for core MCP protocol lifecycle methods (`initialize`, `tools/list`,
/// `ping`, `notifications/initialized`). Returns `None` if the method requires runtime execution.
pub fn handle_protocol_method(req: &JsonRpcRequest) -> Option<JsonRpcResponse> {
    let id = req.id.clone().unwrap_or(JsonRpcId::Null);
    match req.method.as_str() {
        "initialize" => {
            let result = McpInitializeResult {
                protocol_version: MCP_PROTOCOL_VERSION.to_owned(),
                capabilities: McpServerCapabilities {
                    tools: Some(McpToolsCapability {
                        list_changed: Some(false),
                    }),
                    resources: None,
                    prompts: None,
                },
                server_info: McpImplementation {
                    name: "osbx-code-brain".to_owned(),
                    version: env!("CARGO_PKG_VERSION").to_owned(),
                },
                instructions: Some(
                    "Project Brain MCP server. Start with `orient` to get repo bearings, \
                     use `find_entity`/`get_entity`/`read_query` to traverse architecture, \
                     `search_knowledge` for notes/docs/skills/memories, `remember` to record \
                     durable decisions, and `source_read`/`source_search` for cross-repo source."
                        .to_owned(),
                ),
            };
            Some(JsonRpcResponse::success(
                id,
                serde_json::to_value(result).unwrap_or_else(|_| json!({})),
            ))
        }
        "notifications/initialized" | "ping" => Some(JsonRpcResponse::success(id, json!({}))),
        "tools/list" => {
            let result = McpToolsListResult {
                tools: brain_mcp_tool_definitions(),
            };
            Some(JsonRpcResponse::success(
                id,
                serde_json::to_value(result).unwrap_or_else(|_| json!({})),
            ))
        }
        _ => None,
    }
}

/// Build an `OrientResult` for a Brain (also reused by `POST /api/v1/threads/{id}/turns`
/// to auto-inject Brain bearings on the first turn of a thread).
pub async fn build_orient_summary(
    state: &AppState,
    ctx: &BrainMcpContext,
    params: &OrientParams,
) -> AppResult<OrientResult> {
    let brain = fetch_brain(&state.db, ctx.brain_id).await?;
    let active_repo = params.repo.clone().or_else(|| ctx.repo_slug.clone());
    let thread_id = params.thread_id.or(ctx.thread_id);

    let repos: Vec<String> = brain.projects.iter().map(|p| p.repo_slug.clone()).collect();

    // Key graph entrypoints from FalkorDB.
    let subgraph = state
        .falkor
        .fetch_subgraph(brain.id, &brain.graph_key, active_repo.as_deref(), None, 15)
        .await
        .unwrap_or(osbx_code_proto::BrainSubgraph {
            brain_id: brain.id,
            nodes: Vec::new(),
            edges: Vec::new(),
        });

    let current_thread_notes_id = if let Some(tid) = thread_id {
        sqlx::query_scalar("SELECT notes_document_id FROM threads WHERE id = $1")
            .bind(tid)
            .fetch_optional(&state.db)
            .await?
            .flatten()
    } else {
        None
    };

    // Recent distilled thread notes.
    let recent_note_rows = sqlx::query(
        r#"
        SELECT id, kind, title, project_id, updated_at
        FROM brain_documents
        WHERE brain_id = $1 AND kind = 'notes' AND status <> 'archived'
        ORDER BY updated_at DESC
        LIMIT 8
        "#,
    )
    .bind(brain.id)
    .fetch_all(&state.db)
    .await?;
    let recent_notes: Vec<BrainDocumentSummary> = recent_note_rows
        .iter()
        .filter_map(|r| brain_document_summary_from_row(r).ok())
        .collect();

    // Brain docs, skills, and curated memories index.
    let doc_rows = sqlx::query(
        r#"
        SELECT id, kind, title, project_id, updated_at
        FROM brain_documents
        WHERE brain_id = $1 AND kind IN ('doc', 'skill', 'memory') AND status <> 'archived'
        ORDER BY updated_at DESC
        LIMIT 15
        "#,
    )
    .bind(brain.id)
    .fetch_all(&state.db)
    .await?;
    let docs_and_skills: Vec<BrainDocumentSummary> = doc_rows
        .iter()
        .filter_map(|r| brain_document_summary_from_row(r).ok())
        .collect();

    let mut summary = format!(
        "# Project Brain: {}\nRepos: {}\n",
        brain.name,
        if repos.is_empty() {
            "(none bound)".to_owned()
        } else {
            repos.join(", ")
        }
    );
    if let Some(desc) = &brain.description {
        summary.push_str(&format!("Description: {desc}\n"));
    }
    if !subgraph.nodes.is_empty() {
        summary.push_str("\n## Key Graph Entrypoints\n");
        for node in subgraph.nodes.iter().take(10) {
            summary.push_str(&format!(
                "- `{}` [{}]: {}\n",
                node.id,
                node.label,
                node.description.as_deref().unwrap_or(&node.name)
            ));
        }
    }
    if !recent_notes.is_empty() {
        summary.push_str("\n## Recent Thread Notes\n");
        for n in recent_notes.iter().take(5) {
            summary.push_str(&format!("- `notes:{}`: {}\n", n.id, n.title));
        }
    }
    if !docs_and_skills.is_empty() {
        summary.push_str("\n## Docs, Skills & Memories\n");
        for d in docs_and_skills.iter().take(10) {
            summary.push_str(&format!("- `{}:{}`: {}\n", d.kind.as_str(), d.id, d.title));
        }
    }

    Ok(OrientResult {
        brain_id: brain.id,
        brain_name: brain.name,
        repo: active_repo,
        repos,
        key_entrypoints: subgraph.nodes,
        current_thread_notes_id,
        recent_notes,
        docs_and_skills,
        summary,
    })
}

async fn execute_brain_tool(
    state: &AppState,
    ctx: &BrainMcpContext,
    tool: BrainMcpTool,
    arguments: JsonValue,
) -> McpToolCallResult {
    match tool {
        BrainMcpTool::Orient => {
            let params: OrientParams = serde_json::from_value(arguments).unwrap_or_default();
            match build_orient_summary(state, ctx, &params).await {
                Ok(res) => McpToolCallResult::json(&res)
                    .unwrap_or_else(|e| McpToolCallResult::error(e.to_string())),
                Err(err) => McpToolCallResult::error(err.to_string()),
            }
        }
        BrainMcpTool::FindEntity => {
            let params: FindEntityParams = match serde_json::from_value(arguments) {
                Ok(p) => p,
                Err(e) => return McpToolCallResult::error(format!("invalid params: {e}")),
            };
            let limit = params.limit.unwrap_or(10).clamp(1, 100);
            let queries = params.queries();
            let boost_repo = params.repo.as_deref().or(ctx.repo_slug.as_deref());

            let mut all_hits: Vec<BrainSearchHit> = Vec::new();
            if queries.is_empty() {
                if let Ok(hits) = search_graph_nodes(
                    &state.db,
                    state.embedder.as_ref(),
                    ctx.brain_id,
                    "",
                    params.label.as_deref(),
                    params.repo.as_deref(),
                    boost_repo,
                    limit,
                )
                .await
                {
                    all_hits.extend(hits);
                }
            } else {
                for q in queries {
                    match search_graph_nodes(
                        &state.db,
                        state.embedder.as_ref(),
                        ctx.brain_id,
                        q,
                        params.label.as_deref(),
                        params.repo.as_deref(),
                        boost_repo,
                        limit,
                    )
                    .await
                    {
                        Ok(hits) => all_hits.extend(hits),
                        Err(e) => return McpToolCallResult::error(e.to_string()),
                    }
                }
            }

            all_hits.sort_by(|a, b| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            dedup_hits(&mut all_hits);
            all_hits.truncate(limit);

            McpToolCallResult::json(&FindEntityResult { hits: all_hits })
                .unwrap_or_else(|e| McpToolCallResult::error(e.to_string()))
        }
        BrainMcpTool::GetEntity => {
            let params: GetEntityParams = match serde_json::from_value(arguments) {
                Ok(p) => p,
                Err(e) => return McpToolCallResult::error(format!("invalid params: {e}")),
            };
            let include_edges = params.include_edges.unwrap_or(true);
            let brain = match fetch_brain(&state.db, ctx.brain_id).await {
                Ok(b) => b,
                Err(e) => return McpToolCallResult::error(e.to_string()),
            };

            let mut entities = Vec::new();
            let mut not_found = Vec::new();

            for raw_id in params.entity_ids() {
                if let Some(doc_uuid) = parse_prefixed_doc_id(raw_id) {
                    let doc_row = sqlx::query(
                        r#"
                        SELECT id, brain_id, project_id, thread_id, kind, title, content, metadata, status, created_at, updated_at
                        FROM brain_documents
                        WHERE brain_id = $1 AND id = $2
                        "#,
                    )
                    .bind(ctx.brain_id)
                    .bind(doc_uuid)
                    .fetch_optional(&state.db)
                    .await;

                    if let Ok(Some(r)) = doc_row
                        && let Ok(doc) = brain_document_from_row(&r)
                    {
                        entities.push(EntityDetail::Document { document: doc });
                        continue;
                    }
                    not_found.push(raw_id.to_owned());
                    continue;
                }

                // Otherwise look up FalkorDB graph node + anchored docs.
                match state
                    .falkor
                    .get_node_with_edges(&brain.graph_key, raw_id, include_edges)
                    .await
                {
                    Ok(Some((node, incoming, outgoing))) => {
                        let anchored_rows = sqlx::query(
                            r#"
                            SELECT id, kind, title, project_id, updated_at
                            FROM brain_documents
                            WHERE brain_id = $1 AND $2 = ANY(anchored_node_ids) AND status <> 'archived'
                            ORDER BY updated_at DESC
                            LIMIT 10
                            "#,
                        )
                        .bind(ctx.brain_id)
                        .bind(raw_id)
                        .fetch_all(&state.db)
                        .await
                        .unwrap_or_default();

                        let anchored_docs = anchored_rows
                            .iter()
                            .filter_map(|r| brain_document_summary_from_row(r).ok())
                            .collect();

                        entities.push(EntityDetail::GraphNode {
                            node,
                            incoming,
                            outgoing,
                            anchored_docs,
                        });
                    }
                    _ => not_found.push(raw_id.to_owned()),
                }
            }

            McpToolCallResult::json(&GetEntityResult {
                entities,
                not_found,
            })
            .unwrap_or_else(|e| McpToolCallResult::error(e.to_string()))
        }
        BrainMcpTool::ReadQuery => {
            let params: ReadQueryParams = match serde_json::from_value(arguments) {
                Ok(p) => p,
                Err(e) => return McpToolCallResult::error(format!("invalid params: {e}")),
            };
            let brain = match fetch_brain(&state.db, ctx.brain_id).await {
                Ok(b) => b,
                Err(e) => return McpToolCallResult::error(e.to_string()),
            };
            match state
                .falkor
                .read_query(
                    &brain.graph_key,
                    &params.cypher,
                    &params.params,
                    params.limit,
                )
                .await
            {
                Ok(res) => McpToolCallResult::json(&ReadQueryResult {
                    columns: res.columns,
                    rows: res.rows,
                    row_count: res.row_count,
                })
                .unwrap_or_else(|e| McpToolCallResult::error(e.to_string())),
                Err(e) => McpToolCallResult::error(e.to_string()),
            }
        }
        BrainMcpTool::ListSchema => {
            let brain = match fetch_brain(&state.db, ctx.brain_id).await {
                Ok(b) => b,
                Err(e) => return McpToolCallResult::error(e.to_string()),
            };
            match state.falkor.list_schema(&brain.graph_key).await {
                Ok(schema) => McpToolCallResult::json(&schema)
                    .unwrap_or_else(|e| McpToolCallResult::error(e.to_string())),
                Err(e) => McpToolCallResult::error(e.to_string()),
            }
        }
        BrainMcpTool::SearchKnowledge => {
            let params: SearchKnowledgeParams = match serde_json::from_value(arguments) {
                Ok(p) => p,
                Err(e) => return McpToolCallResult::error(format!("invalid params: {e}")),
            };
            let limit = params.limit.unwrap_or(10).clamp(1, 100);
            let queries = params.queries();
            let boost_repo = params.repo.as_deref().or(ctx.repo_slug.as_deref());

            let mut all_hits = Vec::new();
            if queries.is_empty() {
                if let Ok(hits) = search_documents(
                    &state.db,
                    state.embedder.as_ref(),
                    ctx.brain_id,
                    "",
                    params.kind,
                    params.repo.as_deref(),
                    params.node_id.as_deref(),
                    boost_repo,
                    limit,
                )
                .await
                {
                    all_hits.extend(hits);
                }
            } else {
                for q in queries {
                    match search_documents(
                        &state.db,
                        state.embedder.as_ref(),
                        ctx.brain_id,
                        q,
                        params.kind,
                        params.repo.as_deref(),
                        params.node_id.as_deref(),
                        boost_repo,
                        limit,
                    )
                    .await
                    {
                        Ok(hits) => all_hits.extend(hits),
                        Err(e) => return McpToolCallResult::error(e.to_string()),
                    }
                }
            }

            all_hits.sort_by(|a, b| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            dedup_hits(&mut all_hits);
            all_hits.truncate(limit);

            McpToolCallResult::json(&SearchKnowledgeResult { hits: all_hits })
                .unwrap_or_else(|e| McpToolCallResult::error(e.to_string()))
        }
        BrainMcpTool::Remember => {
            let params: RememberParams = match serde_json::from_value(arguments) {
                Ok(p) => p,
                Err(e) => return McpToolCallResult::error(format!("invalid params: {e}")),
            };
            let doc_id = Uuid::new_v4();
            let kind = params.kind.unwrap_or(BrainDocumentKind::Memory);
            let title = params.title.unwrap_or_else(|| {
                let first_line = params.content.lines().next().unwrap_or("Memory").trim();
                first_line.chars().take(80).collect()
            });
            let repo = params.repo.or_else(|| ctx.repo_slug.clone());
            let metadata = json!({
                "tags": params.tags,
                "source": "mcp_remember",
            });

            // Quick initial embedding so it is immediately searchable while async curator refines links.
            let vec_str = state
                .embedder
                .embed_one(&format!("{title}\n{}", params.content))
                .await
                .ok()
                .map(|v| format_pgvector(&v));

            let insert = sqlx::query(
                r#"
                INSERT INTO brain_documents
                    (id, brain_id, project_id, thread_id, repo_slug, kind, title, content, anchored_node_ids, metadata, status, embedding)
                VALUES
                    ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'pending_curation', $11::vector)
                "#,
            )
            .bind(doc_id)
            .bind(ctx.brain_id)
            .bind(ctx.project_id)
            .bind(ctx.thread_id)
            .bind(repo.as_deref())
            .bind(kind.as_str())
            .bind(&title)
            .bind(&params.content)
            .bind(&params.related_node_ids)
            .bind(&metadata)
            .bind(vec_str.as_deref())
            .execute(&state.db)
            .await;

            match insert {
                Ok(_) => {
                    spawn_curate_memory(state.clone(), ctx.brain_id, doc_id);
                    McpToolCallResult::json(&RememberResult {
                        document_id: doc_id,
                        queued_for_curation: true,
                        message: format!(
                            "Saved {} `{}:{}` and queued for background curation",
                            kind.as_str(),
                            kind.as_str(),
                            doc_id
                        ),
                    })
                    .unwrap_or_else(|e| McpToolCallResult::error(e.to_string()))
                }
                Err(e) => McpToolCallResult::error(format!("failed to save memory: {e}")),
            }
        }
        BrainMcpTool::CorrectGraph => {
            let params: CorrectGraphParams = match serde_json::from_value(arguments) {
                Ok(p) => p,
                Err(e) => return McpToolCallResult::error(format!("invalid params: {e}")),
            };
            let flag_id = Uuid::new_v4();
            let (target_kind, target_id) = match (&params.node_id, &params.edge_id) {
                (Some(nid), _) => ("node", Some(nid.clone())),
                (None, Some(eid)) => ("edge", Some(eid.clone())),
                (None, None) => ("missing_node", None),
            };
            let evidence_json = if params.evidence.is_empty() {
                None
            } else {
                serde_json::to_string(&params.evidence).ok()
            };

            let res = sqlx::query(
                r#"
                INSERT INTO brain_graph_flags
                    (id, brain_id, project_id, thread_id, target_kind, target_id, issue, suggested_fix, evidence, status, created_by)
                VALUES
                    ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'pending', 'agent')
                "#,
            )
            .bind(flag_id)
            .bind(ctx.brain_id)
            .bind(ctx.project_id)
            .bind(ctx.thread_id)
            .bind(target_kind)
            .bind(target_id.as_deref())
            .bind(&params.reason)
            .bind(params.suggested_fix.as_deref())
            .bind(evidence_json.as_deref())
            .execute(&state.db)
            .await;

            match res {
                Ok(_) => {
                    spawn_verify_flag(state.clone(), ctx.brain_id, flag_id);
                    McpToolCallResult::json(&CorrectGraphResult {
                        flag_id,
                        status: BrainGraphFlagStatus::Pending,
                        message: "Graph correction flag recorded and queued for verification"
                            .to_owned(),
                    })
                    .unwrap_or_else(|e| McpToolCallResult::error(e.to_string()))
                }
                Err(e) => McpToolCallResult::error(format!("failed to record flag: {e}")),
            }
        }
        BrainMcpTool::SourceRead => {
            let params: SourceReadParams = match serde_json::from_value(arguments) {
                Ok(p) => p,
                Err(e) => return McpToolCallResult::error(format!("invalid params: {e}")),
            };
            match execute_source_read(state, ctx, &params).await {
                Ok(res) => McpToolCallResult::json(&res)
                    .unwrap_or_else(|e| McpToolCallResult::error(e.to_string())),
                Err(e) => McpToolCallResult::error(e.to_string()),
            }
        }
        BrainMcpTool::SourceSearch => {
            let params: SourceSearchParams = match serde_json::from_value(arguments) {
                Ok(p) => p,
                Err(e) => return McpToolCallResult::error(format!("invalid params: {e}")),
            };
            match execute_source_search(state, ctx, &params).await {
                Ok(res) => McpToolCallResult::json(&res)
                    .unwrap_or_else(|e| McpToolCallResult::error(e.to_string())),
                Err(e) => McpToolCallResult::error(e.to_string()),
            }
        }
    }
}

async fn execute_source_read(
    state: &AppState,
    ctx: &BrainMcpContext,
    params: &SourceReadParams,
) -> AppResult<SourceReadResult> {
    // 1. Try cached `brain_repo_files` snapshot first.
    let cached = sqlx::query(
        r#"
        SELECT commit_sha, content_text
        FROM brain_repo_files
        WHERE brain_id = $1 AND repo_slug = $2 AND path = $3
        "#,
    )
    .bind(ctx.brain_id)
    .bind(&params.repo)
    .bind(&params.path)
    .fetch_optional(&state.db)
    .await?;

    if let Some(row) = cached {
        let commit_sha: String = row.try_get("commit_sha")?;
        let text: String = row.try_get("content_text")?;
        let (sliced, start_line, end_line, total_lines) =
            slice_lines(&text, params.start_line, params.end_line);
        return Ok(SourceReadResult {
            repo: params.repo.clone(),
            path: params.path.clone(),
            commit_sha: Some(commit_sha),
            start_line,
            end_line,
            total_lines,
            content: sliced,
            from_live_sandbox: false,
        });
    }

    // 2. Live sandbox fallback if a sandbox for that bound project is online.
    let target_project_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT project_id FROM brain_projects WHERE brain_id = $1 AND repo_slug = $2",
    )
    .bind(ctx.brain_id)
    .bind(&params.repo)
    .fetch_optional(&state.db)
    .await?;

    let sandbox_id = target_project_id
        .and_then(|pid| state.agent_hub.find_online_sandbox_for_project(pid))
        .or(ctx.sandbox_id);

    if let Some(sid) = sandbox_id {
        let cwd = state
            .agent_hub
            .get_workspace_path(sid)
            .unwrap_or_else(|| "/workspace".to_owned());
        let file = state
            .agent_hub
            .rpc_read_file(
                sid,
                cwd,
                params.path.clone(),
                params.start_line,
                params.end_line,
                Some(256 * 1024),
            )
            .await?;

        let total_lines = file.content.lines().count() as u32;
        let start_line = params.start_line.unwrap_or(1);
        let end_line = params
            .end_line
            .unwrap_or(start_line.saturating_add(total_lines.saturating_sub(1)));

        return Ok(SourceReadResult {
            repo: params.repo.clone(),
            path: params.path.clone(),
            commit_sha: None,
            start_line,
            end_line,
            total_lines,
            content: file.content,
            from_live_sandbox: true,
        });
    }

    Err(crate::error::AppError::not_found(format!(
        "source file '{}:{}' not found in Brain cache and no online sandbox available",
        params.repo, params.path
    )))
}

async fn execute_source_search(
    state: &AppState,
    ctx: &BrainMcpContext,
    params: &SourceSearchParams,
) -> AppResult<SourceSearchResult> {
    let limit = params.limit.unwrap_or(40).clamp(1, 200);
    let query_lower = params.query.to_ascii_lowercase();
    let prefix_pattern = params.path_prefix.as_ref().map(|p| format!("{p}%"));

    let rows = sqlx::query(
        r#"
        SELECT repo_slug, path, commit_sha, content_text,
               ts_rank_cd(tsv, plainto_tsquery('simple', $2))::float8 AS rank
        FROM brain_repo_files
        WHERE brain_id = $1
          AND ($3::text IS NULL OR repo_slug = $3)
          AND ($4::text IS NULL OR path LIKE $4)
          AND (
              tsv @@ plainto_tsquery('simple', $2)
              OR content_text ILIKE '%' || $2 || '%'
              OR path ILIKE '%' || $2 || '%'
          )
        ORDER BY rank DESC, path ASC
        LIMIT 50
        "#,
    )
    .bind(ctx.brain_id)
    .bind(&params.query)
    .bind(params.repo.as_deref())
    .bind(prefix_pattern.as_deref())
    .fetch_all(&state.db)
    .await?;

    let mut hits = Vec::new();
    for row in &rows {
        let repo: String = row.try_get("repo_slug")?;
        let path: String = row.try_get("path")?;
        let commit_sha: String = row.try_get("commit_sha")?;
        let content: String = row.try_get("content_text")?;
        let rank: f64 = row.try_get("rank").unwrap_or(0.5);

        let mut matched_line = false;
        for (idx, line) in content.lines().enumerate() {
            if line.to_ascii_lowercase().contains(&query_lower) {
                matched_line = true;
                hits.push(SourceSearchHit {
                    repo: repo.clone(),
                    path: path.clone(),
                    commit_sha: Some(commit_sha.clone()),
                    line_number: (idx + 1) as u32,
                    line: line.chars().take(240).collect(),
                    score: rank.max(0.1),
                });
                if hits.len() >= limit {
                    break;
                }
            }
        }
        if !matched_line && hits.len() < limit {
            hits.push(SourceSearchHit {
                repo,
                path,
                commit_sha: Some(commit_sha),
                line_number: 1,
                line: content
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(240)
                    .collect(),
                score: rank.max(0.05),
            });
        }
        if hits.len() >= limit {
            break;
        }
    }

    let total = hits.len();
    Ok(SourceSearchResult { hits, total })
}

fn parse_prefixed_doc_id(raw: &str) -> Option<Uuid> {
    for prefix in ["notes:", "doc:", "skill:", "memory:"] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return Uuid::parse_str(rest).ok();
        }
    }
    None
}

fn slice_lines(
    content: &str,
    start_line: Option<u32>,
    end_line: Option<u32>,
) -> (String, u32, u32, u32) {
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len() as u32;
    if total == 0 {
        return (String::new(), 1, 0, 0);
    }
    let start = start_line.unwrap_or(1).max(1).min(total);
    let end = end_line.unwrap_or(total).max(start).min(total);
    let slice = lines[(start - 1) as usize..end as usize].join("\n");
    (slice, start, end, total)
}

fn dedup_hits(hits: &mut Vec<BrainSearchHit>) {
    let mut seen = std::collections::HashSet::new();
    hits.retain(|h| seen.insert(h.id.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_initialize_and_tools_list_protocol_dispatch() {
        let init_req = JsonRpcRequest::new(
            Some(JsonRpcId::Number(1)),
            "initialize",
            Some(json!({ "protocolVersion": MCP_PROTOCOL_VERSION })),
        );
        let init_resp = handle_protocol_method(&init_req).expect("initialize handled");
        assert!(init_resp.error.is_none());
        let init_res: McpInitializeResult =
            serde_json::from_value(init_resp.result.unwrap()).unwrap();
        assert_eq!(init_res.server_info.name, "osbx-code-brain");
        assert_eq!(init_res.protocol_version, MCP_PROTOCOL_VERSION);

        let list_req =
            JsonRpcRequest::new(Some(JsonRpcId::String("req-2".into())), "tools/list", None);
        let list_resp = handle_protocol_method(&list_req).expect("tools/list handled");
        assert!(list_resp.error.is_none());
        let list_res: McpToolsListResult =
            serde_json::from_value(list_resp.result.unwrap()).unwrap();
        assert_eq!(list_res.tools.len(), 10);
        let names: Vec<&str> = list_res.tools.iter().map(|t| t.name.as_str()).collect();
        for expected in [
            "orient",
            "find_entity",
            "get_entity",
            "read_query",
            "list_schema",
            "search_knowledge",
            "remember",
            "correct_graph",
            "source_read",
            "source_search",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
    }

    #[test]
    fn parses_prefixed_doc_ids_and_slices_lines() {
        let id = Uuid::new_v4();
        assert_eq!(parse_prefixed_doc_id(&format!("notes:{id}")), Some(id));
        assert_eq!(parse_prefixed_doc_id(&format!("memory:{id}")), Some(id));
        assert_eq!(parse_prefixed_doc_id("svc:api"), None);

        let (slice, s, e, total) = slice_lines("a\nb\nc\nd\ne", Some(2), Some(4));
        assert_eq!(slice, "b\nc\nd");
        assert_eq!((s, e, total), (2, 4, 5));
    }
}
