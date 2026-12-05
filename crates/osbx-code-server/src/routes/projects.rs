//! Project CRUD and Agent Setup Profile synchronization routes.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use osbx_code_proto::{
    AgentSetupProfile, CreateProjectRequest, Project, ServerToAgent, UpdateAgentSetupRequest,
    UpdateProjectRequest,
};

use crate::auth::AuthPrincipal;
use crate::db::{
    effort_to_db, fetch_project, fetch_project_setup_profile, project_from_row,
    setup_profile_from_row, slugify,
};
use crate::error::{AppError, AppResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/projects", get(list_projects).post(create_project))
        .route(
            "/projects/{id}",
            get(get_project)
                .patch(update_project)
                .delete(delete_project),
        )
        .route(
            "/projects/{id}/setup",
            get(get_project_setup).put(put_project_setup),
        )
}

async fn list_projects(
    State(state): State<AppState>,
    AuthPrincipal(principal): AuthPrincipal,
) -> AppResult<Json<Vec<Project>>> {
    let rows = sqlx::query(
        r#"
        SELECT p.id, p.owner_user_id, p.slug, p.name, p.description, p.repo_url,
               p.default_branch, bp.brain_id, p.created_at, p.updated_at
        FROM projects p
        LEFT JOIN brain_projects bp ON bp.project_id = p.id
        WHERE p.owner_user_id = $1
        ORDER BY p.created_at DESC
        "#,
    )
    .bind(principal.id)
    .fetch_all(&state.db)
    .await?;

    let projects = rows
        .iter()
        .map(project_from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;

    Ok(Json(projects))
}

async fn create_project(
    State(state): State<AppState>,
    AuthPrincipal(principal): AuthPrincipal,
    Json(req): Json<CreateProjectRequest>,
) -> AppResult<(StatusCode, Json<Project>)> {
    if req.name.trim().is_empty() {
        return Err(AppError::bad_request("project name cannot be empty"));
    }

    let id = Uuid::new_v4();
    let slug = req
        .slug
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(slugify)
        .unwrap_or_else(|| slugify(&req.name));
    let description = req.description.unwrap_or_default();
    let default_branch = req.default_branch.unwrap_or_else(|| "main".to_owned());

    sqlx::query(
        r#"
        INSERT INTO projects (id, owner_user_id, slug, name, description, repo_url, default_branch)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        "#,
    )
    .bind(id)
    .bind(principal.id)
    .bind(&slug)
    .bind(req.name.trim())
    .bind(&description)
    .bind(req.repo_url.as_deref())
    .bind(&default_branch)
    .execute(&state.db)
    .await?;

    if let Some(brain_id) = req.brain_id {
        sqlx::query(
            r#"
            INSERT INTO brain_projects (brain_id, project_id, repo_slug, git_url)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (project_id) DO UPDATE SET brain_id = EXCLUDED.brain_id, repo_slug = EXCLUDED.repo_slug
            "#,
        )
        .bind(brain_id)
        .bind(id)
        .bind(&slug)
        .bind(req.repo_url.as_deref())
        .execute(&state.db)
        .await?;
    }

    let project = fetch_project(&state.db, id).await?;
    Ok((StatusCode::CREATED, Json(project)))
}

async fn get_project(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Project>> {
    let project = fetch_project(&state.db, id).await?;
    Ok(Json(project))
}

async fn update_project(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateProjectRequest>,
) -> AppResult<Json<Project>> {
    let existing = fetch_project(&state.db, id).await?;

    sqlx::query(
        r#"
        UPDATE projects
        SET name = COALESCE($2, name),
            description = COALESCE($3, description),
            repo_url = COALESCE($4, repo_url),
            default_branch = COALESCE($5, default_branch)
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(req.name.as_deref())
    .bind(req.description.as_deref())
    .bind(req.repo_url.as_deref())
    .bind(req.default_branch.as_deref())
    .execute(&state.db)
    .await?;

    if let Some(brain_opt) = req.brain_id {
        match brain_opt {
            Some(brain_id) => {
                sqlx::query(
                    r#"
                    INSERT INTO brain_projects (brain_id, project_id, repo_slug, git_url)
                    VALUES ($1, $2, $3, $4)
                    ON CONFLICT (project_id) DO UPDATE SET brain_id = EXCLUDED.brain_id
                    "#,
                )
                .bind(brain_id)
                .bind(id)
                .bind(&existing.slug)
                .bind(req.repo_url.as_deref().or(existing.repo_url.as_deref()))
                .execute(&state.db)
                .await?;
            }
            None => {
                sqlx::query("DELETE FROM brain_projects WHERE project_id = $1")
                    .bind(id)
                    .execute(&state.db)
                    .await?;
            }
        }
    }

    let updated = fetch_project(&state.db, id).await?;
    Ok(Json(updated))
}

async fn delete_project(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let res = sqlx::query("DELETE FROM projects WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::not_found(format!("project {id} not found")));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, Default)]
struct SetupQuery {
    sandbox_id: Option<Uuid>,
}

async fn get_project_setup(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
    Query(query): Query<SetupQuery>,
) -> AppResult<Json<AgentSetupProfile>> {
    // Ensure project exists.
    let _ = fetch_project(&state.db, id).await?;
    let profile = fetch_project_setup_profile(&state.db, id, query.sandbox_id).await?;
    Ok(Json(profile))
}

async fn put_project_setup(
    State(state): State<AppState>,
    AuthPrincipal(principal): AuthPrincipal,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateAgentSetupRequest>,
) -> AppResult<Json<AgentSetupProfile>> {
    let _ = fetch_project(&state.db, id).await?;

    let mcp_json = serde_json::to_value(&req.mcp_servers)?;
    let instructions_str = serde_json::to_string(&req.instructions)?;
    let skills_json = serde_json::to_value(&req.skills)?;
    let presets_json = json!({
        "harness_presets": req.harness_presets,
        "auto_wire_brain_mcp": req.auto_wire_brain_mcp,
        "auto_wire_gortex_mcp": req.auto_wire_gortex_mcp,
    });

    let primary_preset = req.harness_presets.first();
    let default_model = primary_preset.and_then(|p| p.model.as_deref());
    let default_effort = primary_preset.and_then(|p| p.effort).map(effort_to_db);
    let default_perm = primary_preset
        .map(|p| p.permission_mode.as_str())
        .unwrap_or("default");
    let default_account_slot = primary_preset.and_then(|p| p.default_account_slot.as_deref());
    let allowed_slots: Vec<String> = primary_preset
        .map(|p| p.allowed_account_slots.clone())
        .unwrap_or_default();

    let row = if let Some(sandbox_id) = req.sandbox_id {
        sqlx::query(
            r#"
            INSERT INTO agent_setup_profiles (
                owner_user_id, project_id, sandbox_id, mcp_servers, instructions, skills,
                default_harness, default_model, default_effort, default_permission_mode,
                default_account_slot, allowed_account_slots, presets, revision
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 1)
            ON CONFLICT (sandbox_id) WHERE sandbox_id IS NOT NULL
            DO UPDATE SET
                mcp_servers = EXCLUDED.mcp_servers,
                instructions = EXCLUDED.instructions,
                skills = EXCLUDED.skills,
                default_harness = EXCLUDED.default_harness,
                default_model = EXCLUDED.default_model,
                default_effort = EXCLUDED.default_effort,
                default_permission_mode = EXCLUDED.default_permission_mode,
                default_account_slot = EXCLUDED.default_account_slot,
                allowed_account_slots = EXCLUDED.allowed_account_slots,
                presets = EXCLUDED.presets,
                revision = agent_setup_profiles.revision + 1
            RETURNING id, project_id, sandbox_id, mcp_servers, instructions, skills,
                      default_harness, presets, revision, updated_at
            "#,
        )
        .bind(principal.id)
        .bind(id)
        .bind(sandbox_id)
        .bind(&mcp_json)
        .bind(&instructions_str)
        .bind(&skills_json)
        .bind(req.default_harness.as_deref())
        .bind(default_model)
        .bind(default_effort)
        .bind(default_perm)
        .bind(default_account_slot)
        .bind(&allowed_slots)
        .bind(&presets_json)
        .fetch_one(&state.db)
        .await?
    } else {
        sqlx::query(
            r#"
            INSERT INTO agent_setup_profiles (
                owner_user_id, project_id, sandbox_id, mcp_servers, instructions, skills,
                default_harness, default_model, default_effort, default_permission_mode,
                default_account_slot, allowed_account_slots, presets, revision
            )
            VALUES ($1, $2, NULL, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, 1)
            ON CONFLICT (project_id) WHERE sandbox_id IS NULL
            DO UPDATE SET
                mcp_servers = EXCLUDED.mcp_servers,
                instructions = EXCLUDED.instructions,
                skills = EXCLUDED.skills,
                default_harness = EXCLUDED.default_harness,
                default_model = EXCLUDED.default_model,
                default_effort = EXCLUDED.default_effort,
                default_permission_mode = EXCLUDED.default_permission_mode,
                default_account_slot = EXCLUDED.default_account_slot,
                allowed_account_slots = EXCLUDED.allowed_account_slots,
                presets = EXCLUDED.presets,
                revision = agent_setup_profiles.revision + 1
            RETURNING id, project_id, sandbox_id, mcp_servers, instructions, skills,
                      default_harness, presets, revision, updated_at
            "#,
        )
        .bind(principal.id)
        .bind(id)
        .bind(&mcp_json)
        .bind(&instructions_str)
        .bind(&skills_json)
        .bind(req.default_harness.as_deref())
        .bind(default_model)
        .bind(default_effort)
        .bind(default_perm)
        .bind(default_account_slot)
        .bind(&allowed_slots)
        .bind(&presets_json)
        .fetch_one(&state.db)
        .await?
    };

    let profile = setup_profile_from_row(&row)?;

    // Push `ServerToAgent::SyncSetup` to target connected sandbox(es).
    let target_sandboxes = if let Some(sid) = req.sandbox_id {
        vec![sid]
    } else {
        state.agent_hub.connected_sandboxes_for_project(id)
    };

    for sid in target_sandboxes {
        let brain_mcp_url = state
            .agent_hub
            .brain_mcp_url_for(sid, &state.config.brain_mcp_local_url);
        let _ = state
            .agent_hub
            .send_command(
                sid,
                ServerToAgent::SyncSetup {
                    profile: profile.clone(),
                    brain_mcp_url,
                },
            )
            .await;
    }

    Ok(Json(profile))
}
