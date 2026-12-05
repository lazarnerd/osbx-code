use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use osbx_code_proto::{AgentToServer, GortexHookMode, GortexStatus};
use reqwest::Method;
use tokio::process::Command;
use tracing::{debug, warn};
use uuid::Uuid;

const GORTEX_HTTP_TIMEOUT: Duration = Duration::from_secs(15);
const GORTEX_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub struct GortexBridge {
    endpoint: String,
    client: reqwest::Client,
    binary_override: Option<PathBuf>,
}

impl GortexBridge {
    pub fn new(endpoint: impl Into<String>) -> Result<Self> {
        // Always bypass HTTP_PROXY for local loopback calls to 127.0.0.1:7411.
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(GORTEX_HTTP_TIMEOUT)
            .build()
            .context("failed to build direct loopback reqwest client for Gortex")?;

        Ok(Self {
            endpoint: endpoint.into().trim_end_matches('/').to_owned(),
            client,
            binary_override: None,
        })
    }

    pub fn with_binary(mut self, binary: PathBuf) -> Self {
        self.binary_override = Some(binary);
        self
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn find_binary(&self) -> Option<PathBuf> {
        if let Some(bin) = &self.binary_override {
            return bin.exists().then(|| bin.clone());
        }
        find_executable_in_paths(
            "gortex",
            &[
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/opt/harnesses/gortex/bin"),
            ],
        )
    }

    /// Probes both `http://127.0.0.1:7411` and `gortex daemon status`.
    pub async fn probe_status(&self) -> GortexStatus {
        let binary = self.find_binary();
        let mut status = GortexStatus {
            available: binary.is_some(),
            running: false,
            version: None,
            endpoint: self.endpoint.clone(),
            hook_mode: GortexHookMode::None,
            tracked_paths: Vec::new(),
            error: None,
        };

        // 1. Probe HTTP daemon endpoints (`/v1/status`, fallback `/v1/health`).
        if let Some(http_info) = self.probe_http().await {
            status.available = true;
            status.running = true;
            if http_info.version.is_some() {
                status.version = http_info.version;
            }
            if let Some(mode) = http_info.hook_mode {
                status.hook_mode = mode;
            }
            if !http_info.tracked_paths.is_empty() {
                status.tracked_paths = http_info.tracked_paths;
            }
        }

        // 2. Probe `gortex daemon status` CLI (and `--version` if needed).
        if let Some(bin) = &binary {
            if let Ok(output) = tokio::time::timeout(
                GORTEX_PROBE_TIMEOUT,
                Command::new(bin).args(["daemon", "status"]).output(),
            )
            .await
            {
                match output {
                    Ok(out) => {
                        let combined = format!(
                            "{}\n{}",
                            String::from_utf8_lossy(&out.stdout),
                            String::from_utf8_lossy(&out.stderr)
                        );
                        if out.status.success() {
                            parse_cli_status(&combined, &mut status);
                        } else if !status.running {
                            // Daemon installed but not running
                            parse_cli_status(&combined, &mut status);
                        }
                    }
                    Err(err) => {
                        debug!("gortex daemon status execution failed: {err}");
                    }
                }
            }

            if status.version.is_none()
                && let Ok(Ok(out)) = tokio::time::timeout(
                    GORTEX_PROBE_TIMEOUT,
                    Command::new(bin).arg("--version").output(),
                )
                .await
                && out.status.success()
            {
                let v = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !v.is_empty() {
                    status.version = Some(v);
                }
            }
        }

        status
    }

    async fn probe_http(&self) -> Option<ParsedGortexInfo> {
        for path in ["/v1/status", "/v1/health"] {
            let url = format!("{}{path}", self.endpoint);
            let req = self.client.get(&url).timeout(GORTEX_PROBE_TIMEOUT).send();
            if let Ok(resp) = req.await
                && resp.status().is_success()
            {
                let body = resp.text().await.unwrap_or_default();
                let mut info = ParsedGortexInfo::default();
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
                    info.version = json
                        .get("version")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned);
                    if let Some(mode_str) = json
                        .get("hook_mode")
                        .or_else(|| json.get("hookMode"))
                        .and_then(|v| v.as_str())
                        && let Ok(mode) = mode_str.parse::<GortexHookMode>()
                    {
                        info.hook_mode = Some(mode);
                    }
                    if let Some(arr) = json
                        .get("tracked_paths")
                        .or_else(|| json.get("trackedPaths"))
                        .or_else(|| json.get("workspaces"))
                        .and_then(|v| v.as_array())
                    {
                        for item in arr {
                            if let Some(s) = item.as_str() {
                                info.tracked_paths.push(s.to_owned());
                            } else if let Some(s) = item.get("path").and_then(|v| v.as_str()) {
                                info.tracked_paths.push(s.to_owned());
                            }
                        }
                    }
                }
                return Some(info);
            }
        }
        None
    }

    /// Forwards an allowed `/v1/*` HTTP request to the local Gortex daemon.
    pub async fn handle_http_proxy(
        &self,
        req_id: Uuid,
        method: &str,
        path: &str,
        query: Option<&str>,
        headers: &BTreeMap<String, String>,
        body: Option<&str>,
    ) -> AgentToServer {
        if let Err(err) = validate_gortex_proxy_path(path) {
            return AgentToServer::GortexHttpResponse {
                req_id,
                status: 400,
                headers: BTreeMap::new(),
                body: String::new(),
                error: Some(err.to_string()),
            };
        }

        let http_method = match Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes()) {
            Ok(m)
                if matches!(
                    m,
                    Method::GET
                        | Method::POST
                        | Method::PUT
                        | Method::PATCH
                        | Method::DELETE
                        | Method::HEAD
                ) =>
            {
                m
            }
            _ => {
                return AgentToServer::GortexHttpResponse {
                    req_id,
                    status: 400,
                    headers: BTreeMap::new(),
                    body: String::new(),
                    error: Some(format!("disallowed HTTP method for Gortex proxy: {method}")),
                };
            }
        };

        let mut url = format!("{}{path}", self.endpoint);
        if let Some(q) = query
            && !q.is_empty()
        {
            if q.contains('\r') || q.contains('\n') {
                return AgentToServer::GortexHttpResponse {
                    req_id,
                    status: 400,
                    headers: BTreeMap::new(),
                    body: String::new(),
                    error: Some("invalid query string containing control characters".to_owned()),
                };
            }
            url.push('?');
            url.push_str(q.trim_start_matches('?'));
        }

        let mut req_builder = self.client.request(http_method, &url);
        for (k, v) in headers {
            let lower = k.to_ascii_lowercase();
            // Do not forward hop-by-hop or host/auth spoofing headers
            if matches!(
                lower.as_str(),
                "host" | "connection" | "transfer-encoding" | "content-length"
            ) {
                continue;
            }
            req_builder = req_builder.header(k.as_str(), v.as_str());
        }
        if let Some(b) = body {
            req_builder = req_builder.body(b.to_owned());
        }

        match req_builder.send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let mut resp_headers = BTreeMap::new();
                for (k, v) in resp.headers() {
                    if let Ok(val) = v.to_str() {
                        resp_headers.insert(k.as_str().to_owned(), val.to_owned());
                    }
                }
                match resp.text().await {
                    Ok(resp_body) => AgentToServer::GortexHttpResponse {
                        req_id,
                        status,
                        headers: resp_headers,
                        body: resp_body,
                        error: None,
                    },
                    Err(err) => AgentToServer::GortexHttpResponse {
                        req_id,
                        status: 502,
                        headers: BTreeMap::new(),
                        body: String::new(),
                        error: Some(format!("failed to read Gortex response body: {err}")),
                    },
                }
            }
            Err(err) => AgentToServer::GortexHttpResponse {
                req_id,
                status: 502,
                headers: BTreeMap::new(),
                body: String::new(),
                error: Some(format!("failed to reach local Gortex daemon: {err}")),
            },
        }
    }

    /// Runs `gortex install --yes --hook-mode <mode>` (or `--no-hooks` for `none`).
    pub async fn set_hook_mode(&self, mode: GortexHookMode) -> (GortexStatus, Option<String>) {
        let Some(bin) = self.find_binary() else {
            let mut status = self.probe_status().await;
            let err = "gortex binary is not installed in this sandbox".to_owned();
            status.error = Some(err.clone());
            return (status, Some(err));
        };

        let args = build_set_hook_mode_args(mode);
        let output = Command::new(&bin).args(&args).output().await;
        let error = match output {
            Ok(out) if out.status.success() => None,
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                let detail = if !stderr.is_empty() { stderr } else { stdout };
                Some(format!(
                    "gortex {} failed (exit {:?}): {detail}",
                    args.join(" "),
                    out.status.code()
                ))
            }
            Err(err) => Some(format!("failed to execute gortex: {err}")),
        };

        let mut status = self.probe_status().await;
        if error.is_none() {
            status.hook_mode = mode;
        } else {
            status.error = error.clone();
        }
        (status, error)
    }

    /// Runs `gortex track --loading-wait 30s <path>` — NEVER runs `gortex init`.
    pub async fn track_path(&self, path: &Path) -> (GortexStatus, Option<String>) {
        let Some(bin) = self.find_binary() else {
            let mut status = self.probe_status().await;
            let err = "gortex binary is not installed in this sandbox".to_owned();
            status.error = Some(err.clone());
            return (status, Some(err));
        };

        if !path.exists() {
            let mut status = self.probe_status().await;
            let err = format!("path does not exist: {}", path.display());
            status.error = Some(err.clone());
            return (status, Some(err));
        }

        let args = build_track_path_args(path);
        let output = Command::new(&bin).args(&args).output().await;
        let error = match output {
            Ok(out) if out.status.success() => None,
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                let detail = if !stderr.is_empty() { stderr } else { stdout };
                Some(format!(
                    "gortex track failed (exit {:?}): {detail}",
                    out.status.code()
                ))
            }
            Err(err) => Some(format!("failed to execute gortex track: {err}")),
        };

        let mut status = self.probe_status().await;
        if let Some(err) = &error {
            status.error = Some(err.clone());
        } else {
            let path_str = path.to_string_lossy().to_string();
            if !status.tracked_paths.contains(&path_str) {
                status.tracked_paths.push(path_str);
            }
        }
        (status, error)
    }

    /// Non-fatal helper called after creating a new git worktree.
    pub async fn track_path_nonfatal(&self, path: &Path) {
        if self.find_binary().is_none() {
            return;
        }
        let (_status, err) = self.track_path(path).await;
        if let Some(msg) = err {
            warn!(
                path = %path.display(),
                "non-fatal gortex track failed: {msg}"
            );
        }
    }
}

pub fn build_set_hook_mode_args(mode: GortexHookMode) -> Vec<String> {
    match mode {
        GortexHookMode::None => vec![
            "install".to_owned(),
            "--yes".to_owned(),
            "--no-hooks".to_owned(),
        ],
        other => vec![
            "install".to_owned(),
            "--yes".to_owned(),
            "--hook-mode".to_owned(),
            other.as_str().to_owned(),
        ],
    }
}

pub fn build_track_path_args(path: &Path) -> Vec<String> {
    vec![
        "track".to_owned(),
        "--loading-wait".to_owned(),
        "30s".to_owned(),
        path.to_string_lossy().to_string(),
    ]
}

/// Strictly validates that a proxied Gortex path targets `/v1/...` with zero path traversal,
/// encoded dot-segments, backslashes, schemes, or control characters.
pub fn validate_gortex_proxy_path(path: &str) -> Result<()> {
    if path.is_empty() || !path.starts_with("/v1/") {
        bail!("Gortex proxy path must start with /v1/: got '{path}'");
    }
    if path.contains('?') || path.contains('#') {
        bail!("Gortex proxy path must not contain query or fragment delimiters: '{path}'");
    }
    if path.contains('\\') || path.contains('@') || path.contains("://") {
        bail!("Gortex proxy path contains forbidden characters: '{path}'");
    }
    if path.bytes().any(|b| b < 0x20 || b == 0x7f) {
        bail!("Gortex proxy path contains control characters");
    }
    let lower = path.to_ascii_lowercase();
    if lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") {
        bail!("Gortex proxy path contains percent-encoded traversal sequence");
    }
    for segment in path.split('/') {
        if segment == "." || segment == ".." {
            bail!("Gortex proxy path contains path traversal segment: '{path}'");
        }
    }
    Ok(())
}

#[derive(Debug, Default)]
struct ParsedGortexInfo {
    version: Option<String>,
    hook_mode: Option<GortexHookMode>,
    tracked_paths: Vec<String>,
}

fn parse_cli_status(output: &str, status: &mut GortexStatus) {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return;
    }

    if let Ok(json) = serde_json::from_str::<serde_json::Value>(trimmed) {
        if let Some(running) = json.get("running").and_then(|v| v.as_bool()) {
            status.running = running;
        }
        if let Some(ver) = json.get("version").and_then(|v| v.as_str()) {
            status.version = Some(ver.to_owned());
        }
        if let Some(mode) = json
            .get("hook_mode")
            .or_else(|| json.get("hookMode"))
            .and_then(|v| v.as_str())
            && let Ok(parsed) = mode.parse::<GortexHookMode>()
        {
            status.hook_mode = parsed;
        }
        if let Some(arr) = json
            .get("tracked_paths")
            .or_else(|| json.get("trackedPaths"))
            .or_else(|| json.get("workspaces"))
            .and_then(|v| v.as_array())
        {
            for item in arr {
                if let Some(s) = item.as_str()
                    && !status.tracked_paths.iter().any(|p| p == s)
                {
                    status.tracked_paths.push(s.to_owned());
                } else if let Some(s) = item.get("path").and_then(|v| v.as_str())
                    && !status.tracked_paths.iter().any(|p| p == s)
                {
                    status.tracked_paths.push(s.to_owned());
                }
            }
        }
        return;
    }

    for line in trimmed.lines() {
        let lower = line.to_ascii_lowercase();
        if (lower.contains("status:") || lower.contains("daemon:")) && lower.contains("running") {
            status.running = true;
        }
        if let Some((key, val)) = line.split_once(':') {
            let k = key.trim().to_ascii_lowercase();
            let v = val.trim();
            match k.as_str() {
                "version" if !v.is_empty() && status.version.is_none() => {
                    status.version = Some(v.to_owned());
                }
                "hook_mode" | "hook mode" | "hooks" => {
                    if let Ok(mode) = v.to_ascii_lowercase().parse::<GortexHookMode>() {
                        status.hook_mode = mode;
                    }
                }
                _ => {}
            }
        }
    }
}

pub(crate) fn find_executable_in_paths(name: &str, extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let candidate = dir.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    for dir in extra_dirs {
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use axum::extract::Query;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::json;
    use tokio::net::TcpListener;

    #[test]
    fn validate_gortex_proxy_path_enforces_v1_prefix_and_no_traversal() {
        assert!(validate_gortex_proxy_path("/v1/status").is_ok());
        assert!(validate_gortex_proxy_path("/v1/symbols/search").is_ok());
        assert!(validate_gortex_proxy_path("/v1/impact/blast-radius").is_ok());

        assert!(validate_gortex_proxy_path("/").is_err());
        assert!(validate_gortex_proxy_path("/mcp").is_err());
        assert!(validate_gortex_proxy_path("/v1").is_err());
        assert!(validate_gortex_proxy_path("/v2/status").is_err());
        assert!(validate_gortex_proxy_path("/v1/../etc/passwd").is_err());
        assert!(validate_gortex_proxy_path("/v1/./secret").is_err());
        assert!(validate_gortex_proxy_path("/v1/%2e%2e/mcp").is_err());
        assert!(validate_gortex_proxy_path("/v1/foo\\bar").is_err());
        assert!(validate_gortex_proxy_path("http://evil.com/v1/status").is_err());
        assert!(validate_gortex_proxy_path("/v1/status\r\nX-Inject: 1").is_err());
    }

    #[test]
    fn hook_mode_and_track_args_match_contract() {
        assert_eq!(
            build_set_hook_mode_args(GortexHookMode::Enrich),
            vec!["install", "--yes", "--hook-mode", "enrich"]
        );
        assert_eq!(
            build_set_hook_mode_args(GortexHookMode::ConsultUnlock),
            vec!["install", "--yes", "--hook-mode", "consult-unlock"]
        );
        assert_eq!(
            build_set_hook_mode_args(GortexHookMode::None),
            vec!["install", "--yes", "--no-hooks"]
        );
        let track_args = build_track_path_args(Path::new("/workspace"));
        assert_eq!(
            track_args,
            vec!["track", "--loading-wait", "30s", "/workspace"]
        );
        assert!(!track_args.iter().any(|a| a == "init"));
    }

    #[tokio::test]
    async fn gortex_http_proxy_forwards_v1_and_rejects_disallowed_paths() {
        let app = Router::new()
            .route(
                "/v1/status",
                get(|| async {
                    Json(json!({
                        "version": "0.9.1",
                        "hook_mode": "enrich",
                        "tracked_paths": ["/workspace"]
                    }))
                }),
            )
            .route(
                "/v1/symbols/search",
                post(
                    |Query(q): Query<BTreeMap<String, String>>, body: String| async move {
                        Json(json!({
                            "query": q,
                            "received_body": body
                        }))
                    },
                ),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let bridge = GortexBridge::new(format!("http://{addr}")).unwrap();

        // Probe HTTP
        let status = bridge.probe_status().await;
        assert!(status.available);
        assert!(status.running);
        assert_eq!(status.version.as_deref(), Some("0.9.1"));
        assert_eq!(status.hook_mode, GortexHookMode::Enrich);
        assert_eq!(status.tracked_paths, vec!["/workspace"]);

        // Allowed /v1/ POST request
        let req_id = Uuid::new_v4();
        let resp = bridge
            .handle_http_proxy(
                req_id,
                "POST",
                "/v1/symbols/search",
                Some("q=Router"),
                &BTreeMap::new(),
                Some("{\"limit\":5}"),
            )
            .await;
        match resp {
            AgentToServer::GortexHttpResponse {
                req_id: rid,
                status: code,
                body,
                error,
                ..
            } => {
                assert_eq!(rid, req_id);
                assert_eq!(code, 200);
                assert!(error.is_none());
                assert!(body.contains("Router"));
                assert!(body.contains("limit"));
            }
            other => panic!("unexpected response: {other:?}"),
        }

        // Disallowed path traversal
        let bad = bridge
            .handle_http_proxy(
                Uuid::new_v4(),
                "GET",
                "/v1/../mcp",
                None,
                &BTreeMap::new(),
                None,
            )
            .await;
        match bad {
            AgentToServer::GortexHttpResponse { status, error, .. } => {
                assert_eq!(status, 400);
                assert!(error.is_some());
            }
            other => panic!("unexpected response: {other:?}"),
        }

        server.abort();
    }
}
