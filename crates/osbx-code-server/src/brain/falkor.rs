//! FalkorDB OpenCypher client over `redis` (`GRAPH.QUERY` / `GRAPH.RO_QUERY`),
//! with a strict read-only Cypher guard, subgraph extraction, and node/edge upserts.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use redis::aio::ConnectionManager;
use serde_json::{Map, Value as JsonValue};
use uuid::Uuid;

use osbx_code_proto::{
    BRAIN_EDGE_TYPES, BRAIN_NODE_LABELS, BrainGraphEdge, BrainGraphNode, BrainSubgraph,
    CypherQueryResponse, ListSchemaResult,
};

use crate::error::{AppError, AppResult};

/// Read-only `CALL` procedures allowed inside `read_query`.
const ALLOWED_RO_CALL_PROCEDURES: &[&str] = &[
    "db.labels",
    "db.relationshiptypes",
    "db.propertykeys",
    "db.indexes",
    "db.schema",
    "db.schema.visualization",
];

/// Write/mutation keywords strictly prohibited in read-only OpenCypher queries.
const FORBIDDEN_WRITE_KEYWORDS: &[&str] = &[
    "CREATE",
    "MERGE",
    "DELETE",
    "DETACH",
    "SET",
    "REMOVE",
    "DROP",
    "LOAD",
    "FOREACH",
    "ALTER",
    "COPY",
    "IMPORT",
    "BULK",
    "GRANT",
    "REVOKE",
    "DENY",
    "EXPLAIN_WRITE",
];

/// Validate that a Cypher query is strictly read-only.
///
/// Strips single-line (`//...`), block (`/*...*/`), string literals (`'...'`, `"..."`),
/// and backtick-escaped identifiers (`` `...` ``) before tokenizing so write keywords
/// cannot be smuggled past comments or casing tricks, while string values like
/// `'create user'` remain allowed.
pub fn validate_read_only_cypher(cypher: &str) -> Result<(), String> {
    let trimmed = cypher.trim();
    if trimmed.is_empty() {
        return Err("Cypher query cannot be empty".to_owned());
    }
    if trimmed.len() > 16_384 {
        return Err("Cypher query exceeds maximum length (16 KiB)".to_owned());
    }

    let stripped = strip_cypher_comments_and_literals(trimmed)?;

    // Disallow stacked statements via `;`.
    if stripped.contains(';') {
        return Err("multiple semicolon-separated Cypher statements are not allowed".to_owned());
    }

    let tokens = tokenize_cypher(&stripped);
    if tokens.is_empty() {
        return Err("Cypher query contains no executable clauses".to_owned());
    }

    for (idx, token) in tokens.iter().enumerate() {
        let upper = token.to_ascii_uppercase();
        if FORBIDDEN_WRITE_KEYWORDS.contains(&upper.as_str()) {
            return Err(format!(
                "write clause '{upper}' is forbidden in read-only Cypher queries"
            ));
        }

        if upper == "CALL" {
            // Inspect procedure name right after CALL (skipping `{` subquery check).
            let Some(next) = tokens.get(idx + 1) else {
                return Err("incomplete CALL clause".to_owned());
            };
            if next == "{" {
                // Subquery `CALL { ... }` is allowed only if its inner tokens are read-only
                // (checked by continuing the loop).
                continue;
            }
            let proc_name = next.to_ascii_lowercase();
            if !ALLOWED_RO_CALL_PROCEDURES.contains(&proc_name.as_str()) {
                return Err(format!(
                    "CALL procedure '{next}' is not allowlisted for read-only Cypher queries"
                ));
            }
        }
    }

    Ok(())
}

/// Replace comments, quoted strings, and backtick identifiers with spaces so keyword scanning
/// operates strictly on Cypher grammar tokens.
fn strip_cypher_comments_and_literals(input: &str) -> Result<String, String> {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        // Line comment: // ... \n
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        // Block comment: /* ... */
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            let mut closed = false;
            while i + 1 < chars.len() {
                if chars[i] == '*' && chars[i + 1] == '/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("unterminated block comment in Cypher query".to_owned());
            }
            out.push(' ');
            continue;
        }
        // Single- or double-quoted string literal
        if c == '\'' || c == '"' {
            let quote = c;
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i += 2;
                    continue;
                }
                if chars[i] == quote {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("unterminated string literal in Cypher query".to_owned());
            }
            out.push(' ');
            continue;
        }
        // Backtick-escaped identifier: `...`
        if c == '`' {
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '`' {
                    if i + 1 < chars.len() && chars[i + 1] == '`' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err("unterminated backtick identifier in Cypher query".to_owned());
            }
            out.push(' ');
            continue;
        }

        out.push(c);
        i += 1;
    }

    Ok(out)
}

/// Tokenize stripped Cypher into identifier/dotted-procedure words and `{` markers.
fn tokenize_cypher(stripped: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();

    for ch in stripped.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            cur.push(ch);
        } else {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            if ch == '{' {
                tokens.push("{".to_owned());
            }
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }

    tokens
}

/// Sanitize a Cypher identifier (label or relationship type) against injection.
pub fn sanitize_cypher_ident(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if cleaned.is_empty() || cleaned.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        fallback.to_owned()
    } else {
        cleaned
    }
}

/// Format a Cypher `CYPHER key=val ...` parameter prefix for FalkorDB.
pub fn format_cypher_with_params(cypher: &str, params: &BTreeMap<String, JsonValue>) -> String {
    if params.is_empty() {
        return cypher.to_owned();
    }
    let mut prefix = String::from("CYPHER ");
    for (k, v) in params {
        let safe_key = sanitize_cypher_ident(k, "p");
        prefix.push_str(&safe_key);
        prefix.push('=');
        prefix.push_str(&json_to_cypher_literal(v));
        prefix.push(' ');
    }
    prefix.push_str(cypher);
    prefix
}

pub fn json_to_cypher_literal(v: &JsonValue) -> String {
    match v {
        JsonValue::Null => "null".to_owned(),
        JsonValue::Bool(b) => b.to_string(),
        JsonValue::Number(n) => n.to_string(),
        JsonValue::String(s) => format!("'{}'", escape_cypher_string(s)),
        JsonValue::Array(items) => {
            let rendered: Vec<String> = items.iter().map(json_to_cypher_literal).collect();
            format!("[{}]", rendered.join(", "))
        }
        JsonValue::Object(map) => {
            let rendered: Vec<String> = map
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}: {}",
                        sanitize_cypher_ident(k, "k"),
                        json_to_cypher_literal(v)
                    )
                })
                .collect();
            format!("{{{}}}", rendered.join(", "))
        }
    }
}

pub fn escape_cypher_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

/// Async FalkorDB client speaking `GRAPH.QUERY` and `GRAPH.RO_QUERY` over Redis RESP.
#[derive(Clone)]
pub struct FalkorClient {
    url: String,
    conn: Option<ConnectionManager>,
}

impl FalkorClient {
    /// Create a lazy disconnected client handle (useful for offline tests or deferred connect).
    pub fn disconnected(url: &str) -> Self {
        Self {
            url: url.to_owned(),
            conn: None,
        }
    }

    /// Connect to FalkorDB lazily/resiliently: if FalkorDB is temporarily unreachable at startup
    /// we log a warning and reconnect on demand.
    pub async fn connect(url: &str) -> Self {
        let conn = match redis::Client::open(url) {
            Ok(client) => match tokio::time::timeout(
                std::time::Duration::from_secs(2),
                ConnectionManager::new(client),
            )
            .await
            {
                Ok(Ok(mgr)) => {
                    tracing::info!(url, "connected to FalkorDB");
                    Some(mgr)
                }
                Ok(Err(err)) => {
                    tracing::warn!(url, error = %err, "FalkorDB not reachable yet; will retry on demand");
                    None
                }
                Err(_) => {
                    tracing::warn!(
                        url,
                        "FalkorDB initial connect timed out; will retry on demand"
                    );
                    None
                }
            },
            Err(err) => {
                tracing::warn!(url, error = %err, "invalid FalkorDB URL");
                None
            }
        };

        Self {
            url: url.to_owned(),
            conn,
        }
    }

    async fn connection(&self) -> AppResult<ConnectionManager> {
        if let Some(conn) = &self.conn {
            return Ok(conn.clone());
        }
        let client = redis::Client::open(self.url.as_str())
            .map_err(|e| AppError::service_unavailable(format!("FalkorDB client error: {e}")))?;
        ConnectionManager::new(client)
            .await
            .map_err(|e| AppError::service_unavailable(format!("FalkorDB unreachable: {e}")))
    }

    /// Ping FalkorDB for health checks.
    pub async fn ping(&self) -> bool {
        let Ok(mut conn) = self.connection().await else {
            return false;
        };
        let res: redis::RedisResult<String> = redis::cmd("PING").query_async(&mut conn).await;
        res.is_ok()
    }

    /// Execute a strictly validated read-only OpenCypher query via `GRAPH.RO_QUERY`.
    pub async fn read_query(
        &self,
        graph_key: &str,
        cypher: &str,
        params: &BTreeMap<String, JsonValue>,
        limit: Option<usize>,
    ) -> AppResult<CypherQueryResponse> {
        validate_read_only_cypher(cypher).map_err(AppError::bad_request)?;
        let query = format_cypher_with_params(cypher, params);

        let mut conn = self.connection().await?;
        let raw: redis::Value = match redis::cmd("GRAPH.RO_QUERY")
            .arg(graph_key)
            .arg(&query)
            .query_async(&mut conn)
            .await
        {
            Ok(val) => val,
            Err(err) => {
                // Empty/uninitialized graph in FalkorDB often returns an empty-graph error on RO_QUERY.
                let msg = err.to_string();
                if msg.contains("empty") || msg.contains("doesn't exist") {
                    return Ok(CypherQueryResponse {
                        columns: Vec::new(),
                        rows: Vec::new(),
                        row_count: 0,
                    });
                }
                return Err(AppError::bad_request(format!(
                    "FalkorDB query failed: {msg}"
                )));
            }
        };

        let mut resp = parse_graph_result(&raw);
        if let Some(max_rows) = limit
            && resp.rows.len() > max_rows
        {
            resp.rows.truncate(max_rows);
            resp.row_count = resp.rows.len();
        }
        Ok(resp)
    }

    /// Execute a write OpenCypher query via `GRAPH.QUERY` (internal use only: indexer/verifier).
    pub async fn write_query(
        &self,
        graph_key: &str,
        cypher: &str,
        params: &BTreeMap<String, JsonValue>,
    ) -> AppResult<CypherQueryResponse> {
        let query = format_cypher_with_params(cypher, params);
        let mut conn = self.connection().await?;
        let raw: redis::Value = redis::cmd("GRAPH.QUERY")
            .arg(graph_key)
            .arg(&query)
            .query_async(&mut conn)
            .await
            .map_err(|e| AppError::internal(format!("FalkorDB write failed: {e}")))?;

        Ok(parse_graph_result(&raw))
    }

    /// Upsert a structured `BrainGraphNode` into FalkorDB.
    pub async fn upsert_node(&self, graph_key: &str, node: &BrainGraphNode) -> AppResult<()> {
        let label = sanitize_cypher_ident(&node.label, "Concept");
        let cypher = format!(
            "MERGE (n:{label} {{id: $id}}) \
             SET n.name = $name, \
                 n.label = $label, \
                 n.description = $description, \
                 n.aliases = $aliases, \
                 n.repo = $repo, \
                 n.evidence = $evidence, \
                 n.confidence = $confidence, \
                 n.indexed_sha = $indexed_sha, \
                 n.created_by = $created_by, \
                 n.updated_at = $updated_at \
             RETURN n.id"
        );

        let mut params = BTreeMap::new();
        params.insert("id".to_owned(), JsonValue::String(node.id.clone()));
        params.insert("name".to_owned(), JsonValue::String(node.name.clone()));
        params.insert("label".to_owned(), JsonValue::String(label));
        params.insert(
            "description".to_owned(),
            JsonValue::String(node.description.clone().unwrap_or_default()),
        );
        params.insert(
            "aliases".to_owned(),
            JsonValue::Array(
                node.aliases
                    .iter()
                    .map(|s| JsonValue::String(s.clone()))
                    .collect(),
            ),
        );
        params.insert(
            "repo".to_owned(),
            JsonValue::String(node.repo.clone().unwrap_or_default()),
        );
        params.insert(
            "evidence".to_owned(),
            JsonValue::Array(
                node.evidence
                    .iter()
                    .map(|s| JsonValue::String(s.clone()))
                    .collect(),
            ),
        );
        params.insert(
            "confidence".to_owned(),
            serde_json::json!(node.confidence.unwrap_or(1.0)),
        );
        params.insert(
            "indexed_sha".to_owned(),
            JsonValue::String(node.indexed_sha.clone().unwrap_or_default()),
        );
        params.insert(
            "created_by".to_owned(),
            JsonValue::String(
                node.created_by
                    .clone()
                    .unwrap_or_else(|| "indexer".to_owned()),
            ),
        );
        params.insert(
            "updated_at".to_owned(),
            JsonValue::String(node.updated_at.unwrap_or_else(Utc::now).to_rfc3339()),
        );

        self.write_query(graph_key, &cypher, &params).await?;
        Ok(())
    }

    /// Upsert a structured `BrainGraphEdge` between two existing nodes in FalkorDB.
    pub async fn upsert_edge(&self, graph_key: &str, edge: &BrainGraphEdge) -> AppResult<()> {
        let edge_type = sanitize_cypher_ident(&edge.edge_type, "RELATES_TO");
        let cypher = format!(
            "MATCH (a {{id: $source}}), (b {{id: $target}}) \
             MERGE (a)-[r:{edge_type} {{id: $id}}]->(b) \
             SET r.description = $description, \
                 r.repo = $repo, \
                 r.evidence = $evidence, \
                 r.confidence = $confidence \
             RETURN r.id"
        );

        let mut params = BTreeMap::new();
        params.insert("id".to_owned(), JsonValue::String(edge.id.clone()));
        params.insert("source".to_owned(), JsonValue::String(edge.source.clone()));
        params.insert("target".to_owned(), JsonValue::String(edge.target.clone()));
        params.insert(
            "description".to_owned(),
            JsonValue::String(edge.description.clone().unwrap_or_default()),
        );
        params.insert(
            "repo".to_owned(),
            JsonValue::String(edge.repo.clone().unwrap_or_default()),
        );
        params.insert(
            "evidence".to_owned(),
            JsonValue::Array(
                edge.evidence
                    .iter()
                    .map(|s| JsonValue::String(s.clone()))
                    .collect(),
            ),
        );
        params.insert(
            "confidence".to_owned(),
            serde_json::json!(edge.confidence.unwrap_or(1.0)),
        );

        self.write_query(graph_key, &cypher, &params).await?;
        Ok(())
    }

    /// Fetch a subgraph of nodes and edges for UI graph canvas visualization.
    pub async fn fetch_subgraph(
        &self,
        brain_id: Uuid,
        graph_key: &str,
        repo_filter: Option<&str>,
        label_filter: Option<&str>,
        limit: usize,
    ) -> AppResult<BrainSubgraph> {
        let label_clause = label_filter
            .map(|l| format!(":{}", sanitize_cypher_ident(l, "Concept")))
            .unwrap_or_default();

        let mut params = BTreeMap::new();
        let where_clause = if let Some(repo) = repo_filter {
            params.insert("repo".to_owned(), JsonValue::String(repo.to_owned()));
            "WHERE n.repo = $repo "
        } else {
            ""
        };

        let nodes_cypher = format!(
            "MATCH (n{label_clause}) {where_clause}\
             RETURN n.id, labels(n), n.name, n.description, n.aliases, n.repo, \
                    n.evidence, n.confidence, n.indexed_sha, n.created_by, n.updated_at \
             LIMIT {limit}"
        );

        let node_res = match self
            .read_query(graph_key, &nodes_cypher, &params, None)
            .await
        {
            Ok(r) => r,
            Err(_) => {
                return Ok(BrainSubgraph {
                    brain_id,
                    nodes: Vec::new(),
                    edges: Vec::new(),
                });
            }
        };

        let mut nodes = Vec::with_capacity(node_res.rows.len());
        let mut node_ids = Vec::with_capacity(node_res.rows.len());
        for row in &node_res.rows {
            if let Some(node) = node_from_cypher_row(row) {
                node_ids.push(node.id.clone());
                nodes.push(node);
            }
        }

        if node_ids.is_empty() {
            return Ok(BrainSubgraph {
                brain_id,
                nodes,
                edges: Vec::new(),
            });
        }

        let mut edge_params = BTreeMap::new();
        edge_params.insert(
            "ids".to_owned(),
            JsonValue::Array(node_ids.into_iter().map(JsonValue::String).collect()),
        );
        let edges_cypher = format!(
            "MATCH (a)-[r]->(b) \
             WHERE a.id IN $ids AND b.id IN $ids \
             RETURN r.id, type(r), a.id, b.id, r.description, r.repo, r.evidence, r.confidence \
             LIMIT {}",
            limit.saturating_mul(4)
        );

        let edge_res = self
            .read_query(graph_key, &edges_cypher, &edge_params, None)
            .await
            .unwrap_or(CypherQueryResponse {
                columns: Vec::new(),
                rows: Vec::new(),
                row_count: 0,
            });

        let edges = edge_res
            .rows
            .iter()
            .filter_map(|row| edge_from_cypher_row(row))
            .collect();

        Ok(BrainSubgraph {
            brain_id,
            nodes,
            edges,
        })
    }

    /// Fetch a single node and its 1-hop incoming/outgoing edges by `node_id`.
    pub async fn get_node_with_edges(
        &self,
        graph_key: &str,
        node_id: &str,
        include_edges: bool,
    ) -> AppResult<Option<(BrainGraphNode, Vec<BrainGraphEdge>, Vec<BrainGraphEdge>)>> {
        let mut params = BTreeMap::new();
        params.insert("id".to_owned(), JsonValue::String(node_id.to_owned()));

        let node_cypher = "MATCH (n {id: $id}) \
             RETURN n.id, labels(n), n.name, n.description, n.aliases, n.repo, \
                    n.evidence, n.confidence, n.indexed_sha, n.created_by, n.updated_at \
             LIMIT 1";
        let res = self
            .read_query(graph_key, node_cypher, &params, None)
            .await?;
        let Some(first_row) = res.rows.first() else {
            return Ok(None);
        };
        let Some(node) = node_from_cypher_row(first_row) else {
            return Ok(None);
        };

        if !include_edges {
            return Ok(Some((node, Vec::new(), Vec::new())));
        }

        let in_cypher = "MATCH (src)-[r]->(n {id: $id}) \
             RETURN r.id, type(r), src.id, n.id, r.description, r.repo, r.evidence, r.confidence \
             LIMIT 100";
        let out_cypher = "MATCH (n {id: $id})-[r]->(dst) \
             RETURN r.id, type(r), n.id, dst.id, r.description, r.repo, r.evidence, r.confidence \
             LIMIT 100";

        let incoming = self
            .read_query(graph_key, in_cypher, &params, None)
            .await
            .map(|r| {
                r.rows
                    .iter()
                    .filter_map(|row| edge_from_cypher_row(row))
                    .collect()
            })
            .unwrap_or_default();
        let outgoing = self
            .read_query(graph_key, out_cypher, &params, None)
            .await
            .map(|r| {
                r.rows
                    .iter()
                    .filter_map(|row| edge_from_cypher_row(row))
                    .collect()
            })
            .unwrap_or_default();

        Ok(Some((node, incoming, outgoing)))
    }

    /// List node labels, edge types, and counts from FalkorDB (supplemented with canonical schema).
    pub async fn list_schema(&self, graph_key: &str) -> AppResult<ListSchemaResult> {
        let mut node_counts = BTreeMap::new();
        let mut edge_counts = BTreeMap::new();

        if let Ok(res) = self
            .read_query(
                graph_key,
                "MATCH (n) RETURN labels(n), count(n)",
                &BTreeMap::new(),
                None,
            )
            .await
        {
            for row in res.rows {
                let label =
                    extract_first_label(row.first()).unwrap_or_else(|| "Concept".to_owned());
                let count = row.get(1).and_then(|v| v.as_u64()).unwrap_or(0);
                *node_counts.entry(label).or_insert(0) += count;
            }
        }

        if let Ok(res) = self
            .read_query(
                graph_key,
                "MATCH ()-[r]->() RETURN type(r), count(r)",
                &BTreeMap::new(),
                None,
            )
            .await
        {
            for row in res.rows {
                if let Some(et) = row.first().and_then(|v| v.as_str()) {
                    let count = row.get(1).and_then(|v| v.as_u64()).unwrap_or(0);
                    *edge_counts.entry(et.to_owned()).or_insert(0) += count;
                }
            }
        }

        let mut node_labels: Vec<String> =
            BRAIN_NODE_LABELS.iter().map(|s| (*s).to_owned()).collect();
        for k in node_counts.keys() {
            if !node_labels.contains(k) {
                node_labels.push(k.clone());
            }
        }

        let mut edge_types: Vec<String> =
            BRAIN_EDGE_TYPES.iter().map(|s| (*s).to_owned()).collect();
        for k in edge_counts.keys() {
            if !edge_types.contains(k) {
                edge_types.push(k.clone());
            }
        }

        Ok(ListSchemaResult {
            node_labels,
            edge_types,
            node_counts,
            edge_counts,
        })
    }
}

// ---------------------------------------------------------------------------
// RESP -> JSON Parsing Helpers for FalkorDB `GRAPH.QUERY` / `GRAPH.RO_QUERY`
// ---------------------------------------------------------------------------

fn parse_graph_result(val: &redis::Value) -> CypherQueryResponse {
    // FalkorDB standard reply is a 3-element array: [header, rows, stats],
    // or a 1-element array: [stats] when no RETURN clause was present.
    let redis::Value::Array(top) = val else {
        return CypherQueryResponse {
            columns: Vec::new(),
            rows: Vec::new(),
            row_count: 0,
        };
    };

    if top.len() < 2 {
        return CypherQueryResponse {
            columns: Vec::new(),
            rows: Vec::new(),
            row_count: 0,
        };
    }

    let columns = match &top[0] {
        redis::Value::Array(cols) => cols
            .iter()
            .map(|v| match redis_value_to_json(v) {
                JsonValue::String(s) => s,
                other => other.to_string(),
            })
            .collect(),
        _ => Vec::new(),
    };

    let rows = match &top[1] {
        redis::Value::Array(raw_rows) => raw_rows
            .iter()
            .map(|row| match row {
                redis::Value::Array(cells) => cells.iter().map(redis_value_to_json).collect(),
                other => vec![redis_value_to_json(other)],
            })
            .collect::<Vec<Vec<JsonValue>>>(),
        _ => Vec::new(),
    };

    let row_count = rows.len();
    CypherQueryResponse {
        columns,
        rows,
        row_count,
    }
}

fn redis_value_to_json(val: &redis::Value) -> JsonValue {
    match val {
        redis::Value::Nil => JsonValue::Null,
        redis::Value::Int(i) => JsonValue::from(*i),
        redis::Value::Double(f) => serde_json::Number::from_f64(*f)
            .map(JsonValue::Number)
            .unwrap_or(JsonValue::Null),
        redis::Value::Boolean(b) => JsonValue::Bool(*b),
        redis::Value::BulkString(bytes) => {
            let s = String::from_utf8_lossy(bytes).into_owned();
            JsonValue::String(s)
        }
        redis::Value::SimpleString(s) => JsonValue::String(s.clone()),
        redis::Value::Okay => JsonValue::String("OK".to_owned()),
        redis::Value::Array(items) | redis::Value::Set(items) => {
            JsonValue::Array(items.iter().map(redis_value_to_json).collect())
        }
        redis::Value::Map(pairs) => {
            let mut map = Map::new();
            for (k, v) in pairs {
                let key = match redis_value_to_json(k) {
                    JsonValue::String(s) => s,
                    other => other.to_string(),
                };
                map.insert(key, redis_value_to_json(v));
            }
            JsonValue::Object(map)
        }
        redis::Value::VerbatimString { text, .. } => JsonValue::String(text.clone()),
        redis::Value::BigNumber(n) => JsonValue::String(n.to_string()),
        redis::Value::Attribute { data, .. } => redis_value_to_json(data),
        redis::Value::Push { data, .. } => {
            JsonValue::Array(data.iter().map(redis_value_to_json).collect())
        }
        redis::Value::ServerError(err) => JsonValue::String(format!("{err:?}")),
    }
}

fn extract_first_label(val: Option<&JsonValue>) -> Option<String> {
    match val {
        Some(JsonValue::Array(arr)) => arr.first().and_then(|v| v.as_str()).map(ToOwned::to_owned),
        Some(JsonValue::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn extract_string_list(val: Option<&JsonValue>) -> Vec<String> {
    match val {
        Some(JsonValue::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        Some(JsonValue::String(s)) if !s.is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn opt_non_empty_str(val: Option<&JsonValue>) -> Option<String> {
    val.and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn node_from_cypher_row(row: &[JsonValue]) -> Option<BrainGraphNode> {
    let id = opt_non_empty_str(row.first())?;
    let label = extract_first_label(row.get(1)).unwrap_or_else(|| "Concept".to_owned());
    let name = opt_non_empty_str(row.get(2)).unwrap_or_else(|| id.clone());
    let description = opt_non_empty_str(row.get(3));
    let aliases = extract_string_list(row.get(4));
    let repo = opt_non_empty_str(row.get(5));
    let evidence = extract_string_list(row.get(6));
    let confidence = row
        .get(7)
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .map(|f| f as f32);
    let indexed_sha = opt_non_empty_str(row.get(8));
    let created_by = opt_non_empty_str(row.get(9));
    let updated_at = opt_non_empty_str(row.get(10))
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|dt| dt.with_timezone(&Utc));

    Some(BrainGraphNode {
        id,
        label,
        name,
        description,
        aliases,
        repo,
        evidence,
        confidence,
        indexed_sha,
        created_by,
        updated_at,
        properties: Map::new(),
    })
}

fn edge_from_cypher_row(row: &[JsonValue]) -> Option<BrainGraphEdge> {
    let edge_type = opt_non_empty_str(row.get(1)).unwrap_or_else(|| "RELATES_TO".to_owned());
    let source = opt_non_empty_str(row.get(2))?;
    let target = opt_non_empty_str(row.get(3))?;
    let id =
        opt_non_empty_str(row.first()).unwrap_or_else(|| format!("{source}-{edge_type}->{target}"));
    let description = opt_non_empty_str(row.get(4));
    let repo = opt_non_empty_str(row.get(5));
    let evidence = extract_string_list(row.get(6));
    let confidence = row
        .get(7)
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .map(|f| f as f32);

    Some(BrainGraphEdge {
        id,
        edge_type,
        source,
        target,
        description,
        repo,
        evidence,
        confidence,
        properties: Map::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_valid_read_only_queries() {
        let valid = [
            "MATCH (n:Service) RETURN n.id, n.name LIMIT 25",
            "MATCH (a:Service)-[r:CALLS]->(b:APIEndpoint) WHERE a.repo = 'osbx-code' RETURN a, r, b",
            "MATCH (n) WHERE n.description CONTAINS 'CREATE OR DELETE' RETURN n.id",
            "/* comment mentioning DROP and DELETE */ MATCH (n) RETURN count(n)",
            "// MERGE (x) line comment\nMATCH (n:Repository) OPTIONAL MATCH (n)-[:OWNS]->(s) RETURN n, collect(s)",
            "CALL db.labels() YIELD label RETURN label",
            "MATCH (n) WHERE n.`delete` = 'set' RETURN n.name",
        ];

        for q in valid {
            assert!(
                validate_read_only_cypher(q).is_ok(),
                "expected query to be allowed: {q}"
            );
        }
    }

    #[test]
    fn rejects_write_clauses_and_unsafe_procedures() {
        let forbidden = [
            "",
            "CREATE (n:Service {id: 'x'})",
            "MATCH (n) MERGE (m:Concept {id: 'y'}) RETURN m",
            "MATCH (n) DELETE n",
            "MATCH (n) DETACH DELETE n",
            "MATCH (n) SET n.name = 'hacked' RETURN n",
            "MATCH (n) REMOVE n.description RETURN n",
            "DROP INDEX ON :Service(id)",
            "CALL dbms.procedures()",
            "CALL apoc.periodic.iterate('MATCH (n) RETURN n', 'DELETE n', {})",
            "MATCH (n) RETURN n; DELETE n",
            "MATCH (n) /* unclosed comment",
            "MATCH (n) WHERE n.name = 'unclosed",
            "MATCH (n) CALL { WITH n DELETE n } RETURN n",
        ];

        for q in forbidden {
            assert!(
                validate_read_only_cypher(q).is_err(),
                "expected query to be rejected: {q}"
            );
        }
    }

    #[test]
    fn formats_cypher_parameters_safely() {
        let mut params = BTreeMap::new();
        params.insert("repo".to_owned(), JsonValue::String("osbx'code".to_owned()));
        params.insert("limit".to_owned(), JsonValue::from(10));
        let rendered = format_cypher_with_params("MATCH (n) RETURN n", &params);
        assert!(rendered.starts_with("CYPHER "));
        assert!(rendered.contains("repo='osbx\\'code'"));
        assert!(rendered.contains("limit=10"));
    }
}
