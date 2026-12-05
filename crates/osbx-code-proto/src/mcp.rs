//! JSON-RPC 2.0 and MCP Streamable HTTP helper types for Project Brains MCP tools.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::models::{
    BrainDocument, BrainDocumentKind, BrainDocumentSummary, BrainGraphEdge, BrainGraphFlagStatus,
    BrainGraphNode, BrainSearchHit,
};

pub const JSONRPC_VERSION: &str = "2.0";
pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

pub const JSONRPC_PARSE_ERROR: i32 = -32700;
pub const JSONRPC_INVALID_REQUEST: i32 = -32600;
pub const JSONRPC_METHOD_NOT_FOUND: i32 = -32601;
pub const JSONRPC_INVALID_PARAMS: i32 = -32602;
pub const JSONRPC_INTERNAL_ERROR: i32 = -32603;

// ---------------------------------------------------------------------------
// JSON-RPC 2.0 Envelope Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JsonRpcId {
    Number(i64),
    String(String),
    Null,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    #[serde(default = "default_jsonrpc_version")]
    pub jsonrpc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<JsonRpcId>,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Value>,
}

impl JsonRpcRequest {
    pub fn new(
        id: Option<JsonRpcId>,
        method: impl Into<String>,
        params: Option<serde_json::Value>,
    ) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            method: method.into(),
            params,
        }
    }

    pub fn is_notification(&self) -> bool {
        self.id.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl JsonRpcError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(code: i32, message: impl Into<String>, data: serde_json::Value) -> Self {
        Self {
            code,
            message: message.into(),
            data: Some(data),
        }
    }

    pub fn parse_error(message: impl Into<String>) -> Self {
        Self::new(JSONRPC_PARSE_ERROR, message)
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(JSONRPC_INVALID_REQUEST, message)
    }

    pub fn method_not_found(method: impl Into<String>) -> Self {
        Self::new(
            JSONRPC_METHOD_NOT_FOUND,
            format!("method not found: {}", method.into()),
        )
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(JSONRPC_INVALID_PARAMS, message)
    }

    pub fn internal_error(message: impl Into<String>) -> Self {
        Self::new(JSONRPC_INTERNAL_ERROR, message)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    #[serde(default = "default_jsonrpc_version")]
    pub jsonrpc: String,
    pub id: JsonRpcId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    pub fn success(id: JsonRpcId, result: serde_json::Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn error(id: JsonRpcId, error: JsonRpcError) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

fn default_jsonrpc_version() -> String {
    JSONRPC_VERSION.to_owned()
}

// ---------------------------------------------------------------------------
// MCP Streamable HTTP Core Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpImplementation {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct McpToolsCapability {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_changed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct McpServerCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<McpToolsCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompts: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpInitializeParams {
    pub protocol_version: String,
    #[serde(default)]
    pub capabilities: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_info: Option<McpImplementation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpInitializeResult {
    pub protocol_version: String,
    pub capabilities: McpServerCapabilities,
    pub server_info: McpImplementation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpToolsListResult {
    pub tools: Vec<McpToolDefinition>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpToolCallParams {
    pub name: String,
    #[serde(default)]
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpContentBlock {
    Text {
        text: String,
    },
    Resource {
        uri: String,
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "mimeType")]
        mime_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolCallResult {
    pub content: Vec<McpContentBlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<serde_json::Value>,
}

impl McpToolCallResult {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![McpContentBlock::Text { text: text.into() }],
            is_error: Some(false),
            structured_content: None,
        }
    }

    pub fn json<T: Serialize>(value: &T) -> Result<Self, serde_json::Error> {
        let structured = serde_json::to_value(value)?;
        let pretty = serde_json::to_string_pretty(&structured)?;
        Ok(Self {
            content: vec![McpContentBlock::Text { text: pretty }],
            is_error: Some(false),
            structured_content: Some(structured),
        })
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: vec![McpContentBlock::Text {
                text: message.into(),
            }],
            is_error: Some(true),
            structured_content: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Brain MCP Tool Catalog & Strongly-Typed Tool Payloads
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrainMcpTool {
    Orient,
    FindEntity,
    GetEntity,
    ReadQuery,
    ListSchema,
    SearchKnowledge,
    Remember,
    CorrectGraph,
    SourceRead,
    SourceSearch,
}

impl BrainMcpTool {
    pub const ALL: &'static [Self] = &[
        Self::Orient,
        Self::FindEntity,
        Self::GetEntity,
        Self::ReadQuery,
        Self::ListSchema,
        Self::SearchKnowledge,
        Self::Remember,
        Self::CorrectGraph,
        Self::SourceRead,
        Self::SourceSearch,
    ];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Orient => "orient",
            Self::FindEntity => "find_entity",
            Self::GetEntity => "get_entity",
            Self::ReadQuery => "read_query",
            Self::ListSchema => "list_schema",
            Self::SearchKnowledge => "search_knowledge",
            Self::Remember => "remember",
            Self::CorrectGraph => "correct_graph",
            Self::SourceRead => "source_read",
            Self::SourceSearch => "source_search",
        }
    }
}

impl fmt::Display for BrainMcpTool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown Brain MCP tool: {0}")]
pub struct ParseBrainMcpToolError(pub String);

impl FromStr for BrainMcpTool {
    type Err = ParseBrainMcpToolError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "orient" => Ok(Self::Orient),
            "find_entity" => Ok(Self::FindEntity),
            "get_entity" => Ok(Self::GetEntity),
            "read_query" => Ok(Self::ReadQuery),
            "list_schema" => Ok(Self::ListSchema),
            "search_knowledge" => Ok(Self::SearchKnowledge),
            "remember" => Ok(Self::Remember),
            "correct_graph" => Ok(Self::CorrectGraph),
            "source_read" => Ok(Self::SourceRead),
            "source_search" => Ok(Self::SourceSearch),
            other => Err(ParseBrainMcpToolError(other.to_owned())),
        }
    }
}

// 1. orient
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OrientParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrientResult {
    pub brain_id: Uuid,
    pub brain_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default)]
    pub repos: Vec<String>,
    #[serde(default)]
    pub key_entrypoints: Vec<BrainGraphNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_thread_notes_id: Option<Uuid>,
    #[serde(default)]
    pub recent_notes: Vec<BrainDocumentSummary>,
    #[serde(default)]
    pub docs_and_skills: Vec<BrainDocumentSummary>,
    pub summary: String,
}

// 2. find_entity
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FindEntityParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    #[serde(default)]
    pub qs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl FindEntityParams {
    pub fn queries(&self) -> Vec<&str> {
        let mut out = Vec::new();
        if let Some(q) = &self.q
            && !q.trim().is_empty()
        {
            out.push(q.as_str());
        }
        for q in &self.qs {
            if !q.trim().is_empty() {
                out.push(q.as_str());
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FindEntityResult {
    #[serde(default)]
    pub hits: Vec<BrainSearchHit>,
}

// 3. get_entity
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GetEntityParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_edges: Option<bool>,
}

impl GetEntityParams {
    pub fn entity_ids(&self) -> Vec<&str> {
        let mut out = Vec::new();
        if let Some(id) = &self.id
            && !id.trim().is_empty()
        {
            out.push(id.as_str());
        }
        for id in &self.ids {
            if !id.trim().is_empty() {
                out.push(id.as_str());
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntityDetail {
    GraphNode {
        node: BrainGraphNode,
        #[serde(default)]
        incoming: Vec<BrainGraphEdge>,
        #[serde(default)]
        outgoing: Vec<BrainGraphEdge>,
        #[serde(default)]
        anchored_docs: Vec<BrainDocumentSummary>,
    },
    Document {
        document: BrainDocument,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GetEntityResult {
    #[serde(default)]
    pub entities: Vec<EntityDetail>,
    #[serde(default)]
    pub not_found: Vec<String>,
}

// 4. read_query
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadQueryParams {
    pub cypher: String,
    #[serde(default)]
    pub params: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReadQueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<serde_json::Value>>,
    pub row_count: usize,
}

// 5. list_schema
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ListSchemaParams {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListSchemaResult {
    #[serde(default)]
    pub node_labels: Vec<String>,
    #[serde(default)]
    pub edge_types: Vec<String>,
    #[serde(default)]
    pub node_counts: BTreeMap<String, u64>,
    #[serde(default)]
    pub edge_counts: BTreeMap<String, u64>,
}

// 6. search_knowledge
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SearchKnowledgeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    #[serde(default)]
    pub qs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<BrainDocumentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl SearchKnowledgeParams {
    pub fn queries(&self) -> Vec<&str> {
        let mut out = Vec::new();
        if let Some(q) = &self.q
            && !q.trim().is_empty()
        {
            out.push(q.as_str());
        }
        for q in &self.qs {
            if !q.trim().is_empty() {
                out.push(q.as_str());
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchKnowledgeResult {
    #[serde(default)]
    pub hits: Vec<BrainSearchHit>,
}

// 7. remember
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RememberParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<BrainDocumentKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default)]
    pub related_node_ids: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RememberResult {
    pub document_id: Uuid,
    pub queued_for_curation: bool,
    pub message: String,
}

// 8. correct_graph
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorrectGraphParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_id: Option<String>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_fix: Option<String>,
    #[serde(default)]
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorrectGraphResult {
    pub flag_id: Uuid,
    pub status: BrainGraphFlagStatus,
    pub message: String,
}

// 9. source_read
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceReadParams {
    pub repo: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceReadResult {
    pub repo: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    pub start_line: u32,
    pub end_line: u32,
    pub total_lines: u32,
    pub content: String,
    #[serde(default)]
    pub from_live_sandbox: bool,
}

// 10. source_search
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSearchParams {
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceSearchHit {
    pub repo: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    pub line_number: u32,
    pub line: String,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceSearchResult {
    #[serde(default)]
    pub hits: Vec<SourceSearchHit>,
    pub total: usize,
}

/// Returns the canonical MCP `tools/list` definitions for all 10 Brain MCP tools.
pub fn brain_mcp_tool_definitions() -> Vec<McpToolDefinition> {
    vec![
        McpToolDefinition {
            name: BrainMcpTool::Orient.as_str().to_owned(),
            description: "Return one-page repo bearings, key graph entrypoints, current thread notes ID, recent thread notes, and Brain docs/skills index.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "repo": { "type": "string", "description": "Optional repository slug to focus bearings on." },
                    "thread_id": { "type": "string", "format": "uuid", "description": "Optional current thread UUID." }
                }
            }),
        },
        McpToolDefinition {
            name: BrainMcpTool::FindEntity.as_str().to_owned(),
            description: "Batchable hybrid lexical + vector search over Brain knowledge graph nodes with file:line anchors.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "q": { "type": "string", "description": "Single search query." },
                    "qs": { "type": "array", "items": { "type": "string" }, "description": "Batch of search queries." },
                    "repo": { "type": "string", "description": "Optional repository slug boost/filter." },
                    "label": { "type": "string", "description": "Optional node label filter." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                }
            }),
        },
        McpToolDefinition {
            name: BrainMcpTool::GetEntity.as_str().to_owned(),
            description: "Batchable lookup of graph nodes (with 1-hop incoming/outgoing edges and anchored docs) or notes:/doc:/skill:/memory: documents.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Single node ID or prefixed document ID." },
                    "ids": { "type": "array", "items": { "type": "string" }, "description": "Batch of node/document IDs." },
                    "include_edges": { "type": "boolean", "default": true }
                }
            }),
        },
        McpToolDefinition {
            name: BrainMcpTool::ReadQuery.as_str().to_owned(),
            description: "Execute a read-only OpenCypher traversal against the Brain's FalkorDB knowledge graph.".to_owned(),
            input_schema: json!({
                "type": "object",
                "required": ["cypher"],
                "properties": {
                    "cypher": { "type": "string", "description": "Read-only OpenCypher query." },
                    "params": { "type": "object", "description": "Optional query parameters." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
                }
            }),
        },
        McpToolDefinition {
            name: BrainMcpTool::ListSchema.as_str().to_owned(),
            description: "List Brain knowledge graph node labels, relationship types, and counts.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {}
            }),
        },
        McpToolDefinition {
            name: BrainMcpTool::SearchKnowledge.as_str().to_owned(),
            description: "Batchable hybrid FTS + pgvector search over Brain notes, docs, skills, and memories.".to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "q": { "type": "string" },
                    "qs": { "type": "array", "items": { "type": "string" } },
                    "kind": { "type": "string", "enum": ["notes", "doc", "skill", "memory"] },
                    "repo": { "type": "string" },
                    "node_id": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                }
            }),
        },
        McpToolDefinition {
            name: BrainMcpTool::Remember.as_str().to_owned(),
            description: "Save a durable rule, architectural decision, or discovery to the Brain memory curator.".to_owned(),
            input_schema: json!({
                "type": "object",
                "required": ["content"],
                "properties": {
                    "title": { "type": "string" },
                    "content": { "type": "string" },
                    "kind": { "type": "string", "enum": ["notes", "doc", "skill", "memory"] },
                    "repo": { "type": "string" },
                    "related_node_ids": { "type": "array", "items": { "type": "string" } },
                    "tags": { "type": "array", "items": { "type": "string" } }
                }
            }),
        },
        McpToolDefinition {
            name: BrainMcpTool::CorrectGraph.as_str().to_owned(),
            description: "Flag a stale or contradicting knowledge graph node or edge with file:line evidence for verification.".to_owned(),
            input_schema: json!({
                "type": "object",
                "required": ["reason"],
                "properties": {
                    "node_id": { "type": "string" },
                    "edge_id": { "type": "string" },
                    "reason": { "type": "string" },
                    "suggested_fix": { "type": "string" },
                    "evidence": { "type": "array", "items": { "type": "string" } }
                }
            }),
        },
        McpToolDefinition {
            name: BrainMcpTool::SourceRead.as_str().to_owned(),
            description: "Read committed source code from any repository bound to the Brain (cached snapshot or live sandbox fallback).".to_owned(),
            input_schema: json!({
                "type": "object",
                "required": ["repo", "path"],
                "properties": {
                    "repo": { "type": "string" },
                    "path": { "type": "string" },
                    "start_line": { "type": "integer", "minimum": 1 },
                    "end_line": { "type": "integer", "minimum": 1 },
                    "commit_sha": { "type": "string" }
                }
            }),
        },
        McpToolDefinition {
            name: BrainMcpTool::SourceSearch.as_str().to_owned(),
            description: "Search committed source code across repositories bound to the Brain.".to_owned(),
            input_schema: json!({
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "repo": { "type": "string" },
                    "path_prefix": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                }
            }),
        },
    ]
}
