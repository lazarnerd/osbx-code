use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use clap::{Args, Parser, Subcommand};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const AGENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_MCP_PORT: u16 = 7420;
pub const DEFAULT_PROXY_URL: &str = "http://127.0.0.1:3128";
pub const DEFAULT_GORTEX_URL: &str = "http://127.0.0.1:7411";

#[derive(Debug, Parser)]
#[command(
    name = "osbx-code-agent",
    version = AGENT_VERSION,
    about = "Lightweight in-sandbox agent for osbx-code"
)]
pub struct Cli {
    #[command(flatten)]
    pub common: CommonArgs,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Args)]
pub struct CommonArgs {
    /// Base URL of osbx-code-server (e.g., http://127.0.0.1:4100 or https://code.example.com)
    #[arg(long, env = "OSBX_CODE_SERVER_URL", global = true)]
    pub server_url: Option<String>,

    /// Enrollment token used on first boot to register this sandbox
    #[arg(long, env = "OSBX_CODE_ENROLL_TOKEN", global = true)]
    pub enroll_token: Option<String>,

    /// Directory for credentials, worktrees, and agent state (default: ~/.osbx-code)
    #[arg(long, env = "OSBX_CODE_STATE_DIR", global = true)]
    pub state_dir: Option<PathBuf>,

    /// Primary workspace directory (default: $WORKSPACE_DIR or /workspace)
    #[arg(long, env = "OSBX_CODE_WORKSPACE_DIR", global = true)]
    pub workspace_dir: Option<PathBuf>,

    /// Local loopback port for the Brain MCP HTTP bridge
    #[arg(long, env = "OSBX_CODE_MCP_PORT", default_value_t = DEFAULT_MCP_PORT, global = true)]
    pub mcp_port: u16,

    /// Explicit HTTP CONNECT proxy URL (default: HTTP_PROXY or http://127.0.0.1:3128; pass "none" for direct)
    #[arg(long, env = "OSBX_CODE_PROXY", global = true)]
    pub proxy: Option<String>,

    /// Optional project slug/repo hint sent during enrollment
    #[arg(long, env = "OSBX_CODE_PROJECT_HINT", global = true)]
    pub project_hint: Option<String>,

    /// Sandbox display name (default: $SANDBOX_NAME or hostname)
    #[arg(long, env = "SANDBOX_NAME", global = true)]
    pub sandbox_name: Option<String>,

    /// Local Gortex daemon endpoint
    #[arg(long, env = "OSBX_CODE_GORTEX_URL", default_value = DEFAULT_GORTEX_URL, global = true)]
    pub gortex_url: String,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the persistent background sandbox agent daemon
    Daemon,
    /// Inspect credentials, daemon status, harnesses, and Gortex status
    Status {
        /// Output status as JSON
        #[arg(long)]
        json: bool,
    },
    /// Explicitly enroll this sandbox and save credentials
    Enroll {
        /// Re-enroll even if credentials.json already exists
        #[arg(long)]
        force: bool,
    },
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub server_url: Option<String>,
    pub enroll_token: Option<String>,
    pub state_dir: PathBuf,
    pub workspace_dir: PathBuf,
    pub mcp_port: u16,
    pub proxy_url: Option<String>,
    pub project_hint: Option<String>,
    pub sandbox_name: String,
    pub hostname: Option<String>,
    pub gortex_url: String,
    pub home_dir: PathBuf,
}

impl AgentConfig {
    pub fn from_args(args: CommonArgs) -> Self {
        let home_dir = resolve_home_dir();
        let state_dir = args
            .state_dir
            .unwrap_or_else(|| home_dir.join(".osbx-code"));
        let workspace_dir = args.workspace_dir.unwrap_or_else(resolve_workspace_dir);
        let proxy_url = resolve_proxy_url(args.proxy);
        let hostname = detect_hostname();
        let sandbox_name = args
            .sandbox_name
            .filter(|s| !s.trim().is_empty())
            .or_else(|| hostname.clone())
            .unwrap_or_else(|| "osbx-sandbox".to_owned());

        Self {
            server_url: args.server_url.filter(|s| !s.trim().is_empty()),
            enroll_token: args.enroll_token.filter(|s| !s.trim().is_empty()),
            state_dir,
            workspace_dir,
            mcp_port: args.mcp_port,
            proxy_url,
            project_hint: args.project_hint.filter(|s| !s.trim().is_empty()),
            sandbox_name,
            hostname,
            gortex_url: args.gortex_url,
            home_dir,
        }
    }

    pub fn credentials_path(&self) -> PathBuf {
        self.state_dir.join("credentials.json")
    }

    pub fn pid_path(&self) -> PathBuf {
        self.state_dir.join("daemon.pid")
    }

    pub fn worktrees_dir(&self) -> PathBuf {
        self.state_dir.join("worktrees")
    }

    pub fn mcp_bridge_url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.mcp_port)
    }

    pub fn require_server_url(&self, creds: Option<&Credentials>) -> Result<String> {
        self.server_url
            .clone()
            .or_else(|| creds.map(|c| c.server_url.clone()))
            .ok_or_else(|| {
                anyhow!("server URL is required; set OSBX_CODE_SERVER_URL or pass --server-url")
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub sandbox_id: Uuid,
    pub sandbox_token: String,
    pub server_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ws_url: Option<String>,
    pub enrolled_at: DateTime<Utc>,
}

impl Credentials {
    pub fn load(path: &Path) -> Result<Option<Self>> {
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read credentials at {}", path.display()))?;
        let creds: Self = serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse credentials at {}", path.display()))?;
        Ok(Some(creds))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            ensure_dir_mode(parent, 0o700)?;
        }

        let json = serde_json::to_string_pretty(self)
            .context("failed to serialize credentials to JSON")?;

        let tmp_path = path.with_extension("json.tmp");
        write_file_mode(&tmp_path, json.as_bytes(), 0o600)?;
        fs::rename(&tmp_path, path).with_context(|| {
            format!(
                "failed to atomically move credentials into {}",
                path.display()
            )
        })?;
        Ok(())
    }
}

pub fn ensure_dir_mode(dir: &Path, mode: u32) -> Result<()> {
    fs::create_dir_all(dir)
        .with_context(|| format!("failed to create directory {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(mode))
            .with_context(|| format!("failed to set permissions on {}", dir.display()))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    Ok(())
}

pub fn write_file_mode(path: &Path, contents: &[u8], mode: u32) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(mode)
            .open(path)
            .with_context(|| format!("failed to create {}", path.display()))?;
        file.write_all(contents)
            .with_context(|| format!("failed to write {}", path.display()))?;
        file.sync_all()
            .with_context(|| format!("failed to sync {}", path.display()))?;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .with_context(|| format!("failed to chmod {}", path.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        fs::write(path, contents).with_context(|| format!("failed to write {}", path.display()))?;
    }
    Ok(())
}

pub fn write_pid_file(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        ensure_dir_mode(parent, 0o700)?;
    }
    let pid = std::process::id().to_string();
    write_file_mode(path, pid.as_bytes(), 0o600)
}

pub fn read_running_pid(path: &Path) -> Option<u32> {
    let raw = fs::read_to_string(path).ok()?;
    let pid: u32 = raw.trim().parse().ok()?;
    if is_pid_alive(pid) { Some(pid) } else { None }
}

pub fn is_pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        if pid == 0 || pid > i32::MAX as u32 {
            return false;
        }
        // SAFETY: kill with signal 0 only checks process existence.
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

fn resolve_home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/home/agent"))
}

fn resolve_workspace_dir() -> PathBuf {
    std::env::var_os("WORKSPACE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/workspace"))
}

pub fn resolve_proxy_url(explicit: Option<String>) -> Option<String> {
    if let Some(raw) = explicit {
        return normalize_proxy_value(&raw);
    }
    for env_key in ["HTTP_PROXY", "http_proxy"] {
        if let Ok(val) = std::env::var(env_key)
            && !val.trim().is_empty()
        {
            return normalize_proxy_value(&val);
        }
    }
    Some(DEFAULT_PROXY_URL.to_owned())
}

fn normalize_proxy_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("direct")
        || trimmed.eq_ignore_ascii_case("off")
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn detect_hostname() -> Option<String> {
    if let Ok(h) = std::env::var("HOSTNAME")
        && !h.trim().is_empty()
    {
        return Some(h.trim().to_owned());
    }
    if let Ok(h) = fs::read_to_string("/etc/hostname")
        && !h.trim().is_empty()
    {
        return Some(h.trim().to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn credentials_save_and_load_with_0600_permissions() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("state").join("credentials.json");
        let creds = Credentials {
            sandbox_id: Uuid::new_v4(),
            sandbox_token: "sbx_tok_secret_123".to_owned(),
            server_url: "http://127.0.0.1:4100".to_owned(),
            project_id: Some(Uuid::new_v4()),
            ws_url: Some("ws://127.0.0.1:4100/api/v1/agents/ws".to_owned()),
            enrolled_at: Utc::now(),
        };

        creds.save(&path).unwrap();
        let loaded = Credentials::load(&path).unwrap().unwrap();
        assert_eq!(loaded, creds);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn normalize_proxy_supports_explicit_direct_disable() {
        assert_eq!(resolve_proxy_url(Some("none".to_owned())), None);
        assert_eq!(resolve_proxy_url(Some("direct".to_owned())), None);
        assert_eq!(resolve_proxy_url(Some("".to_owned())), None);
        assert_eq!(
            resolve_proxy_url(Some("http://127.0.0.1:3128".to_owned())),
            Some("http://127.0.0.1:3128".to_owned())
        );
    }
}
