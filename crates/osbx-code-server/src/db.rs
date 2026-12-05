//! Database row mapping and shared query helpers using runtime `sqlx::query`.

use chrono::{DateTime, Utc};
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use osbx_code_proto::{
    AgentSetupProfile, Brain, BrainDocument, BrainDocumentKind, BrainDocumentStatus,
    BrainDocumentSummary, BrainGraphFlag, BrainGraphFlagStatus, BrainLlmConfig,
    BrainProjectBinding, EffortLevel, EnrollmentToken, GitMetadata, GortexStatus, HarnessInfo,
    HarnessPreset, IndexJobState, IndexJobStatus, IndexMode, InstructionBlock, McpServerConfig,
    PermissionMode, Project, Sandbox, SandboxStatus, SecretAccountSlot, SkillBundle, Thread,
    ThreadStatus, Turn, TurnEvent, TurnEventRecord, TurnStatus, TurnUsage, WorktreeMode,
};

use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Slug & Enum Conversion Helpers
// ---------------------------------------------------------------------------

pub fn slugify(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_dash = false;
    for ch in input.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        format!("item-{}", &Uuid::new_v4().simple().to_string()[..8])
    } else {
        trimmed
    }
}

pub fn thread_status_to_db(status: ThreadStatus) -> &'static str {
    match status {
        ThreadStatus::Idle => "idle",
        ThreadStatus::Running => "working",
        ThreadStatus::WaitingForInput => "waiting_prompt",
        ThreadStatus::Error => "error",
        ThreadStatus::Archived => "archived",
    }
}

pub fn thread_status_from_db(s: &str) -> ThreadStatus {
    match s {
        "working" | "running" => ThreadStatus::Running,
        "waiting_prompt" | "waiting_for_input" => ThreadStatus::WaitingForInput,
        "error" => ThreadStatus::Error,
        "archived" => ThreadStatus::Archived,
        _ => ThreadStatus::Idle,
    }
}

pub fn turn_status_to_db(status: TurnStatus) -> &'static str {
    match status {
        TurnStatus::Queued => "queued",
        TurnStatus::Running => "running",
        TurnStatus::WaitingForPrompt => "waiting_prompt",
        TurnStatus::Completed => "completed",
        TurnStatus::Interrupted => "interrupted",
        TurnStatus::Failed => "failed",
    }
}

pub fn turn_status_from_db(s: &str) -> TurnStatus {
    match s {
        "running" => TurnStatus::Running,
        "waiting_prompt" | "waiting_for_prompt" => TurnStatus::WaitingForPrompt,
        "completed" => TurnStatus::Completed,
        "interrupted" => TurnStatus::Interrupted,
        "failed" => TurnStatus::Failed,
        _ => TurnStatus::Queued,
    }
}

pub fn permission_mode_from_db(s: &str) -> PermissionMode {
    match s {
        "acceptEdits" | "accept_edits" => PermissionMode::AcceptEdits,
        "plan" => PermissionMode::Plan,
        "bypassPermissions" | "bypass_permissions" => PermissionMode::BypassPermissions,
        _ => PermissionMode::Default,
    }
}

pub fn effort_to_db(effort: EffortLevel) -> &'static str {
    match effort {
        EffortLevel::Low => "low",
        EffortLevel::Medium => "medium",
        EffortLevel::High => "high",
        EffortLevel::Max => "max",
    }
}

pub fn effort_from_db(s: &str) -> Option<EffortLevel> {
    match s {
        "low" => Some(EffortLevel::Low),
        "medium" => Some(EffortLevel::Medium),
        "high" => Some(EffortLevel::High),
        "max" => Some(EffortLevel::Max),
        _ => None,
    }
}

pub fn worktree_mode_to_db(mode: WorktreeMode) -> &'static str {
    match mode {
        WorktreeMode::WorkspaceRoot => "workspace_root",
        WorktreeMode::Worktree => "worktree",
    }
}

pub fn worktree_mode_from_db(s: &str) -> WorktreeMode {
    match s {
        "worktree" => WorktreeMode::Worktree,
        _ => WorktreeMode::WorkspaceRoot,
    }
}

pub fn sandbox_status_from_db(s: &str) -> SandboxStatus {
    match s {
        "online" => SandboxStatus::Online,
        "revoked" => SandboxStatus::Revoked,
        _ => SandboxStatus::Offline,
    }
}

pub fn brain_indexing_status_to_db(state: IndexJobState) -> &'static str {
    match state {
        IndexJobState::Idle => "idle",
        IndexJobState::Queued => "queued",
        IndexJobState::Running => "indexing",
        IndexJobState::Completed => "ready",
        IndexJobState::Failed => "error",
    }
}

pub fn brain_indexing_status_from_db(s: &str) -> IndexJobState {
    match s {
        "queued" => IndexJobState::Queued,
        "indexing" | "running" => IndexJobState::Running,
        "ready" | "completed" => IndexJobState::Completed,
        "error" | "failed" => IndexJobState::Failed,
        _ => IndexJobState::Idle,
    }
}

pub fn index_job_state_to_db(state: IndexJobState) -> &'static str {
    match state {
        IndexJobState::Idle | IndexJobState::Queued => "queued",
        IndexJobState::Running => "running",
        IndexJobState::Completed => "completed",
        IndexJobState::Failed => "failed",
    }
}

pub fn index_job_state_from_db(s: &str) -> IndexJobState {
    match s {
        "queued" => IndexJobState::Queued,
        "running" => IndexJobState::Running,
        "completed" => IndexJobState::Completed,
        "failed" | "cancelled" => IndexJobState::Failed,
        _ => IndexJobState::Idle,
    }
}

pub fn index_mode_to_db(mode: IndexMode) -> &'static str {
    match mode {
        IndexMode::Incremental => "incremental",
        IndexMode::Full => "full",
    }
}

pub fn index_mode_from_db(s: &str) -> IndexMode {
    match s {
        "full" => IndexMode::Full,
        _ => IndexMode::Incremental,
    }
}

pub fn doc_kind_from_db(s: &str) -> BrainDocumentKind {
    match s {
        "notes" => BrainDocumentKind::Notes,
        "skill" => BrainDocumentKind::Skill,
        "memory" => BrainDocumentKind::Memory,
        _ => BrainDocumentKind::Doc,
    }
}

pub fn doc_status_to_db(status: BrainDocumentStatus) -> &'static str {
    match status {
        BrainDocumentStatus::Active => "active",
        BrainDocumentStatus::Draft => "pending_curation",
        BrainDocumentStatus::Archived => "archived",
    }
}

pub fn doc_status_from_db(s: &str) -> BrainDocumentStatus {
    match s {
        "pending_curation" | "draft" => BrainDocumentStatus::Draft,
        "archived" | "superseded" => BrainDocumentStatus::Archived,
        _ => BrainDocumentStatus::Active,
    }
}

pub fn flag_status_to_db(status: BrainGraphFlagStatus) -> &'static str {
    match status {
        BrainGraphFlagStatus::Pending => "pending",
        BrainGraphFlagStatus::Verified => "verified",
        BrainGraphFlagStatus::Applied => "applied",
        BrainGraphFlagStatus::Rejected => "rejected",
    }
}

pub fn flag_status_from_db(s: &str) -> BrainGraphFlagStatus {
    match s {
        "verified" => BrainGraphFlagStatus::Verified,
        "applied" => BrainGraphFlagStatus::Applied,
        "rejected" => BrainGraphFlagStatus::Rejected,
        _ => BrainGraphFlagStatus::Pending,
    }
}

// ---------------------------------------------------------------------------
// Row Mappers
// ---------------------------------------------------------------------------

pub fn project_from_row(row: &PgRow) -> sqlx::Result<Project> {
    let description: String = row.try_get("description")?;
    let default_branch: String = row.try_get("default_branch")?;
    Ok(Project {
        id: row.try_get("id")?,
        owner_id: row.try_get("owner_user_id")?,
        slug: row.try_get("slug")?,
        name: row.try_get("name")?,
        description: (!description.is_empty()).then_some(description),
        repo_url: row.try_get("repo_url")?,
        default_branch: (!default_branch.is_empty()).then_some(default_branch),
        brain_id: row.try_get("brain_id")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub fn enrollment_token_from_row(row: &PgRow) -> sqlx::Result<EnrollmentToken> {
    Ok(EnrollmentToken {
        id: row.try_get("id")?,
        owner_id: row.try_get("owner_user_id")?,
        project_id: row.try_get("project_id")?,
        label: row.try_get("name")?,
        token_prefix: row.try_get("token_prefix")?,
        reusable: row.try_get("reusable")?,
        use_count: row.try_get("use_count")?,
        max_uses: row.try_get("max_uses")?,
        expires_at: row.try_get("expires_at")?,
        revoked_at: row.try_get("revoked_at")?,
        created_at: row.try_get("created_at")?,
    })
}

pub fn sandbox_from_row(row: &PgRow) -> sqlx::Result<Sandbox> {
    let status_str: String = row.try_get("status")?;
    let git_remote: Option<String> = row.try_get("git_remote")?;
    let git_branch: Option<String> = row.try_get("git_branch")?;
    let git_head_sha: Option<String> = row.try_get("git_head_sha")?;
    let metadata: serde_json::Value = row.try_get("metadata")?;

    let git = if git_remote.is_some() || git_branch.is_some() || git_head_sha.is_some() {
        let dirty = metadata
            .get("git_dirty")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let repo_root = metadata
            .get("git_repo_root")
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned);
        Some(GitMetadata {
            is_git_repo: true,
            repo_root,
            remote_url: git_remote,
            branch: git_branch,
            head_sha: git_head_sha,
            dirty,
        })
    } else {
        None
    };

    let harnesses_val: serde_json::Value = row.try_get("harnesses")?;
    let harnesses: Vec<HarnessInfo> = serde_json::from_value(harnesses_val).unwrap_or_default();

    let slots_val: serde_json::Value = row.try_get("secret_slots")?;
    let secret_slots: Vec<SecretAccountSlot> =
        serde_json::from_value(slots_val).unwrap_or_default();

    let gortex_val: serde_json::Value = row.try_get("gortex_status")?;
    let gortex: Option<GortexStatus> = if gortex_val.as_object().is_some_and(|m| !m.is_empty()) {
        serde_json::from_value(gortex_val).ok()
    } else {
        None
    };

    let mcp_val: serde_json::Value = row.try_get("mcp_status")?;
    let mcp_bridge_url = mcp_val
        .get("bridge_url")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);

    Ok(Sandbox {
        id: row.try_get("id")?,
        owner_id: row.try_get("owner_user_id")?,
        project_id: row.try_get("project_id")?,
        name: row.try_get("name")?,
        hostname: row.try_get("hostname")?,
        status: sandbox_status_from_db(&status_str),
        agent_version: row.try_get("agent_version")?,
        workspace_path: row.try_get("workspace_path")?,
        git,
        harnesses,
        secret_slots,
        gortex,
        mcp_bridge_url,
        last_seen_at: row.try_get("last_seen_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub fn setup_profile_from_row(row: &PgRow) -> sqlx::Result<AgentSetupProfile> {
    let mcp_val: serde_json::Value = row.try_get("mcp_servers")?;
    let mcp_servers: Vec<McpServerConfig> = serde_json::from_value(mcp_val).unwrap_or_default();

    let instructions_raw: String = row.try_get("instructions")?;
    let instructions: Vec<InstructionBlock> = if instructions_raw.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&instructions_raw).unwrap_or_else(|_| {
            vec![InstructionBlock {
                id: "default".to_owned(),
                title: "Project Instructions".to_owned(),
                target: "all".to_owned(),
                content: instructions_raw,
                enabled: true,
            }]
        })
    };

    let skills_val: serde_json::Value = row.try_get("skills")?;
    let skills: Vec<SkillBundle> = serde_json::from_value(skills_val).unwrap_or_default();

    let presets_val: serde_json::Value = row.try_get("presets")?;
    let harness_presets: Vec<HarnessPreset> = presets_val
        .get("harness_presets")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let auto_wire_brain_mcp = presets_val
        .get("auto_wire_brain_mcp")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let auto_wire_gortex_mcp = presets_val
        .get("auto_wire_gortex_mcp")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let revision: i64 = row.try_get("revision")?;
    let project_id: Option<Uuid> = row.try_get("project_id")?;

    Ok(AgentSetupProfile {
        id: row.try_get("id")?,
        project_id: project_id.unwrap_or_else(Uuid::nil),
        sandbox_id: row.try_get("sandbox_id")?,
        version: revision.max(0) as u64,
        mcp_servers,
        instructions,
        skills,
        default_harness: row.try_get("default_harness")?,
        harness_presets,
        auto_wire_brain_mcp,
        auto_wire_gortex_mcp,
        updated_at: row.try_get("updated_at")?,
    })
}

pub fn thread_from_row(row: &PgRow) -> sqlx::Result<Thread> {
    let status_str: String = row.try_get("status")?;
    let perm_str: String = row.try_get("permission_mode")?;
    let effort_opt: Option<String> = row.try_get("effort")?;
    let wt_mode_str: String = row.try_get("worktree_mode")?;

    Ok(Thread {
        id: row.try_get("id")?,
        project_id: row.try_get("project_id")?,
        sandbox_id: row.try_get("sandbox_id")?,
        owner_id: row.try_get("owner_user_id")?,
        title: row.try_get("title")?,
        harness_id: row.try_get("harness")?,
        model: row.try_get("model")?,
        effort: effort_opt.as_deref().and_then(effort_from_db),
        permission_mode: permission_mode_from_db(&perm_str),
        osbx_account_slot: row.try_get("account_slot")?,
        worktree_mode: worktree_mode_from_db(&wt_mode_str),
        worktree_path: row.try_get("worktree_path")?,
        branch: row.try_get("worktree_branch")?,
        base_ref: row.try_get("base_ref")?,
        native_session_id: row.try_get("native_session_id")?,
        status: thread_status_from_db(&status_str),
        brain_notes_doc_id: row.try_get("notes_document_id")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub fn turn_from_row(row: &PgRow) -> sqlx::Result<Turn> {
    let status_str: String = row.try_get("status")?;
    let perm_str: String = row.try_get("permission_mode")?;
    let effort_opt: Option<String> = row.try_get("effort")?;

    let input_tokens: i64 = row.try_get("input_tokens")?;
    let output_tokens: i64 = row.try_get("output_tokens")?;
    let cache_read_tokens: i64 = row.try_get("cache_read_tokens")?;
    let cache_write_tokens: i64 = row.try_get("cache_write_tokens")?;
    let cost_usd: Option<f64> = row.try_get("cost_usd")?;

    let usage = if input_tokens > 0
        || output_tokens > 0
        || cache_read_tokens > 0
        || cache_write_tokens > 0
        || cost_usd.is_some()
    {
        Some(TurnUsage {
            input_tokens: input_tokens.max(0) as u64,
            output_tokens: output_tokens.max(0) as u64,
            cache_read_tokens: cache_read_tokens.max(0) as u64,
            cache_creation_tokens: cache_write_tokens.max(0) as u64,
            cost_usd,
            duration_ms: None,
        })
    } else {
        None
    };

    Ok(Turn {
        id: row.try_get("id")?,
        thread_id: row.try_get("thread_id")?,
        turn_number: row.try_get("turn_number")?,
        prompt: row.try_get("prompt")?,
        harness_id: row.try_get("harness")?,
        model: row.try_get("model")?,
        effort: effort_opt.as_deref().and_then(effort_from_db),
        permission_mode: permission_mode_from_db(&perm_str),
        osbx_account_slot: row.try_get("account_slot")?,
        status: turn_status_from_db(&status_str),
        usage,
        error: row.try_get("error_message")?,
        started_at: row.try_get("started_at")?,
        completed_at: row.try_get("completed_at")?,
        created_at: row.try_get("created_at")?,
    })
}

pub fn turn_event_from_row(row: &PgRow) -> sqlx::Result<TurnEventRecord> {
    let raw_id: i64 = row.try_get("id")?;
    let payload_val: serde_json::Value = row.try_get("payload")?;
    let payload: TurnEvent =
        serde_json::from_value(payload_val).unwrap_or_else(|e| TurnEvent::TurnError {
            code: "decode_error".to_owned(),
            message: format!("failed to decode stored turn event: {e}"),
            recoverable: true,
        });

    Ok(TurnEventRecord {
        id: Uuid::from_u128(raw_id.max(0) as u128),
        thread_id: row.try_get("thread_id")?,
        turn_id: row.try_get("turn_id")?,
        seq: row.try_get("seq")?,
        event_type: row.try_get("event_type")?,
        payload,
        created_at: row.try_get("created_at")?,
    })
}

pub fn brain_project_from_row(row: &PgRow) -> sqlx::Result<BrainProjectBinding> {
    Ok(BrainProjectBinding {
        brain_id: row.try_get("brain_id")?,
        project_id: row.try_get("project_id")?,
        repo_slug: row.try_get("repo_slug")?,
        git_url: row.try_get("git_url")?,
        last_indexed_sha: row.try_get("last_indexed_sha")?,
        last_indexed_at: row.try_get("last_indexed_at")?,
    })
}

pub fn brain_from_row(row: &PgRow, projects: Vec<BrainProjectBinding>) -> sqlx::Result<Brain> {
    let description: String = row.try_get("description")?;
    let llm_val: serde_json::Value = row.try_get("llm_provider_config")?;
    let llm_config: Option<BrainLlmConfig> = if llm_val.as_object().is_some_and(|m| !m.is_empty()) {
        serde_json::from_value(llm_val).ok()
    } else {
        None
    };
    let indexing_status_str: String = row.try_get("indexing_status")?;

    Ok(Brain {
        id: row.try_get("id")?,
        owner_id: row.try_get("owner_user_id")?,
        name: row.try_get("name")?,
        description: (!description.is_empty()).then_some(description),
        graph_key: row.try_get("graph_key")?,
        llm_config,
        indexing_status: brain_indexing_status_from_db(&indexing_status_str),
        projects,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub fn brain_document_from_row(row: &PgRow) -> sqlx::Result<BrainDocument> {
    let kind_str: String = row.try_get("kind")?;
    let status_str: String = row.try_get("status")?;
    Ok(BrainDocument {
        id: row.try_get("id")?,
        brain_id: row.try_get("brain_id")?,
        project_id: row.try_get("project_id")?,
        thread_id: row.try_get("thread_id")?,
        kind: doc_kind_from_db(&kind_str),
        title: row.try_get("title")?,
        content: row.try_get("content")?,
        metadata: row.try_get("metadata")?,
        status: doc_status_from_db(&status_str),
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub fn brain_document_summary_from_row(row: &PgRow) -> sqlx::Result<BrainDocumentSummary> {
    let kind_str: String = row.try_get("kind")?;
    Ok(BrainDocumentSummary {
        id: row.try_get("id")?,
        kind: doc_kind_from_db(&kind_str),
        title: row.try_get("title")?,
        project_id: row.try_get("project_id")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub fn brain_graph_flag_from_row(row: &PgRow) -> sqlx::Result<BrainGraphFlag> {
    let target_kind: String = row.try_get("target_kind")?;
    let target_id: Option<String> = row.try_get("target_id")?;
    let status_str: String = row.try_get("status")?;
    let evidence_raw: Option<String> = row.try_get("evidence")?;

    let (node_id, edge_id) = match target_kind.as_str() {
        "edge" | "missing_edge" => (None, target_id),
        _ => (target_id, None),
    };

    let evidence = evidence_raw
        .map(|raw| {
            serde_json::from_str::<Vec<String>>(&raw).unwrap_or_else(|_| {
                raw.lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect()
            })
        })
        .unwrap_or_default();

    Ok(BrainGraphFlag {
        id: row.try_get("id")?,
        brain_id: row.try_get("brain_id")?,
        node_id,
        edge_id,
        reason: row.try_get("issue")?,
        suggested_fix: row.try_get("suggested_fix")?,
        evidence,
        status: flag_status_from_db(&status_str),
        created_at: row.try_get("created_at")?,
        resolved_at: row.try_get("resolved_at")?,
    })
}

pub fn index_job_from_row(row: &PgRow) -> sqlx::Result<IndexJobStatus> {
    let status_str: String = row.try_get("status")?;
    let mode_str: String = row.try_get("mode")?;
    let files_processed: i32 = row.try_get("files_processed")?;
    let nodes_upserted: i32 = row.try_get("nodes_upserted")?;
    let edges_upserted: i32 = row.try_get("edges_upserted")?;

    Ok(IndexJobStatus {
        job_id: Some(row.try_get("id")?),
        brain_id: row.try_get("brain_id")?,
        project_id: row.try_get("project_id")?,
        state: index_job_state_from_db(&status_str),
        mode: index_mode_from_db(&mode_str),
        files_scanned: files_processed.max(0) as u32,
        files_total: files_processed.max(0) as u32,
        nodes_upserted: nodes_upserted.max(0) as u32,
        edges_upserted: edges_upserted.max(0) as u32,
        used_gortex: row.try_get("used_gortex")?,
        message: row.try_get("progress_message")?,
        error: row.try_get("error_message")?,
        started_at: row.try_get("started_at")?,
        finished_at: row.try_get("completed_at")?,
    })
}

// ---------------------------------------------------------------------------
// High-Level Fetch Helpers
// ---------------------------------------------------------------------------

pub async fn fetch_project(pool: &PgPool, id: Uuid) -> AppResult<Project> {
    let row = sqlx::query(
        r#"
        SELECT p.id, p.owner_user_id, p.slug, p.name, p.description, p.repo_url,
               p.default_branch, bp.brain_id, p.created_at, p.updated_at
        FROM projects p
        LEFT JOIN brain_projects bp ON bp.project_id = p.id
        WHERE p.id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::not_found(format!("project {id} not found")))?;

    Ok(project_from_row(&row)?)
}

pub async fn fetch_sandbox(pool: &PgPool, id: Uuid) -> AppResult<Sandbox> {
    let row = sqlx::query(
        r#"
        SELECT id, owner_user_id, project_id, name, hostname, status, workspace_path,
               git_remote, git_branch, git_head_sha, agent_version, harnesses,
               secret_slots, gortex_status, mcp_status, metadata, last_seen_at,
               created_at, updated_at
        FROM sandboxes
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::not_found(format!("sandbox {id} not found")))?;

    Ok(sandbox_from_row(&row)?)
}

pub async fn fetch_thread(pool: &PgPool, id: Uuid) -> AppResult<Thread> {
    let row = sqlx::query(
        r#"
        SELECT id, owner_user_id, project_id, sandbox_id, title, status, harness,
               model, effort, permission_mode, account_slot, worktree_mode,
               worktree_path, worktree_branch, base_ref, native_session_id,
               notes_document_id, created_at, updated_at
        FROM threads
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::not_found(format!("thread {id} not found")))?;

    Ok(thread_from_row(&row)?)
}

pub async fn fetch_brain(pool: &PgPool, id: Uuid) -> AppResult<Brain> {
    let row = sqlx::query(
        r#"
        SELECT id, owner_user_id, name, description, graph_key, llm_provider_config,
               indexing_status, created_at, updated_at
        FROM brains
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::not_found(format!("brain {id} not found")))?;

    let proj_rows = sqlx::query(
        r#"
        SELECT brain_id, project_id, repo_slug, git_url, last_indexed_sha, last_indexed_at
        FROM brain_projects
        WHERE brain_id = $1
        ORDER BY repo_slug ASC
        "#,
    )
    .bind(id)
    .fetch_all(pool)
    .await?;

    let projects = proj_rows
        .iter()
        .map(brain_project_from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;

    Ok(brain_from_row(&row, projects)?)
}

pub async fn fetch_project_setup_profile(
    pool: &PgPool,
    project_id: Uuid,
    sandbox_id: Option<Uuid>,
) -> AppResult<AgentSetupProfile> {
    let row = if let Some(sid) = sandbox_id {
        sqlx::query(
            r#"
            SELECT id, project_id, sandbox_id, mcp_servers, instructions, skills,
                   default_harness, presets, revision, updated_at
            FROM agent_setup_profiles
            WHERE sandbox_id = $1
            "#,
        )
        .bind(sid)
        .fetch_optional(pool)
        .await?
    } else {
        None
    };

    let row = match row {
        Some(r) => Some(r),
        None => {
            sqlx::query(
                r#"
                SELECT id, project_id, sandbox_id, mcp_servers, instructions, skills,
                       default_harness, presets, revision, updated_at
                FROM agent_setup_profiles
                WHERE project_id = $1 AND sandbox_id IS NULL
                "#,
            )
            .bind(project_id)
            .fetch_optional(pool)
            .await?
        }
    };

    match row {
        Some(r) => Ok(setup_profile_from_row(&r)?),
        None => Ok(AgentSetupProfile {
            id: Uuid::nil(),
            project_id,
            sandbox_id,
            version: 0,
            mcp_servers: Vec::new(),
            instructions: Vec::new(),
            skills: Vec::new(),
            default_harness: Some("claude".to_owned()),
            harness_presets: Vec::new(),
            auto_wire_brain_mcp: true,
            auto_wire_gortex_mcp: true,
            updated_at: DateTime::<Utc>::from_timestamp(0, 0).unwrap_or_else(Utc::now),
        }),
    }
}
