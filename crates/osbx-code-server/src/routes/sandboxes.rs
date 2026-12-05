//! Sandbox management, enrollment token lifecycle, agent enrollment, and agent WebSocket endpoint.

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::{Duration, Utc};
use serde::Deserialize;
use sqlx::Row;
use uuid::Uuid;

use osbx_code_proto::{
    BrowserEvent, CreateEnrollmentTokenResponse, EnrollRequest, EnrollResponse, EnrollmentToken,
    Sandbox, SandboxStatus, ServerToAgent,
};

use crate::auth::{AuthPrincipal, SandboxAuth, generate_token, hash_token};
use crate::db::{
    enrollment_token_from_row, fetch_project_setup_profile, fetch_sandbox, sandbox_from_row,
};
use crate::error::{AppError, AppResult};
use crate::hub::handle_agent_socket;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sandboxes", get(list_sandboxes))
        .route(
            "/sandboxes/enrollment-tokens",
            get(list_enrollment_tokens).post(create_enrollment_token),
        )
        .route(
            "/sandboxes/enrollment-tokens/{id}",
            delete(delete_enrollment_token),
        )
        .route(
            "/sandboxes/{id}",
            get(get_sandbox)
                .patch(update_sandbox)
                .delete(delete_sandbox),
        )
        .route("/agents/enroll", post(enroll_agent))
        .route("/agents/ws", get(agent_ws_upgrade))
}

#[derive(Debug, Deserialize, Default)]
struct ListSandboxesQuery {
    project_id: Option<Uuid>,
}

async fn list_sandboxes(
    State(state): State<AppState>,
    AuthPrincipal(principal): AuthPrincipal,
    Query(query): Query<ListSandboxesQuery>,
) -> AppResult<Json<Vec<Sandbox>>> {
    let rows = sqlx::query(
        r#"
        SELECT id, owner_user_id, project_id, name, hostname, status, workspace_path,
               git_remote, git_branch, git_head_sha, agent_version, harnesses,
               secret_slots, gortex_status, mcp_status, metadata, last_seen_at,
               created_at, updated_at
        FROM sandboxes
        WHERE owner_user_id = $1
          AND ($2::uuid IS NULL OR project_id = $2)
        ORDER BY created_at DESC
        "#,
    )
    .bind(principal.id)
    .bind(query.project_id)
    .fetch_all(&state.db)
    .await?;

    let mut sandboxes = rows
        .iter()
        .map(sandbox_from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;

    // Reflect live WS connection status from AgentHub.
    for sbx in &mut sandboxes {
        if sbx.status != SandboxStatus::Revoked {
            sbx.status = if state.agent_hub.is_online(sbx.id) {
                SandboxStatus::Online
            } else {
                SandboxStatus::Offline
            };
        }
    }

    Ok(Json(sandboxes))
}

async fn get_sandbox(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Sandbox>> {
    let mut sbx = fetch_sandbox(&state.db, id).await?;
    if sbx.status != SandboxStatus::Revoked {
        sbx.status = if state.agent_hub.is_online(sbx.id) {
            SandboxStatus::Online
        } else {
            SandboxStatus::Offline
        };
    }
    Ok(Json(sbx))
}

#[derive(Debug, Deserialize)]
struct UpdateSandboxRequest {
    project_id: Option<Uuid>,
    name: Option<String>,
}

async fn update_sandbox(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateSandboxRequest>,
) -> AppResult<Json<Sandbox>> {
    sqlx::query(
        r#"
        UPDATE sandboxes
        SET project_id = COALESCE($2, project_id),
            name = COALESCE($3, name)
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(req.project_id)
    .bind(req.name.as_deref())
    .execute(&state.db)
    .await?;

    let sbx = fetch_sandbox(&state.db, id).await?;

    // Sync live AgentHub project binding and push updated Agent Setup Profile if online.
    if req.project_id.is_some() {
        state.agent_hub.set_sandbox_project(id, sbx.project_id);
        if let Some(pid) = sbx.project_id
            && state.agent_hub.is_online(id)
            && let Ok(profile) = fetch_project_setup_profile(&state.db, pid, Some(id)).await
        {
            let brain_mcp_url = state
                .agent_hub
                .brain_mcp_url_for(id, &state.config.brain_mcp_local_url);
            let _ = state
                .agent_hub
                .send_command(
                    id,
                    ServerToAgent::SyncSetup {
                        profile,
                        brain_mcp_url,
                    },
                )
                .await;
        }
    }

    state.browser_hub.publish(BrowserEvent::SandboxUpdated {
        sandbox: sbx.clone(),
    });
    Ok(Json(sbx))
}

async fn delete_sandbox(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let res = sqlx::query("DELETE FROM sandboxes WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found(format!("sandbox {id} not found")));
    }

    state
        .agent_hub
        .evict_sandbox(id, "sandbox revoked", &state.browser_hub);

    state
        .browser_hub
        .publish(BrowserEvent::SandboxStatusChanged {
            sandbox_id: id,
            status: SandboxStatus::Revoked,
            last_seen_at: Some(Utc::now()),
        });

    Ok(StatusCode::NO_CONTENT)
}

async fn list_enrollment_tokens(
    State(state): State<AppState>,
    AuthPrincipal(principal): AuthPrincipal,
) -> AppResult<Json<Vec<EnrollmentToken>>> {
    let rows = sqlx::query(
        r#"
        SELECT id, owner_user_id, project_id, name, token_prefix, reusable,
               use_count, max_uses, expires_at, revoked_at, created_at
        FROM enrollment_tokens
        WHERE owner_user_id = $1
        ORDER BY created_at DESC
        "#,
    )
    .bind(principal.id)
    .fetch_all(&state.db)
    .await?;

    let tokens = rows
        .iter()
        .map(enrollment_token_from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;

    Ok(Json(tokens))
}

#[derive(Debug, Deserialize)]
struct CreateEnrollmentTokenBody {
    label: String,
    #[serde(default)]
    project_id: Option<Uuid>,
    #[serde(default)]
    reusable: bool,
    #[serde(default)]
    max_uses: Option<i32>,
    #[serde(default)]
    expires_in_secs: Option<u64>,
    #[serde(default)]
    expires_in_hours: Option<u64>,
}

async fn create_enrollment_token(
    State(state): State<AppState>,
    AuthPrincipal(principal): AuthPrincipal,
    Json(req): Json<CreateEnrollmentTokenBody>,
) -> AppResult<(StatusCode, Json<CreateEnrollmentTokenResponse>)> {
    if req.label.trim().is_empty() {
        return Err(AppError::bad_request(
            "enrollment token label cannot be empty",
        ));
    }

    let (plaintext, prefix, token_hash) = generate_token("osbx_enr");
    let id = Uuid::new_v4();
    let expires_in_secs = req
        .expires_in_secs
        .or_else(|| req.expires_in_hours.map(|h| h.saturating_mul(3600)));
    let expires_at = expires_in_secs.map(|secs| Utc::now() + Duration::seconds(secs as i64));

    let row = sqlx::query(
        r#"
        INSERT INTO enrollment_tokens
            (id, owner_user_id, project_id, name, token_hash, token_prefix, reusable, max_uses, expires_at)
        VALUES
            ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id, owner_user_id, project_id, name, token_prefix, reusable,
                  use_count, max_uses, expires_at, revoked_at, created_at
        "#,
    )
    .bind(id)
    .bind(principal.id)
    .bind(req.project_id)
    .bind(req.label.trim())
    .bind(&token_hash)
    .bind(&prefix)
    .bind(req.reusable)
    .bind(req.max_uses)
    .bind(expires_at)
    .fetch_one(&state.db)
    .await?;

    let token = enrollment_token_from_row(&row)?;
    Ok((
        StatusCode::CREATED,
        Json(CreateEnrollmentTokenResponse {
            token,
            plaintext_token: plaintext,
        }),
    ))
}

async fn delete_enrollment_token(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let res = sqlx::query("DELETE FROM enrollment_tokens WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found(format!(
            "enrollment token {id} not found"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Public agent enrollment endpoint: exchanges a hashed enrollment token for a unique
/// `sandbox_id` and high-entropy per-sandbox bearer token.
async fn enroll_agent(
    State(state): State<AppState>,
    Json(req): Json<EnrollRequest>,
) -> AppResult<(StatusCode, Json<EnrollResponse>)> {
    if req.enrollment_token.trim().is_empty() {
        return Err(AppError::unauthorized("missing enrollment_token"));
    }

    let token_hash = hash_token(req.enrollment_token.trim());

    let token_row = sqlx::query(
        r#"
        SELECT id, owner_user_id, project_id, reusable, max_uses, use_count, expires_at, revoked_at
        FROM enrollment_tokens
        WHERE token_hash = $1
        "#,
    )
    .bind(&token_hash)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::unauthorized("invalid enrollment token"))?;

    let token_id: Uuid = token_row.try_get("id")?;
    let owner_user_id: Uuid = token_row.try_get("owner_user_id")?;
    let mut project_id: Option<Uuid> = token_row.try_get("project_id")?;
    let reusable: bool = token_row.try_get("reusable")?;
    let max_uses: Option<i32> = token_row.try_get("max_uses")?;
    let use_count: i32 = token_row.try_get("use_count")?;
    let expires_at: Option<chrono::DateTime<Utc>> = token_row.try_get("expires_at")?;
    let revoked_at: Option<chrono::DateTime<Utc>> = token_row.try_get("revoked_at")?;

    if revoked_at.is_some() {
        return Err(AppError::unauthorized("enrollment token has been revoked"));
    }
    if let Some(exp) = expires_at
        && exp <= Utc::now()
    {
        return Err(AppError::unauthorized("enrollment token has expired"));
    }
    if !reusable && use_count >= 1 {
        return Err(AppError::unauthorized(
            "one-time enrollment token has already been used",
        ));
    }
    if let Some(max) = max_uses
        && use_count >= max
    {
        return Err(AppError::unauthorized(
            "enrollment token reached maximum uses",
        ));
    }

    // If token was not pinned to a project, attempt to match `project_hint` by slug or UUID.
    if project_id.is_none()
        && let Some(hint) = req
            .project_hint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        if let Ok(uid) = Uuid::parse_str(hint) {
            project_id =
                sqlx::query_scalar("SELECT id FROM projects WHERE id = $1 AND owner_user_id = $2")
                    .bind(uid)
                    .bind(owner_user_id)
                    .fetch_optional(&state.db)
                    .await?;
        } else {
            project_id = sqlx::query_scalar(
                "SELECT id FROM projects WHERE slug = $1 AND owner_user_id = $2",
            )
            .bind(hint)
            .bind(owner_user_id)
            .fetch_optional(&state.db)
            .await?;
        }
    }

    let (sandbox_token, _prefix, sandbox_token_hash) = generate_token("osbx_sbx");
    let sandbox_id = Uuid::new_v4();

    sqlx::query(
        r#"
        INSERT INTO sandboxes (
            id, owner_user_id, project_id, enrollment_token_id, name, hostname,
            token_hash, status, workspace_path, agent_version, last_seen_at
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, 'offline', $8, $9, now())
        "#,
    )
    .bind(sandbox_id)
    .bind(owner_user_id)
    .bind(project_id)
    .bind(token_id)
    .bind(req.sandbox_name.trim())
    .bind(req.hostname.as_deref())
    .bind(&sandbox_token_hash)
    .bind(&req.workspace_path)
    .bind(&req.agent_version)
    .execute(&state.db)
    .await?;

    sqlx::query(
        "UPDATE enrollment_tokens SET use_count = use_count + 1, last_used_at = now() WHERE id = $1",
    )
    .bind(token_id)
    .execute(&state.db)
    .await?;

    if let Ok(sandbox) = fetch_sandbox(&state.db, sandbox_id).await {
        state
            .browser_hub
            .publish(BrowserEvent::SandboxUpdated { sandbox });
    }

    Ok((
        StatusCode::CREATED,
        Json(EnrollResponse {
            sandbox_id,
            sandbox_token,
            project_id,
            ws_url: Some("/api/v1/agents/ws".to_owned()),
        }),
    ))
}

async fn agent_ws_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    auth: SandboxAuth,
) -> Response {
    ws.on_upgrade(move |socket| handle_agent_socket(socket, state, auth))
}
