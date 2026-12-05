//! Gortex 3-way integration routes: live status, hook_mode control, and validated `/v1/*` proxy.

use std::collections::BTreeMap;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value as JsonValue, json};
use uuid::Uuid;

use osbx_code_proto::GortexStatus;

use crate::auth::AuthPrincipal;
use crate::db::fetch_sandbox;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/sandboxes/{id}/gortex/status", get(get_gortex_status))
        .route(
            "/sandboxes/{id}/gortex/hook-mode",
            put(set_gortex_hook_mode),
        )
        .route("/sandboxes/{id}/gortex/query", post(proxy_gortex_query))
}

#[derive(Debug, Deserialize, Default)]
struct GortexStatusQuery {
    #[serde(default)]
    refresh: bool,
}

async fn get_gortex_status(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(sandbox_id): Path<Uuid>,
    Query(query): Query<GortexStatusQuery>,
) -> AppResult<Json<GortexStatus>> {
    if query.refresh && state.agent_hub.is_online(sandbox_id) {
        let refreshed = state
            .agent_hub
            .rpc_gortex_refresh_status(sandbox_id)
            .await?;
        return Ok(Json(refreshed));
    }

    if let Some(live) = state.agent_hub.get_gortex_status(sandbox_id) {
        return Ok(Json(live));
    }

    let sandbox = fetch_sandbox(&state.db, sandbox_id).await?;
    Ok(Json(sandbox.gortex.unwrap_or_default()))
}

#[derive(Debug, Deserialize)]
struct HookModeBody {
    #[serde(alias = "hook_mode")]
    mode: osbx_code_proto::GortexHookMode,
}

async fn set_gortex_hook_mode(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(sandbox_id): Path<Uuid>,
    Json(req): Json<HookModeBody>,
) -> AppResult<Json<GortexStatus>> {
    let _ = fetch_sandbox(&state.db, sandbox_id).await?;
    let status = state
        .agent_hub
        .rpc_gortex_set_hook_mode(sandbox_id, req.mode)
        .await?;
    Ok(Json(status))
}

/// Split a raw Gortex path that may contain `?query` into `(clean_path, merged_query)`.
pub fn split_gortex_path_and_query(
    raw_path: &str,
    explicit_query: Option<String>,
) -> (String, Option<String>) {
    match raw_path.split_once('?') {
        Some((p, embedded_q)) => {
            let embedded = embedded_q.trim();
            let merged = match (embedded.is_empty(), explicit_query) {
                (true, q) => q,
                (false, None) => Some(embedded.to_owned()),
                (false, Some(q)) if q.trim().is_empty() => Some(embedded.to_owned()),
                (false, Some(q)) => Some(format!("{embedded}&{}", q.trim())),
            };
            (p.to_owned(), merged)
        }
        None => (raw_path.to_owned(), explicit_query),
    }
}

/// Validate that a Gortex proxy request targets strictly `/v1/*` without traversal,
/// query smuggling, fragments, or encoded path separators.
pub fn validate_gortex_proxy_path(method: &str, path: &str) -> Result<String, String> {
    let upper = method.trim().to_ascii_uppercase();
    if !matches!(upper.as_str(), "GET" | "POST") {
        return Err(format!(
            "unsupported Gortex proxy method '{upper}': only GET and POST are allowed"
        ));
    }

    let trimmed = path.trim();
    if !trimmed.starts_with("/v1/") {
        return Err(format!(
            "invalid Gortex proxy path '{trimmed}': path must start with /v1/"
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.contains("..")
        || trimmed.contains("://")
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains('\\')
        || trimmed.contains('\r')
        || trimmed.contains('\n')
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
    {
        return Err("invalid characters or path traversal in Gortex proxy path".to_owned());
    }
    Ok(upper)
}

#[derive(Debug, Deserialize)]
struct GortexProxyBody {
    #[serde(default = "default_get")]
    method: String,
    #[serde(default, alias = "endpoint")]
    path: Option<String>,
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    body: Option<JsonValue>,
    // High-level convenience fields sent by the web UI Gortex panel:
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    symbol: Option<String>,
    #[serde(default)]
    files: Option<Vec<String>>,
}

fn default_get() -> String {
    "GET".to_owned()
}

async fn proxy_gortex_query(
    State(state): State<AppState>,
    AuthPrincipal(_principal): AuthPrincipal,
    Path(sandbox_id): Path<Uuid>,
    Json(req): Json<GortexProxyBody>,
) -> AppResult<(StatusCode, Json<JsonValue>)> {
    let (raw_method, raw_path, raw_query, raw_body) = if let Some(path) = req.path {
        (req.method, path, req.query, req.body)
    } else {
        match req.kind.as_deref() {
            Some("callers") => (
                "GET".to_owned(),
                "/v1/callers".to_owned(),
                req.symbol.map(|s| format!("symbol={s}")),
                None,
            ),
            Some("callees") => (
                "GET".to_owned(),
                "/v1/callees".to_owned(),
                req.symbol.map(|s| format!("symbol={s}")),
                None,
            ),
            Some("impact") => (
                "POST".to_owned(),
                "/v1/impact".to_owned(),
                None,
                Some(json!({ "files": req.files.unwrap_or_default() })),
            ),
            _ => (
                "GET".to_owned(),
                "/v1/symbols".to_owned(),
                req.query.or(req.symbol).map(|q| format!("q={q}")),
                None,
            ),
        }
    };

    let (clean_path, merged_query) = split_gortex_path_and_query(&raw_path, raw_query);
    let method =
        validate_gortex_proxy_path(&raw_method, &clean_path).map_err(AppError::bad_request)?;
    let body_str = raw_body.map(|v| v.to_string());

    let mut headers = BTreeMap::new();
    if body_str.is_some() {
        headers.insert("content-type".to_owned(), "application/json".to_owned());
    }

    let reply = state
        .agent_hub
        .rpc_gortex_http(
            sandbox_id,
            method,
            clean_path,
            merged_query,
            headers,
            body_str,
        )
        .await?;

    if let Some(err) = reply.error {
        return Err(AppError::bad_gateway(format!("Gortex proxy error: {err}")));
    }

    let status = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let parsed_body: JsonValue = serde_json::from_str(&reply.body).unwrap_or_else(|_| {
        json!({
            "raw": reply.body,
            "status": reply.status,
        })
    });

    Ok((status, Json(parsed_body)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_splits_gortex_proxy_paths() {
        assert_eq!(
            validate_gortex_proxy_path("get", "/v1/symbols").unwrap(),
            "GET"
        );
        assert_eq!(
            validate_gortex_proxy_path("POST", "/v1/impact").unwrap(),
            "POST"
        );
        assert!(validate_gortex_proxy_path("DELETE", "/v1/symbols").is_err());
        assert!(validate_gortex_proxy_path("GET", "/mcp").is_err());
        assert!(validate_gortex_proxy_path("GET", "/v1/../secret").is_err());
        assert!(validate_gortex_proxy_path("GET", "http://evil/v1/x").is_err());
        assert!(validate_gortex_proxy_path("GET", "/v1/symbols?q=foo").is_err());
        assert!(validate_gortex_proxy_path("GET", "/v1/symbols#frag").is_err());
        assert!(validate_gortex_proxy_path("GET", "/v1/a\\b").is_err());
        assert!(validate_gortex_proxy_path("GET", "/v1/%2e%2e/secret").is_err());
        assert!(validate_gortex_proxy_path("GET", "/v1/a%2fb").is_err());
        assert!(validate_gortex_proxy_path("GET", "/v1/a%5cb").is_err());

        let (p, q) = split_gortex_path_and_query("/v1/symbols?q=foo", None);
        assert_eq!(p, "/v1/symbols");
        assert_eq!(q.as_deref(), Some("q=foo"));
        assert!(validate_gortex_proxy_path("GET", &p).is_ok());

        let (p2, q2) =
            split_gortex_path_and_query("/v1/symbols?q=foo", Some("limit=10".to_owned()));
        assert_eq!(p2, "/v1/symbols");
        assert_eq!(q2.as_deref(), Some("q=foo&limit=10"));
    }
}
