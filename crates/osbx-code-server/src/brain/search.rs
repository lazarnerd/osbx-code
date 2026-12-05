//! Hybrid Reciprocal Rank Fusion (RRF) search over Postgres FTS (`ts_rank_cd`)
//! and `pgvector` cosine distance, with filter parsing and same-repo boost.

use std::collections::HashMap;

use sqlx::{PgPool, Row};
use uuid::Uuid;

use osbx_code_proto::{BrainDocumentKind, BrainSearchHit, BrainSearchHitKind};

use crate::brain::embedder::{Embedder, format_pgvector};
use crate::db::doc_kind_from_db;
use crate::error::AppResult;

/// Standard RRF dampening constant (`k = 60`).
pub const RRF_K: f64 = 60.0;

/// Ranking boost multiplier applied to hits matching the active repository slug.
pub const SAME_REPO_BOOST: f64 = 1.25;

/// Parsed search query + inline filters (`type:notes|doc|skill|memory`, `repo:<slug>`, `node:<id>`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedSearchQuery {
    pub text: String,
    pub doc_kind: Option<BrainDocumentKind>,
    pub repo_filter: Option<String>,
    pub node_id_filter: Option<String>,
}

/// Parse inline filter tokens from a query string while keeping free-text terms intact.
pub fn parse_search_query(raw: &str) -> ParsedSearchQuery {
    let mut parsed = ParsedSearchQuery::default();
    let mut free_terms = Vec::new();

    for token in raw.split_whitespace() {
        if let Some(kind_raw) = token
            .strip_prefix("type:")
            .or_else(|| token.strip_prefix("kind:"))
        {
            match kind_raw.to_ascii_lowercase().as_str() {
                "notes" | "note" => {
                    parsed.doc_kind = Some(BrainDocumentKind::Notes);
                    continue;
                }
                "doc" | "docs" => {
                    parsed.doc_kind = Some(BrainDocumentKind::Doc);
                    continue;
                }
                "skill" | "skills" => {
                    parsed.doc_kind = Some(BrainDocumentKind::Skill);
                    continue;
                }
                "memory" | "memories" => {
                    parsed.doc_kind = Some(BrainDocumentKind::Memory);
                    continue;
                }
                _ => {}
            }
        } else if let Some(repo) = token.strip_prefix("repo:")
            && !repo.is_empty()
        {
            parsed.repo_filter = Some(repo.to_owned());
            continue;
        } else if let Some(node_id) = token.strip_prefix("node:")
            && !node_id.is_empty()
        {
            parsed.node_id_filter = Some(node_id.to_owned());
            continue;
        }

        free_terms.push(token);
    }

    parsed.text = free_terms.join(" ");
    parsed
}

/// A single candidate entry contributed by either lexical or vector retrieval.
#[derive(Debug, Clone)]
pub struct RrfCandidate {
    pub hit: BrainSearchHit,
    pub lexical_rank: Option<usize>,
    pub vector_rank: Option<usize>,
}

/// Fuse ranked lexical and vector hit lists using Reciprocal Rank Fusion (`1 / (k + rank)`)
/// with an optional same-repo ranking boost (`SAME_REPO_BOOST`).
pub fn rrf_fuse(
    lexical_hits: Vec<BrainSearchHit>,
    vector_hits: Vec<BrainSearchHit>,
    boost_repo: Option<&str>,
    limit: usize,
) -> Vec<BrainSearchHit> {
    let mut merged: HashMap<String, RrfCandidate> = HashMap::new();

    for (rank_idx, hit) in lexical_hits.into_iter().enumerate() {
        let rank = rank_idx + 1;
        let lex_score = hit.lexical_score.or(Some(hit.score));
        merged
            .entry(hit.id.clone())
            .and_modify(|cand| {
                cand.lexical_rank = Some(rank);
                cand.hit.lexical_score = lex_score;
            })
            .or_insert_with(|| {
                let mut h = hit;
                h.lexical_score = lex_score;
                RrfCandidate {
                    hit: h,
                    lexical_rank: Some(rank),
                    vector_rank: None,
                }
            });
    }

    for (rank_idx, hit) in vector_hits.into_iter().enumerate() {
        let rank = rank_idx + 1;
        let vec_score = hit.vector_score.or(Some(hit.score));
        merged
            .entry(hit.id.clone())
            .and_modify(|cand| {
                cand.vector_rank = Some(rank);
                cand.hit.vector_score = vec_score;
            })
            .or_insert_with(|| {
                let mut h = hit;
                h.vector_score = vec_score;
                RrfCandidate {
                    hit: h,
                    lexical_rank: None,
                    vector_rank: Some(rank),
                }
            });
    }

    let mut scored: Vec<BrainSearchHit> = merged
        .into_values()
        .map(|mut cand| {
            let mut rrf = 0.0;
            if let Some(lr) = cand.lexical_rank {
                rrf += 1.0 / (RRF_K + lr as f64);
            }
            if let Some(vr) = cand.vector_rank {
                rrf += 1.0 / (RRF_K + vr as f64);
            }
            if let Some(target_repo) = boost_repo
                && cand.hit.repo.as_deref() == Some(target_repo)
            {
                rrf *= SAME_REPO_BOOST;
            }
            cand.hit.score = rrf;
            cand.hit
        })
        .collect();

    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });
    scored.truncate(limit);
    scored
}

/// Hybrid FTS + pgvector search over `brain_documents`.
#[allow(clippy::too_many_arguments)]
pub async fn search_documents(
    pool: &PgPool,
    embedder: &dyn Embedder,
    brain_id: Uuid,
    raw_query: &str,
    explicit_kind: Option<BrainDocumentKind>,
    explicit_repo: Option<&str>,
    explicit_node_id: Option<&str>,
    boost_repo: Option<&str>,
    limit: usize,
) -> AppResult<Vec<BrainSearchHit>> {
    let parsed = parse_search_query(raw_query);
    let kind_filter = explicit_kind.or(parsed.doc_kind);
    let repo_filter = explicit_repo.map(ToOwned::to_owned).or(parsed.repo_filter);
    let node_filter = explicit_node_id
        .map(ToOwned::to_owned)
        .or(parsed.node_id_filter);
    let query_text = parsed.text;
    let fetch_limit = (limit.max(1) * 3).min(150) as i64;
    let kind_str = kind_filter.map(|k| k.as_str().to_owned());

    // If no free-text terms remain, return recent filtered documents cleanly.
    if query_text.trim().is_empty() {
        let rows = sqlx::query(
            r#"
            SELECT id, kind, title, content, repo_slug, metadata
            FROM brain_documents
            WHERE brain_id = $1
              AND status <> 'archived'
              AND ($2::text IS NULL OR kind = $2)
              AND ($3::text IS NULL OR repo_slug = $3)
              AND ($4::text IS NULL OR $4 = ANY(anchored_node_ids))
            ORDER BY updated_at DESC
            LIMIT $5
            "#,
        )
        .bind(brain_id)
        .bind(kind_str.as_deref())
        .bind(repo_filter.as_deref())
        .bind(node_filter.as_deref())
        .bind(limit.max(1) as i64)
        .fetch_all(pool)
        .await?;

        return Ok(rows
            .into_iter()
            .map(|row| doc_row_to_hit(&row, 1.0, Some(1.0), None))
            .collect());
    }

    // 1. Lexical FTS search via `ts_rank_cd`.
    let lex_rows = sqlx::query(
        r#"
        SELECT id, kind, title, content, repo_slug, metadata,
               ts_rank_cd(tsv, websearch_to_tsquery('english', $2))::float8 AS lex_score
        FROM brain_documents
        WHERE brain_id = $1
          AND status <> 'archived'
          AND ($3::text IS NULL OR kind = $3)
          AND ($4::text IS NULL OR repo_slug = $4)
          AND ($5::text IS NULL OR $5 = ANY(anchored_node_ids))
          AND (
              tsv @@ websearch_to_tsquery('english', $2)
              OR title ILIKE '%' || $2 || '%'
              OR content ILIKE '%' || $2 || '%'
          )
        ORDER BY lex_score DESC, updated_at DESC
        LIMIT $6
        "#,
    )
    .bind(brain_id)
    .bind(&query_text)
    .bind(kind_str.as_deref())
    .bind(repo_filter.as_deref())
    .bind(node_filter.as_deref())
    .bind(fetch_limit)
    .fetch_all(pool)
    .await?;

    let lexical_hits: Vec<BrainSearchHit> = lex_rows
        .iter()
        .map(|row| {
            let score: f64 = row.try_get("lex_score").unwrap_or(0.0);
            doc_row_to_hit(row, score, Some(score), None)
        })
        .collect();

    // 2. Semantic vector search via pgvector cosine distance (`<=>`).
    let mut vector_hits = Vec::new();
    if let Ok(embedding) = embedder.embed_one(&query_text).await {
        let vec_literal = format_pgvector(&embedding);
        let vec_rows = sqlx::query(
            r#"
            SELECT id, kind, title, content, repo_slug, metadata,
                   (1.0 - (embedding <=> $2::vector))::float8 AS vec_score
            FROM brain_documents
            WHERE brain_id = $1
              AND status <> 'archived'
              AND embedding IS NOT NULL
              AND ($3::text IS NULL OR kind = $3)
              AND ($4::text IS NULL OR repo_slug = $4)
              AND ($5::text IS NULL OR $5 = ANY(anchored_node_ids))
            ORDER BY embedding <=> $2::vector ASC
            LIMIT $6
            "#,
        )
        .bind(brain_id)
        .bind(&vec_literal)
        .bind(kind_str.as_deref())
        .bind(repo_filter.as_deref())
        .bind(node_filter.as_deref())
        .bind(fetch_limit)
        .fetch_all(pool)
        .await?;

        vector_hits = vec_rows
            .iter()
            .map(|row| {
                let score: f64 = row.try_get("vec_score").unwrap_or(0.0);
                doc_row_to_hit(row, score, None, Some(score))
            })
            .collect();
    }

    Ok(rrf_fuse(
        lexical_hits,
        vector_hits,
        boost_repo,
        limit.max(1),
    ))
}

/// Hybrid FTS + pgvector search over `brain_node_embeddings` (graph entities).
#[allow(clippy::too_many_arguments)]
pub async fn search_graph_nodes(
    pool: &PgPool,
    embedder: &dyn Embedder,
    brain_id: Uuid,
    raw_query: &str,
    label_filter: Option<&str>,
    repo_filter: Option<&str>,
    boost_repo: Option<&str>,
    limit: usize,
) -> AppResult<Vec<BrainSearchHit>> {
    let parsed = parse_search_query(raw_query);
    let repo_eff = repo_filter.map(ToOwned::to_owned).or(parsed.repo_filter);
    let query_text = parsed.text;
    let fetch_limit = (limit.max(1) * 3).min(150) as i64;

    if query_text.trim().is_empty() {
        let rows = sqlx::query(
            r#"
            SELECT node_id, node_type, repo_slug, name, description, evidence
            FROM brain_node_embeddings
            WHERE brain_id = $1
              AND ($2::text IS NULL OR node_type = $2)
              AND ($3::text IS NULL OR repo_slug = $3)
            ORDER BY updated_at DESC
            LIMIT $4
            "#,
        )
        .bind(brain_id)
        .bind(label_filter)
        .bind(repo_eff.as_deref())
        .bind(limit.max(1) as i64)
        .fetch_all(pool)
        .await?;

        return Ok(rows
            .iter()
            .map(|row| node_row_to_hit(row, 1.0, Some(1.0), None))
            .collect());
    }

    // 1. Lexical FTS + alias/name match.
    let lex_rows = sqlx::query(
        r#"
        SELECT node_id, node_type, repo_slug, name, description, evidence,
               ts_rank_cd(tsv, websearch_to_tsquery('english', $2))::float8 AS lex_score
        FROM brain_node_embeddings
        WHERE brain_id = $1
          AND ($3::text IS NULL OR node_type = $3)
          AND ($4::text IS NULL OR repo_slug = $4)
          AND (
              tsv @@ websearch_to_tsquery('english', $2)
              OR name ILIKE '%' || $2 || '%'
              OR description ILIKE '%' || $2 || '%'
              OR $2 = ANY(aliases)
          )
        ORDER BY lex_score DESC, updated_at DESC
        LIMIT $5
        "#,
    )
    .bind(brain_id)
    .bind(&query_text)
    .bind(label_filter)
    .bind(repo_eff.as_deref())
    .bind(fetch_limit)
    .fetch_all(pool)
    .await?;

    let lexical_hits: Vec<BrainSearchHit> = lex_rows
        .iter()
        .map(|row| {
            let score: f64 = row.try_get("lex_score").unwrap_or(0.0);
            node_row_to_hit(row, score, Some(score), None)
        })
        .collect();

    // 2. Semantic pgvector cosine search.
    let mut vector_hits = Vec::new();
    if let Ok(embedding) = embedder.embed_one(&query_text).await {
        let vec_literal = format_pgvector(&embedding);
        let vec_rows = sqlx::query(
            r#"
            SELECT node_id, node_type, repo_slug, name, description, evidence,
                   (1.0 - (embedding <=> $2::vector))::float8 AS vec_score
            FROM brain_node_embeddings
            WHERE brain_id = $1
              AND embedding IS NOT NULL
              AND ($3::text IS NULL OR node_type = $3)
              AND ($4::text IS NULL OR repo_slug = $4)
            ORDER BY embedding <=> $2::vector ASC
            LIMIT $5
            "#,
        )
        .bind(brain_id)
        .bind(&vec_literal)
        .bind(label_filter)
        .bind(repo_eff.as_deref())
        .bind(fetch_limit)
        .fetch_all(pool)
        .await?;

        vector_hits = vec_rows
            .iter()
            .map(|row| {
                let score: f64 = row.try_get("vec_score").unwrap_or(0.0);
                node_row_to_hit(row, score, None, Some(score))
            })
            .collect();
    }

    Ok(rrf_fuse(
        lexical_hits,
        vector_hits,
        boost_repo,
        limit.max(1),
    ))
}

fn doc_row_to_hit(
    row: &sqlx::postgres::PgRow,
    score: f64,
    lexical_score: Option<f64>,
    vector_score: Option<f64>,
) -> BrainSearchHit {
    let id: Uuid = row.try_get("id").unwrap_or_else(|_| Uuid::nil());
    let kind_str: String = row.try_get("kind").unwrap_or_else(|_| "doc".to_owned());
    let doc_kind = doc_kind_from_db(&kind_str);
    let title: String = row.try_get("title").unwrap_or_default();
    let content: String = row.try_get("content").unwrap_or_default();
    let repo: Option<String> = row.try_get("repo_slug").unwrap_or(None);
    let metadata: serde_json::Value = row
        .try_get("metadata")
        .unwrap_or_else(|_| serde_json::json!({}));

    BrainSearchHit {
        id: format!("{}:{}", doc_kind.as_str(), id),
        kind: BrainSearchHitKind::Document,
        doc_kind: Some(doc_kind),
        node_type: None,
        title,
        snippet: make_snippet(&content, 240),
        repo,
        evidence: Vec::new(),
        score,
        lexical_score,
        vector_score,
        metadata,
    }
}

fn node_row_to_hit(
    row: &sqlx::postgres::PgRow,
    score: f64,
    lexical_score: Option<f64>,
    vector_score: Option<f64>,
) -> BrainSearchHit {
    let node_id: String = row.try_get("node_id").unwrap_or_default();
    let node_type: String = row
        .try_get("node_type")
        .unwrap_or_else(|_| "Concept".to_owned());
    let repo: Option<String> = row.try_get("repo_slug").unwrap_or(None);
    let name: String = row.try_get("name").unwrap_or_else(|_| node_id.clone());
    let description: String = row.try_get("description").unwrap_or_default();
    let evidence_raw: Option<String> = row.try_get("evidence").unwrap_or(None);
    let evidence = evidence_raw
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();

    BrainSearchHit {
        id: node_id,
        kind: BrainSearchHitKind::GraphNode,
        doc_kind: None,
        node_type: Some(node_type),
        title: name,
        snippet: make_snippet(&description, 240),
        repo,
        evidence,
        score,
        lexical_score,
        vector_score,
        metadata: serde_json::json!({}),
    }
}

fn make_snippet(text: &str, max_chars: usize) -> String {
    let compact: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= max_chars {
        compact
    } else {
        let mut s: String = compact.chars().take(max_chars).collect();
        s.push_str("...");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_hit(id: &str, repo: Option<&str>, score: f64) -> BrainSearchHit {
        BrainSearchHit {
            id: id.to_owned(),
            kind: BrainSearchHitKind::Document,
            doc_kind: Some(BrainDocumentKind::Memory),
            node_type: None,
            title: id.to_owned(),
            snippet: String::new(),
            repo: repo.map(ToOwned::to_owned),
            evidence: Vec::new(),
            score,
            lexical_score: None,
            vector_score: None,
            metadata: serde_json::json!({}),
        }
    }

    #[test]
    fn parses_inline_search_filters() {
        let parsed = parse_search_query("type:notes repo:osbx-code node:svc-api websocket auth");
        assert_eq!(parsed.doc_kind, Some(BrainDocumentKind::Notes));
        assert_eq!(parsed.repo_filter.as_deref(), Some("osbx-code"));
        assert_eq!(parsed.node_id_filter.as_deref(), Some("svc-api"));
        assert_eq!(parsed.text, "websocket auth");

        let parsed2 = parse_search_query("type:skill memory curation");
        assert_eq!(parsed2.doc_kind, Some(BrainDocumentKind::Skill));
        assert_eq!(parsed2.text, "memory curation");
    }

    #[test]
    fn rrf_fuses_ranks_and_boosts_same_repo() {
        let lexical = vec![
            mk_hit("a", Some("other-repo"), 0.9),
            mk_hit("b", Some("osbx-code"), 0.7),
            mk_hit("c", Some("osbx-code"), 0.5),
        ];
        let vector = vec![
            mk_hit("b", Some("osbx-code"), 0.88),
            mk_hit("d", Some("other-repo"), 0.85),
            mk_hit("a", Some("other-repo"), 0.70),
        ];

        let fused = rrf_fuse(lexical, vector, Some("osbx-code"), 10);
        // `b` appears in both lists AND gets same-repo boost -> rank #1.
        assert_eq!(fused[0].id, "b");
        assert!(fused[0].lexical_score.is_some());
        assert!(fused[0].vector_score.is_some());
        // `a` appears in both lists -> rank #2.
        assert_eq!(fused[1].id, "a");
        // Verify exact RRF formula on `b`: (1/62 + 1/61) * 1.25.
        let expected_b = (1.0 / 62.0 + 1.0 / 61.0) * SAME_REPO_BOOST;
        assert!((fused[0].score - expected_b).abs() < 1e-9);
    }
}
