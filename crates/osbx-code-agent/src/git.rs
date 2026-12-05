use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use chrono::{DateTime, Utc};
use osbx_code_proto::{
    GitCommitEntry, GitDiffFile, GitDiffResponse, GitFileStatus, GitLogResponse, GitMetadata,
    GitStatusResponse, ListTreeResponse, ReadFileResponse, RpcError, TreeEntry, TreeEntryKind,
    WorktreeInfo,
};
use sha2::{Digest, Sha256};
use tokio::process::Command;
use uuid::Uuid;

use crate::gortex::GortexBridge;

const DEFAULT_MAX_DIFF_BYTES: usize = 512 * 1024;
const DEFAULT_MAX_FILE_BYTES: usize = 512 * 1024;
const DEFAULT_MAX_TREE_ENTRIES: usize = 2000;
const DEFAULT_MAX_TREE_DEPTH: u32 = 8;

#[derive(Debug, Clone)]
pub struct GitManager {
    workspace_dir: PathBuf,
    worktrees_dir: PathBuf,
    gortex: Option<GortexBridge>,
}

impl GitManager {
    pub fn new(
        workspace_dir: PathBuf,
        worktrees_dir: PathBuf,
        gortex: Option<GortexBridge>,
    ) -> Self {
        Self {
            workspace_dir,
            worktrees_dir,
            gortex,
        }
    }

    pub fn workspace_dir(&self) -> &Path {
        &self.workspace_dir
    }

    pub fn worktrees_dir(&self) -> &Path {
        &self.worktrees_dir
    }

    /// Collects high-level git metadata for `Hello` / `InventoryUpdated`.
    pub async fn collect_git_metadata(&self) -> Option<GitMetadata> {
        if !self.workspace_dir.exists() {
            return None;
        }
        let repo_root = match run_git(&self.workspace_dir, &["rev-parse", "--show-toplevel"]).await
        {
            Ok(root) => root.trim().to_owned(),
            Err(_) => {
                return Some(GitMetadata {
                    is_git_repo: false,
                    ..Default::default()
                });
            }
        };

        let remote_url = run_git(&self.workspace_dir, &["remote", "get-url", "origin"])
            .await
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());

        let branch = run_git(&self.workspace_dir, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && s != "HEAD");

        let head_sha = run_git(&self.workspace_dir, &["rev-parse", "HEAD"])
            .await
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());

        let dirty = run_git(&self.workspace_dir, &["status", "--porcelain"])
            .await
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);

        Some(GitMetadata {
            is_git_repo: true,
            repo_root: Some(repo_root),
            remote_url,
            branch,
            head_sha,
            dirty,
        })
    }

    /// Validates that a requested working directory lies within either `workspace_dir` or `worktrees_dir`.
    pub fn validate_cwd(&self, cwd: &str) -> Result<PathBuf, RpcError> {
        let requested = if cwd.trim().is_empty() || cwd == "." {
            self.workspace_dir.clone()
        } else {
            let p = PathBuf::from(cwd);
            if p.is_absolute() {
                p
            } else {
                self.workspace_dir.join(p)
            }
        };

        let canonical = fs::canonicalize(&requested).map_err(|err| {
            RpcError::new(
                "invalid_path",
                format!("failed to resolve cwd '{}': {err}", requested.display()),
            )
        })?;

        if !self.is_within_allowed_roots(&canonical) {
            return Err(RpcError::new(
                "path_outside_workspace",
                format!(
                    "path '{}' is outside allowed workspace/worktree roots",
                    canonical.display()
                ),
            ));
        }

        Ok(canonical)
    }

    fn is_within_allowed_roots(&self, canonical_path: &Path) -> bool {
        let mut roots = Vec::new();
        if let Ok(ws) = fs::canonicalize(&self.workspace_dir) {
            roots.push(ws);
        }
        if let Ok(wt) = fs::canonicalize(&self.worktrees_dir) {
            roots.push(wt);
        }
        roots.iter().any(|root| canonical_path.starts_with(root))
    }

    /// Safely resolves a path relative to a validated `cwd`, defeating `..` and symlink traversal.
    fn resolve_safe_path(&self, cwd: &Path, sub_path: &str) -> Result<PathBuf, RpcError> {
        let raw = Path::new(sub_path);
        for comp in raw.components() {
            if matches!(comp, Component::ParentDir) {
                return Err(RpcError::new(
                    "path_traversal",
                    format!("path traversal is not allowed: '{sub_path}'"),
                ));
            }
        }
        let candidate = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            cwd.join(raw)
        };
        let canonical = fs::canonicalize(&candidate).map_err(|err| {
            RpcError::new(
                "not_found",
                format!("path '{}' could not be resolved: {err}", sub_path),
            )
        })?;
        if !canonical.starts_with(cwd) {
            return Err(RpcError::new(
                "path_outside_root",
                format!("path '{sub_path}' escapes root '{}'", cwd.display()),
            ));
        }
        Ok(canonical)
    }

    pub async fn create_worktree(
        &self,
        thread_id: Uuid,
        branch: &str,
        base_ref: Option<&str>,
        requested_path: Option<&str>,
        track_with_gortex: bool,
    ) -> Result<WorktreeInfo, RpcError> {
        validate_git_ref_name(branch)?;
        if let Some(base) = base_ref {
            validate_git_ref_name(base)?;
        }

        fs::create_dir_all(&self.worktrees_dir).map_err(|err| {
            RpcError::new(
                "io_error",
                format!(
                    "failed to create worktrees dir '{}': {err}",
                    self.worktrees_dir.display()
                ),
            )
        })?;

        let canonical_wt_root = fs::canonicalize(&self.worktrees_dir).map_err(|err| {
            RpcError::new(
                "io_error",
                format!("failed to canonicalize worktrees dir: {err}"),
            )
        })?;

        let target_path = if let Some(custom) = requested_path {
            let p = PathBuf::from(custom);
            if p.components().any(|c| matches!(c, Component::ParentDir)) {
                return Err(RpcError::new(
                    "path_traversal",
                    format!("invalid worktree path: '{custom}'"),
                ));
            }
            let full = if p.is_absolute() {
                p
            } else {
                canonical_wt_root.join(p)
            };
            if !full.starts_with(&canonical_wt_root) {
                return Err(RpcError::new(
                    "path_outside_worktrees",
                    format!(
                        "worktree path '{}' must reside under '{}'",
                        full.display(),
                        canonical_wt_root.display()
                    ),
                ));
            }
            full
        } else {
            canonical_wt_root.join(thread_id.to_string())
        };

        let target_str = target_path.to_string_lossy().to_string();
        let mut args: Vec<&str> = vec!["worktree", "add", "-b", branch, &target_str];
        if let Some(base) = base_ref
            && !base.trim().is_empty()
        {
            args.push(base);
        }

        // If branch already exists, fall back to checking it out without `-b`
        let add_res = run_git(&self.workspace_dir, &args).await;
        if let Err(first_err) = add_res {
            if first_err.message.contains("already exists") {
                run_git(
                    &self.workspace_dir,
                    &["worktree", "add", &target_str, branch],
                )
                .await?;
            } else {
                return Err(first_err);
            }
        }

        if track_with_gortex && let Some(gortex) = &self.gortex {
            gortex.track_path_nonfatal(&target_path).await;
        }

        let head_sha = run_git(&target_path, &["rev-parse", "HEAD"])
            .await
            .ok()
            .map(|s| s.trim().to_owned());

        Ok(WorktreeInfo {
            path: target_str,
            branch: Some(branch.to_owned()),
            head_sha,
            is_main: false,
            is_bare: false,
            is_detached: false,
            thread_id: Some(thread_id),
        })
    }

    pub async fn remove_worktree(&self, path: &str, force: bool) -> Result<(), RpcError> {
        let canonical = self.validate_cwd(path)?;
        let ws_canonical = fs::canonicalize(&self.workspace_dir).map_err(|err| {
            RpcError::new("io_error", format!("failed to resolve workspace: {err}"))
        })?;
        if canonical == ws_canonical {
            return Err(RpcError::new(
                "forbidden",
                "refusing to remove the main workspace root as a worktree",
            ));
        }

        let canonical_str = canonical.to_string_lossy().to_string();
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(&canonical_str);
        run_git(&self.workspace_dir, &args).await?;
        Ok(())
    }

    pub async fn list_worktrees(&self) -> Result<Vec<WorktreeInfo>, RpcError> {
        let out = run_git(&self.workspace_dir, &["worktree", "list", "--porcelain"]).await?;
        Ok(parse_worktree_porcelain(&out, &self.worktrees_dir))
    }

    pub async fn git_status(&self, cwd: &str) -> Result<GitStatusResponse, RpcError> {
        let dir = self.validate_cwd(cwd)?;
        let raw = run_git(
            &dir,
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                "--untracked-files=all",
            ],
        )
        .await?;

        let mut resp = parse_status_v2(&raw);

        // Enrich tracked changed files with additions/deletions from numstat
        let mut stats: HashMap<String, (u32, u32)> = HashMap::new();
        for numstat_args in [
            &["diff", "--numstat"][..],
            &["diff", "--cached", "--numstat"][..],
        ] {
            if let Ok(ns) = run_git(&dir, numstat_args).await {
                for line in ns.lines() {
                    let mut parts = line.split('\t');
                    let Some(add_s) = parts.next() else { continue };
                    let Some(del_s) = parts.next() else { continue };
                    let Some(path) = parts.next() else { continue };
                    let add = add_s.parse::<u32>().unwrap_or(0);
                    let del = del_s.parse::<u32>().unwrap_or(0);
                    let entry = stats.entry(path.to_owned()).or_insert((0, 0));
                    entry.0 = entry.0.saturating_add(add);
                    entry.1 = entry.1.saturating_add(del);
                }
            }
        }

        for file in &mut resp.files {
            if let Some((add, del)) = stats.get(&file.path) {
                file.additions = Some(*add);
                file.deletions = Some(*del);
            }
        }

        resp.dirty = !resp.files.is_empty();
        Ok(resp)
    }

    pub async fn git_diff(
        &self,
        cwd: &str,
        base_ref: Option<&str>,
        staged: bool,
        paths: &[String],
        max_bytes: Option<usize>,
    ) -> Result<GitDiffResponse, RpcError> {
        let dir = self.validate_cwd(cwd)?;
        if let Some(base) = base_ref {
            validate_git_ref_name(base)?;
        }
        for p in paths {
            if p.starts_with('-')
                || Path::new(p)
                    .components()
                    .any(|c| matches!(c, Component::ParentDir))
            {
                return Err(RpcError::new(
                    "invalid_path",
                    format!("invalid diff path filter: '{p}'"),
                ));
            }
        }

        let mut args: Vec<String> = vec!["diff".to_owned(), "--no-color".to_owned()];
        if staged {
            args.push("--cached".to_owned());
        }
        if let Some(base) = base_ref
            && !base.trim().is_empty()
        {
            args.push(base.to_owned());
        }
        if !paths.is_empty() {
            args.push("--".to_owned());
            args.extend(paths.iter().cloned());
        }

        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let full_diff = run_git(&dir, &arg_refs).await?;
        let limit = max_bytes.unwrap_or(DEFAULT_MAX_DIFF_BYTES);
        let (unified_diff, truncated) = truncate_utf8(&full_diff, limit);
        let files = parse_unified_diff_files(&unified_diff);

        Ok(GitDiffResponse {
            unified_diff,
            files,
            truncated,
        })
    }

    pub async fn git_log(
        &self,
        cwd: &str,
        limit: u32,
        ref_name: Option<&str>,
    ) -> Result<GitLogResponse, RpcError> {
        let dir = self.validate_cwd(cwd)?;
        if let Some(r) = ref_name {
            validate_git_ref_name(r)?;
        }

        let limit_clamped = limit.clamp(1, 500).to_string();
        let format_arg = "--format=%H%x1f%h%x1f%an%x1f%ae%x1f%aI%x1f%s%x1f%b%x1e";
        let mut args = vec!["log", "-n", &limit_clamped, format_arg];
        if let Some(r) = ref_name
            && !r.trim().is_empty()
        {
            args.push(r);
        }

        let output = match run_git(&dir, &args).await {
            Ok(o) => o,
            Err(err) if err.message.contains("does not have any commits") => {
                return Ok(GitLogResponse {
                    commits: Vec::new(),
                });
            }
            Err(err) => return Err(err),
        };

        let mut commits = Vec::new();
        for rec in output.split('\x1e') {
            let trimmed = rec.trim();
            if trimmed.is_empty() {
                continue;
            }
            let fields: Vec<&str> = trimmed.split('\x1f').collect();
            if fields.len() < 6 {
                continue;
            }
            let committed_at = DateTime::parse_from_rfc3339(fields[4])
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now());
            let body = fields
                .get(6)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_owned);

            commits.push(GitCommitEntry {
                sha: fields[0].to_owned(),
                short_sha: fields[1].to_owned(),
                author_name: fields[2].to_owned(),
                author_email: fields[3].to_owned(),
                committed_at,
                subject: fields[5].to_owned(),
                body,
            });
        }

        Ok(GitLogResponse { commits })
    }

    pub async fn read_file(
        &self,
        cwd: &str,
        path: &str,
        start_line: Option<u32>,
        end_line: Option<u32>,
        max_bytes: Option<usize>,
    ) -> Result<ReadFileResponse, RpcError> {
        let dir = self.validate_cwd(cwd)?;
        let full_path = self.resolve_safe_path(&dir, path)?;
        let meta = fs::metadata(&full_path)
            .map_err(|err| RpcError::new("io_error", format!("failed to stat '{path}': {err}")))?;
        if !meta.is_file() {
            return Err(RpcError::new(
                "not_a_file",
                format!("path '{path}' is not a regular file"),
            ));
        }

        let bytes = fs::read(&full_path)
            .map_err(|err| RpcError::new("io_error", format!("failed to read '{path}': {err}")))?;
        let size_bytes = bytes.len() as u64;
        let digest = hex::encode(Sha256::digest(&bytes));
        let limit = max_bytes.unwrap_or(DEFAULT_MAX_FILE_BYTES);

        // Detect binary via NUL byte or invalid UTF-8
        let has_nul = bytes.iter().take(8192).any(|&b| b == 0);
        if has_nul {
            return Ok(ReadFileResponse {
                path: path.to_owned(),
                content: String::new(),
                size_bytes,
                truncated: false,
                is_binary: true,
                sha256: Some(digest),
            });
        }

        let Ok(text) = String::from_utf8(bytes) else {
            return Ok(ReadFileResponse {
                path: path.to_owned(),
                content: String::new(),
                size_bytes,
                truncated: false,
                is_binary: true,
                sha256: Some(digest),
            });
        };

        let sliced = if start_line.is_some() || end_line.is_some() {
            let start_idx = start_line.unwrap_or(1).saturating_sub(1) as usize;
            let end_idx = end_line.map(|e| e as usize);
            text.lines()
                .enumerate()
                .filter(|(i, _)| *i >= start_idx && end_idx.is_none_or(|e| *i < e))
                .map(|(_, l)| l)
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            text
        };

        let (content, truncated) = truncate_utf8(&sliced, limit);
        Ok(ReadFileResponse {
            path: path.to_owned(),
            content,
            size_bytes,
            truncated,
            is_binary: false,
            sha256: Some(digest),
        })
    }

    pub async fn list_tree(
        &self,
        cwd: &str,
        sub_path: Option<&str>,
        max_depth: Option<u32>,
        max_entries: Option<usize>,
        include_hidden: bool,
    ) -> Result<ListTreeResponse, RpcError> {
        let dir = self.validate_cwd(cwd)?;
        let root = match sub_path {
            Some(sub) if !sub.trim().is_empty() && sub != "." => {
                self.resolve_safe_path(&dir, sub)?
            }
            _ => dir.clone(),
        };

        let depth_limit = max_depth.unwrap_or(DEFAULT_MAX_TREE_DEPTH);
        let entry_limit = max_entries.unwrap_or(DEFAULT_MAX_TREE_ENTRIES);
        let mut entries = Vec::new();
        let mut truncated = false;

        walk_tree(
            &root,
            &root,
            0,
            depth_limit,
            entry_limit,
            include_hidden,
            &mut entries,
            &mut truncated,
        )?;

        Ok(ListTreeResponse {
            root: root.to_string_lossy().to_string(),
            entries,
            truncated,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_tree(
    base: &Path,
    current: &Path,
    depth: u32,
    max_depth: u32,
    max_entries: usize,
    include_hidden: bool,
    out: &mut Vec<TreeEntry>,
    truncated: &mut bool,
) -> Result<(), RpcError> {
    if depth >= max_depth {
        return Ok(());
    }

    let read_dir = fs::read_dir(current).map_err(|err| {
        RpcError::new(
            "io_error",
            format!("failed to read directory '{}': {err}", current.display()),
        )
    })?;

    let mut children: Vec<fs::DirEntry> = read_dir.filter_map(Result::ok).collect();
    children.sort_by_key(|e| e.file_name());

    for child in children {
        let name = child.file_name().to_string_lossy().to_string();
        if name == ".git" || (!include_hidden && name.starts_with('.')) {
            continue;
        }
        if out.len() >= max_entries {
            *truncated = true;
            return Ok(());
        }

        let path = child.path();
        let rel = path
            .strip_prefix(base)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();

        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let ft = meta.file_type();
        let (kind, size_bytes) = if ft.is_symlink() {
            (TreeEntryKind::Symlink, None)
        } else if ft.is_dir() {
            (TreeEntryKind::Directory, None)
        } else {
            (TreeEntryKind::File, Some(meta.len()))
        };

        out.push(TreeEntry {
            path: rel,
            name,
            kind,
            size_bytes,
        });

        if ft.is_dir() {
            walk_tree(
                base,
                &path,
                depth + 1,
                max_depth,
                max_entries,
                include_hidden,
                out,
                truncated,
            )?;
            if *truncated {
                return Ok(());
            }
        }
    }

    Ok(())
}

async fn run_git(cwd: &Path, args: &[&str]) -> Result<String, RpcError> {
    let output = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .await
        .map_err(|err| RpcError::new("git_exec_error", format!("failed to spawn git: {err}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        return Err(RpcError::new(
            "git_failed",
            format!("git {} failed: {msg}", args.join(" ")),
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn validate_git_ref_name(name: &str) -> Result<(), RpcError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.contains("..")
        || trimmed.contains('\0')
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.contains(' ')
    {
        return Err(RpcError::new(
            "invalid_ref",
            format!("invalid git ref or branch name: '{name}'"),
        ));
    }
    Ok(())
}

fn parse_worktree_porcelain(raw: &str, worktrees_dir: &Path) -> Vec<WorktreeInfo> {
    let mut result = Vec::new();
    let mut current_path: Option<String> = None;
    let mut current_head: Option<String> = None;
    let mut current_branch: Option<String> = None;
    let mut current_bare = false;
    let mut current_detached = false;

    let flush = |result: &mut Vec<WorktreeInfo>,
                 path: &mut Option<String>,
                 head: &mut Option<String>,
                 branch: &mut Option<String>,
                 bare: &mut bool,
                 detached: &mut bool| {
        if let Some(p) = path.take() {
            let is_main = result.is_empty();
            let thread_id = Path::new(&p).parent().and_then(|parent| {
                let wt_canon = fs::canonicalize(worktrees_dir).ok();
                let p_canon = fs::canonicalize(parent).ok();
                if wt_canon.is_some() && wt_canon == p_canon {
                    Path::new(&p)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .and_then(|s| Uuid::parse_str(s).ok())
                } else {
                    None
                }
            });

            result.push(WorktreeInfo {
                path: p,
                branch: branch.take(),
                head_sha: head.take(),
                is_main,
                is_bare: *bare,
                is_detached: *detached,
                thread_id,
            });
        }
        *bare = false;
        *detached = false;
    };

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(
                &mut result,
                &mut current_path,
                &mut current_head,
                &mut current_branch,
                &mut current_bare,
                &mut current_detached,
            );
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("worktree ") {
            current_path = Some(rest.to_owned());
        } else if let Some(rest) = trimmed.strip_prefix("HEAD ") {
            current_head = Some(rest.to_owned());
        } else if let Some(rest) = trimmed.strip_prefix("branch ") {
            let short = rest.strip_prefix("refs/heads/").unwrap_or(rest);
            current_branch = Some(short.to_owned());
        } else if trimmed == "bare" {
            current_bare = true;
        } else if trimmed == "detached" {
            current_detached = true;
        }
    }

    flush(
        &mut result,
        &mut current_path,
        &mut current_head,
        &mut current_branch,
        &mut current_bare,
        &mut current_detached,
    );

    result
}

fn parse_status_v2(raw: &str) -> GitStatusResponse {
    let mut resp = GitStatusResponse::default();

    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("# branch.oid ") {
            if rest != "(initial)" {
                resp.head_sha = Some(rest.to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.head ") {
            if rest != "(detached)" {
                resp.branch = Some(rest.to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for part in rest.split_whitespace() {
                if let Some(a) = part.strip_prefix('+') {
                    resp.ahead = a.parse().unwrap_or(0);
                } else if let Some(b) = part.strip_prefix('-') {
                    resp.behind = b.parse().unwrap_or(0);
                }
            }
        } else if let Some(rest) = line.strip_prefix("? ") {
            resp.files.push(GitFileStatus {
                path: rest.to_owned(),
                old_path: None,
                index_status: "?".to_owned(),
                worktree_status: "?".to_owned(),
                staged: false,
                unstaged: true,
                untracked: true,
                additions: None,
                deletions: None,
            });
        } else if line.starts_with("1 ") || line.starts_with("2 ") || line.starts_with("u ") {
            let mut fields = line.splitn(9, ' ');
            let kind = fields.next().unwrap_or("");
            let xy = fields.next().unwrap_or("..");
            let idx = xy.chars().next().unwrap_or('.');
            let wt = xy.chars().nth(1).unwrap_or('.');

            if kind == "1" {
                let path = fields.nth(6).unwrap_or("").to_owned();
                resp.files.push(GitFileStatus {
                    path,
                    old_path: None,
                    index_status: idx.to_string(),
                    worktree_status: wt.to_string(),
                    staged: idx != '.',
                    unstaged: wt != '.',
                    untracked: false,
                    additions: None,
                    deletions: None,
                });
            } else if kind == "2" {
                // `2 XY sub mH mI mW hH hI Xscore path\torigPath`
                let mut fields10 = line.splitn(10, ' ');
                let path_pair = fields10.nth(9).unwrap_or("");
                let (path, old_path) = match path_pair.split_once('\t') {
                    Some((new_p, old_p)) => (new_p.to_owned(), Some(old_p.to_owned())),
                    None => (path_pair.to_owned(), None),
                };
                resp.files.push(GitFileStatus {
                    path,
                    old_path,
                    index_status: idx.to_string(),
                    worktree_status: wt.to_string(),
                    staged: idx != '.',
                    unstaged: wt != '.',
                    untracked: false,
                    additions: None,
                    deletions: None,
                });
            } else if kind == "u" {
                // `u XY sub m1 m2 m3 mW h1 h2 h3 path`
                let mut fields11 = line.splitn(11, ' ');
                let path = fields11.nth(10).unwrap_or("").to_owned();
                resp.files.push(GitFileStatus {
                    path,
                    old_path: None,
                    index_status: idx.to_string(),
                    worktree_status: wt.to_string(),
                    staged: true,
                    unstaged: true,
                    untracked: false,
                    additions: None,
                    deletions: None,
                });
            }
        }
    }

    resp
}

fn parse_unified_diff_files(diff: &str) -> Vec<GitDiffFile> {
    let mut files = Vec::new();
    let mut current_lines: Vec<&str> = Vec::new();

    for line in diff.lines() {
        if line.starts_with("diff --git ") && !current_lines.is_empty() {
            if let Some(parsed) = build_diff_file(&current_lines) {
                files.push(parsed);
            }
            current_lines.clear();
        }
        current_lines.push(line);
    }

    if !current_lines.is_empty()
        && let Some(parsed) = build_diff_file(&current_lines)
    {
        files.push(parsed);
    }

    files
}

fn build_diff_file(lines: &[&str]) -> Option<GitDiffFile> {
    let header = *lines.first()?;
    if !header.starts_with("diff --git ") {
        return None;
    }

    let mut path = String::new();
    let mut old_path: Option<String> = None;
    let mut additions: u32 = 0;
    let mut deletions: u32 = 0;
    let mut binary = false;

    // Fallback parse from `diff --git a/foo b/bar`
    if let Some(rest) = header.strip_prefix("diff --git ") {
        let mut parts = rest.split_whitespace();
        let a = parts.next().unwrap_or("");
        let b = parts.next().unwrap_or("");
        let a_clean = a.strip_prefix("a/").unwrap_or(a);
        let b_clean = b.strip_prefix("b/").unwrap_or(b);
        path = b_clean.to_owned();
        if a_clean != b_clean {
            old_path = Some(a_clean.to_owned());
        }
    }

    for &line in lines {
        if let Some(r) = line.strip_prefix("rename from ") {
            old_path = Some(r.to_owned());
        } else if let Some(r) = line.strip_prefix("rename to ") {
            path = r.to_owned();
        } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
            binary = true;
        } else if line.starts_with('+') && !line.starts_with("+++ ") {
            additions = additions.saturating_add(1);
        } else if line.starts_with('-') && !line.starts_with("--- ") {
            deletions = deletions.saturating_add(1);
        }
    }

    Some(GitDiffFile {
        path,
        old_path,
        additions,
        deletions,
        binary,
        patch: lines.join("\n"),
    })
}

fn truncate_utf8(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    (input[..end].to_owned(), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    async fn init_temp_repo() -> (TempDir, GitManager) {
        let temp = TempDir::new().unwrap();
        let ws = temp.path().join("workspace");
        let wts = temp.path().join("worktrees");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&wts).unwrap();

        run_git(&ws, &["init", "-b", "main"]).await.unwrap();
        run_git(&ws, &["config", "user.name", "Test User"])
            .await
            .unwrap();
        run_git(&ws, &["config", "user.email", "test@example.com"])
            .await
            .unwrap();
        run_git(
            &ws,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/example/repo.git",
            ],
        )
        .await
        .unwrap();

        fs::write(ws.join("README.md"), "# Hello\nline2\nline3\nline4\n").unwrap();
        fs::create_dir_all(ws.join("src")).unwrap();
        fs::write(ws.join("src/lib.rs"), "pub fn answer() -> u32 { 42 }\n").unwrap();
        fs::write(ws.join(".hidden"), "secret-ish\n").unwrap();

        run_git(&ws, &["add", "README.md", "src/lib.rs"])
            .await
            .unwrap();
        run_git(&ws, &["commit", "-m", "Initial commit"])
            .await
            .unwrap();

        let mgr = GitManager::new(ws, wts, None);
        (temp, mgr)
    }

    #[tokio::test]
    async fn git_metadata_status_diff_log_file_tree_and_worktrees() {
        let (_temp, mgr) = init_temp_repo().await;
        let ws_str = mgr.workspace_dir().to_string_lossy().to_string();

        // 1. Metadata
        let meta = mgr.collect_git_metadata().await.unwrap();
        assert!(meta.is_git_repo);
        assert_eq!(meta.branch.as_deref(), Some("main"));
        assert_eq!(
            meta.remote_url.as_deref(),
            Some("https://github.com/example/repo.git")
        );
        assert!(meta.head_sha.is_some());
        assert!(meta.dirty); // .hidden is untracked

        // 2. Modify tracked file & check status + diff
        fs::write(
            mgr.workspace_dir().join("src/lib.rs"),
            "pub fn answer() -> u32 { 99 }\n// extra\n",
        )
        .unwrap();

        let status = mgr.git_status(&ws_str).await.unwrap();
        assert_eq!(status.branch.as_deref(), Some("main"));
        assert!(status.dirty);
        let lib_status = status
            .files
            .iter()
            .find(|f| f.path == "src/lib.rs")
            .unwrap();
        assert!(lib_status.unstaged);
        assert_eq!(lib_status.additions, Some(2));
        assert_eq!(lib_status.deletions, Some(1));

        let diff = mgr.git_diff(&ws_str, None, false, &[], None).await.unwrap();
        assert!(!diff.truncated);
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].path, "src/lib.rs");
        assert_eq!(diff.files[0].additions, 2);
        assert_eq!(diff.files[0].deletions, 1);

        // 3. Git log
        let log = mgr.git_log(&ws_str, 10, None).await.unwrap();
        assert_eq!(log.commits.len(), 1);
        assert_eq!(log.commits[0].subject, "Initial commit");
        assert_eq!(log.commits[0].author_name, "Test User");

        // 4. ReadFile (range + traversal rejection)
        let read = mgr
            .read_file(&ws_str, "README.md", Some(2), Some(3), None)
            .await
            .unwrap();
        assert_eq!(read.content, "line2\nline3");
        assert!(!read.is_binary);
        assert!(read.sha256.is_some());

        let traversal_err = mgr
            .read_file(&ws_str, "../../etc/passwd", None, None, None)
            .await
            .unwrap_err();
        assert_eq!(traversal_err.code, "path_traversal");

        // 5. ListTree (hidden vs non-hidden)
        let tree = mgr
            .list_tree(&ws_str, None, Some(4), Some(100), false)
            .await
            .unwrap();
        assert!(tree.entries.iter().any(|e| e.path == "README.md"));
        assert!(tree.entries.iter().any(|e| e.path == "src/lib.rs"));
        assert!(!tree.entries.iter().any(|e| e.name == ".hidden"));

        let tree_hidden = mgr
            .list_tree(&ws_str, None, Some(4), Some(100), true)
            .await
            .unwrap();
        assert!(tree_hidden.entries.iter().any(|e| e.name == ".hidden"));

        // 6. Worktree create, list, remove
        let thread_id = Uuid::new_v4();
        let wt = mgr
            .create_worktree(thread_id, "feat/test-branch", Some("HEAD"), None, false)
            .await
            .unwrap();
        assert_eq!(wt.branch.as_deref(), Some("feat/test-branch"));
        assert_eq!(wt.thread_id, Some(thread_id));
        assert!(Path::new(&wt.path).exists());

        let worktrees = mgr.list_worktrees().await.unwrap();
        assert_eq!(worktrees.len(), 2);
        assert!(worktrees.iter().any(|w| w.is_main));
        assert!(
            worktrees.iter().any(|w| w.thread_id == Some(thread_id)
                && w.branch.as_deref() == Some("feat/test-branch"))
        );

        mgr.remove_worktree(&wt.path, false).await.unwrap();
        assert!(!Path::new(&wt.path).exists());

        // Refusing to remove workspace root
        let rm_main_err = mgr.remove_worktree(&ws_str, true).await.unwrap_err();
        assert_eq!(rm_main_err.code, "forbidden");
    }
}
