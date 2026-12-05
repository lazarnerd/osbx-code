//! Background repository graph indexer for Project Brains.
//!
//! Fetches tracked files via a connected sandbox agent (`ListTree` + `ReadFile`) or
//! falls back to a shallow `git clone` when `git_url` is configured, optionally enriches
//! the prompt with verified structural code-graph data from in-sandbox Gortex via
//! `GortexHttpProxy`, synthesizes architectural nodes/edges using the Brain's LLM (or a
//! deterministic manifest/file heuristic when no LLM is configured), upserts into FalkorDB,
//! embeds nodes into `brain_node_embeddings`, caches source snapshots in `brain_repo_files`,
//! and broadcasts `IndexJobUpdated` progress events.

use std::collections::BTreeMap;
use std::path::Path;

use chrono::Utc;
use serde::Deserialize;
use serde_json::Map;
use sqlx::Row;
use uuid::Uuid;

use osbx_code_proto::{
    BRAIN_EDGE_TYPES, BRAIN_NODE_LABELS, BrainGraphEdge, BrainGraphNode, BrainLlmConfig,
    BrowserEvent, IndexJobState, IndexJobStatus, IndexMode, TreeEntryKind,
};

use crate::brain::embedder::format_pgvector;
use crate::brain::llm::extract_json_from_llm;
use crate::db::{
    brain_indexing_status_to_db, fetch_brain, index_job_state_to_db, index_mode_to_db,
};
use crate::error::AppResult;
use crate::state::AppState;

const MAX_FILES_TO_CACHE: usize = 120;
const MAX_FILE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
struct CollectedFile {
    path: String,
    content: String,
    language: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct LlmGraphExtraction {
    #[serde(default)]
    nodes: Vec<LlmNodeSpec>,
    #[serde(default)]
    edges: Vec<LlmEdgeSpec>,
}

#[derive(Debug, Deserialize)]
struct LlmNodeSpec {
    id: String,
    #[serde(default = "default_concept_label")]
    label: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    evidence: Vec<String>,
    #[serde(default)]
    confidence: Option<f32>,
}

#[derive(Debug, Deserialize)]
struct LlmEdgeSpec {
    #[serde(default)]
    id: Option<String>,
    #[serde(default = "default_relates_to")]
    edge_type: String,
    source: String,
    target: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    evidence: Vec<String>,
    #[serde(default)]
    confidence: Option<f32>,
}

fn default_concept_label() -> String {
    "Concept".to_owned()
}

fn default_relates_to() -> String {
    "RELATES_TO".to_owned()
}

/// Enqueue a new `brain_index_jobs` row and spawn the background indexing task.
pub async fn enqueue_index_job(
    state: AppState,
    brain_id: Uuid,
    project_id: Option<Uuid>,
    mode: IndexMode,
) -> AppResult<IndexJobStatus> {
    let brain = fetch_brain(&state.db, brain_id).await?;
    let target_project_id = project_id.or_else(|| brain.projects.first().map(|p| p.project_id));
    let sandbox_id =
        target_project_id.and_then(|pid| state.agent_hub.find_online_sandbox_for_project(pid));

    let job_id = Uuid::new_v4();
    let mode_db = index_mode_to_db(mode);

    sqlx::query(
        r#"
        INSERT INTO brain_index_jobs (id, brain_id, project_id, sandbox_id, mode, status, progress_message)
        VALUES ($1, $2, $3, $4, $5, 'queued', 'Indexing job queued')
        "#,
    )
    .bind(job_id)
    .bind(brain_id)
    .bind(target_project_id)
    .bind(sandbox_id)
    .bind(mode_db)
    .execute(&state.db)
    .await?;

    let _ = sqlx::query("UPDATE brains SET indexing_status = $2 WHERE id = $1")
        .bind(brain_id)
        .bind(brain_indexing_status_to_db(IndexJobState::Queued))
        .execute(&state.db)
        .await;

    let initial_status = IndexJobStatus {
        job_id: Some(job_id),
        brain_id,
        project_id: target_project_id,
        state: IndexJobState::Queued,
        mode,
        files_scanned: 0,
        files_total: 0,
        nodes_upserted: 0,
        edges_upserted: 0,
        used_gortex: false,
        message: Some("Indexing job queued".to_owned()),
        error: None,
        started_at: None,
        finished_at: None,
    };

    state.browser_hub.publish(BrowserEvent::IndexJobUpdated {
        status: initial_status.clone(),
    });

    tokio::spawn(async move {
        if let Err(err) = run_index_job(state.clone(), job_id, brain_id, project_id, mode).await {
            tracing::error!(%brain_id, %job_id, error = %err, "brain index job failed");
            let now = Utc::now();
            let err_msg = err.to_string();
            let _ = sqlx::query(
                r#"
                UPDATE brain_index_jobs
                SET status = 'failed', error_message = $2, progress_message = 'Indexing failed', completed_at = $3
                WHERE id = $1
                "#,
            )
            .bind(job_id)
            .bind(&err_msg)
            .bind(now)
            .execute(&state.db)
            .await;

            let _ = sqlx::query("UPDATE brains SET indexing_status = 'error' WHERE id = $1")
                .bind(brain_id)
                .execute(&state.db)
                .await;

            state.browser_hub.publish(BrowserEvent::IndexJobUpdated {
                status: IndexJobStatus {
                    job_id: Some(job_id),
                    brain_id,
                    project_id: target_project_id,
                    state: IndexJobState::Failed,
                    mode,
                    files_scanned: 0,
                    files_total: 0,
                    nodes_upserted: 0,
                    edges_upserted: 0,
                    used_gortex: false,
                    message: Some("Indexing failed".to_owned()),
                    error: Some(err_msg),
                    started_at: None,
                    finished_at: Some(now),
                },
            });
        }
    });

    Ok(initial_status)
}

async fn run_index_job(
    state: AppState,
    job_id: Uuid,
    brain_id: Uuid,
    only_project_id: Option<Uuid>,
    mode: IndexMode,
) -> anyhow::Result<()> {
    let started_at = Utc::now();
    let brain = fetch_brain(&state.db, brain_id)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    sqlx::query(
        "UPDATE brain_index_jobs SET status = 'running', started_at = $2, progress_message = 'Starting repository scan' WHERE id = $1",
    )
    .bind(job_id)
    .bind(started_at)
    .execute(&state.db)
    .await?;

    sqlx::query("UPDATE brains SET indexing_status = 'indexing' WHERE id = $1")
        .bind(brain_id)
        .execute(&state.db)
        .await?;

    let targets: Vec<_> = brain
        .projects
        .iter()
        .filter(|bp| only_project_id.is_none_or(|pid| bp.project_id == pid))
        .cloned()
        .collect();

    let mut total_files = 0u32;
    let mut total_nodes = 0u32;
    let mut total_edges = 0u32;
    let mut used_gortex_any = false;
    let mut latest_sha: Option<String> = None;

    for binding in &targets {
        let sandbox_id = state
            .agent_hub
            .find_online_sandbox_for_project(binding.project_id);

        let (files, commit_sha) = if let Some(sid) = sandbox_id {
            let cwd = state
                .agent_hub
                .get_workspace_path(sid)
                .unwrap_or_else(|| "/workspace".to_owned());
            collect_files_from_sandbox(&state, sid, &cwd).await?
        } else if let Some(git_url) = binding.git_url.as_deref().filter(|s| !s.trim().is_empty()) {
            collect_files_from_git_url(git_url).await?
        } else {
            tracing::info!(
                %brain_id,
                repo = %binding.repo_slug,
                "no online sandbox or git_url for repo; skipping file scan"
            );
            (Vec::new(), None)
        };

        let effective_sha = commit_sha
            .clone()
            .unwrap_or_else(|| "working-tree".to_owned());
        latest_sha = Some(effective_sha.clone());

        // Cache indexed source files in Postgres `brain_repo_files`.
        for f in &files {
            let _ = sqlx::query(
                r#"
                INSERT INTO brain_repo_files (brain_id, project_id, repo_slug, commit_sha, path, language, size_bytes, content_text)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                ON CONFLICT (brain_id, repo_slug, path)
                DO UPDATE SET
                    project_id = EXCLUDED.project_id,
                    commit_sha = EXCLUDED.commit_sha,
                    language = EXCLUDED.language,
                    size_bytes = EXCLUDED.size_bytes,
                    content_text = EXCLUDED.content_text,
                    indexed_at = now()
                "#,
            )
            .bind(brain_id)
            .bind(binding.project_id)
            .bind(&binding.repo_slug)
            .bind(&effective_sha)
            .bind(&f.path)
            .bind(f.language.as_deref())
            .bind(f.content.len() as i32)
            .bind(&f.content)
            .execute(&state.db)
            .await;
        }
        total_files += files.len() as u32;

        // Optional 3-way Gortex enrichment: query in-sandbox Gortex structural code graph when available.
        let gortex_digest = if let Some(sid) = sandbox_id {
            fetch_gortex_structural_digest(&state, sid).await
        } else {
            None
        };
        if gortex_digest.is_some() {
            used_gortex_any = true;
        }

        // Synthesize graph nodes & edges via configured LLM, or deterministic manifest heuristic fallback.
        let (nodes, edges) = synthesize_repo_graph(
            &state,
            brain.llm_config.as_ref(),
            &binding.repo_slug,
            &effective_sha,
            &files,
            gortex_digest.as_deref(),
        )
        .await;

        // Upsert nodes into FalkorDB & embed into Postgres `brain_node_embeddings`.
        for node in &nodes {
            if let Err(err) = state.falkor.upsert_node(&brain.graph_key, node).await {
                tracing::warn!(%brain_id, node_id = %node.id, error = %err, "FalkorDB node upsert skipped");
            }
            upsert_node_embedding(&state, brain_id, node).await;
            total_nodes += 1;
        }

        // Upsert edges into FalkorDB.
        for edge in &edges {
            if let Err(err) = state.falkor.upsert_edge(&brain.graph_key, edge).await {
                tracing::warn!(%brain_id, edge_id = %edge.id, error = %err, "FalkorDB edge upsert skipped");
            }
            total_edges += 1;
        }

        let _ = sqlx::query(
            r#"
            UPDATE brain_projects
            SET last_indexed_sha = $3, last_indexed_at = now()
            WHERE brain_id = $1 AND project_id = $2
            "#,
        )
        .bind(brain_id)
        .bind(binding.project_id)
        .bind(&effective_sha)
        .execute(&state.db)
        .await;

        publish_progress(
            &state,
            job_id,
            brain_id,
            Some(binding.project_id),
            IndexJobState::Running,
            mode,
            total_files,
            total_nodes,
            total_edges,
            used_gortex_any,
            Some(format!("Indexed repo '{}'", binding.repo_slug)),
            started_at,
            None,
        )
        .await;
    }

    let finished_at = Utc::now();
    sqlx::query(
        r#"
        UPDATE brain_index_jobs
        SET status = $2,
            to_sha = $3,
            used_gortex = $4,
            files_processed = $5,
            nodes_upserted = $6,
            edges_upserted = $7,
            progress_message = $8,
            completed_at = $9
        WHERE id = $1
        "#,
    )
    .bind(job_id)
    .bind(index_job_state_to_db(IndexJobState::Completed))
    .bind(latest_sha.as_deref())
    .bind(used_gortex_any)
    .bind(total_files as i32)
    .bind(total_nodes as i32)
    .bind(total_edges as i32)
    .bind(format!(
        "Indexed {} files, {} nodes, {} edges",
        total_files, total_nodes, total_edges
    ))
    .bind(finished_at)
    .execute(&state.db)
    .await?;

    sqlx::query("UPDATE brains SET indexing_status = 'ready', last_indexed_at = $2 WHERE id = $1")
        .bind(brain_id)
        .bind(finished_at)
        .execute(&state.db)
        .await?;

    publish_progress(
        &state,
        job_id,
        brain_id,
        only_project_id,
        IndexJobState::Completed,
        mode,
        total_files,
        total_nodes,
        total_edges,
        used_gortex_any,
        Some(format!(
            "Completed: {} files, {} nodes, {} edges",
            total_files, total_nodes, total_edges
        )),
        started_at,
        Some(finished_at),
    )
    .await;

    state
        .browser_hub
        .publish(BrowserEvent::BrainUpdated { brain_id });

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn publish_progress(
    state: &AppState,
    job_id: Uuid,
    brain_id: Uuid,
    project_id: Option<Uuid>,
    job_state: IndexJobState,
    mode: IndexMode,
    files: u32,
    nodes: u32,
    edges: u32,
    used_gortex: bool,
    message: Option<String>,
    started_at: chrono::DateTime<Utc>,
    finished_at: Option<chrono::DateTime<Utc>>,
) {
    let _ = sqlx::query(
        r#"
        UPDATE brain_index_jobs
        SET files_processed = $2, nodes_upserted = $3, edges_upserted = $4,
            used_gortex = $5, progress_message = $6
        WHERE id = $1
        "#,
    )
    .bind(job_id)
    .bind(files as i32)
    .bind(nodes as i32)
    .bind(edges as i32)
    .bind(used_gortex)
    .bind(message.as_deref())
    .execute(&state.db)
    .await;

    state.browser_hub.publish(BrowserEvent::IndexJobUpdated {
        status: IndexJobStatus {
            job_id: Some(job_id),
            brain_id,
            project_id,
            state: job_state,
            mode,
            files_scanned: files,
            files_total: files,
            nodes_upserted: nodes,
            edges_upserted: edges,
            used_gortex,
            message,
            error: None,
            started_at: Some(started_at),
            finished_at,
        },
    });
}

async fn collect_files_from_sandbox(
    state: &AppState,
    sandbox_id: Uuid,
    cwd: &str,
) -> anyhow::Result<(Vec<CollectedFile>, Option<String>)> {
    let sha = state
        .agent_hub
        .rpc_git_status(sandbox_id, cwd.to_owned())
        .await
        .ok()
        .and_then(|st| st.head_sha);

    let tree = state
        .agent_hub
        .rpc_list_tree(sandbox_id, cwd.to_owned(), None, Some(6), Some(500), false)
        .await
        .map_err(|e| anyhow::anyhow!("sandbox ListTree failed: {e}"))?;

    let mut candidate_paths: Vec<String> = tree
        .entries
        .into_iter()
        .filter(|e| e.kind == TreeEntryKind::File && is_indexable_path(&e.path))
        .map(|e| e.path)
        .collect();

    // Prioritize manifests, docs, and entrypoints before general source files.
    candidate_paths.sort_by_key(|p| (file_priority(p), p.clone()));
    candidate_paths.truncate(MAX_FILES_TO_CACHE);

    let mut collected = Vec::new();
    for path in candidate_paths {
        if let Ok(file) = state
            .agent_hub
            .rpc_read_file(
                sandbox_id,
                cwd.to_owned(),
                path.clone(),
                None,
                None,
                Some(MAX_FILE_BYTES),
            )
            .await
            && !file.is_binary
        {
            collected.push(CollectedFile {
                language: detect_language(&path),
                path,
                content: file.content,
            });
        }
    }

    Ok((collected, sha))
}

async fn collect_files_from_git_url(
    git_url: &str,
) -> anyhow::Result<(Vec<CollectedFile>, Option<String>)> {
    let temp_dir = std::env::temp_dir().join(format!("osbx-brain-clone-{}", Uuid::new_v4()));
    let clone_status = tokio::process::Command::new("git")
        .args(["clone", "--depth", "1", git_url])
        .arg(&temp_dir)
        .output()
        .await?;

    if !clone_status.status.success() {
        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
        return Err(anyhow::anyhow!(
            "git clone failed: {}",
            String::from_utf8_lossy(&clone_status.stderr)
        ));
    }

    let sha_out = tokio::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&temp_dir)
        .output()
        .await
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());

    let ls_out = tokio::process::Command::new("git")
        .args(["ls-files"])
        .current_dir(&temp_dir)
        .output()
        .await?;

    let mut paths: Vec<String> = String::from_utf8_lossy(&ls_out.stdout)
        .lines()
        .map(str::trim)
        .filter(|p| !p.is_empty() && is_indexable_path(p))
        .map(ToOwned::to_owned)
        .collect();
    paths.sort_by_key(|p| (file_priority(p), p.clone()));
    paths.truncate(MAX_FILES_TO_CACHE);

    let mut collected = Vec::new();
    for rel_path in paths {
        let full = temp_dir.join(&rel_path);
        if let Ok(bytes) = tokio::fs::read(&full).await
            && bytes.len() <= MAX_FILE_BYTES
            && let Ok(text) = String::from_utf8(bytes)
        {
            collected.push(CollectedFile {
                language: detect_language(&rel_path),
                path: rel_path,
                content: text,
            });
        }
    }

    let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    Ok((collected, sha_out))
}

/// Query in-sandbox Gortex over `GortexHttpProxy` for structural metadata.
/// Gracefully returns `None` when Gortex is absent or offline.
async fn fetch_gortex_structural_digest(state: &AppState, sandbox_id: Uuid) -> Option<String> {
    let gortex = state.agent_hub.get_gortex_status(sandbox_id)?;
    if !gortex.available || !gortex.running {
        return None;
    }

    let mut sections = Vec::new();
    for path in ["/v1/status", "/v1/overview", "/v1/symbols?limit=50"] {
        let (clean_path, query) = match path.split_once('?') {
            Some((p, q)) => (p.to_owned(), Some(q.to_owned())),
            None => (path.to_owned(), None),
        };
        if let Ok(reply) = state
            .agent_hub
            .rpc_gortex_http(
                sandbox_id,
                "GET".to_owned(),
                clean_path,
                query,
                BTreeMap::new(),
                None,
            )
            .await
            && reply.status >= 200
            && reply.status < 300
            && !reply.body.trim().is_empty()
        {
            let truncated: String = reply.body.chars().take(4000).collect();
            sections.push(format!("### Gortex {path}\n{truncated}"));
        }
    }

    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

async fn synthesize_repo_graph(
    state: &AppState,
    brain_llm: Option<&BrainLlmConfig>,
    repo_slug: &str,
    commit_sha: &str,
    files: &[CollectedFile],
    gortex_digest: Option<&str>,
) -> (Vec<BrainGraphNode>, Vec<BrainGraphEdge>) {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();

    // Always ensure a canonical `Repository` root node exists.
    let repo_node_id = format!("repo:{repo_slug}");
    nodes.push(BrainGraphNode {
        id: repo_node_id.clone(),
        label: "Repository".to_owned(),
        name: repo_slug.to_owned(),
        description: Some(format!(
            "Repository '{repo_slug}' ({} indexed files)",
            files.len()
        )),
        aliases: vec![repo_slug.to_owned()],
        repo: Some(repo_slug.to_owned()),
        evidence: Vec::new(),
        confidence: Some(1.0),
        indexed_sha: Some(commit_sha.to_owned()),
        created_by: Some("indexer".to_owned()),
        updated_at: Some(Utc::now()),
        properties: Map::new(),
    });

    // If an LLM provider is configured, prompt it to extract architectural entities and edges.
    if state.llm.resolve_config(brain_llm).is_some() && !files.is_empty() {
        let mut context = String::new();
        if let Some(gortex) = gortex_digest {
            context.push_str("## Verified Structural Digest from Gortex\n");
            context.push_str(gortex);
            context.push_str("\n\n");
        }
        context.push_str("## Repository File Samples\n");
        for f in files.iter().take(24) {
            let preview: String = f.content.chars().take(1500).collect();
            context.push_str(&format!("--- FILE: {} ---\n{}\n\n", f.path, preview));
        }

        let system_prompt = format!(
            "You are a software architecture graph indexer. Emit STRICT JSON with shape \
             {{\"nodes\": [{{\"id\": \"...\", \"label\": \"...\", \"name\": \"...\", \
             \"description\": \"...\", \"aliases\": [], \"evidence\": [\"path:line\"], \"confidence\": 0.9}}], \
             \"edges\": [{{\"edge_type\": \"...\", \"source\": \"...\", \"target\": \"...\", \
             \"description\": \"...\", \"evidence\": [\"path:line\"]}}]}}. \
             Allowed node labels: {:?}. Allowed edge types: {:?}. \
             Connect top-level services/capabilities from '{repo_node_id}' using OWNS edges.",
            BRAIN_NODE_LABELS, BRAIN_EDGE_TYPES
        );

        let user_prompt = format!(
            "Extract the architectural knowledge graph for repository '{repo_slug}' (commit {commit_sha}).\n\n{context}"
        );

        if let Ok(reply) = state
            .llm
            .complete(brain_llm, &system_prompt, &user_prompt)
            .await
            && let Some(json_val) = extract_json_from_llm(&reply)
            && let Ok(parsed) = serde_json::from_value::<LlmGraphExtraction>(json_val)
        {
            for n in parsed.nodes {
                if n.id.trim().is_empty() {
                    continue;
                }
                nodes.push(BrainGraphNode {
                    id: n.id,
                    label: n.label,
                    name: n.name,
                    description: n.description,
                    aliases: n.aliases,
                    repo: Some(repo_slug.to_owned()),
                    evidence: n.evidence,
                    confidence: Some(n.confidence.unwrap_or(0.85)),
                    indexed_sha: Some(commit_sha.to_owned()),
                    created_by: Some("llm-indexer".to_owned()),
                    updated_at: Some(Utc::now()),
                    properties: Map::new(),
                });
            }

            for e in parsed.edges {
                if e.source.trim().is_empty() || e.target.trim().is_empty() {
                    continue;
                }
                let id =
                    e.id.unwrap_or_else(|| format!("{}-{}-{}", e.source, e.edge_type, e.target));
                edges.push(BrainGraphEdge {
                    id,
                    edge_type: e.edge_type,
                    source: e.source,
                    target: e.target,
                    description: e.description,
                    repo: Some(repo_slug.to_owned()),
                    evidence: e.evidence,
                    confidence: Some(e.confidence.unwrap_or(0.85)),
                    properties: Map::new(),
                });
            }

            return (nodes, edges);
        }
    }

    // Deterministic fallback heuristic when LLM is unavailable/unconfigured:
    // create `Service` / `Capability` nodes for manifests and top-level modules.
    for f in files {
        let lower = f.path.to_ascii_lowercase();
        let (label, name) = if lower.ends_with("cargo.toml")
            || lower.ends_with("package.json")
            || lower.ends_with("docker-compose.yml")
        {
            let dir_name = Path::new(&f.path)
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(repo_slug);
            ("Service", format!("{dir_name} ({})", f.path))
        } else if lower.ends_with(".sql") {
            ("Database", f.path.clone())
        } else if lower.ends_with("design.md") || lower.ends_with("readme.md") {
            ("Concept", f.path.clone())
        } else {
            continue;
        };

        let node_id = format!("{repo_slug}:{}", f.path.replace('/', ":"));
        nodes.push(BrainGraphNode {
            id: node_id.clone(),
            label: label.to_owned(),
            name,
            description: Some(format!("Indexed manifest/module from {}", f.path)),
            aliases: vec![f.path.clone()],
            repo: Some(repo_slug.to_owned()),
            evidence: vec![format!("{}:1", f.path)],
            confidence: Some(0.8),
            indexed_sha: Some(commit_sha.to_owned()),
            created_by: Some("heuristic-indexer".to_owned()),
            updated_at: Some(Utc::now()),
            properties: Map::new(),
        });
        edges.push(BrainGraphEdge {
            id: format!("{repo_node_id}-OWNS-{node_id}"),
            edge_type: "OWNS".to_owned(),
            source: repo_node_id.clone(),
            target: node_id,
            description: Some(format!("Repository owns {}", f.path)),
            repo: Some(repo_slug.to_owned()),
            evidence: vec![format!("{}:1", f.path)],
            confidence: Some(0.9),
            properties: Map::new(),
        });
    }

    (nodes, edges)
}

pub async fn upsert_node_embedding(state: &AppState, brain_id: Uuid, node: &BrainGraphNode) {
    let embed_text = format!(
        "{} ({}) {} {}",
        node.name,
        node.label,
        node.aliases.join(" "),
        node.description.as_deref().unwrap_or("")
    );
    let vec_str = state
        .embedder
        .embed_one(&embed_text)
        .await
        .ok()
        .map(|v| format_pgvector(&v));
    let evidence_joined = if node.evidence.is_empty() {
        None
    } else {
        Some(node.evidence.join("\n"))
    };

    let _ = sqlx::query(
        r#"
        INSERT INTO brain_node_embeddings
            (brain_id, node_id, node_type, repo_slug, name, description, aliases, evidence, confidence, indexed_sha, embedding)
        VALUES
            ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::vector)
        ON CONFLICT (brain_id, node_id)
        DO UPDATE SET
            node_type = EXCLUDED.node_type,
            repo_slug = EXCLUDED.repo_slug,
            name = EXCLUDED.name,
            description = EXCLUDED.description,
            aliases = EXCLUDED.aliases,
            evidence = EXCLUDED.evidence,
            confidence = EXCLUDED.confidence,
            indexed_sha = EXCLUDED.indexed_sha,
            embedding = COALESCE(EXCLUDED.embedding, brain_node_embeddings.embedding),
            updated_at = now()
        "#,
    )
    .bind(brain_id)
    .bind(&node.id)
    .bind(&node.label)
    .bind(node.repo.as_deref())
    .bind(&node.name)
    .bind(node.description.as_deref().unwrap_or(""))
    .bind(&node.aliases)
    .bind(evidence_joined.as_deref())
    .bind(node.confidence.unwrap_or(1.0) as f64)
    .bind(node.indexed_sha.as_deref())
    .bind(vec_str.as_deref())
    .execute(&state.db)
    .await;
}

/// Helper to load recent index jobs for a Brain.
pub async fn list_index_jobs(state: &AppState, brain_id: Uuid) -> AppResult<Vec<IndexJobStatus>> {
    let rows = sqlx::query(
        r#"
        SELECT id, brain_id, project_id, mode, status, used_gortex,
               files_processed, nodes_upserted, edges_upserted,
               progress_message, error_message, started_at, completed_at
        FROM brain_index_jobs
        WHERE brain_id = $1
        ORDER BY created_at DESC
        LIMIT 50
        "#,
    )
    .bind(brain_id)
    .fetch_all(&state.db)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let _id: Uuid = row.try_get("id")?;
        out.push(crate::db::index_job_from_row(row)?);
    }
    Ok(out)
}

fn is_indexable_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    for skip in [
        "target/",
        "node_modules/",
        ".git/",
        "dist/",
        "build/",
        "Cargo.lock",
        "package-lock.json",
        "bun.lock",
    ] {
        if lower.contains(&skip.to_ascii_lowercase()) {
            return false;
        }
    }
    matches!(
        Path::new(path).extension().and_then(|e| e.to_str()),
        Some(
            "rs" | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "py"
                | "go"
                | "sql"
                | "toml"
                | "yaml"
                | "yml"
                | "json"
                | "md"
                | "sh"
                | "dockerfile"
        )
    ) || lower.ends_with("dockerfile")
}

fn file_priority(path: &str) -> u8 {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with("readme.md") || lower.ends_with("design.md") {
        0
    } else if lower.ends_with("cargo.toml")
        || lower.ends_with("package.json")
        || lower.ends_with("docker-compose.yml")
        || lower.ends_with("osbx-compose.yml")
    {
        1
    } else if lower.ends_with(".sql") || lower.contains("main.rs") || lower.contains("lib.rs") {
        2
    } else {
        3
    }
}

fn detect_language(path: &str) -> Option<String> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    let lang = match ext.as_str() {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" => "javascript",
        "py" => "python",
        "go" => "go",
        "sql" => "sql",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "json" => "json",
        "md" => "markdown",
        "sh" => "shell",
        _ => return None,
    };
    Some(lang.to_owned())
}
