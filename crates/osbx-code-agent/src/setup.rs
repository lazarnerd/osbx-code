use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use osbx_code_proto::{
    AgentSetupProfile, AgentToServer, InstructionBlock, McpServerConfig, McpTransport, SkillBundle,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::config::ensure_dir_mode;

pub const MARKER_START: &str = "<!-- osbx-code:start -->";
pub const MARKER_END: &str = "<!-- osbx-code:end -->";
pub const BRAIN_MCP_SERVER_NAME: &str = "osbx-brain";
pub const GORTEX_MCP_SERVER_NAME: &str = "gortex";

#[derive(Debug, Clone)]
pub struct SetupManager {
    home_dir: PathBuf,
    state_dir: PathBuf,
    local_brain_mcp_url: String,
    gortex_mcp_url: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SetupManifest {
    #[serde(default)]
    managed_mcp_servers: BTreeSet<String>,
    #[serde(default)]
    managed_skills: BTreeSet<String>,
}

impl SetupManager {
    pub fn new(
        home_dir: PathBuf,
        state_dir: PathBuf,
        local_brain_mcp_url: String,
        gortex_endpoint: &str,
    ) -> Self {
        let gortex_mcp_url = format!("{}/mcp", gortex_endpoint.trim_end_matches('/'));
        Self {
            home_dir,
            state_dir,
            local_brain_mcp_url,
            gortex_mcp_url,
        }
    }

    /// Applies an [`AgentSetupProfile`] pushed from the server via `ServerToAgent::SyncSetup`
    /// and returns the corresponding [`AgentToServer::SetupAck`].
    pub fn apply_setup(
        &self,
        profile: &AgentSetupProfile,
        brain_mcp_url_override: Option<&str>,
        gortex_available: bool,
    ) -> AgentToServer {
        match self.apply_setup_inner(profile, brain_mcp_url_override, gortex_available) {
            Ok(warnings) => AgentToServer::SetupAck {
                profile_version: profile.version,
                applied: true,
                warnings,
                error: None,
            },
            Err(err) => AgentToServer::SetupAck {
                profile_version: profile.version,
                applied: false,
                warnings: Vec::new(),
                error: Some(err.to_string()),
            },
        }
    }

    fn apply_setup_inner(
        &self,
        profile: &AgentSetupProfile,
        brain_mcp_url_override: Option<&str>,
        gortex_available: bool,
    ) -> Result<Vec<String>> {
        ensure_dir_mode(&self.state_dir, 0o700)?;
        let mut warnings = Vec::new();
        let prev_manifest = self.load_manifest();
        let mut next_manifest = SetupManifest::default();

        // 1. Build effective MCP server configs (always auto-wiring local Brain MCP bridge).
        let brain_url = brain_mcp_url_override
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.local_brain_mcp_url);

        let effective_mcps = self.build_effective_mcp_servers(profile, brain_url, gortex_available);
        for name in effective_mcps.keys() {
            next_manifest.managed_mcp_servers.insert(name.clone());
        }

        // Non-invasively merge into Claude Code (`~/.claude.json`)
        let claude_json_path = self.home_dir.join(".claude.json");
        merge_mcp_config_file(
            &claude_json_path,
            &effective_mcps,
            &prev_manifest.managed_mcp_servers,
            McpConfigFlavor::Claude,
        )
        .with_context(|| {
            format!(
                "failed to sync Claude MCP config at {}",
                claude_json_path.display()
            )
        })?;

        // Non-invasively merge into Antigravity (`~/.gemini/antigravity/mcp_config.json`)
        let agy_mcp_path = self
            .home_dir
            .join(".gemini")
            .join("antigravity")
            .join("mcp_config.json");
        merge_mcp_config_file(
            &agy_mcp_path,
            &effective_mcps,
            &prev_manifest.managed_mcp_servers,
            McpConfigFlavor::Agy,
        )
        .with_context(|| {
            format!(
                "failed to sync agy MCP config at {}",
                agy_mcp_path.display()
            )
        })?;

        // 2. Write marker-bounded instruction blocks into user-level harness config dirs
        //    (never touching tracked git repo files).
        let claude_md = self.home_dir.join(".claude").join("CLAUDE.md");
        sync_instruction_file(&claude_md, &profile.instructions, "claude")
            .with_context(|| format!("failed to sync instructions at {}", claude_md.display()))?;

        let agy_md = self.home_dir.join(".gemini").join("GEMINI.md");
        sync_instruction_file(&agy_md, &profile.instructions, "agy")
            .with_context(|| format!("failed to sync instructions at {}", agy_md.display()))?;

        // 3. Sync SKILL.md bundles into user-level skill discovery dirs
        let claude_skills_dir = self.home_dir.join(".claude").join("skills");
        let agy_skills_dir = self
            .home_dir
            .join(".gemini")
            .join("antigravity")
            .join("skills");

        for skill in &profile.skills {
            if !skill.enabled {
                continue;
            }
            let Some(safe_name) = sanitize_skill_name(&skill.name) else {
                warnings.push(format!("skipped skill with invalid name '{}'", skill.name));
                continue;
            };
            next_manifest.managed_skills.insert(safe_name.clone());
            let content = render_skill_md(skill);
            write_skill_file(&claude_skills_dir, &safe_name, &content)?;
            write_skill_file(&agy_skills_dir, &safe_name, &content)?;
        }

        // Clean up previously managed skills that were removed or disabled
        for old_skill in prev_manifest
            .managed_skills
            .difference(&next_manifest.managed_skills)
        {
            remove_skill_dir(&claude_skills_dir, old_skill);
            remove_skill_dir(&agy_skills_dir, old_skill);
        }

        // 4. Persist full profile & default presets in `<state_dir>/setup_profile.json`
        let profile_path = self.state_dir.join("setup_profile.json");
        let profile_json = serde_json::to_string_pretty(profile)?;
        fs::write(&profile_path, profile_json).with_context(|| {
            format!(
                "failed to persist setup profile at {}",
                profile_path.display()
            )
        })?;

        self.save_manifest(&next_manifest)?;

        Ok(warnings)
    }

    fn build_effective_mcp_servers(
        &self,
        profile: &AgentSetupProfile,
        brain_url: &str,
        gortex_available: bool,
    ) -> BTreeMap<String, McpServerConfig> {
        let mut servers = BTreeMap::new();

        for srv in &profile.mcp_servers {
            if !srv.enabled || srv.name.trim().is_empty() {
                continue;
            }
            servers.insert(srv.name.trim().to_owned(), srv.clone());
        }

        // Always auto-wire the local Brain MCP bridge unless explicitly overridden with the same name.
        servers.insert(
            BRAIN_MCP_SERVER_NAME.to_owned(),
            McpServerConfig {
                name: BRAIN_MCP_SERVER_NAME.to_owned(),
                transport: McpTransport::Http,
                url: Some(brain_url.to_owned()),
                command: None,
                args: Vec::new(),
                env: BTreeMap::new(),
                headers: BTreeMap::new(),
                enabled: true,
                managed: true,
            },
        );

        if profile.auto_wire_gortex_mcp
            && gortex_available
            && !servers.contains_key(GORTEX_MCP_SERVER_NAME)
        {
            servers.insert(
                GORTEX_MCP_SERVER_NAME.to_owned(),
                McpServerConfig {
                    name: GORTEX_MCP_SERVER_NAME.to_owned(),
                    transport: McpTransport::Http,
                    url: Some(self.gortex_mcp_url.clone()),
                    command: None,
                    args: Vec::new(),
                    env: BTreeMap::new(),
                    headers: BTreeMap::new(),
                    enabled: true,
                    managed: true,
                },
            );
        }

        servers
    }

    fn manifest_path(&self) -> PathBuf {
        self.state_dir.join("setup_manifest.json")
    }

    fn load_manifest(&self) -> SetupManifest {
        let path = self.manifest_path();
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    fn save_manifest(&self, manifest: &SetupManifest) -> Result<()> {
        let path = self.manifest_path();
        let data = serde_json::to_string_pretty(manifest)?;
        fs::write(&path, data)
            .with_context(|| format!("failed to write setup manifest at {}", path.display()))
    }
}

#[derive(Debug, Clone, Copy)]
enum McpConfigFlavor {
    Claude,
    Agy,
}

fn merge_mcp_config_file(
    path: &Path,
    managed_servers: &BTreeMap<String, McpServerConfig>,
    previously_managed: &BTreeSet<String>,
    flavor: McpConfigFlavor,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut root: Map<String, Value> = if path.exists() {
        let raw = fs::read_to_string(path)?;
        serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    } else {
        Map::new()
    };

    let mut mcp_map: Map<String, Value> = root
        .get("mcpServers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    // Remove previously osbx-code-managed entries that are no longer in the desired set
    for old_name in previously_managed {
        if !managed_servers.contains_key(old_name) {
            mcp_map.remove(old_name);
        }
    }

    // Upsert desired managed entries without disturbing any user-owned entries
    for (name, cfg) in managed_servers {
        mcp_map.insert(name.clone(), encode_mcp_entry(cfg, flavor));
    }

    root.insert("mcpServers".to_owned(), Value::Object(mcp_map));
    let serialized = serde_json::to_string_pretty(&Value::Object(root))?;
    fs::write(path, serialized)?;
    Ok(())
}

fn encode_mcp_entry(cfg: &McpServerConfig, flavor: McpConfigFlavor) -> Value {
    match cfg.transport {
        McpTransport::Stdio => {
            let mut obj = Map::new();
            if matches!(flavor, McpConfigFlavor::Claude) {
                obj.insert("type".to_owned(), json!("stdio"));
            }
            if let Some(cmd) = &cfg.command {
                obj.insert("command".to_owned(), json!(cmd));
            }
            if !cfg.args.is_empty() {
                obj.insert("args".to_owned(), json!(cfg.args));
            }
            if !cfg.env.is_empty() {
                obj.insert("env".to_owned(), json!(cfg.env));
            }
            Value::Object(obj)
        }
        McpTransport::Http | McpTransport::Sse => {
            let mut obj = Map::new();
            let transport_type = match cfg.transport {
                McpTransport::Http => "http",
                McpTransport::Sse => "sse",
                McpTransport::Stdio => "stdio",
            };
            match flavor {
                McpConfigFlavor::Claude => {
                    obj.insert("type".to_owned(), json!(transport_type));
                    if let Some(url) = &cfg.url {
                        obj.insert("url".to_owned(), json!(url));
                    }
                }
                McpConfigFlavor::Agy => {
                    obj.insert("type".to_owned(), json!(transport_type));
                    if let Some(url) = &cfg.url {
                        obj.insert("serverUrl".to_owned(), json!(url));
                        obj.insert("url".to_owned(), json!(url));
                    }
                }
            }
            if !cfg.headers.is_empty() {
                obj.insert("headers".to_owned(), json!(cfg.headers));
            }
            Value::Object(obj)
        }
    }
}

fn sync_instruction_file(
    path: &Path,
    instructions: &[InstructionBlock],
    target_harness: &str,
) -> Result<()> {
    let matching: Vec<&InstructionBlock> = instructions
        .iter()
        .filter(|b| {
            b.enabled
                && (b.target.eq_ignore_ascii_case("all")
                    || b.target.eq_ignore_ascii_case(target_harness))
        })
        .collect();

    let existing = if path.exists() {
        fs::read_to_string(path)?
    } else {
        if matching.is_empty() {
            return Ok(());
        }
        String::new()
    };

    let managed_body = if matching.is_empty() {
        None
    } else {
        let sections: Vec<String> = matching
            .iter()
            .map(|b| {
                if b.title.trim().is_empty() {
                    b.content.trim().to_owned()
                } else {
                    format!("## {}\n\n{}", b.title.trim(), b.content.trim())
                }
            })
            .collect();
        Some(sections.join("\n\n"))
    };

    let updated = apply_marker_block(&existing, managed_body.as_deref());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, updated)?;
    Ok(())
}

/// Replaces or inserts the `<!-- osbx-code:start --> ... <!-- osbx-code:end -->` managed block
/// while preserving all user content outside the markers.
pub fn apply_marker_block(existing: &str, managed_body: Option<&str>) -> String {
    let stripped = if let (Some(start_idx), Some(end_idx)) =
        (existing.find(MARKER_START), existing.find(MARKER_END))
        && start_idx <= end_idx
    {
        let before = existing[..start_idx].trim_end();
        let after = existing[end_idx + MARKER_END.len()..].trim_start();
        match (before.is_empty(), after.is_empty()) {
            (true, true) => String::new(),
            (false, true) => before.to_owned(),
            (true, false) => after.to_owned(),
            (false, false) => format!("{before}\n\n{after}"),
        }
    } else {
        existing.trim_end().to_owned()
    };

    match managed_body {
        None => {
            if stripped.is_empty() {
                String::new()
            } else {
                format!("{stripped}\n")
            }
        }
        Some(body) => {
            let block = format!("{MARKER_START}\n{}\n{MARKER_END}", body.trim());
            if stripped.is_empty() {
                format!("{block}\n")
            } else {
                format!("{stripped}\n\n{block}\n")
            }
        }
    }
}

fn sanitize_skill_name(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
        return None;
    }
    if trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn render_skill_md(skill: &SkillBundle) -> String {
    let trimmed = skill.content.trim();
    if trimmed.starts_with("---") {
        format!("{trimmed}\n")
    } else {
        format!(
            "---\nname: {}\ndescription: {}\n---\n\n{trimmed}\n",
            skill.name.trim(),
            skill.description.trim()
        )
    }
}

fn write_skill_file(skills_root: &Path, safe_name: &str, content: &str) -> Result<()> {
    let dir = skills_root.join(safe_name);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("SKILL.md"), content)?;
    Ok(())
}

fn remove_skill_dir(skills_root: &Path, safe_name: &str) {
    let dir = skills_root.join(safe_name);
    if dir.is_dir() {
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use osbx_code_proto::{HarnessPreset, PermissionMode};
    use tempfile::TempDir;
    use uuid::Uuid;

    #[test]
    fn setup_sync_merges_mcp_markers_skills_and_preserves_user_content() {
        let dir = TempDir::new().unwrap();
        let home = dir.path().join("home");
        let state = dir.path().join("state");
        fs::create_dir_all(&home).unwrap();

        // Pre-populate user-owned ~/.claude.json and ~/.claude/CLAUDE.md
        fs::write(
            home.join(".claude.json"),
            r#"{"theme":"dark","mcpServers":{"user-custom":{"type":"stdio","command":"my-mcp"}}}"#,
        )
        .unwrap();
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::write(
            home.join(".claude/CLAUDE.md"),
            "# My personal rules\nAlways write tests.\n",
        )
        .unwrap();

        let mgr = SetupManager::new(
            home.clone(),
            state.clone(),
            "http://127.0.0.1:7420/mcp".to_owned(),
            "http://127.0.0.1:7411",
        );

        let profile = AgentSetupProfile {
            id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            sandbox_id: None,
            version: 3,
            mcp_servers: vec![McpServerConfig {
                name: "docs-mcp".to_owned(),
                transport: McpTransport::Http,
                url: Some("https://docs.example.com/mcp".to_owned()),
                command: None,
                args: Vec::new(),
                env: BTreeMap::new(),
                headers: BTreeMap::new(),
                enabled: true,
                managed: true,
            }],
            instructions: vec![InstructionBlock {
                id: "inst-1".to_owned(),
                title: "Repo Conventions".to_owned(),
                target: "all".to_owned(),
                content: "Prefer cargo clippy -D warnings.".to_owned(),
                enabled: true,
            }],
            skills: vec![
                SkillBundle {
                    name: "rust-testing".to_owned(),
                    description: "Run cargo test".to_owned(),
                    content: "Always run `cargo test`.".to_owned(),
                    enabled: true,
                },
                SkillBundle {
                    name: "../evil".to_owned(),
                    description: "bad".to_owned(),
                    content: "nope".to_owned(),
                    enabled: true,
                },
            ],
            default_harness: Some("claude".to_owned()),
            harness_presets: vec![HarnessPreset {
                harness_id: "claude".to_owned(),
                model: Some("claude-sonnet-4-6".to_owned()),
                effort: None,
                permission_mode: PermissionMode::AcceptEdits,
                default_account_slot: Some("anthropic:work".to_owned()),
                allowed_account_slots: vec!["anthropic:work".to_owned()],
                extra_args: Vec::new(),
            }],
            auto_wire_brain_mcp: true,
            auto_wire_gortex_mcp: true,
            updated_at: Utc::now(),
        };

        let ack = mgr.apply_setup(&profile, None, true);
        match ack {
            AgentToServer::SetupAck {
                profile_version,
                applied,
                warnings,
                error,
            } => {
                assert_eq!(profile_version, 3);
                assert!(applied);
                assert!(error.is_none());
                assert_eq!(warnings.len(), 1); // ../evil skipped
            }
            other => panic!("unexpected ack: {other:?}"),
        }

        // Verify ~/.claude.json preserved user keys & user-custom MCP while adding osbx-brain, gortex, docs-mcp
        let claude_json: Value =
            serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(claude_json["theme"], "dark");
        assert_eq!(
            claude_json["mcpServers"]["user-custom"]["command"],
            "my-mcp"
        );
        assert_eq!(
            claude_json["mcpServers"]["osbx-brain"]["url"],
            "http://127.0.0.1:7420/mcp"
        );
        assert_eq!(
            claude_json["mcpServers"]["gortex"]["url"],
            "http://127.0.0.1:7411/mcp"
        );
        assert_eq!(
            claude_json["mcpServers"]["docs-mcp"]["url"],
            "https://docs.example.com/mcp"
        );

        // Verify agy mcp_config.json
        let agy_json: Value = serde_json::from_str(
            &fs::read_to_string(home.join(".gemini/antigravity/mcp_config.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            agy_json["mcpServers"]["osbx-brain"]["serverUrl"],
            "http://127.0.0.1:7420/mcp"
        );

        // Verify marker-bounded instructions preserved user content
        let claude_md = fs::read_to_string(home.join(".claude/CLAUDE.md")).unwrap();
        assert!(claude_md.contains("# My personal rules"));
        assert!(claude_md.contains(MARKER_START));
        assert!(claude_md.contains("Prefer cargo clippy -D warnings."));
        assert!(claude_md.contains(MARKER_END));

        // Verify skill files written
        assert!(home.join(".claude/skills/rust-testing/SKILL.md").exists());
        assert!(
            home.join(".gemini/antigravity/skills/rust-testing/SKILL.md")
                .exists()
        );

        // Re-sync with docs-mcp and rust-testing removed: verify managed cleanup preserves user-custom!
        let mut profile2 = profile.clone();
        profile2.version = 4;
        profile2.mcp_servers.clear();
        profile2.skills.clear();
        profile2.instructions.clear();
        let ack2 = mgr.apply_setup(&profile2, None, false);
        assert!(matches!(
            ack2,
            AgentToServer::SetupAck { applied: true, .. }
        ));

        let claude_json2: Value =
            serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
        assert!(claude_json2["mcpServers"].get("user-custom").is_some());
        assert!(claude_json2["mcpServers"].get("osbx-brain").is_some());
        assert!(claude_json2["mcpServers"].get("docs-mcp").is_none());
        assert!(claude_json2["mcpServers"].get("gortex").is_none());
        assert!(!home.join(".claude/skills/rust-testing/SKILL.md").exists());

        let claude_md2 = fs::read_to_string(home.join(".claude/CLAUDE.md")).unwrap();
        assert!(claude_md2.contains("# My personal rules"));
        assert!(!claude_md2.contains(MARKER_START));
    }
}
