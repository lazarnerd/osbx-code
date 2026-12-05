use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use osbx_code_proto::{HarnessCapabilities, HarnessInfo, SecretAccountSlot};
use serde::Deserialize;
use tracing::debug;

use crate::gortex::is_executable;
use crate::harness::HarnessRegistry;

#[derive(Debug, Clone)]
pub struct DiscoveryConfig {
    pub relay_harnesses_dir: PathBuf,
    pub opt_harnesses_dir: PathBuf,
    pub path_dirs: Vec<PathBuf>,
    pub secret_slot_files: Vec<PathBuf>,
    pub secret_slot_env_override: Option<String>,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        let path_dirs = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();

        Self {
            relay_harnesses_dir: PathBuf::from("/etc/relay/harnesses.d"),
            opt_harnesses_dir: PathBuf::from("/opt/harnesses"),
            path_dirs,
            secret_slot_files: vec![
                PathBuf::from("/etc/osbx/secret-slots.json"),
                PathBuf::from("/run/osbx/secret-slots.json"),
                PathBuf::from("/etc/relay/secret-slots.json"),
            ],
            secret_slot_env_override: None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct RelayHarnessDescriptor {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default, alias = "binary_path", alias = "command", alias = "exec")]
    binary: Option<String>,
    #[serde(default)]
    protocol: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    models: Vec<String>,
}

#[derive(Debug, Clone)]
struct CandidateHarness {
    id: String,
    name: Option<String>,
    binary_path: PathBuf,
    protocol: Option<String>,
    version: Option<String>,
    models: Vec<String>,
}

/// Scans `/etc/relay/harnesses.d/*.yaml`, `/opt/harnesses/*/bin`,
/// `/opt/harnesses/*/node_modules/.bin`, and `PATH`, probing any matched harnesses.
pub async fn discover_harnesses(
    config: &DiscoveryConfig,
    registry: &HarnessRegistry,
) -> Vec<HarnessInfo> {
    let mut candidates: BTreeMap<String, CandidateHarness> = BTreeMap::new();

    // 1. Scan `/etc/relay/harnesses.d/*.yaml` (highest priority metadata)
    for desc in scan_relay_descriptors(&config.relay_harnesses_dir) {
        let id = desc
            .id
            .or_else(|| desc.name.as_deref().map(normalize_harness_id))
            .unwrap_or_default();
        if id.is_empty() {
            continue;
        }
        if let Some(bin_raw) = desc.binary
            && let Some(resolved) = resolve_binary_path(&bin_raw, config)
        {
            candidates.insert(
                id.clone(),
                CandidateHarness {
                    id,
                    name: desc.name,
                    binary_path: resolved,
                    protocol: desc.protocol,
                    version: desc.version,
                    models: desc.models,
                },
            );
        }
    }

    // 2. Scan `/opt/harnesses/*/bin`, `/opt/harnesses/*/node_modules/.bin`, and `PATH`
    // for known harness binaries (currently `claude` and `agy`).
    let mut search_dirs = collect_opt_harness_bin_dirs(&config.opt_harnesses_dir);
    search_dirs.extend(config.path_dirs.iter().cloned());

    for (harness_id, bin_names) in [("claude", &["claude"][..]), ("agy", &["agy"][..])] {
        if candidates.contains_key(harness_id) {
            continue;
        }
        if let Some(found) = find_first_executable(&search_dirs, bin_names) {
            candidates.insert(
                harness_id.to_owned(),
                CandidateHarness {
                    id: harness_id.to_owned(),
                    name: None,
                    binary_path: found,
                    protocol: None,
                    version: None,
                    models: Vec::new(),
                },
            );
        }
    }

    // 3. Probe each discovered candidate through its registered HarnessAdapter
    let mut results = Vec::new();
    for (_id, cand) in candidates {
        if let Some(adapter) = registry.get(&cand.id) {
            let probe_res = adapter.probe(&cand.binary_path).await;
            let (version, mut capabilities) = match probe_res {
                Ok(res) => (res.version.or(cand.version), res.capabilities),
                Err(err) => {
                    debug!(harness = %cand.id, "harness probe failed: {err}");
                    (cand.version, HarnessCapabilities::default())
                }
            };
            if !cand.models.is_empty() {
                for m in cand.models {
                    if !capabilities.models.contains(&m) {
                        capabilities.models.push(m);
                    }
                }
            }
            results.push(HarnessInfo {
                id: cand.id,
                name: cand
                    .name
                    .unwrap_or_else(|| adapter.display_name().to_owned()),
                version,
                binary_path: cand.binary_path.to_string_lossy().to_string(),
                protocol: cand
                    .protocol
                    .unwrap_or_else(|| adapter.protocol().to_owned()),
                available: true,
                capabilities,
            });
        } else {
            // Discovered via relay descriptor even if no built-in adapter exists yet
            results.push(HarnessInfo {
                id: cand.id.clone(),
                name: cand.name.unwrap_or(cand.id),
                version: cand.version,
                binary_path: cand.binary_path.to_string_lossy().to_string(),
                protocol: cand.protocol.unwrap_or_else(|| "unknown".to_owned()),
                available: true,
                capabilities: HarnessCapabilities {
                    models: cand.models,
                    ..Default::default()
                },
            });
        }
    }

    results
}

fn scan_relay_descriptors(dir: &Path) -> Vec<RelayHarnessDescriptor> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
                ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml")
            })
        })
        .collect();
    files.sort();

    let mut out = Vec::new();
    for file in files {
        match fs::read_to_string(&file) {
            Ok(raw) => match serde_yaml::from_str::<RelayHarnessDescriptor>(&raw) {
                Ok(desc) => out.push(desc),
                Err(err) => debug!(path = %file.display(), "ignoring invalid harness yaml: {err}"),
            },
            Err(err) => debug!(path = %file.display(), "failed to read harness yaml: {err}"),
        }
    }
    out
}

fn collect_opt_harness_bin_dirs(opt_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(opt_dir) else {
        return Vec::new();
    };
    let mut subdirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subdirs.sort();

    let mut dirs = Vec::new();
    for sub in subdirs {
        let bin = sub.join("bin");
        if bin.is_dir() {
            dirs.push(bin);
        }
        let nm_bin = sub.join("node_modules").join(".bin");
        if nm_bin.is_dir() {
            dirs.push(nm_bin);
        }
    }
    dirs
}

fn resolve_binary_path(raw: &str, config: &DiscoveryConfig) -> Option<PathBuf> {
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        return is_executable(&p).then_some(p);
    }
    let mut dirs = collect_opt_harness_bin_dirs(&config.opt_harnesses_dir);
    dirs.extend(config.path_dirs.iter().cloned());
    find_first_executable(&dirs, &[raw])
}

fn find_first_executable(dirs: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    for dir in dirs {
        for name in names {
            let candidate = dir.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn normalize_harness_id(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    if lower.contains("claude") {
        "claude".to_owned()
    } else if lower == "agy" || lower.contains("antigravity") {
        "agy".to_owned()
    } else {
        lower.replace(' ', "-")
    }
}

/// Detects available `osbx` secret account slots from non-secret slot metadata env vars and
/// config files. Strictly NEVER reads or transmits raw secret values or provider API keys.
pub fn discover_secret_slots(config: &DiscoveryConfig) -> Vec<SecretAccountSlot> {
    let mut slots: Vec<SecretAccountSlot> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // 1. Metadata files (e.g. /etc/osbx/secret-slots.json)
    for file in &config.secret_slot_files {
        if let Ok(raw) = fs::read_to_string(file) {
            for slot in parse_slot_spec(&raw) {
                if seen.insert(slot.slot.clone()) {
                    slots.push(slot);
                }
            }
        }
    }

    // 2. Non-secret slot list environment variables
    if let Some(override_val) = &config.secret_slot_env_override {
        for slot in parse_slot_spec(override_val) {
            if seen.insert(slot.slot.clone()) {
                slots.push(slot);
            }
        }
    } else {
        for key in [
            "OSBX_SECRET_SLOTS",
            "OSBX_ACCOUNT_SLOTS",
            "OSBX_PROXY_ACCOUNTS",
        ] {
            if let Ok(raw) = std::env::var(key) {
                for slot in parse_slot_spec(&raw) {
                    if seen.insert(slot.slot.clone()) {
                        slots.push(slot);
                    }
                }
            }
        }
    }

    // Ensure at least the first slot per provider is marked default if none explicitly marked
    let mut providers_with_default: HashSet<String> = slots
        .iter()
        .filter(|s| s.is_default)
        .map(|s| s.provider.clone())
        .collect();

    for slot in &mut slots {
        if !providers_with_default.contains(&slot.provider) {
            slot.is_default = true;
            providers_with_default.insert(slot.provider.clone());
        }
    }

    slots
}

#[derive(Debug, Deserialize)]
struct SlotFileEntry {
    #[serde(default)]
    slot: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default, alias = "account")]
    account_name: Option<String>,
    #[serde(default)]
    proxy_username: Option<String>,
    #[serde(default)]
    is_default: bool,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum SlotFilePayload {
    List(Vec<SlotFileEntry>),
    Strings(Vec<String>),
    Wrapped { slots: Vec<SlotFileEntry> },
}

pub fn parse_slot_spec(raw: &str) -> Vec<SecretAccountSlot> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    if (trimmed.starts_with('[') || trimmed.starts_with('{'))
        && let Ok(payload) = serde_json::from_str::<SlotFilePayload>(trimmed)
    {
        return match payload {
            SlotFilePayload::List(entries) => {
                entries.into_iter().filter_map(entry_to_slot).collect()
            }
            SlotFilePayload::Wrapped { slots } => {
                slots.into_iter().filter_map(entry_to_slot).collect()
            }
            SlotFilePayload::Strings(names) => names
                .into_iter()
                .filter_map(|s| parse_single_slot_token(&s))
                .collect(),
        };
    }

    // Comma / semicolon / whitespace separated tokens like "anthropic:personal,anthropic:work"
    trimmed
        .split([',', ';', '\n'])
        .filter_map(|tok| parse_single_slot_token(tok.trim()))
        .collect()
}

fn entry_to_slot(entry: SlotFileEntry) -> Option<SecretAccountSlot> {
    // Deliberately ignore any unknown secret value fields (struct does not capture them).
    if let Some(slot_str) = entry.slot {
        let mut parsed = parse_single_slot_token(&slot_str)?;
        if let Some(p) = entry.provider {
            parsed.provider = p;
        }
        if let Some(a) = entry.account_name {
            parsed.account_name = a;
        }
        if let Some(u) = entry.proxy_username {
            parsed.proxy_username = u;
        }
        parsed.is_default = entry.is_default;
        return Some(parsed);
    }

    let provider = entry.provider.unwrap_or_else(|| "default".to_owned());
    let account_name = entry.account_name?;
    let slot = format!("{provider}:{account_name}");
    let proxy_username = entry.proxy_username.unwrap_or_else(|| account_name.clone());

    Some(SecretAccountSlot {
        slot,
        provider,
        account_name,
        proxy_username,
        is_default: entry.is_default,
    })
}

fn parse_single_slot_token(token: &str) -> Option<SecretAccountSlot> {
    let cleaned = token.trim();
    if cleaned.is_empty() {
        return None;
    }
    // Reject anything that looks like a key=value secret leak
    if cleaned.contains('=') {
        return None;
    }

    let (provider, account_name) = match cleaned.split_once(':') {
        Some((p, a)) if !p.trim().is_empty() && !a.trim().is_empty() => {
            (p.trim().to_owned(), a.trim().to_owned())
        }
        _ => ("default".to_owned(), cleaned.to_owned()),
    };

    Some(SecretAccountSlot {
        slot: format!("{provider}:{account_name}"),
        provider,
        account_name: account_name.clone(),
        proxy_username: account_name,
        is_default: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn create_fake_executable(path: &Path, script: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[tokio::test]
    async fn discovers_harnesses_from_relay_yaml_and_opt_harnesses() {
        let dir = TempDir::new().unwrap();
        let relay_dir = dir.path().join("relay");
        let opt_dir = dir.path().join("opt");
        fs::create_dir_all(&relay_dir).unwrap();

        let claude_bin = opt_dir.join("claude/node_modules/.bin/claude");
        create_fake_executable(&claude_bin, "#!/bin/sh\necho '1.2.3 (Claude Code)'\n");

        let agy_bin = opt_dir.join("agy/bin/agy");
        create_fake_executable(&agy_bin, "#!/bin/sh\necho 'agy 0.5.0'\n");

        fs::write(
            relay_dir.join("claude.yaml"),
            format!(
                "id: claude\nname: Claude Code\nbinary: {}\nmodels:\n  - claude-sonnet-4-6\n",
                claude_bin.display()
            ),
        )
        .unwrap();

        let cfg = DiscoveryConfig {
            relay_harnesses_dir: relay_dir,
            opt_harnesses_dir: opt_dir,
            path_dirs: Vec::new(),
            secret_slot_files: Vec::new(),
            secret_slot_env_override: Some("anthropic:personal,anthropic:work".to_owned()),
        };

        let registry = HarnessRegistry::new();
        let harnesses = discover_harnesses(&cfg, &registry).await;

        assert_eq!(harnesses.len(), 2);
        let claude = harnesses.iter().find(|h| h.id == "claude").unwrap();
        assert_eq!(claude.protocol, "stream-json");
        assert!(
            claude
                .capabilities
                .models
                .contains(&"claude-sonnet-4-6".to_owned())
        );
        assert_eq!(claude.version.as_deref(), Some("1.2.3 (Claude Code)"));

        let agy = harnesses.iter().find(|h| h.id == "agy").unwrap();
        assert_eq!(agy.protocol, "acp");
        assert_eq!(agy.version.as_deref(), Some("agy 0.5.0"));

        let slots = discover_secret_slots(&cfg);
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[0].slot, "anthropic:personal");
        assert_eq!(slots[0].proxy_username, "personal");
        assert!(slots[0].is_default);
        assert_eq!(slots[1].slot, "anthropic:work");
        assert!(!slots[1].is_default);
    }

    #[test]
    fn secret_slot_parser_ignores_secret_value_fields_and_key_value_pairs() {
        let json = r#"{
            "slots": [
                {
                    "provider": "anthropic",
                    "account": "work",
                    "proxy_username": "work",
                    "api_key": "sk-ant-MUST-NEVER-BE-READ",
                    "is_default": true
                }
            ]
        }"#;
        let slots = parse_slot_spec(json);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].slot, "anthropic:work");
        assert_eq!(slots[0].proxy_username, "work");
        assert!(slots[0].is_default);

        // Reject raw KEY=VALUE env-style leaks
        let rejected = parse_slot_spec("ANTHROPIC_API_KEY=sk-123,anthropic:personal");
        assert_eq!(rejected.len(), 1);
        assert_eq!(rejected[0].slot, "anthropic:personal");
    }
}
