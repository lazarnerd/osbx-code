//! Threads, Turns, Prompts, Worktrees, and Git inspection routes.

use std::collections::BTreeMap;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

use osbx_code_proto::{
    BrowserEvent, CreateThreadRequest, GitDiffResponse, GitLogResponse, GitStatusResponse,
    OrientParams, RespondPromptRequest, ServerToAgent, StartTurnRequest, Thread, ThreadStatus,
    Turn, TurnEventRecord, TurnStatus, UpdateThreadRequest, WorktreeMode,
};

use crate::auth::AuthPrincipal;
use crate::brain::mcp::{BrainMcpContext, build_orient_summary};
use crate::db::{
    effort_to_db, fetch_thread, thread_from_row, thread_status_to_db, turn_event_from_row,
    turn_from_row, turn_status_to_db, worktree_mode_to_db,
};
use crate::error::{AppError, AppResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/threads", get(list_threads).post(create_thread))
        .route(
            "/threads/{id}",
            get(get_thread).patch(update_thread).delete(delete_thread),
        )
        .route("/threads/{id}/events", get(list_thread_events))
        .route("/threads/{id}/turns", get(list_turns).post(start_turn))
        .route("/threads/{id}/interrupt", post(interrupt_thread))
        .route(
            "/threads/{id}/prompts/{req_id}/respond",
            post(respond_prompt),
        )
        .route("/threads/{id}/git/status", get(thread_git_status))
        .route("/threads/{id}/git/diff", get(thread_git_diff))
        .route("/threads/{id}/git/log", get(thread_git_log))
}

#[derive(Debug, Deserialize, Default)]
struct ListThreadsQuery {
    project_id: Option<Uuid>,
    sandbox_id: Option<Uuid>,
}

async fn list_threads(
    State(state): State<AppState>,
    AuthPrincipal(principal): AuthPrincipal,
    Query(query): Query<ListThreadsQuery>,
) -> AppResult<Json<Vec<Thread>>> {
    let rows = sqlx::query(
        r#"
        SELECT id, owner_user_id, project_id, sandbox_id, title, status, harness,
               model, effort, permission_mode, account_slot, worktree_mode,
               worktree_path, worktree_branch, base_ref, native_session_id,
               notes_document_id, created_at, updated_at
        FROM threads
        WHERE owner_user_id = $1
          AND ($2::uuid IS NULL OR project_id = $2)
          AND ($3::uuid IS NULL OR sandbox_id = $3)
        ORDER BY last_activity_at DESC
        "#,
    )
    .bind(principal.id)
    .bind(query.project_id)
    .bind(query.sandbox_id)
    .fetch_all(&state.db)
    .await?;

    let threads = rows
        .iter()
        .map(thread_from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;

    Ok(Json(threads))
}

async fn create_thread(
    State(state): State<AppState>,
    AuthPrincipal(principal): AuthPrincipal,
    Json(req): Json<CreateThreadRequest>,
) -> AppResult<(StatusCode, Json<Thread>)> {
    let thread_id = Uuid::new_v4();
    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("New Thread")
        .to_owned();
    let harness_id = req.harness_id.unwrap_or_else(|| "claude".to_owned());

    // Pick explicitly requested sandbox or fall back to an online sandbox for the project.
    let sandbox_id = req.sandbox_id.or_else(|| {
        state
            .agent_hub
            .find_online_sandbox_for_project(req.project_id)
    });

    let mut worktree_path: Option<String> = None;
    let mut branch = req.branch.clone();

    if req.worktree_mode == WorktreeMode::Worktree {
        let sid = sandbox_id.ok_or_else(|| {
            AppError::service_unavailable(
                "cannot create git worktree: no online sandbox attached to this project",
            )
        })?;
        let wt_branch = branch
            .clone()
            .unwrap_or_else(|| format!("thread/{}", &thread_id.simple().to_string()[..8]));
        let wt = state
            .agent_hub
            .rpc_create_worktree(
                sid,
                thread_id,
                wt_branch.clone(),
                req.base_ref.clone(),
                None,
            )
            .await?;
        worktree_path = Some(wt.path);
        branch = wt.branch.or(Some(wt_branch));
    }

    sqlx::query(
        r#"
        INSERT INTO threads (
            id, owner_user_id, project_id, sandbox_id, title, status, harness,
            model, effort, permission_mode, account_slot, worktree_mode,
            worktree_path, worktree_branch, base_ref
        )
        VALUES ($1, $2, $3, $4, $5, 'idle', $6, $7, $8, $9, $10, $11, $12, $13, $14)
        "#,
    )
    .bind(thread_id)
    .bind(principal.id)
    .bind(req.project_id)
    .bind(sandbox_id)
    .bind(&title)
    .bind(&harness_id)
    .bind(req.model.as_deref())
    .bind(req.effort.map(effort_to_db))
    .bind(req.permission_mode.as_str())
    .bind(req.osbx_account_slot.as_deref())
    .bind(worktree_mode_to_db(req.worktree_mode))
    .bind(worktree_path.as_deref())
    .bind(branch.as_deref())
    .bind(req.base_ref.as_deref())
    .execute(&state.db)
    .await?;

    let thread = fetch_thread(&state.db, thread_id).await?;
    state.browser_hub.publish(BrowserEvent::ThreadUpdated {
        thread: thread.clone(),
    });

    Ok((StatusCode::CREATED, Json(thread)))
}

async fn get_thread(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Thread>> {
    Ok(Json(fetch_thread(&state.db, id).await?))
}

async fn update_thread(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateThreadRequest>,
) -> AppResult<Json<Thread>> {
    let _ = fetch_thread(&state.db, id).await?;

    sqlx::query(
        r#"
        UPDATE threads
        SET title = COALESCE($2, title),
            sandbox_id = COALESCE($3, sandbox_id),
            harness = COALESCE($4, harness),
            model = COALESCE($5, model),
            effort = COALESCE($6, effort),
            permission_mode = COALESCE($7, permission_mode),
            account_slot = COALESCE($8, account_slot),
            status = COALESCE($9, status)
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(req.title.as_deref())
    .bind(req.sandbox_id)
    .bind(req.harness_id.as_deref())
    .bind(req.model.as_deref())
    .bind(req.effort.map(effort_to_db))
    .bind(req.permission_mode.map(|p| p.as_str()))
    .bind(req.osbx_account_slot.as_deref())
    .bind(req.status.map(thread_status_to_db))
    .execute(&state.db)
    .await?;

    let updated = fetch_thread(&state.db, id).await?;
    state.browser_hub.publish(BrowserEvent::ThreadUpdated {
        thread: updated.clone(),
    });
    Ok(Json(updated))
}

async fn delete_thread(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let thread = fetch_thread(&state.db, id).await?;

    // Best-effort worktree cleanup if thread created one on an online sandbox.
    if thread.worktree_mode == WorktreeMode::Worktree
        && let (Some(sid), Some(path)) = (thread.sandbox_id, thread.worktree_path.clone())
        && state.agent_hub.is_online(sid)
    {
        let _ = state.agent_hub.rpc_remove_worktree(sid, path, true).await;
    }

    sqlx::query("DELETE FROM threads WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, Default)]
struct ThreadEventsQuery {
    after_seq: Option<i64>,
    turn_id: Option<Uuid>,
    limit: Option<i64>,
}

#[derive(Debug, Serialize)]
struct ThreadEventsResponse {
    thread_id: Uuid,
    turns: Vec<Turn>,
    events: Vec<TurnEventRecord>,
}

async fn list_thread_events(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
    Query(query): Query<ThreadEventsQuery>,
) -> AppResult<Json<ThreadEventsResponse>> {
    let _ = fetch_thread(&state.db, id).await?;

    let turn_rows = sqlx::query(
        r#"
        SELECT id, thread_id, turn_number, prompt, status, harness, model, effort,
               permission_mode, account_slot, input_tokens, output_tokens,
               cache_read_tokens, cache_write_tokens, cost_usd, error_message,
               started_at, completed_at, created_at
        FROM turns
        WHERE thread_id = $1
        ORDER BY turn_number ASC
        "#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    let turns = turn_rows
        .iter()
        .map(turn_from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;

    let limit = query.limit.unwrap_or(500).clamp(1, 2000);
    let event_rows = sqlx::query(
        r#"
        SELECT id, turn_id, thread_id, seq, event_type, payload, created_at
        FROM turn_events
        WHERE thread_id = $1
          AND ($2::uuid IS NULL OR turn_id = $2)
          AND ($3::bigint IS NULL OR seq > $3)
        ORDER BY seq ASC
        LIMIT $4
        "#,
    )
    .bind(id)
    .bind(query.turn_id)
    .bind(query.after_seq)
    .bind(limit)
    .fetch_all(&state.db)
    .await?;

    let events = event_rows
        .iter()
        .map(turn_event_from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;

    Ok(Json(ThreadEventsResponse {
        thread_id: id,
        turns,
        events,
    }))
}

async fn list_turns(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<Turn>>> {
    let _ = fetch_thread(&state.db, id).await?;
    let rows = sqlx::query(
        r#"
        SELECT id, thread_id, turn_number, prompt, status, harness, model, effort,
               permission_mode, account_slot, input_tokens, output_tokens,
               cache_read_tokens, cache_write_tokens, cost_usd, error_message,
               started_at, completed_at, created_at
        FROM turns
        WHERE thread_id = $1
        ORDER BY turn_number ASC
        "#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;

    let turns = rows
        .iter()
        .map(turn_from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;
    Ok(Json(turns))
}

async fn start_turn(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(thread_id): Path<Uuid>,
    Json(req): Json<StartTurnRequest>,
) -> AppResult<(StatusCode, Json<Turn>)> {
    if req.prompt.trim().is_empty() {
        return Err(AppError::bad_request("turn prompt cannot be empty"));
    }

    let thread = fetch_thread(&state.db, thread_id).await?;
    let sandbox_id = thread
        .sandbox_id
        .or_else(|| {
            state
                .agent_hub
                .find_online_sandbox_for_project(thread.project_id)
        })
        .ok_or_else(|| {
            AppError::service_unavailable("no online sandbox available for this thread")
        })?;

    if !state.agent_hub.is_online(sandbox_id) {
        return Err(AppError::service_unavailable(format!(
            "sandbox {sandbox_id} is currently offline"
        )));
    }

    // If steering an active turn, dispatch SteerTurn directly.
    if req.steer {
        let active_turn_row = sqlx::query(
            r#"
            SELECT id, thread_id, turn_number, prompt, status, harness, model, effort,
                   permission_mode, account_slot, input_tokens, output_tokens,
                   cache_read_tokens, cache_write_tokens, cost_usd, error_message,
                   started_at, completed_at, created_at
            FROM turns
            WHERE thread_id = $1 AND status IN ('running', 'waiting_prompt')
            ORDER BY turn_number DESC
            LIMIT 1
            "#,
        )
        .bind(thread_id)
        .fetch_optional(&state.db)
        .await?;

        if let Some(row) = active_turn_row {
            let active_turn = turn_from_row(&row)?;
            state
                .agent_hub
                .send_command(
                    sandbox_id,
                    ServerToAgent::SteerTurn {
                        thread_id,
                        turn_id: active_turn.id,
                        message: req.prompt,
                    },
                )
                .await?;
            return Ok((StatusCode::OK, Json(active_turn)));
        }
    }

    let next_turn_number: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(turn_number), 0) + 1 FROM turns WHERE thread_id = $1",
    )
    .bind(thread_id)
    .fetch_one(&state.db)
    .await?;

    let turn_id = Uuid::new_v4();
    let harness_id = req.harness_id.unwrap_or_else(|| thread.harness_id.clone());
    let model = req.model.or_else(|| thread.model.clone());
    let effort = req.effort.or(thread.effort);
    let permission_mode = req.permission_mode.unwrap_or(thread.permission_mode);
    let account_slot = req
        .osbx_account_slot
        .or_else(|| thread.osbx_account_slot.clone());
    let started_at = Utc::now();

    let row = sqlx::query(
        r#"
        INSERT INTO turns (
            id, thread_id, turn_number, prompt, status, harness, model, effort,
            permission_mode, account_slot, started_at
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        RETURNING id, thread_id, turn_number, prompt, status, harness, model, effort,
                  permission_mode, account_slot, input_tokens, output_tokens,
                  cache_read_tokens, cache_write_tokens, cost_usd, error_message,
                  started_at, completed_at, created_at
        "#,
    )
    .bind(turn_id)
    .bind(thread_id)
    .bind(next_turn_number)
    .bind(&req.prompt)
    .bind(turn_status_to_db(TurnStatus::Running))
    .bind(&harness_id)
    .bind(model.as_deref())
    .bind(effort.map(effort_to_db))
    .bind(permission_mode.as_str())
    .bind(account_slot.as_deref())
    .bind(started_at)
    .fetch_one(&state.db)
    .await?;
    let turn = turn_from_row(&row)?;

    // Auto-inject Brain `orient` summary on the first turn if the project is bound to a Brain!
    let mut system_prompt_append: Option<String> = None;
    if next_turn_number == 1 {
        let brain_row = sqlx::query(
            "SELECT brain_id, repo_slug FROM brain_projects WHERE project_id = $1 LIMIT 1",
        )
        .bind(thread.project_id)
        .fetch_optional(&state.db)
        .await?;

        if let Some(brow) = brain_row {
            let brain_id: Uuid = brow.try_get("brain_id")?;
            let repo_slug: String = brow.try_get("repo_slug")?;
            let ctx = BrainMcpContext {
                brain_id,
                project_id: Some(thread.project_id),
                repo_slug: Some(repo_slug.clone()),
                thread_id: Some(thread_id),
                sandbox_id: Some(sandbox_id),
            };
            if let Ok(orient) = build_orient_summary(
                &state,
                &ctx,
                &OrientParams {
                    repo: Some(repo_slug),
                    thread_id: Some(thread_id),
                },
            )
            .await
            {
                system_prompt_append = Some(orient.summary);
            }
        }
    }

    let cwd = resolve_thread_cwd(&state, &thread, sandbox_id);

    // Update thread status & sandbox binding.
    sqlx::query(
        r#"
        UPDATE threads
        SET status = $2,
            sandbox_id = $3,
            harness = $4,
            model = $5,
            effort = $6,
            permission_mode = $7,
            account_slot = $8,
            last_activity_at = now()
        WHERE id = $1
        "#,
    )
    .bind(thread_id)
    .bind(thread_status_to_db(ThreadStatus::Running))
    .bind(sandbox_id)
    .bind(&harness_id)
    .bind(model.as_deref())
    .bind(effort.map(effort_to_db))
    .bind(permission_mode.as_str())
    .bind(account_slot.as_deref())
    .execute(&state.db)
    .await?;

    state
        .agent_hub
        .send_command(
            sandbox_id,
            ServerToAgent::StartTurn {
                thread_id,
                turn_id,
                prompt: req.prompt,
                harness_id,
                model,
                effort,
                permission_mode,
                osbx_account_slot: account_slot,
                cwd,
                native_session_id: thread.native_session_id,
                system_prompt_append,
                env: BTreeMap::new(),
            },
        )
        .await?;

    if let Ok(updated_thread) = fetch_thread(&state.db, thread_id).await {
        state.browser_hub.publish(BrowserEvent::ThreadUpdated {
            thread: updated_thread,
        });
    }
    state
        .browser_hub
        .publish(BrowserEvent::TurnUpdated { turn: turn.clone() });

    Ok((StatusCode::CREATED, Json(turn)))
}

async fn interrupt_thread(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(thread_id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let thread = fetch_thread(&state.db, thread_id).await?;
    let sandbox_id = thread
        .sandbox_id
        .ok_or_else(|| AppError::bad_request("thread is not attached to a sandbox"))?;

    let turn_id: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT id FROM turns
        WHERE thread_id = $1 AND status IN ('queued', 'running', 'waiting_prompt')
        ORDER BY turn_number DESC
        LIMIT 1
        "#,
    )
    .bind(thread_id)
    .fetch_optional(&state.db)
    .await?;

    let turn_id =
        turn_id.ok_or_else(|| AppError::bad_request("no active turn to interrupt in thread"))?;

    state
        .agent_hub
        .send_command(
            sandbox_id,
            ServerToAgent::InterruptTurn { thread_id, turn_id },
        )
        .await?;

    sqlx::query("UPDATE turns SET status = $2, completed_at = now() WHERE id = $1")
        .bind(turn_id)
        .bind(turn_status_to_db(TurnStatus::Interrupted))
        .execute(&state.db)
        .await?;
    sqlx::query("UPDATE threads SET status = $2, last_activity_at = now() WHERE id = $1")
        .bind(thread_id)
        .bind(thread_status_to_db(ThreadStatus::Idle))
        .execute(&state.db)
        .await?;

    if let Ok(updated) = fetch_thread(&state.db, thread_id).await {
        state
            .browser_hub
            .publish(BrowserEvent::ThreadUpdated { thread: updated });
    }

    Ok(StatusCode::ACCEPTED)
}

async fn respond_prompt(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path((thread_id, req_id)): Path<(Uuid, String)>,
    Json(req): Json<RespondPromptRequest>,
) -> AppResult<StatusCode> {
    let thread = fetch_thread(&state.db, thread_id).await?;
    let sandbox_id = thread
        .sandbox_id
        .ok_or_else(|| AppError::bad_request("thread is not attached to a sandbox"))?;

    let turn_id: Uuid = sqlx::query_scalar(
        r#"
        SELECT id FROM turns
        WHERE thread_id = $1
        ORDER BY turn_number DESC
        LIMIT 1
        "#,
    )
    .bind(thread_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::not_found("no turn found for thread"))?;

    state
        .agent_hub
        .send_command(
            sandbox_id,
            ServerToAgent::AnswerPrompt {
                thread_id,
                turn_id,
                request_id: req_id,
                approved: req.approved,
                answer: req.answer,
                selected_options: req.selected_options,
                payload: req.payload,
            },
        )
        .await?;

    sqlx::query("UPDATE turns SET status = $2 WHERE id = $1 AND status = 'waiting_prompt'")
        .bind(turn_id)
        .bind(turn_status_to_db(TurnStatus::Running))
        .execute(&state.db)
        .await?;
    sqlx::query("UPDATE threads SET status = $2 WHERE id = $1 AND status = 'waiting_prompt'")
        .bind(thread_id)
        .bind(thread_status_to_db(ThreadStatus::Running))
        .execute(&state.db)
        .await?;

    Ok(StatusCode::ACCEPTED)
}

async fn thread_git_status(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(thread_id): Path<Uuid>,
) -> AppResult<Json<GitStatusResponse>> {
    let (sandbox_id, cwd) = resolve_thread_sandbox_and_cwd(&state, thread_id).await?;
    let status = state.agent_hub.rpc_git_status(sandbox_id, cwd).await?;
    Ok(Json(status))
}

#[derive(Debug, Deserialize, Default)]
struct GitDiffQuery {
    base_ref: Option<String>,
    #[serde(default)]
    staged: bool,
    path: Option<String>,
    max_bytes: Option<usize>,
}

async fn thread_git_diff(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(thread_id): Path<Uuid>,
    Query(query): Query<GitDiffQuery>,
) -> AppResult<Json<GitDiffResponse>> {
    let (sandbox_id, cwd) = resolve_thread_sandbox_and_cwd(&state, thread_id).await?;
    let paths = query.path.into_iter().collect();
    let diff = state
        .agent_hub
        .rpc_git_diff(
            sandbox_id,
            cwd,
            query.base_ref,
            query.staged,
            paths,
            query.max_bytes,
        )
        .await?;
    Ok(Json(diff))
}

#[derive(Debug, Deserialize, Default)]
struct GitLogQuery {
    limit: Option<u32>,
    ref_name: Option<String>,
}

async fn thread_git_log(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(thread_id): Path<Uuid>,
    Query(query): Query<GitLogQuery>,
) -> AppResult<Json<GitLogResponse>> {
    let (sandbox_id, cwd) = resolve_thread_sandbox_and_cwd(&state, thread_id).await?;
    let limit = query.limit.unwrap_or(30).clamp(1, 200);
    let log = state
        .agent_hub
        .rpc_git_log(sandbox_id, cwd, limit, query.ref_name)
        .await?;
    Ok(Json(log))
}

async fn resolve_thread_sandbox_and_cwd(
    state: &AppState,
    thread_id: Uuid,
) -> AppResult<(Uuid, String)> {
    let thread = fetch_thread(&state.db, thread_id).await?;
    let sandbox_id = thread
        .sandbox_id
        .or_else(|| {
            state
                .agent_hub
                .find_online_sandbox_for_project(thread.project_id)
        })
        .ok_or_else(|| {
            AppError::service_unavailable("no online sandbox available for git inspection")
        })?;
    let cwd = resolve_thread_cwd(state, &thread, sandbox_id);
    Ok((sandbox_id, cwd))
}

fn resolve_thread_cwd(state: &AppState, thread: &Thread, sandbox_id: Uuid) -> String {
    if thread.worktree_mode == WorktreeMode::Worktree
        && let Some(wt_path) = &thread.worktree_path
        && !wt_path.trim().is_empty()
    {
        return wt_path.clone();
    }
    state
        .agent_hub
        .get_workspace_path(sandbox_id)
        .unwrap_or_else(|| "/workspace".to_owned())
}
