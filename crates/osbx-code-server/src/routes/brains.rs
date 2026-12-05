//! Project Brains CRUD, project binding, indexing, graph visualization,
//! read-only Cypher explorer, documents CRUD, hybrid RRF search, flags, and Streamable HTTP MCP.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value as JsonValue, json};
use sqlx::Row;
use uuid::Uuid;

use osbx_code_proto::{
    BindBrainProjectRequest, Brain, BrainDocument, BrainDocumentKind, BrainGraphFlag,
    BrainGraphFlagStatus, BrainProjectBinding, BrainSearchHit, BrainSubgraph,
    CreateBrainDocumentRequest, CreateBrainRequest, CypherQueryRequest, CypherQueryResponse,
    IndexJobStatus, JsonRpcResponse, TriggerIndexRequest, UpdateBrainDocumentRequest,
    UpdateBrainRequest,
};

use crate::auth::AuthPrincipal;
use crate::brain::embedder::format_pgvector;
use crate::brain::indexer::{enqueue_index_job, list_index_jobs};
use crate::brain::mcp::{BrainMcpContext, handle_mcp_jsonrpc};
use crate::brain::search::{search_documents, search_graph_nodes};
use crate::db::{
    brain_document_from_row, brain_from_row, brain_graph_flag_from_row, brain_project_from_row,
    doc_status_to_db, fetch_brain, fetch_project, flag_status_to_db, slugify,
};
use crate::error::{AppError, AppResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/brains", get(list_brains).post(create_brain))
        .route(
            "/brains/{id}",
            get(get_brain).patch(update_brain).delete(delete_brain),
        )
        .route(
            "/brains/{id}/projects/{project_id}",
            post(bind_project).delete(unbind_project),
        )
        .route("/brains/{id}/index", post(trigger_index))
        .route("/brains/{id}/index-jobs", get(get_index_jobs))
        .route("/brains/{id}/graph", get(get_brain_graph))
        .route("/brains/{id}/query", post(run_brain_cypher_query))
        .route(
            "/brains/{id}/documents",
            get(list_documents).post(create_document),
        )
        .route(
            "/brains/{id}/documents/{doc_id}",
            get(get_document)
                .patch(update_document)
                .delete(delete_document),
        )
        .route("/brains/{id}/search", get(search_brain))
        .route("/brains/{id}/flags", get(list_flags).patch(patch_flag_body))
        .route(
            "/brains/{id}/flags/{flag_id}",
            axum::routing::patch(patch_flag_by_id),
        )
        .route("/brains/{id}/mcp", post(brain_mcp_http))
}

async fn list_brains(
    State(state): State<AppState>,
    AuthPrincipal(principal): AuthPrincipal,
) -> AppResult<Json<Vec<Brain>>> {
    let rows = sqlx::query(
        r#"
        SELECT id, owner_user_id, name, description, graph_key, llm_provider_config,
               indexing_status, created_at, updated_at
        FROM brains
        WHERE owner_user_id = $1
        ORDER BY created_at DESC
        "#,
    )
    .bind(principal.id)
    .fetch_all(&state.db)
    .await?;

    let mut brains = Vec::with_capacity(rows.len());
    for row in &rows {
        let brain_id: Uuid = row.try_get("id")?;
        let proj_rows = sqlx::query(
            r#"
            SELECT brain_id, project_id, repo_slug, git_url, last_indexed_sha, last_indexed_at
            FROM brain_projects
            WHERE brain_id = $1
            ORDER BY repo_slug ASC
            "#,
        )
        .bind(brain_id)
        .fetch_all(&state.db)
        .await?;
        let projects = proj_rows
            .iter()
            .map(brain_project_from_row)
            .collect::<sqlx::Result<Vec<_>>>()?;
        brains.push(brain_from_row(row, projects)?);
    }

    Ok(Json(brains))
}

async fn create_brain(
    State(state): State<AppState>,
    AuthPrincipal(principal): AuthPrincipal,
    Json(req): Json<CreateBrainRequest>,
) -> AppResult<(StatusCode, Json<Brain>)> {
    if req.name.trim().is_empty() {
        return Err(AppError::bad_request("brain name cannot be empty"));
    }

    let id = Uuid::new_v4();
    let slug = slugify(&req.name);
    let graph_key = format!("brain_{}", id.simple());
    let description = req.description.unwrap_or_default();
    let llm_json = req
        .llm_config
        .map(serde_json::to_value)
        .transpose()?
        .unwrap_or_else(|| json!({}));

    sqlx::query(
        r#"
        INSERT INTO brains (id, owner_user_id, slug, name, description, graph_key, llm_provider_config, embedding_model)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        "#,
    )
    .bind(id)
    .bind(principal.id)
    .bind(&slug)
    .bind(req.name.trim())
    .bind(&description)
    .bind(&graph_key)
    .bind(&llm_json)
    .bind(state.embedder.model_name())
    .execute(&state.db)
    .await?;

    let brain = fetch_brain(&state.db, id).await?;
    Ok((StatusCode::CREATED, Json(brain)))
}

async fn get_brain(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Brain>> {
    Ok(Json(fetch_brain(&state.db, id).await?))
}

async fn update_brain(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateBrainRequest>,
) -> AppResult<Json<Brain>> {
    let _ = fetch_brain(&state.db, id).await?;
    let llm_json = req.llm_config.map(serde_json::to_value).transpose()?;

    sqlx::query(
        r#"
        UPDATE brains
        SET name = COALESCE($2, name),
            description = COALESCE($3, description),
            llm_provider_config = COALESCE($4, llm_provider_config)
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(req.name.as_deref())
    .bind(req.description.as_deref())
    .bind(llm_json)
    .execute(&state.db)
    .await?;

    Ok(Json(fetch_brain(&state.db, id).await?))
}

async fn delete_brain(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let res = sqlx::query("DELETE FROM brains WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found(format!("brain {id} not found")));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn bind_project(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path((brain_id, project_id)): Path<(Uuid, Uuid)>,
    body: Option<Json<BindBrainProjectRequest>>,
) -> AppResult<(StatusCode, Json<BrainProjectBinding>)> {
    let _ = fetch_brain(&state.db, brain_id).await?;
    let project = fetch_project(&state.db, project_id).await?;
    let req = body.map(|b| b.0).unwrap_or_default();

    let repo_slug = req
        .repo_slug
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| project.slug.clone());
    let git_url = req.git_url.or(project.repo_url);

    let row = sqlx::query(
        r#"
        INSERT INTO brain_projects (brain_id, project_id, repo_slug, git_url)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (project_id)
        DO UPDATE SET
            brain_id = EXCLUDED.brain_id,
            repo_slug = EXCLUDED.repo_slug,
            git_url = COALESCE(EXCLUDED.git_url, brain_projects.git_url)
        RETURNING brain_id, project_id, repo_slug, git_url, last_indexed_sha, last_indexed_at
        "#,
    )
    .bind(brain_id)
    .bind(project_id)
    .bind(&repo_slug)
    .bind(git_url.as_deref())
    .fetch_one(&state.db)
    .await?;

    Ok((StatusCode::OK, Json(brain_project_from_row(&row)?)))
}

async fn unbind_project(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path((brain_id, project_id)): Path<(Uuid, Uuid)>,
) -> AppResult<StatusCode> {
    let res = sqlx::query("DELETE FROM brain_projects WHERE brain_id = $1 AND project_id = $2")
        .bind(brain_id)
        .bind(project_id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found(
            "project is not bound to the specified brain",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn trigger_index(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(brain_id): Path<Uuid>,
    body: Option<Json<TriggerIndexRequest>>,
) -> AppResult<(StatusCode, Json<IndexJobStatus>)> {
    let req = body.map(|b| b.0).unwrap_or_default();
    let status = enqueue_index_job(state, brain_id, req.project_id, req.mode).await?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

async fn get_index_jobs(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(brain_id): Path<Uuid>,
) -> AppResult<Json<Vec<IndexJobStatus>>> {
    let _ = fetch_brain(&state.db, brain_id).await?;
    let jobs = list_index_jobs(&state, brain_id).await?;
    Ok(Json(jobs))
}

#[derive(Debug, Deserialize, Default)]
struct GraphQuery {
    repo: Option<String>,
    #[serde(alias = "node_type")]
    label: Option<String>,
    limit: Option<usize>,
}

async fn get_brain_graph(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(brain_id): Path<Uuid>,
    Query(query): Query<GraphQuery>,
) -> AppResult<Json<BrainSubgraph>> {
    let brain = fetch_brain(&state.db, brain_id).await?;
    let limit = query.limit.unwrap_or(200).clamp(1, 1000);
    let subgraph = state
        .falkor
        .fetch_subgraph(
            brain.id,
            &brain.graph_key,
            query.repo.as_deref(),
            query.label.as_deref(),
            limit,
        )
        .await?;
    Ok(Json(subgraph))
}

async fn run_brain_cypher_query(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(brain_id): Path<Uuid>,
    Json(req): Json<CypherQueryRequest>,
) -> AppResult<Json<CypherQueryResponse>> {
    let brain = fetch_brain(&state.db, brain_id).await?;
    let resp = state
        .falkor
        .read_query(&brain.graph_key, &req.cypher, &req.params, req.limit)
        .await?;
    Ok(Json(resp))
}

#[derive(Debug, Deserialize, Default)]
struct ListDocumentsQuery {
    kind: Option<BrainDocumentKind>,
    project_id: Option<Uuid>,
    repo: Option<String>,
}

async fn list_documents(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(brain_id): Path<Uuid>,
    Query(query): Query<ListDocumentsQuery>,
) -> AppResult<Json<Vec<BrainDocument>>> {
    let _ = fetch_brain(&state.db, brain_id).await?;
    let kind_str = query.kind.map(|k| k.as_str().to_owned());

    let rows = sqlx::query(
        r#"
        SELECT id, brain_id, project_id, thread_id, kind, title, content, metadata, status, created_at, updated_at
        FROM brain_documents
        WHERE brain_id = $1
          AND ($2::text IS NULL OR kind = $2)
          AND ($3::uuid IS NULL OR project_id = $3)
          AND ($4::text IS NULL OR repo_slug = $4)
        ORDER BY updated_at DESC
        LIMIT 200
        "#,
    )
    .bind(brain_id)
    .bind(kind_str.as_deref())
    .bind(query.project_id)
    .bind(query.repo.as_deref())
    .fetch_all(&state.db)
    .await?;

    let docs = rows
        .iter()
        .map(brain_document_from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;
    Ok(Json(docs))
}

async fn create_document(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(brain_id): Path<Uuid>,
    Json(req): Json<CreateBrainDocumentRequest>,
) -> AppResult<(StatusCode, Json<BrainDocument>)> {
    let _ = fetch_brain(&state.db, brain_id).await?;
    if req.title.trim().is_empty() {
        return Err(AppError::bad_request("document title cannot be empty"));
    }

    let doc_id = Uuid::new_v4();
    let repo_slug: Option<String> = if let Some(pid) = req.project_id {
        sqlx::query_scalar(
            "SELECT repo_slug FROM brain_projects WHERE brain_id = $1 AND project_id = $2",
        )
        .bind(brain_id)
        .bind(pid)
        .fetch_optional(&state.db)
        .await?
    } else {
        None
    };

    let vec_str = state
        .embedder
        .embed_one(&format!("{}\n{}", req.title, req.content))
        .await
        .ok()
        .map(|v| format_pgvector(&v));

    let metadata = if req.metadata.is_null() {
        json!({})
    } else {
        req.metadata
    };

    let row = sqlx::query(
        r#"
        INSERT INTO brain_documents
            (id, brain_id, project_id, thread_id, repo_slug, kind, title, content, metadata, status, embedding)
        VALUES
            ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::vector)
        RETURNING id, brain_id, project_id, thread_id, kind, title, content, metadata, status, created_at, updated_at
        "#,
    )
    .bind(doc_id)
    .bind(brain_id)
    .bind(req.project_id)
    .bind(req.thread_id)
    .bind(repo_slug.as_deref())
    .bind(req.kind.as_str())
    .bind(req.title.trim())
    .bind(&req.content)
    .bind(&metadata)
    .bind(doc_status_to_db(req.status))
    .bind(vec_str.as_deref())
    .fetch_one(&state.db)
    .await?;

    Ok((StatusCode::CREATED, Json(brain_document_from_row(&row)?)))
}

async fn get_document(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path((brain_id, doc_id)): Path<(Uuid, Uuid)>,
) -> AppResult<Json<BrainDocument>> {
    let row = sqlx::query(
        r#"
        SELECT id, brain_id, project_id, thread_id, kind, title, content, metadata, status, created_at, updated_at
        FROM brain_documents
        WHERE brain_id = $1 AND id = $2
        "#,
    )
    .bind(brain_id)
    .bind(doc_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::not_found(format!("document {doc_id} not found")))?;

    Ok(Json(brain_document_from_row(&row)?))
}

async fn update_document(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path((brain_id, doc_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<UpdateBrainDocumentRequest>,
) -> AppResult<Json<BrainDocument>> {
    let existing =
        sqlx::query("SELECT title, content FROM brain_documents WHERE brain_id = $1 AND id = $2")
            .bind(brain_id)
            .bind(doc_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(|| AppError::not_found(format!("document {doc_id} not found")))?;

    let prev_title: String = existing.try_get("title")?;
    let prev_content: String = existing.try_get("content")?;
    let next_title = req.title.as_deref().unwrap_or(&prev_title);
    let next_content = req.content.as_deref().unwrap_or(&prev_content);

    let vec_str = if req.title.is_some() || req.content.is_some() {
        state
            .embedder
            .embed_one(&format!("{next_title}\n{next_content}"))
            .await
            .ok()
            .map(|v| format_pgvector(&v))
    } else {
        None
    };

    let row = sqlx::query(
        r#"
        UPDATE brain_documents
        SET title = COALESCE($3, title),
            content = COALESCE($4, content),
            metadata = COALESCE($5, metadata),
            status = COALESCE($6, status),
            embedding = COALESCE($7::vector, embedding)
        WHERE brain_id = $1 AND id = $2
        RETURNING id, brain_id, project_id, thread_id, kind, title, content, metadata, status, created_at, updated_at
        "#,
    )
    .bind(brain_id)
    .bind(doc_id)
    .bind(req.title.as_deref())
    .bind(req.content.as_deref())
    .bind(req.metadata)
    .bind(req.status.map(doc_status_to_db))
    .bind(vec_str.as_deref())
    .fetch_one(&state.db)
    .await?;

    Ok(Json(brain_document_from_row(&row)?))
}

async fn delete_document(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path((brain_id, doc_id)): Path<(Uuid, Uuid)>,
) -> AppResult<StatusCode> {
    let res = sqlx::query("DELETE FROM brain_documents WHERE brain_id = $1 AND id = $2")
        .bind(brain_id)
        .bind(doc_id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found(format!("document {doc_id} not found")));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, Default)]
struct SearchBrainQuery {
    #[serde(default)]
    q: String,
    kind: Option<BrainDocumentKind>,
    repo: Option<String>,
    node_id: Option<String>,
    boost_repo: Option<String>,
    #[serde(default = "default_true_bool")]
    include_nodes: bool,
    limit: Option<usize>,
}

fn default_true_bool() -> bool {
    true
}

async fn search_brain(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(brain_id): Path<Uuid>,
    Query(query): Query<SearchBrainQuery>,
) -> AppResult<Json<Vec<BrainSearchHit>>> {
    let _ = fetch_brain(&state.db, brain_id).await?;
    let limit = query.limit.unwrap_or(20).clamp(1, 100);
    let boost = query.boost_repo.as_deref().or(query.repo.as_deref());

    let mut hits = search_documents(
        &state.db,
        state.embedder.as_ref(),
        brain_id,
        &query.q,
        query.kind,
        query.repo.as_deref(),
        query.node_id.as_deref(),
        boost,
        limit,
    )
    .await?;

    if query.include_nodes && query.kind.is_none() && query.node_id.is_none() {
        let node_hits = search_graph_nodes(
            &state.db,
            state.embedder.as_ref(),
            brain_id,
            &query.q,
            None,
            query.repo.as_deref(),
            boost,
            limit,
        )
        .await?;
        hits.extend(node_hits);
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        hits.truncate(limit);
    }

    Ok(Json(hits))
}

#[derive(Debug, Deserialize, Default)]
struct ListFlagsQuery {
    status: Option<BrainGraphFlagStatus>,
}

async fn list_flags(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(brain_id): Path<Uuid>,
    Query(query): Query<ListFlagsQuery>,
) -> AppResult<Json<Vec<BrainGraphFlag>>> {
    let _ = fetch_brain(&state.db, brain_id).await?;
    let status_str = query.status.map(|s| flag_status_to_db(s).to_owned());

    let rows = sqlx::query(
        r#"
        SELECT id, brain_id, target_kind, target_id, issue, suggested_fix,
               evidence, status, resolved_at, created_at
        FROM brain_graph_flags
        WHERE brain_id = $1
          AND ($2::text IS NULL OR status = $2)
        ORDER BY created_at DESC
        LIMIT 100
        "#,
    )
    .bind(brain_id)
    .bind(status_str.as_deref())
    .fetch_all(&state.db)
    .await?;

    let flags = rows
        .iter()
        .map(brain_graph_flag_from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;
    Ok(Json(flags))
}

#[derive(Debug, Deserialize)]
struct PatchFlagRequest {
    flag_id: Option<Uuid>,
    status: BrainGraphFlagStatus,
    verification_notes: Option<String>,
}

async fn patch_flag_body(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(brain_id): Path<Uuid>,
    Json(req): Json<PatchFlagRequest>,
) -> AppResult<Json<BrainGraphFlag>> {
    let flag_id = req
        .flag_id
        .ok_or_else(|| AppError::bad_request("flag_id is required when patching /flags"))?;
    apply_flag_patch(
        &state,
        brain_id,
        flag_id,
        req.status,
        req.verification_notes,
    )
    .await
}

async fn patch_flag_by_id(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path((brain_id, flag_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<PatchFlagRequest>,
) -> AppResult<Json<BrainGraphFlag>> {
    apply_flag_patch(
        &state,
        brain_id,
        flag_id,
        req.status,
        req.verification_notes,
    )
    .await
}

async fn apply_flag_patch(
    state: &AppState,
    brain_id: Uuid,
    flag_id: Uuid,
    status: BrainGraphFlagStatus,
    verification_notes: Option<String>,
) -> AppResult<Json<BrainGraphFlag>> {
    let resolved_at = matches!(
        status,
        BrainGraphFlagStatus::Applied | BrainGraphFlagStatus::Rejected
    )
    .then(Utc::now);

    let row = sqlx::query(
        r#"
        UPDATE brain_graph_flags
        SET status = $3,
            verification_notes = COALESCE($4, verification_notes),
            resolved_at = COALESCE($5, resolved_at)
        WHERE brain_id = $1 AND id = $2
        RETURNING id, brain_id, target_kind, target_id, issue, suggested_fix,
                  evidence, status, resolved_at, created_at
        "#,
    )
    .bind(brain_id)
    .bind(flag_id)
    .bind(flag_status_to_db(status))
    .bind(verification_notes.as_deref())
    .bind(resolved_at)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::not_found(format!("graph flag {flag_id} not found")))?;

    Ok(Json(brain_graph_flag_from_row(&row)?))
}

/// Direct Streamable HTTP MCP JSON-RPC 2.0 endpoint (`POST /api/v1/brains/{id}/mcp`).
async fn brain_mcp_http(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(brain_id): Path<Uuid>,
    Json(payload): Json<JsonValue>,
) -> AppResult<Json<JsonRpcResponse>> {
    let brain = fetch_brain(&state.db, brain_id).await?;
    let first_proj = brain.projects.first();
    let ctx = BrainMcpContext {
        brain_id,
        project_id: first_proj.map(|p| p.project_id),
        repo_slug: first_proj.map(|p| p.repo_slug.clone()),
        thread_id: None,
        sandbox_id: first_proj.and_then(|p| {
            state
                .agent_hub
                .find_online_sandbox_for_project(p.project_id)
        }),
    };

    let resp = handle_mcp_jsonrpc(&state, &ctx, payload).await;
    Ok(Json(resp))
}
