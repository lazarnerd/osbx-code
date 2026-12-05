//! Async Session Distiller, Memory Curator (`remember`), and Graph Flag Verifier (`correct_graph`).

use chrono::Utc;
use sqlx::Row;
use uuid::Uuid;

use osbx_code_proto::{BrainDocumentKind, BrainGraphFlagStatus, BrowserEvent, TurnEvent};

use crate::brain::embedder::format_pgvector;
use crate::db::{fetch_brain, flag_status_to_db};
use crate::state::AppState;

/// Spawn background distillation for a completed turn, updating or creating the thread's
/// `notes` Brain document (`threads.notes_document_id`).
pub fn spawn_distill_turn(state: AppState, thread_id: Uuid, turn_id: Uuid) {
    tokio::spawn(async move {
        if let Err(err) = distill_turn_inner(&state, thread_id, turn_id).await {
            tracing::warn!(%thread_id, %turn_id, error = %err, "session distiller skipped");
        }
    });
}

async fn distill_turn_inner(
    state: &AppState,
    thread_id: Uuid,
    turn_id: Uuid,
) -> anyhow::Result<()> {
    // Resolve thread, project, bound brain, and existing notes doc.
    let row = sqlx::query(
        r#"
        SELECT t.project_id, t.title, t.notes_document_id, bp.brain_id, bp.repo_slug
        FROM threads t
        LEFT JOIN brain_projects bp ON bp.project_id = t.project_id
        WHERE t.id = $1
        "#,
    )
    .bind(thread_id)
    .fetch_optional(&state.db)
    .await?;

    let Some(row) = row else {
        return Ok(());
    };
    let Some(brain_id): Option<Uuid> = row.try_get("brain_id")? else {
        // Project is not bound to a Brain — nothing to distill.
        return Ok(());
    };
    let project_id: Uuid = row.try_get("project_id")?;
    let thread_title: String = row.try_get("title")?;
    let existing_notes_id: Option<Uuid> = row.try_get("notes_document_id")?;
    let repo_slug: Option<String> = row.try_get("repo_slug")?;

    let turn_row = sqlx::query("SELECT turn_number, prompt FROM turns WHERE id = $1")
        .bind(turn_id)
        .fetch_optional(&state.db)
        .await?;
    let Some(turn_row) = turn_row else {
        return Ok(());
    };
    let turn_number: i32 = turn_row.try_get("turn_number")?;
    let prompt: String = turn_row.try_get("prompt")?;

    // Collect streaming turn events to build transcript excerpt.
    let event_rows = sqlx::query(
        "SELECT payload FROM turn_events WHERE turn_id = $1 ORDER BY seq ASC LIMIT 500",
    )
    .bind(turn_id)
    .fetch_all(&state.db)
    .await?;

    let mut assistant_text = String::new();
    let mut tools_used = Vec::new();
    for erow in &event_rows {
        let payload_val: serde_json::Value = erow.try_get("payload")?;
        if let Ok(ev) = serde_json::from_value::<TurnEvent>(payload_val) {
            match ev {
                TurnEvent::AssistantDelta { text } => assistant_text.push_str(&text),
                TurnEvent::TurnComplete {
                    final_text: Some(ft),
                    ..
                } if assistant_text.is_empty() => {
                    assistant_text.push_str(&ft);
                }
                TurnEvent::ToolStart { name, .. } if !tools_used.contains(&name) => {
                    tools_used.push(name);
                }
                _ => {}
            }
        }
    }

    let brain = fetch_brain(&state.db, brain_id)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    // Prefer LLM distillation when configured; otherwise emit a crisp structured markdown note.
    let distilled_section = if state
        .llm
        .resolve_config(brain.llm_config.as_ref())
        .is_some()
    {
        let sys = "You are a concise engineering session distiller. Summarize the completed coding turn \
                   into markdown bullets covering: Goal, Completed Work, Key Decisions/Discoveries, and Next Action.";
        let usr = format!(
            "Thread: {thread_title}\nTurn #{turn_number}\nUser Prompt:\n{prompt}\n\n\
             Tools Used: {:?}\n\nAssistant Output:\n{}",
            tools_used,
            assistant_text.chars().take(6000).collect::<String>()
        );
        state
            .llm
            .complete(brain.llm_config.as_ref(), sys, &usr)
            .await
            .unwrap_or_else(|_| {
                deterministic_turn_summary(turn_number, &prompt, &assistant_text, &tools_used)
            })
    } else {
        deterministic_turn_summary(turn_number, &prompt, &assistant_text, &tools_used)
    };

    let doc_id = if let Some(notes_id) = existing_notes_id {
        let existing_content: String =
            sqlx::query_scalar("SELECT content FROM brain_documents WHERE id = $1")
                .bind(notes_id)
                .fetch_optional(&state.db)
                .await?
                .unwrap_or_default();

        let merged = if existing_content.is_empty() {
            distilled_section
        } else {
            format!("{existing_content}\n\n---\n\n{distilled_section}")
        };
        let embed_vec = state
            .embedder
            .embed_one(&format!("{thread_title}\n{merged}"))
            .await
            .ok()
            .map(|v| format_pgvector(&v));

        sqlx::query(
            r#"
            UPDATE brain_documents
            SET content = $2,
                embedding = COALESCE($3::vector, embedding),
                updated_at = now()
            WHERE id = $1
            "#,
        )
        .bind(notes_id)
        .bind(&merged)
        .bind(embed_vec.as_deref())
        .execute(&state.db)
        .await?;
        notes_id
    } else {
        let new_id = Uuid::new_v4();
        let title = format!("Thread Notes: {thread_title}");
        let embed_vec = state
            .embedder
            .embed_one(&format!("{title}\n{distilled_section}"))
            .await
            .ok()
            .map(|v| format_pgvector(&v));

        sqlx::query(
            r#"
            INSERT INTO brain_documents
                (id, brain_id, project_id, thread_id, repo_slug, kind, title, content, metadata, status, embedding)
            VALUES
                ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'active', $10::vector)
            "#,
        )
        .bind(new_id)
        .bind(brain_id)
        .bind(project_id)
        .bind(thread_id)
        .bind(repo_slug.as_deref())
        .bind(BrainDocumentKind::Notes.as_str())
        .bind(&title)
        .bind(&distilled_section)
        .bind(serde_json::json!({ "thread_id": thread_id, "auto_distilled": true }))
        .bind(embed_vec.as_deref())
        .execute(&state.db)
        .await?;

        sqlx::query("UPDATE threads SET notes_document_id = $2 WHERE id = $1")
            .bind(thread_id)
            .bind(new_id)
            .execute(&state.db)
            .await?;

        new_id
    };

    sqlx::query("UPDATE turns SET distilled_at = now() WHERE id = $1")
        .bind(turn_id)
        .execute(&state.db)
        .await?;

    state
        .browser_hub
        .publish(BrowserEvent::BrainUpdated { brain_id });

    tracing::debug!(%thread_id, %turn_id, %doc_id, "distilled turn into Brain notes");
    Ok(())
}

fn deterministic_turn_summary(
    turn_number: i32,
    prompt: &str,
    assistant_text: &str,
    tools_used: &[String],
) -> String {
    let prompt_snippet: String = prompt.trim().chars().take(280).collect();
    let reply_snippet: String = assistant_text.trim().chars().take(600).collect();
    let tools_line = if tools_used.is_empty() {
        "none".to_owned()
    } else {
        tools_used.join(", ")
    };

    format!(
        "### Turn #{turn_number} ({})\n- **Goal**: {prompt_snippet}\n- **Tools**: {tools_line}\n- **Outcome**: {}",
        Utc::now().format("%Y-%m-%d %H:%M UTC"),
        if reply_snippet.is_empty() {
            "(no assistant text captured)".to_owned()
        } else {
            reply_snippet
        }
    )
}

/// Spawn background memory curation for a `remember` MCP call: embeds the document,
/// links related graph nodes if discovered, and promotes status from `pending_curation` to `active`.
pub fn spawn_curate_memory(state: AppState, brain_id: Uuid, document_id: Uuid) {
    tokio::spawn(async move {
        if let Err(err) = curate_memory_inner(&state, brain_id, document_id).await {
            tracing::warn!(%brain_id, %document_id, error = %err, "memory curator error");
        }
    });
}

async fn curate_memory_inner(
    state: &AppState,
    brain_id: Uuid,
    document_id: Uuid,
) -> anyhow::Result<()> {
    let row = sqlx::query(
        "SELECT title, content, anchored_node_ids FROM brain_documents WHERE id = $1 AND brain_id = $2",
    )
    .bind(document_id)
    .bind(brain_id)
    .fetch_optional(&state.db)
    .await?;

    let Some(row) = row else {
        return Ok(());
    };
    let title: String = row.try_get("title")?;
    let content: String = row.try_get("content")?;
    let mut anchored: Vec<String> = row.try_get("anchored_node_ids")?;

    let embed_text = format!("{title}\n{content}");
    let embedding = state.embedder.embed_one(&embed_text).await?;
    let vec_str = format_pgvector(&embedding);

    // If no graph nodes were explicitly linked, link top semantic graph node match when close.
    if anchored.is_empty() {
        let matched: Vec<String> = sqlx::query_scalar(
            r#"
            SELECT node_id
            FROM brain_node_embeddings
            WHERE brain_id = $1 AND embedding IS NOT NULL
            ORDER BY embedding <=> $2::vector ASC
            LIMIT 2
            "#,
        )
        .bind(brain_id)
        .bind(&vec_str)
        .fetch_all(&state.db)
        .await
        .unwrap_or_default();
        anchored = matched;
    }

    sqlx::query(
        r#"
        UPDATE brain_documents
        SET embedding = $2::vector,
            anchored_node_ids = $3,
            status = 'active',
            updated_at = now()
        WHERE id = $1
        "#,
    )
    .bind(document_id)
    .bind(&vec_str)
    .bind(&anchored)
    .execute(&state.db)
    .await?;

    state
        .browser_hub
        .publish(BrowserEvent::BrainUpdated { brain_id });
    Ok(())
}

/// Spawn background verification for a `correct_graph` flag against cached `brain_repo_files`.
pub fn spawn_verify_flag(state: AppState, brain_id: Uuid, flag_id: Uuid) {
    tokio::spawn(async move {
        if let Err(err) = verify_flag_inner(&state, brain_id, flag_id).await {
            tracing::warn!(%brain_id, %flag_id, error = %err, "flag verifier error");
        }
    });
}

async fn verify_flag_inner(state: &AppState, brain_id: Uuid, flag_id: Uuid) -> anyhow::Result<()> {
    let row = sqlx::query(
        "SELECT evidence, issue FROM brain_graph_flags WHERE id = $1 AND brain_id = $2",
    )
    .bind(flag_id)
    .bind(brain_id)
    .fetch_optional(&state.db)
    .await?;

    let Some(row) = row else {
        return Ok(());
    };
    let evidence_raw: Option<String> = row.try_get("evidence")?;
    let Some(evidence_raw) = evidence_raw else {
        return Ok(());
    };

    // Check whether any cited `path:line` evidence exists in cached `brain_repo_files`.
    let candidates: Vec<String> = serde_json::from_str::<Vec<String>>(&evidence_raw)
        .unwrap_or_else(|_| evidence_raw.lines().map(ToOwned::to_owned).collect());

    let mut verified_paths = Vec::new();
    for item in candidates {
        let path_part = item.split(':').next().unwrap_or("").trim();
        if path_part.is_empty() {
            continue;
        }
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM brain_repo_files WHERE brain_id = $1 AND path = $2)",
        )
        .bind(brain_id)
        .bind(path_part)
        .fetch_one(&state.db)
        .await
        .unwrap_or(false);
        if exists {
            verified_paths.push(path_part.to_owned());
        }
    }

    if !verified_paths.is_empty() {
        let notes = format!(
            "Evidence paths verified in cached repo snapshot: {}",
            verified_paths.join(", ")
        );
        sqlx::query(
            r#"
            UPDATE brain_graph_flags
            SET status = $2, verification_notes = $3, updated_at = now()
            WHERE id = $1 AND status = 'pending'
            "#,
        )
        .bind(flag_id)
        .bind(flag_status_to_db(BrainGraphFlagStatus::Verified))
        .bind(&notes)
        .execute(&state.db)
        .await?;

        state
            .browser_hub
            .publish(BrowserEvent::BrainUpdated { brain_id });
    }

    Ok(())
}
