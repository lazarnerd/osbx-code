use anyhow::Result;
use clap::Parser;
use osbx_code_agent::config::{
    AGENT_VERSION, AgentConfig, Cli, Command, Credentials, read_running_pid,
};
use osbx_code_agent::git::GitManager;
use osbx_code_agent::gortex::GortexBridge;
use osbx_code_agent::harness::HarnessRegistry;
use osbx_code_agent::harness::discovery::{
    DiscoveryConfig, discover_harnesses, discover_secret_slots,
};
use osbx_code_agent::ws_client::{ensure_enrolled, run_daemon};
use serde_json::json;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("osbx_code_agent=info,warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();

    let cli = Cli::parse();
    let config = AgentConfig::from_args(cli.common);

    match cli.command {
        Command::Daemon => run_daemon(config).await,
        Command::Enroll { force } => {
            let creds = ensure_enrolled(&config, force).await?;
            println!(
                "Enrolled sandbox '{}' (id={}) against {}",
                config.sandbox_name, creds.sandbox_id, creds.server_url
            );
            println!(
                "Credentials saved to {}",
                config.credentials_path().display()
            );
            Ok(())
        }
        Command::Status { json: as_json } => print_status(&config, as_json).await,
    }
}

async fn print_status(config: &AgentConfig, as_json: bool) -> Result<()> {
    let creds = Credentials::load(&config.credentials_path())?;
    let daemon_pid = read_running_pid(&config.pid_path());
    let gortex = GortexBridge::new(&config.gortex_url)?;
    let gortex_status = gortex.probe_status().await;
    let git = GitManager::new(
        config.workspace_dir.clone(),
        config.worktrees_dir(),
        Some(gortex),
    );
    let git_meta = git.collect_git_metadata().await;

    let discovery_cfg = DiscoveryConfig::default();
    let registry = HarnessRegistry::new();
    let harnesses = discover_harnesses(&discovery_cfg, &registry).await;
    let secret_slots = discover_secret_slots(&discovery_cfg);

    if as_json {
        let payload = json!({
            "agent_version": AGENT_VERSION,
            "sandbox_name": config.sandbox_name,
            "state_dir": config.state_dir,
            "workspace_dir": config.workspace_dir,
            "proxy_url": config.proxy_url,
            "mcp_bridge_url": config.mcp_bridge_url(),
            "daemon_running": daemon_pid.is_some(),
            "daemon_pid": daemon_pid,
            "enrolled": creds.is_some(),
            "sandbox_id": creds.as_ref().map(|c| c.sandbox_id),
            "server_url": creds.as_ref().map(|c| &c.server_url).or(config.server_url.as_ref()),
            "enrolled_at": creds.as_ref().map(|c| c.enrolled_at),
            "git": git_meta,
            "harnesses": harnesses,
            "secret_slots": secret_slots,
            "gortex": gortex_status,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(());
    }

    println!("osbx-code-agent v{AGENT_VERSION}");
    println!("  Sandbox name : {}", config.sandbox_name);
    println!("  State dir    : {}", config.state_dir.display());
    println!("  Workspace    : {}", config.workspace_dir.display());
    println!("  MCP bridge   : {}", config.mcp_bridge_url());
    println!(
        "  Proxy        : {}",
        config.proxy_url.as_deref().unwrap_or("direct (none)")
    );
    match daemon_pid {
        Some(pid) => println!("  Daemon       : running (pid {pid})"),
        None => println!("  Daemon       : not running"),
    }
    match creds {
        Some(c) => {
            println!("  Enrolled     : yes (sandbox_id={})", c.sandbox_id);
            println!("  Server URL   : {}", c.server_url);
            println!("  Enrolled at  : {}", c.enrolled_at);
        }
        None => {
            println!("  Enrolled     : no (run `osbx-code-agent enroll` or start `daemon`)");
        }
    }
    println!(
        "  Harnesses    : {}",
        if harnesses.is_empty() {
            "none detected".to_owned()
        } else {
            harnesses
                .iter()
                .map(|h| format!("{} ({})", h.id, h.binary_path))
                .collect::<Vec<_>>()
                .join(", ")
        }
    );
    println!(
        "  Secret slots : {}",
        if secret_slots.is_empty() {
            "none detected".to_owned()
        } else {
            secret_slots
                .iter()
                .map(|s| s.slot.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }
    );
    println!(
        "  Gortex       : available={}, running={}, hook_mode={}",
        gortex_status.available, gortex_status.running, gortex_status.hook_mode
    );
    if let Some(gm) = git_meta {
        println!(
            "  Git          : repo={}, branch={}, dirty={}",
            gm.is_git_repo,
            gm.branch.as_deref().unwrap_or("-"),
            gm.dirty
        );
    }

    Ok(())
}
