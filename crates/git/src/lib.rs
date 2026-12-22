//! Pure Git adapter (zero UI framework dependencies): status, stage/unstage,
//! commit, discard, unified diff, branch detection, and per-line gutter diff
//! markers. Talks to the system `git` binary.

pub mod graph;
pub mod updater;

pub use graph::{CommitFileChange, GitGraphCommit};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Builds a `git` command that never flashes a console window on Windows.
fn git_command() -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Builds a `git` command targeting `dir`, transparently delegating to
/// `wsl.exe -d <distro> --cd <linux_path> -- git ...` when `dir` is a WSL UNC
/// path.
fn git_command_in(dir: &Path, args: &[&str]) -> Command {
    if let Some(wsl) = workspace::WslPath::parse(dir) {
        return workspace::wsl_command(&wsl.distro, Some(&wsl.linux_path), "git", args, false);
    }
    let mut cmd = git_command();
    cmd.args(args).current_dir(dir);
    cmd
}

/// Translates `git rev-parse --show-toplevel` stdout back to a host `PathBuf`.
/// For WSL UNC directories, converts the Linux toplevel back to
/// `\\wsl.localhost\<distro>\...`.
fn resolve_discover_root(dir: &Path, git_toplevel_stdout: &str) -> PathBuf {
    if let Some(wsl) = workspace::WslPath::parse(dir) {
        return workspace::linux_path_to_unc(&wsl.distro, git_toplevel_stdout);
    }
    let root = PathBuf::from(git_toplevel_stdout);
    workspace::normalize_wsl_unc(&root.canonicalize().unwrap_or(root))
}

/// Maximum directory depth to scan below the workspace root when discovering
/// nested Git repositories (subprojects / submodules).
const MAX_DISCOVER_DEPTH: usize = 5;
const MAX_UNTRACKED_READ_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum file size (in bytes) eligible for live in-memory gutter diffing.
pub const MAX_LIVE_DIFF_BYTES: usize = 1024 * 1024;
const MAX_DIFF_BYTES: usize = 512 * 1024;
const MAX_STATUS_ENTRIES: usize = 2_000;

fn should_skip_scan_dir(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "node_modules"
                | "target"
                | "dist"
                | "build"
                | "vendor"
                | "venv"
                | "__pycache__"
                | "out"
                | "coverage"
        )
}

/// Canonicalizes `path`, falling back to canonicalizing its nearest existing
/// ancestor and re-appending the remaining suffix (handles deleted files).
fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = path.canonicalize() {
        return workspace::normalize_wsl_unc(&canon);
    }
    let mut suffix = Vec::new();
    let mut cur = path;
    while let Some(name) = cur.file_name() {
        suffix.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        if let Ok(canon_parent) = parent.canonicalize() {
            let mut out = workspace::normalize_wsl_unc(&canon_parent);
            for part in suffix.into_iter().rev() {
                out.push(part);
            }
            return workspace::normalize_wsl_unc(&out);
        }
        cur = parent;
    }
    workspace::normalize_wsl_unc(path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitEntry {
    /// Path relative to the repository root.
    pub path: String,
    /// Status letter: `M`odified, `A`dded, `D`eleted, `R`enamed, `U` untracked, `C`onflict.
    pub code: char,
    /// Original path for renames/copies.
    pub orig_path: Option<String>,
}

impl GitEntry {
    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    pub fn dir_name(&self) -> &str {
        match self.path.rfind('/') {
            Some(i) => &self.path[..i],
            None => "",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatus {
    pub branch: String,
    pub ahead: usize,
    pub behind: usize,
    pub staged: Vec<GitEntry>,
    pub unstaged: Vec<GitEntry>,
}

impl GitStatus {
    pub fn is_clean(&self) -> bool {
        self.staged.is_empty() && self.unstaged.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GutterMark {
    Added,
    Modified,
    Deleted,
}

/// Blame metadata for a single 0-based source line (GitLens-style inline blame).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    pub commit: String,
    pub author: String,
    pub author_time: i64,
    pub summary: String,
}

impl BlameLine {
    pub fn format_inline(&self, now_secs: i64) -> String {
        if self.commit.bytes().all(|b| b == b'0') {
            return "You (uncommitted changes)".to_string();
        }
        let rel = format_relative_unix_time(self.author_time, now_secs);
        let summary = if self.summary.chars().count() > 64 {
            let cut: String = self.summary.chars().take(61).collect();
            format!("{cut}...")
        } else {
            self.summary.clone()
        };
        if summary.is_empty() {
            format!("{}, {}", self.author, rel)
        } else {
            format!("{}, {} • {}", self.author, rel, summary)
        }
    }
}

/// One commit entry in a file's Git history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitEntry {
    pub hash: String,
    pub author: String,
    pub relative_date: String,
    pub summary: String,
}

/// Cached baseline for computing live in-memory gutter diff markers without
/// requiring a file save or spawning `git` on every edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GutterBaseline {
    /// File is tracked and exists in `HEAD` with this UTF-8 content.
    Head(String),
    /// File is untracked or newly staged (not present in `HEAD`).
    Untracked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepo {
    root: PathBuf,
}

/// Paired original and modified full-file contents alongside the unified diff text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiffFileContents {
    pub original: String,
    pub modified: String,
    pub unified_diff: String,
}

impl GitRepo {
    /// Discovers the enclosing Git repository root for `dir`, if any.
    pub fn discover(dir: &Path) -> Option<Self> {
        let out = git_command_in(dir, &["rev-parse", "--show-toplevel"])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if root.is_empty() {
            return None;
        }
        let root = resolve_discover_root(dir, &root);
        Some(Self { root })
    }

    /// Discovers the enclosing Git repository (if any) plus any nested Git
    /// repositories (subprojects / submodules) under `dir`.
    ///
    /// Returns repositories deduplicated and sorted with the enclosing/root
    /// repository first, followed by nested repositories sorted by path.
    pub fn discover_all(dir: &Path) -> Vec<Self> {
        let base = workspace::normalize_wsl_unc(
            &dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()),
        );
        let mut seen = HashSet::new();
        let mut repos = Vec::new();

        let enclosing = Self::discover(&base);
        if let Some(repo) = enclosing {
            seen.insert(repo.root.clone());
            repos.push(repo);
        }

        let mut nested = Vec::new();
        Self::scan_subrepos(&base, 0, &mut seen, &mut nested);
        nested.sort_by(|a, b| a.root.cmp(&b.root));
        repos.extend(nested);
        repos
    }

    fn scan_subrepos(dir: &Path, depth: usize, seen: &mut HashSet<PathBuf>, out: &mut Vec<Self>) {
        if depth > MAX_DISCOVER_DEPTH {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if should_skip_scan_dir(name_str) {
                continue;
            }
            let sub_path = entry.path();
            if sub_path.join(".git").exists() {
                let canon = workspace::normalize_wsl_unc(
                    &sub_path.canonicalize().unwrap_or_else(|_| sub_path.clone()),
                );
                if seen.insert(canon.clone()) {
                    out.push(Self { root: canon });
                }
            }
            Self::scan_subrepos(&sub_path, depth + 1, seen, out);
        }
    }

    /// Returns the index of the most specific (deepest) repository in `repos`
    /// that owns `path`. For nested repos (e.g. `root/` and `root/sub/`), a
    /// file inside `root/sub/` matches `root/sub/`.
    pub fn find_owning_repo_index(repos: &[Self], path: &Path) -> Option<usize> {
        Self::find_owning_in(repos.iter(), path)
    }

    /// Iterator variant of [`Self::find_owning_repo_index`] avoiding intermediate
    /// slice allocation when repos are embedded inside wrapper structs.
    pub fn find_owning_in<'a>(
        repos: impl IntoIterator<Item = &'a Self>,
        path: &Path,
    ) -> Option<usize> {
        let canon = canonicalize_best_effort(path);
        repos
            .into_iter()
            .enumerate()
            .filter(|(_, repo)| canon.starts_with(&repo.root))
            .max_by_key(|(_, repo)| repo.root.as_os_str().len())
            .map(|(idx, _)| idx)
    }

    /// Human-readable label for the repository, relative to `workspace_root`
    /// when it is a nested subproject, or its directory name otherwise.
    pub fn display_name(&self, workspace_root: Option<&Path>) -> String {
        if let Some(ws) = workspace_root {
            let ws_canon = workspace::normalize_wsl_unc(
                &ws.canonicalize().unwrap_or_else(|_| ws.to_path_buf()),
            );
            if let Ok(rel) = self.root.strip_prefix(&ws_canon) {
                if !rel.as_os_str().is_empty() {
                    return rel.to_string_lossy().into_owned();
                }
            }
        }
        self.root
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToString::to_string)
            .unwrap_or_else(|| self.root.display().to_string())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Runs `git init` in `dir` and returns the new repository.
    pub fn init(dir: &Path) -> Result<Self, String> {
        let out = git_command_in(dir, &["init", "-q"])
            .output()
            .map_err(|e| format!("failed to run git: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Self::discover(dir).ok_or_else(|| "git init succeeded but repo not found".to_string())
    }

    /// Repo-relative path for `abs` (canonicalizing symlinks), if inside the repo.
    pub fn relative_path(&self, abs: &Path) -> Option<String> {
        let abs = workspace::normalize_wsl_unc(
            &abs.canonicalize().unwrap_or_else(|_| abs.to_path_buf()),
        );
        if let (Some(root_wsl), Some(abs_wsl)) = (
            workspace::WslPath::parse(&self.root),
            workspace::WslPath::parse(&abs),
        ) {
            if !root_wsl.distro.eq_ignore_ascii_case(&abs_wsl.distro) {
                return None;
            }
            if root_wsl.linux_path == "/" {
                return Some(abs_wsl.linux_path.trim_start_matches('/').to_string());
            }
            let prefix = format!("{}/", root_wsl.linux_path.trim_end_matches('/'));
            return abs_wsl
                .linux_path
                .strip_prefix(&prefix)
                .map(ToString::to_string);
        }
        abs.strip_prefix(&self.root)
            .ok()
            .and_then(|p| p.to_str())
            .map(ToString::to_string)
    }

    pub fn status(&self) -> GitStatus {
        let (branch, ahead, behind) = self.branch_info();
        let mut status = GitStatus {
            branch,
            ahead,
            behind,
            ..GitStatus::default()
        };

        let Some(out) = self.run(&["status", "--porcelain=v1", "-z", "-unormal"]) else {
            return status;
        };
        if !out.status.success() {
            return status;
        }
        let (staged, unstaged) = parse_porcelain_z(&out.stdout);
        status.staged = staged;
        status.unstaged = unstaged;
        status
    }

    pub fn stage(&self, rel_path: &str) -> Result<(), String> {
        self.run_ok(&["add", "-A", "--", rel_path])
    }

    pub fn stage_all(&self) -> Result<(), String> {
        self.run_ok(&["add", "-A"])
    }

    pub fn unstage(&self, rel_path: &str) -> Result<(), String> {
        if self.has_commits() {
            self.run_ok(&["reset", "-q", "HEAD", "--", rel_path])
        } else {
            self.run_ok(&["rm", "-r", "-q", "--cached", "--", rel_path])
        }
    }

    pub fn unstage_all(&self) -> Result<(), String> {
        if self.has_commits() {
            self.run_ok(&["reset", "-q", "HEAD"])
        } else {
            self.run_ok(&["rm", "-r", "-q", "--cached", "."])
        }
    }

    /// Discards working-tree changes of `entry` (deletes it if untracked).
    pub fn discard(&self, entry: &GitEntry) -> Result<(), String> {
        if entry.code == 'U' {
            let full = self.root.join(&entry.path);
            if full.is_dir() {
                std::fs::remove_dir_all(&full).map_err(|e| e.to_string())
            } else {
                std::fs::remove_file(&full).map_err(|e| e.to_string())
            }
        } else {
            self.run_ok(&["checkout", "--", &entry.path])
        }
    }

    /// Commits staged changes. When nothing is staged and `stage_all_if_empty`
    /// is set, stages everything first (VSCode "smart commit").
    pub fn commit(&self, message: &str, stage_all_if_empty: bool) -> Result<String, String> {
        let msg = message.trim();
        if msg.is_empty() {
            return Err("Enter a commit message first".to_string());
        }
        let status = self.status();
        if status.staged.is_empty() {
            if status.unstaged.is_empty() {
                return Err("Nothing to commit (working tree clean)".to_string());
            }
            if !stage_all_if_empty {
                return Err("No staged changes to commit".to_string());
            }
            self.stage_all()?;
        }
        let out = self
            .run(&["commit", "-m", msg])
            .ok_or_else(|| "failed to run git".to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .unwrap_or("Committed")
                .to_string())
        } else {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let combined = if err.is_empty() {
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            } else {
                err
            };
            if combined.contains("user.email") || combined.contains("user.name") {
                Err(
                    "Git identity missing: run `git config --global user.name/user.email`"
                        .to_string(),
                )
            } else {
                Err(combined
                    .lines()
                    .next()
                    .unwrap_or("commit failed")
                    .to_string())
            }
        }
    }

    pub fn branches(&self) -> Vec<String> {
        let Some(out) = self.run(&["branch", "--format=%(refname:short)"]) else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(ToString::to_string)
            .collect()
    }

    pub fn checkout_branch(&self, name: &str) -> Result<String, String> {
        self.run_message(&["checkout", name.trim()], &format!("Switched to {name}"))
    }

    pub fn create_branch(&self, name: &str) -> Result<String, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("Enter a branch name".to_string());
        }
        self.run_message(
            &["checkout", "-b", trimmed],
            &format!("Created & switched to {trimmed}"),
        )
    }

    pub fn fetch(&self) -> Result<String, String> {
        self.run_message(&["fetch", "--all", "--prune"], "Fetched remotes")
    }

    pub fn pull(&self) -> Result<String, String> {
        self.run_message(&["pull"], "Pulled latest changes")
    }

    pub fn push(&self) -> Result<String, String> {
        self.run_message(&["push"], "Pushed commits")
    }

    pub fn stash(&self) -> Result<String, String> {
        self.run_message(&["stash", "push", "-u"], "Stashed changes")
    }

    pub fn stash_pop(&self) -> Result<String, String> {
        self.run_message(&["stash", "pop"], "Popped latest stash")
    }

    fn run_message(&self, args: &[&str], default_ok: &str) -> Result<String, String> {
        let out = self
            .run(args)
            .ok_or_else(|| "failed to run git".to_string())?;
        if out.status.success() {
            let line = String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            Ok(if line.is_empty() {
                default_ok.to_string()
            } else {
                line
            })
        } else {
            let err = String::from_utf8_lossy(&out.stderr)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            let fallback = String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .unwrap_or("git command failed")
                .trim()
                .to_string();
            Err(if err.is_empty() { fallback } else { err })
        }
    }

    /// Reads a file blob at a git revision spec (e.g. `HEAD:src/main.rs` or `:src/main.rs`),
    /// capped to [`MAX_DIFF_BYTES`].
    pub fn show_spec(&self, spec: &str) -> Option<String> {
        let out = self.run(&["show", spec])?;
        if !out.status.success() || out.stdout.len() > MAX_DIFF_BYTES {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Loads original + modified full-file contents alongside the unified diff for
    /// a working-tree (`staged == false`) or index (`staged == true`) entry.
    pub fn diff_file_contents(&self, entry: &GitEntry, staged: bool) -> DiffFileContents {
        let unified_diff = self.diff_file(entry, staged);
        let git_path = entry.path.replace('\\', "/");
        let orig_git_path = entry
            .orig_path
            .as_deref()
            .unwrap_or(&entry.path)
            .replace('\\', "/");

        let (original, modified) = if staged {
            let orig = if entry.code == 'A' {
                String::new()
            } else {
                self.show_spec(&format!("HEAD:{orig_git_path}"))
                    .unwrap_or_default()
            };
            let modi = if entry.code == 'D' {
                String::new()
            } else {
                self.show_spec(&format!(":{git_path}")).unwrap_or_default()
            };
            (orig, modi)
        } else {
            let orig = if entry.code == 'U' || entry.code == 'A' {
                String::new()
            } else {
                self.show_spec(&format!(":{orig_git_path}"))
                    .or_else(|| self.show_spec(&format!("HEAD:{orig_git_path}")))
                    .unwrap_or_default()
            };
            let modi = if entry.code == 'D' {
                String::new()
            } else {
                let full = self.root.join(&entry.path);
                if std::fs::metadata(&full)
                    .map(|m| m.len() <= MAX_DIFF_BYTES as u64)
                    .unwrap_or(false)
                {
                    std::fs::read_to_string(&full).unwrap_or_default()
                } else {
                    String::new()
                }
            };
            (orig, modi)
        };

        DiffFileContents {
            original,
            modified,
            unified_diff,
        }
    }

    /// Loads parent + commit full-file contents alongside the unified diff for one commit.
    pub fn commit_diff_contents(&self, commit: &str, file_path: &Path) -> DiffFileContents {
        let unified_diff = self.commit_diff(commit, file_path);
        let Some(sha) = commit.split_whitespace().next().filter(|s| !s.is_empty()) else {
            return DiffFileContents {
                unified_diff,
                ..Default::default()
            };
        };
        let rel = self
            .relative_path(file_path)
            .map(|r| r.replace('\\', "/"));
        let original = rel
            .as_deref()
            .and_then(|r| self.show_spec(&format!("{sha}^:{r}")))
            .unwrap_or_default();
        let modified = rel
            .as_deref()
            .and_then(|r| self.show_spec(&format!("{sha}:{r}")))
            .unwrap_or_default();
        DiffFileContents {
            original,
            modified,
            unified_diff,
        }
    }

    pub fn diff_file(&self, entry: &GitEntry, staged: bool) -> String {
        if entry.code == 'U' && !staged {
            let full = self.root.join(&entry.path);
            if full.is_dir() {
                return "(untracked directory)".to_string();
            }
            if std::fs::metadata(&full)
                .map(|m| m.len() > MAX_UNTRACKED_READ_BYTES)
                .unwrap_or(false)
            {
                return "(file too large to preview)".to_string();
            }
            return match std::fs::read_to_string(full) {
                Ok(content) => {
                    let lines: Vec<&str> = content.lines().take(300).collect();
                    let mut out = format!("@@ -0,0 +1,{} @@\n", lines.len());
                    for l in lines {
                        out.push('+');
                        out.push_str(l);
                        out.push('\n');
                    }
                    out
                }
                Err(_) => "(binary or unreadable file)".to_string(),
            };
        }
        let mut args = vec!["diff", "--no-color", "--no-ext-diff", "-U3"];
        if staged {
            args.push("--cached");
        }
        args.push("--");
        args.push(&entry.path);
        self.run(&args)
            .map(|o| {
                let slice = if o.stdout.len() > MAX_DIFF_BYTES {
                    &o.stdout[..MAX_DIFF_BYTES]
                } else {
                    &o.stdout[..]
                };
                String::from_utf8_lossy(slice).into_owned()
            })
            .unwrap_or_default()
    }

    /// Computes 0-based line gutter diff markers for `file_path` against `HEAD`.
    /// Untracked files are fully marked as added.
    pub fn gutter_markers(&self, file_path: &Path) -> HashMap<usize, GutterMark> {
        let Some(rel) = self.relative_path(file_path) else {
            return HashMap::new();
        };

        if !self.is_tracked(&rel) {
            let mut marks = HashMap::new();
            if std::fs::metadata(file_path)
                .map(|m| m.len() <= MAX_UNTRACKED_READ_BYTES)
                .unwrap_or(false)
            {
                if let Ok(content) = std::fs::read_to_string(file_path) {
                    for i in 0..content.lines().count().min(20_000) {
                        marks.insert(i, GutterMark::Added);
                    }
                }
            }
            return marks;
        }

        let Some(out) = self.run(&[
            "diff",
            "-U0",
            "--no-color",
            "--no-ext-diff",
            "HEAD",
            "--",
            &rel,
        ]) else {
            return HashMap::new();
        };
        if !out.status.success() {
            return HashMap::new();
        }
        parse_unified_zero_hunks(&String::from_utf8_lossy(&out.stdout))
    }

    /// Loads the `HEAD` baseline for `file_path` so the editor can recompute
    /// gutter diff markers live in memory on every edit (add, modify, delete).
    /// Returns `None` if `file_path` is outside this repo or exceeds
    /// [`MAX_LIVE_DIFF_BYTES`].
    pub fn gutter_baseline(&self, file_path: &Path) -> Option<GutterBaseline> {
        let rel = self.relative_path(file_path)?;
        if !self.is_tracked(&rel) {
            return Some(GutterBaseline::Untracked);
        }
        let git_rel = rel.replace('\\', "/");
        let spec = format!("HEAD:{git_rel}");
        let out = self.run(&["show", &spec])?;
        if !out.status.success() {
            // Newly staged file not yet committed to HEAD.
            return Some(GutterBaseline::Untracked);
        }
        if out.stdout.len() > MAX_LIVE_DIFF_BYTES {
            return None;
        }
        Some(GutterBaseline::Head(
            String::from_utf8_lossy(&out.stdout).into_owned(),
        ))
    }

    /// Computes 0-based line blame metadata for `file_path` via
    /// `git blame --line-porcelain`. Returns an empty map for untracked files
    /// or files larger than [`MAX_LIVE_DIFF_BYTES`].
    pub fn blame_file(&self, file_path: &Path) -> HashMap<usize, BlameLine> {
        let Some(rel) = self.relative_path(file_path) else {
            return HashMap::new();
        };
        if !self.is_tracked(&rel) {
            return HashMap::new();
        }
        if std::fs::metadata(file_path)
            .map(|m| m.len() > MAX_LIVE_DIFF_BYTES as u64)
            .unwrap_or(false)
        {
            return HashMap::new();
        }
        let Some(out) = self.run(&["blame", "--line-porcelain", "--", &rel]) else {
            return HashMap::new();
        };
        if !out.status.success() {
            return HashMap::new();
        }
        parse_blame_porcelain(&String::from_utf8_lossy(&out.stdout))
    }

    /// Returns up to `limit` recent commits that touched `file_path`.
    pub fn file_history(&self, file_path: &Path, limit: usize) -> Vec<CommitEntry> {
        let Some(rel) = self.relative_path(file_path) else {
            return Vec::new();
        };
        if !self.is_tracked(&rel) {
            return Vec::new();
        }
        let limit_str = limit.clamp(1, 200).to_string();
        let Some(out) = self.run(&[
            "log",
            "-n",
            &limit_str,
            "--format=%h\t%an\t%ar\t%s",
            "--",
            &rel,
        ]) else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(4, '\t');
                let hash = parts.next()?.trim().to_string();
                let author = parts.next()?.trim().to_string();
                let relative_date = parts.next()?.trim().to_string();
                let summary = parts.next().unwrap_or("").trim().to_string();
                if hash.is_empty() {
                    None
                } else {
                    Some(CommitEntry {
                        hash,
                        author,
                        relative_date,
                        summary,
                    })
                }
            })
            .collect()
    }

    /// Returns the unified diff of `file_path` introduced by `commit`.
    pub fn commit_diff(&self, commit: &str, file_path: &Path) -> String {
        let sha = commit.trim();
        if sha.is_empty() || sha.starts_with('-') || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return String::new();
        }
        let Some(rel) = self.relative_path(file_path) else {
            return String::new();
        };
        self.run(&["show", "--no-color", "--format=", sha, "--", &rel])
            .map(|o| {
                let slice = if o.stdout.len() > MAX_DIFF_BYTES {
                    &o.stdout[..MAX_DIFF_BYTES]
                } else {
                    &o.stdout[..]
                };
                String::from_utf8_lossy(slice).into_owned()
            })
            .unwrap_or_default()
    }

    fn is_tracked(&self, rel: &str) -> bool {
        self.run(&["ls-files", "--error-unmatch", "--", rel])
            .is_some_and(|o| o.status.success())
    }

    fn has_commits(&self) -> bool {
        self.run(&["rev-parse", "--verify", "-q", "HEAD"])
            .is_some_and(|o| o.status.success())
    }

    fn branch_info(&self) -> (String, usize, usize) {
        let branch = self
            .run(&["symbolic-ref", "--short", "HEAD"])
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.run(&["rev-parse", "--short", "HEAD"])
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "HEAD".to_string());

        let (mut ahead, mut behind) = (0, 0);
        if let Some(out) = self.run(&["rev-list", "--left-right", "--count", "@{u}...HEAD"]) {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut it = text.split_whitespace();
                behind = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                ahead = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            }
        }
        (branch, ahead, behind)
    }

    fn run(&self, args: &[&str]) -> Option<Output> {
        git_command_in(&self.root, args)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("LC_ALL", "C")
            .output()
            .ok()
    }

    fn run_ok(&self, args: &[&str]) -> Result<(), String> {
        let out = self
            .run(args)
            .ok_or_else(|| "failed to run git".to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr)
                .lines()
                .next()
                .unwrap_or("git command failed")
                .to_string())
        }
    }
}

/// Parses `git status --porcelain=v1 -z` into `(staged, unstaged)`.
pub fn parse_porcelain_z(bytes: &[u8]) -> (Vec<GitEntry>, Vec<GitEntry>) {
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let text = String::from_utf8_lossy(bytes);
    let mut fields = text.split('\0').filter(|s| !s.is_empty());

    while let Some(rec) = fields.next() {
        if rec.len() < 4 {
            continue;
        }
        let x = rec.as_bytes()[0] as char;
        let y = rec.as_bytes()[1] as char;
        let path = rec[3..].to_string();

        // Renames/copies carry the original path as the next NUL field.
        let orig_path = if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            fields.next().map(ToString::to_string)
        } else {
            None
        };

        if staged.len() >= MAX_STATUS_ENTRIES && unstaged.len() >= MAX_STATUS_ENTRIES {
            break;
        }
        if x == '?' && y == '?' {
            if unstaged.len() < MAX_STATUS_ENTRIES {
                unstaged.push(GitEntry {
                    path,
                    code: 'U',
                    orig_path: None,
                });
            }
            continue;
        }
        if x == '!' {
            continue;
        }
        let conflict = x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D');
        if conflict {
            if unstaged.len() < MAX_STATUS_ENTRIES {
                unstaged.push(GitEntry {
                    path,
                    code: 'C',
                    orig_path: None,
                });
            }
            continue;
        }
        if x != ' ' && staged.len() < MAX_STATUS_ENTRIES {
            staged.push(GitEntry {
                path: path.clone(),
                code: x,
                orig_path: orig_path.clone(),
            });
        }
        if y != ' ' && unstaged.len() < MAX_STATUS_ENTRIES {
            unstaged.push(GitEntry {
                path,
                code: y,
                orig_path,
            });
        }
    }
    (staged, unstaged)
}

/// Parses `@@ -old_start,old_count +new_start,new_count @@` headers from
/// `git diff -U0` into 0-based line markers.
pub fn parse_unified_zero_hunks(diff: &str) -> HashMap<usize, GutterMark> {
    let mut marks = HashMap::new();
    for line in diff.lines() {
        let Some(rest) = line.strip_prefix("@@ ") else {
            continue;
        };
        let Some((header, _)) = rest.split_once(" @@") else {
            continue;
        };
        let mut parts = header.split_whitespace();
        let Some(old_part) = parts.next().and_then(|s| s.strip_prefix('-')) else {
            continue;
        };
        let Some(new_part) = parts.next().and_then(|s| s.strip_prefix('+')) else {
            continue;
        };
        let (_, old_count) = parse_hunk_range(old_part);
        let (new_start, new_count) = parse_hunk_range(new_part);

        if new_count == 0 {
            marks.insert(new_start, GutterMark::Deleted);
        } else {
            let kind = if old_count == 0 {
                GutterMark::Added
            } else {
                GutterMark::Modified
            };
            let start_row = new_start.saturating_sub(1);
            for offset in 0..new_count {
                marks.insert(start_row + offset, kind);
            }
        }
    }
    marks
}

/// Computes 0-based line gutter diff markers comparing in-memory `current` text
/// against a cached [`GutterBaseline`].
pub fn gutter_markers_from_baseline(
    baseline: &GutterBaseline,
    current: &str,
) -> HashMap<usize, GutterMark> {
    let mut marks = HashMap::new();
    match baseline {
        GutterBaseline::Untracked => {
            if current.len() <= MAX_UNTRACKED_READ_BYTES as usize {
                for i in 0..current.lines().count().min(20_000) {
                    marks.insert(i, GutterMark::Added);
                }
            }
            marks
        }
        GutterBaseline::Head(base) => {
            if base == current {
                return marks;
            }
            let old: Vec<&str> = base.lines().collect();
            let new: Vec<&str> = current.lines().collect();

            let mut prefix = 0;
            let min_len = old.len().min(new.len());
            while prefix < min_len && old[prefix] == new[prefix] {
                prefix += 1;
            }

            let mut suffix = 0;
            while suffix < (old.len() - prefix).min(new.len() - prefix)
                && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
            {
                suffix += 1;
            }

            let a = &old[prefix..old.len() - suffix];
            let b = &new[prefix..new.len() - suffix];

            if a.is_empty() && b.is_empty() {
                return marks;
            }
            if a.is_empty() {
                for i in 0..b.len().min(20_000) {
                    marks.insert(prefix + i, GutterMark::Added);
                }
                return marks;
            }
            if b.is_empty() {
                marks.insert(prefix, GutterMark::Deleted);
                return marks;
            }

            let ops = myers_diff_ops(a, b, 1024);
            let Some(ops) = ops else {
                // Fallback when edit distance exceeds cap: mark changed span modified.
                for i in 0..b.len().min(20_000) {
                    marks.insert(prefix + i, GutterMark::Modified);
                }
                return marks;
            };

            let mut new_idx = 0usize;
            let mut hunk_old = 0usize;
            let mut hunk_new_start = 0usize;
            let mut hunk_new = 0usize;

            let flush_hunk = |marks: &mut HashMap<usize, GutterMark>,
                              hunk_old: &mut usize,
                              hunk_new_start: usize,
                              hunk_new: &mut usize| {
                if *hunk_old == 0 && *hunk_new == 0 {
                    return;
                }
                if *hunk_new == 0 {
                    marks.insert(prefix + hunk_new_start, GutterMark::Deleted);
                } else {
                    let kind = if *hunk_old == 0 {
                        GutterMark::Added
                    } else {
                        GutterMark::Modified
                    };
                    for i in 0..*hunk_new {
                        marks.insert(prefix + hunk_new_start + i, kind);
                    }
                }
                *hunk_old = 0;
                *hunk_new = 0;
            };

            for op in ops {
                match op {
                    DiffOp::Equal => {
                        flush_hunk(&mut marks, &mut hunk_old, hunk_new_start, &mut hunk_new);
                        new_idx += 1;
                    }
                    DiffOp::Delete => {
                        if hunk_old == 0 && hunk_new == 0 {
                            hunk_new_start = new_idx;
                        }
                        hunk_old += 1;
                    }
                    DiffOp::Insert => {
                        if hunk_old == 0 && hunk_new == 0 {
                            hunk_new_start = new_idx;
                        }
                        hunk_new += 1;
                        new_idx += 1;
                    }
                }
            }
            flush_hunk(&mut marks, &mut hunk_old, hunk_new_start, &mut hunk_new);
            marks
        }
    }
}

/// A contiguous changed block between a cached `HEAD` baseline and the current buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GutterHunk {
    pub kind: GutterMark,
    /// 0-based start line in the current buffer (inclusive).
    pub new_start: usize,
    /// Number of lines covered in the current buffer (`0` for a pure deletion).
    pub new_count: usize,
    /// 0-based start line in the original `HEAD` text.
    pub old_start: usize,
    /// Original lines from `HEAD` before the modification or deletion (empty for pure additions).
    pub old_lines: Vec<String>,
}

impl GutterHunk {
    /// Returns `true` if clicking gutter line `line_idx` (0-based) targets this hunk.
    pub fn contains_line(&self, line_idx: usize) -> bool {
        if self.new_count == 0 {
            line_idx == self.new_start
        } else {
            line_idx >= self.new_start && line_idx < self.new_start + self.new_count
        }
    }
}

/// Computes contiguous [`GutterHunk`] blocks (including original `HEAD` lines) comparing
/// in-memory `current` text against a cached [`GutterBaseline`].
pub fn gutter_hunks_from_baseline(baseline: &GutterBaseline, current: &str) -> Vec<GutterHunk> {
    let mut hunks = Vec::new();
    match baseline {
        GutterBaseline::Untracked => {
            if current.len() <= MAX_UNTRACKED_READ_BYTES as usize {
                let count = current.lines().count().min(20_000);
                if count > 0 {
                    hunks.push(GutterHunk {
                        kind: GutterMark::Added,
                        new_start: 0,
                        new_count: count,
                        old_start: 0,
                        old_lines: Vec::new(),
                    });
                }
            }
            hunks
        }
        GutterBaseline::Head(base) => {
            if base == current {
                return hunks;
            }
            let old: Vec<&str> = base.lines().collect();
            let new: Vec<&str> = current.lines().collect();

            let mut prefix = 0;
            let min_len = old.len().min(new.len());
            while prefix < min_len && old[prefix] == new[prefix] {
                prefix += 1;
            }

            let mut suffix = 0;
            while suffix < (old.len() - prefix).min(new.len() - prefix)
                && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
            {
                suffix += 1;
            }

            let a = &old[prefix..old.len() - suffix];
            let b = &new[prefix..new.len() - suffix];

            if a.is_empty() && b.is_empty() {
                return hunks;
            }
            if a.is_empty() {
                hunks.push(GutterHunk {
                    kind: GutterMark::Added,
                    new_start: prefix,
                    new_count: b.len().min(20_000),
                    old_start: prefix,
                    old_lines: Vec::new(),
                });
                return hunks;
            }
            if b.is_empty() {
                hunks.push(GutterHunk {
                    kind: GutterMark::Deleted,
                    new_start: prefix,
                    new_count: 0,
                    old_start: prefix,
                    old_lines: a.iter().take(400).map(|s| (*s).to_string()).collect(),
                });
                return hunks;
            }

            let ops = myers_diff_ops(a, b, 1024);
            let Some(ops) = ops else {
                hunks.push(GutterHunk {
                    kind: GutterMark::Modified,
                    new_start: prefix,
                    new_count: b.len().min(20_000),
                    old_start: prefix,
                    old_lines: a.iter().take(400).map(|s| (*s).to_string()).collect(),
                });
                return hunks;
            };

            let mut old_idx = 0usize;
            let mut new_idx = 0usize;
            let mut hunk_old_start = 0usize;
            let mut hunk_old = 0usize;
            let mut hunk_new_start = 0usize;
            let mut hunk_new = 0usize;

            let flush_hunk = |hunks: &mut Vec<GutterHunk>,
                              hunk_old_start: usize,
                              hunk_old: &mut usize,
                              hunk_new_start: usize,
                              hunk_new: &mut usize| {
                if *hunk_old == 0 && *hunk_new == 0 {
                    return;
                }
                let kind = if *hunk_new == 0 {
                    GutterMark::Deleted
                } else if *hunk_old == 0 {
                    GutterMark::Added
                } else {
                    GutterMark::Modified
                };
                let old_lines = a[hunk_old_start..hunk_old_start + *hunk_old]
                    .iter()
                    .take(400)
                    .map(|s| (*s).to_string())
                    .collect();
                hunks.push(GutterHunk {
                    kind,
                    new_start: prefix + hunk_new_start,
                    new_count: *hunk_new,
                    old_start: prefix + hunk_old_start,
                    old_lines,
                });
                *hunk_old = 0;
                *hunk_new = 0;
            };

            for op in ops {
                match op {
                    DiffOp::Equal => {
                        flush_hunk(
                            &mut hunks,
                            hunk_old_start,
                            &mut hunk_old,
                            hunk_new_start,
                            &mut hunk_new,
                        );
                        old_idx += 1;
                        new_idx += 1;
                    }
                    DiffOp::Delete => {
                        if hunk_old == 0 && hunk_new == 0 {
                            hunk_old_start = old_idx;
                            hunk_new_start = new_idx;
                        }
                        hunk_old += 1;
                        old_idx += 1;
                    }
                    DiffOp::Insert => {
                        if hunk_old == 0 && hunk_new == 0 {
                            hunk_old_start = old_idx;
                            hunk_new_start = new_idx;
                        }
                        hunk_new += 1;
                        new_idx += 1;
                    }
                }
            }
            flush_hunk(
                &mut hunks,
                hunk_old_start,
                &mut hunk_old,
                hunk_new_start,
                &mut hunk_new,
            );
            hunks
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp {
    Equal,
    Delete,
    Insert,
}

/// Myers O(ND) line diff with bounded edit distance `max_d`.
/// Returns `None` if the shortest edit script exceeds `max_d`.
fn myers_diff_ops(a: &[&str], b: &[&str], max_d: usize) -> Option<Vec<DiffOp>> {
    let n = a.len();
    let m = b.len();
    let max = (n + m).min(max_d);
    let offset = max as isize;
    let mut v = vec![0usize; 2 * max + 1];
    let mut trace: Vec<Vec<usize>> = Vec::new();

    let mut found_d = None;
    'outer: for d in 0..=max {
        let d_i = d as isize;
        let lo = (offset - d_i) as usize;
        let hi = (offset + d_i) as usize;
        trace.push(v[lo..=hi].to_vec());

        let mut k = -d_i;
        while k <= d_i {
            let k_idx = (k + offset) as usize;
            let mut x = if k == -d_i || (k != d_i && v[k_idx - 1] < v[k_idx + 1]) {
                v[k_idx + 1]
            } else {
                v[k_idx - 1] + 1
            };
            let mut y = (x as isize - k) as usize;
            while x < n && y < m && a[x] == b[y] {
                x += 1;
                y += 1;
            }
            v[k_idx] = x;
            if x >= n && y >= m {
                found_d = Some(d);
                break 'outer;
            }
            k += 2;
        }
    }

    let final_d = found_d?;
    let mut ops = Vec::with_capacity(n + m);
    let mut x = n;
    let mut y = m;

    for d in (1..=final_d).rev() {
        let d_i = d as isize;
        let v_prev = &trace[d];
        let k = x as isize - y as isize;
        let prev_k = if k == -d_i
            || (k != d_i && v_prev[(k - 1 + d_i) as usize] < v_prev[(k + 1 + d_i) as usize])
        {
            k + 1
        } else {
            k - 1
        };
        let prev_x = v_prev[(prev_k + d_i) as usize];
        let prev_y = (prev_x as isize - prev_k) as usize;

        while x > prev_x && y > prev_y {
            ops.push(DiffOp::Equal);
            x -= 1;
            y -= 1;
        }
        if x == prev_x {
            ops.push(DiffOp::Insert);
        } else {
            ops.push(DiffOp::Delete);
        }
        x = prev_x;
        y = prev_y;
    }

    while x > 0 && y > 0 {
        ops.push(DiffOp::Equal);
        x -= 1;
        y -= 1;
    }

    ops.reverse();
    Some(ops)
}

fn parse_hunk_range(spec: &str) -> (usize, usize) {
    match spec.split_once(',') {
        Some((s, c)) => (s.parse().unwrap_or(0), c.parse().unwrap_or(1)),
        None => (spec.parse().unwrap_or(0), 1),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Context,
    Add,
    Delete,
    Hunk,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffCell {
    pub line_no: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: DiffKind,
    pub header: String,
    pub old: Option<DiffCell>,
    pub new: Option<DiffCell>,
}

/// Converts a unified diff into rows suitable for a side-by-side viewer.
///
/// Deletions are buffered until the matching additions arrive so replacements
/// share a row. Leftover deletions flush as old-only rows.
pub fn side_by_side_diff(diff: &str) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    let mut pending: Vec<DiffCell> = Vec::new();
    let mut next_old = 0usize;
    let mut next_new = 0usize;

    fn flush_pending(rows: &mut Vec<DiffRow>, pending: &mut Vec<DiffCell>) {
        for cell in pending.drain(..) {
            rows.push(DiffRow {
                kind: DiffKind::Delete,
                header: String::new(),
                old: Some(cell),
                new: None,
            });
        }
    }

    for line in diff.lines() {
        if is_diff_meta_line(line) {
            continue;
        }
        if line.starts_with("@@") {
            flush_pending(&mut rows, &mut pending);
            if let Some((old_part, new_part)) = parse_hunk_header(line) {
                let (old_start, _) = parse_hunk_range(old_part);
                let (new_start, _) = parse_hunk_range(new_part);
                next_old = old_start;
                next_new = new_start;
            }
            rows.push(DiffRow {
                kind: DiffKind::Hunk,
                header: line.to_string(),
                old: None,
                new: None,
            });
        } else if let Some(text) = line.strip_prefix(' ') {
            flush_pending(&mut rows, &mut pending);
            rows.push(DiffRow {
                kind: DiffKind::Context,
                header: String::new(),
                old: Some(DiffCell {
                    line_no: next_old,
                    text: text.to_string(),
                }),
                new: Some(DiffCell {
                    line_no: next_new,
                    text: text.to_string(),
                }),
            });
            next_old += 1;
            next_new += 1;
        } else if let Some(text) = line.strip_prefix('-') {
            pending.push(DiffCell {
                line_no: next_old,
                text: text.to_string(),
            });
            next_old += 1;
        } else if let Some(text) = line.strip_prefix('+') {
            let new_cell = DiffCell {
                line_no: next_new,
                text: text.to_string(),
            };
            next_new += 1;
            if pending.is_empty() {
                rows.push(DiffRow {
                    kind: DiffKind::Add,
                    header: String::new(),
                    old: None,
                    new: Some(new_cell),
                });
            } else {
                let old_cell = pending.remove(0);
                rows.push(DiffRow {
                    kind: DiffKind::Add,
                    header: String::new(),
                    old: Some(old_cell),
                    new: Some(new_cell),
                });
            }
        }
    }
    flush_pending(&mut rows, &mut pending);
    rows
}

fn is_diff_meta_line(line: &str) -> bool {
    line.starts_with("diff --git")
        || line.starts_with("index ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
        || line.starts_with("\\ No newline at end of file")
        || line.starts_with("similarity index")
        || line.starts_with("rename ")
}

fn parse_hunk_header(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("@@ ")?;
    let (header, _) = rest.split_once(" @@")?;
    let mut parts = header.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    Some((old_part, new_part))
}

pub fn format_relative_unix_time(timestamp: i64, now_secs: i64) -> String {
    let diff = (now_secs - timestamp).max(0);
    if diff < 60 {
        "just now".to_string()
    } else if diff < 3600 {
        let m = diff / 60;
        if m == 1 {
            "1 minute ago".to_string()
        } else {
            format!("{m} minutes ago")
        }
    } else if diff < 86_400 {
        let h = diff / 3600;
        if h == 1 {
            "1 hour ago".to_string()
        } else {
            format!("{h} hours ago")
        }
    } else if diff < 2_592_000 {
        let d = diff / 86_400;
        if d == 1 {
            "1 day ago".to_string()
        } else {
            format!("{d} days ago")
        }
    } else if diff < 31_536_000 {
        let mo = diff / 2_592_000;
        if mo == 1 {
            "1 month ago".to_string()
        } else {
            format!("{mo} months ago")
        }
    } else {
        let y = diff / 31_536_000;
        if y == 1 {
            "1 year ago".to_string()
        } else {
            format!("{y} years ago")
        }
    }
}

/// Parses `git blame --line-porcelain` output into 0-based line -> [`BlameLine`].
pub fn parse_blame_porcelain(raw: &str) -> HashMap<usize, BlameLine> {
    let mut out = HashMap::new();
    let mut commit = String::new();
    let mut final_line_1: Option<usize> = None;
    let mut author = String::new();
    let mut author_time: i64 = 0;
    let mut summary = String::new();

    for line in raw.lines() {
        if line.starts_with('\t') {
            if let Some(l1) = final_line_1.take() {
                out.insert(
                    l1.saturating_sub(1),
                    BlameLine {
                        commit: commit.clone(),
                        author: author.clone(),
                        author_time,
                        summary: summary.clone(),
                    },
                );
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("author ") {
            author = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("author-time ") {
            author_time = rest.trim().parse().unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("summary ") {
            summary = rest.trim().to_string();
        } else {
            let mut parts = line.split_whitespace();
            if let (Some(sha), Some(_orig), Some(fin)) = (parts.next(), parts.next(), parts.next())
            {
                if sha.len() >= 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                    if let Ok(n) = fin.parse::<usize>() {
                        commit = sha.to_string();
                        final_line_1 = Some(n);
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_repo() -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fastide-git-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(&dir)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run(&["init", "-q"]);
        run(&["config", "user.name", "fastIde Test"]);
        run(&["config", "user.email", "test@fastide.local"]);
        dir
    }

    #[test]
    fn status_stage_unstage_commit_and_gutter_markers() {
        let dir = temp_repo();
        let file = dir.join("hello.rs");
        fs::write(&file, "line1\nline2\nline3\n").unwrap();

        let repo = GitRepo::discover(&dir).unwrap();
        let st = repo.status();
        assert_eq!(st.unstaged.len(), 1);
        assert_eq!(st.unstaged[0].path, "hello.rs");
        assert_eq!(st.unstaged[0].code, 'U');

        // Untracked file: every line is a gutter "added" marker.
        let marks = repo.gutter_markers(&file);
        assert_eq!(marks.len(), 3);

        repo.stage("hello.rs").unwrap();
        assert_eq!(repo.status().staged.len(), 1);
        repo.unstage("hello.rs").unwrap();
        assert!(repo.status().staged.is_empty());

        // Smart commit: nothing staged -> stages everything.
        repo.commit("initial commit", true).unwrap();
        assert!(repo.status().is_clean());
        assert!(repo.commit("again", true).is_err());

        fs::write(&file, "line1\nLINE2\nline3\nline4\n").unwrap();
        let marks = repo.gutter_markers(&file);
        assert_eq!(marks.get(&1), Some(&GutterMark::Modified));
        assert_eq!(marks.get(&3), Some(&GutterMark::Added));

        let entry = repo.status().unstaged[0].clone();
        assert!(repo.diff_file(&entry, false).contains("+LINE2"));

        let wt_contents = repo.diff_file_contents(&entry, false);
        assert_eq!(wt_contents.original, "line1\nline2\nline3\n");
        assert_eq!(wt_contents.modified, "line1\nLINE2\nline3\nline4\n");
        assert!(wt_contents.unified_diff.contains("+LINE2"));

        // Stage the change and verify staged contents compare HEAD vs index.
        repo.stage("hello.rs").unwrap();
        let staged_entry = repo.status().staged[0].clone();
        let staged_contents = repo.diff_file_contents(&staged_entry, true);
        assert_eq!(staged_contents.original, "line1\nline2\nline3\n");
        assert_eq!(staged_contents.modified, "line1\nLINE2\nline3\nline4\n");
        repo.unstage("hello.rs").unwrap();

        // Discard restores the committed content.
        repo.discard(&entry).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "line1\nline2\nline3\n");

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn side_by_side_keeps_context_lines() {
        let diff = "@@ -1,2 +1,2 @@\n line one\n line two\n";
        let rows = side_by_side_diff(diff);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].kind, DiffKind::Hunk);
        assert_eq!(rows[1].kind, DiffKind::Context);
        assert_eq!(
            rows[1].old,
            Some(DiffCell {
                line_no: 1,
                text: "line one".to_string()
            })
        );
        assert_eq!(
            rows[1].new,
            Some(DiffCell {
                line_no: 1,
                text: "line one".to_string()
            })
        );
        assert_eq!(rows[2].old.as_ref().unwrap().line_no, 2);
        assert_eq!(rows[2].new.as_ref().unwrap().line_no, 2);
    }

    #[test]
    fn side_by_side_marks_additions() {
        let diff = "@@ -1,0 +2,2 @@\n+added a\n+added b\n";
        let rows = side_by_side_diff(diff);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].kind, DiffKind::Add);
        assert!(rows[1].old.is_none());
        assert_eq!(rows[1].new.as_ref().unwrap().line_no, 2);
        assert_eq!(rows[1].new.as_ref().unwrap().text, "added a");
        assert_eq!(rows[2].new.as_ref().unwrap().line_no, 3);
    }

    #[test]
    fn side_by_side_marks_deletions() {
        let diff = "@@ -2,2 +1,0 @@\n-removed a\n-removed b\n";
        let rows = side_by_side_diff(diff);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].kind, DiffKind::Delete);
        assert!(rows[1].new.is_none());
        assert_eq!(rows[1].old.as_ref().unwrap().line_no, 2);
        assert_eq!(rows[2].old.as_ref().unwrap().line_no, 3);
    }

    #[test]
    fn side_by_side_pairs_replacements() {
        let diff = "@@ -1,1 +1,1 @@\n-old\n+new\n";
        let rows = side_by_side_diff(diff);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].kind, DiffKind::Add);
        assert_eq!(
            rows[1].old,
            Some(DiffCell {
                line_no: 1,
                text: "old".to_string()
            })
        );
        assert_eq!(
            rows[1].new,
            Some(DiffCell {
                line_no: 1,
                text: "new".to_string()
            })
        );
    }

    #[test]
    fn side_by_side_handles_multiple_hunks() {
        let diff = "@@ -1,1 +1,1 @@\n-a\n+b\n@@ -10,1 +10,1 @@\n-c\n+d\n";
        let rows = side_by_side_diff(diff);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].kind, DiffKind::Hunk);
        assert_eq!(rows[2].kind, DiffKind::Hunk);
        assert_eq!(rows[3].old.as_ref().unwrap().line_no, 10);
        assert_eq!(rows[3].new.as_ref().unwrap().line_no, 10);
    }

    #[test]
    fn side_by_side_handles_untracked_file_header() {
        let diff = "@@ -0,0 +1,3 @@\n+one\n+two\n+three\n";
        let rows = side_by_side_diff(diff);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].kind, DiffKind::Hunk);
        for (idx, row) in rows[1..].iter().enumerate() {
            assert_eq!(row.kind, DiffKind::Add);
            assert!(row.old.is_none());
            assert_eq!(row.new.as_ref().unwrap().line_no, idx + 1);
        }
    }

    #[test]
    fn untracked_diff_uses_valid_hunk_header() {
        let dir = temp_repo();
        let file = dir.join("fresh.txt");
        fs::write(&file, "alpha\nbeta\n").unwrap();

        let repo = GitRepo::discover(&dir).unwrap();
        let entry = repo.status().unstaged[0].clone();
        let diff = repo.diff_file(&entry, false);
        assert!(diff.starts_with("@@ -0,0 +1,2 @@\n"), "got: {diff}");

        let rows = side_by_side_diff(&diff);
        assert_eq!(rows[0].kind, DiffKind::Hunk);
        assert_eq!(rows[1].new.as_ref().unwrap().line_no, 1);
        assert_eq!(rows[2].new.as_ref().unwrap().line_no, 2);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parses_renames_and_spaces_from_porcelain_z() {
        let raw = b"R  new name.rs\0old name.rs\0 M src/a.rs\0?? docs/new file.md\0";
        let (staged, unstaged) = parse_porcelain_z(raw);
        assert_eq!(staged.len(), 1);
        assert_eq!(staged[0].path, "new name.rs");
        assert_eq!(staged[0].orig_path.as_deref(), Some("old name.rs"));
        assert_eq!(unstaged.len(), 2);
        assert_eq!(unstaged[0].path, "src/a.rs");
        assert_eq!(unstaged[1].path, "docs/new file.md");
        assert_eq!(unstaged[1].code, 'U');
        assert_eq!(unstaged[1].file_name(), "new file.md");
        assert_eq!(unstaged[1].dir_name(), "docs");
    }

    fn init_git_dir(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        let status = Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn discover_all_finds_root_and_nested_subproject_repos_and_matches_deepest_owner() {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("fastide-multi-repo-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        // Root repo + two nested subprojects + ignored node_modules repo
        init_git_dir(&root);
        let sub_a = root.join("services/api");
        let sub_b = root.join("frontend");
        let ignored = root.join("node_modules/fake-pkg");
        init_git_dir(&sub_a);
        init_git_dir(&sub_b);
        init_git_dir(&ignored);

        let repos = GitRepo::discover_all(&root);
        assert_eq!(repos.len(), 3, "expected root + frontend + services/api");
        assert_eq!(repos[0].root(), root.canonicalize().unwrap());
        assert_eq!(repos[1].display_name(Some(&root)), "frontend");
        assert_eq!(repos[2].display_name(Some(&root)), "services/api");

        // File in root belongs to root (idx 0)
        let root_file = root.join("README.md");
        fs::write(&root_file, "hi").unwrap();
        assert_eq!(GitRepo::find_owning_repo_index(&repos, &root_file), Some(0));

        // File in frontend belongs to frontend (idx 1), NOT root
        let fe_file = sub_b.join("index.ts");
        fs::write(&fe_file, "export {};").unwrap();
        assert_eq!(GitRepo::find_owning_repo_index(&repos, &fe_file), Some(1));

        // Non-existent (deleted) file inside services/api still resolves to services/api (idx 2)
        let deleted_api_file = sub_a.join("src/deleted.rs");
        assert_eq!(
            GitRepo::find_owning_repo_index(&repos, &deleted_api_file),
            Some(2)
        );

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn discover_all_finds_subprojects_when_workspace_root_is_not_a_repo() {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("fastide-nonrepo-parent-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let sub_a = root.join("alpha");
        let sub_b = root.join("beta");
        init_git_dir(&sub_a);
        init_git_dir(&sub_b);

        let repos = GitRepo::discover_all(&root);
        assert_eq!(repos.len(), 2);
        assert_eq!(repos[0].display_name(Some(&root)), "alpha");
        assert_eq!(repos[1].display_name(Some(&root)), "beta");

        let loose_file = root.join("notes.txt");
        fs::write(&loose_file, "loose").unwrap();
        assert_eq!(GitRepo::find_owning_repo_index(&repos, &loose_file), None);

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn live_gutter_markers_update_on_add_and_delete_without_saving() {
        let dir = temp_repo();
        let file = dir.join("live.rs");
        fs::write(&file, "line1\nline2\nline3\n").unwrap();

        let repo = GitRepo::discover(&dir).unwrap();

        // Untracked file: adding and removing lines updates markers live.
        let untracked_base = repo.gutter_baseline(&file).unwrap();
        assert_eq!(untracked_base, GutterBaseline::Untracked);
        let marks = gutter_markers_from_baseline(&untracked_base, "a\nb\nc\n");
        assert_eq!(marks.len(), 3);
        let marks_after_delete = gutter_markers_from_baseline(&untracked_base, "a\n");
        assert_eq!(marks_after_delete.len(), 1);
        assert_eq!(marks_after_delete.get(&0), Some(&GutterMark::Added));
        assert!(gutter_markers_from_baseline(&untracked_base, "").is_empty());

        // Commit file, then edit in-memory without saving to disk.
        repo.commit("initial", true).unwrap();
        let head_base = repo.gutter_baseline(&file).unwrap();
        assert_eq!(
            head_base,
            GutterBaseline::Head("line1\nline2\nline3\n".to_string())
        );

        // Add lines -> green markers appear live.
        let added = gutter_markers_from_baseline(&head_base, "line1\nline2\nnew_a\nnew_b\nline3\n");
        assert_eq!(added.get(&2), Some(&GutterMark::Added));
        assert_eq!(added.get(&3), Some(&GutterMark::Added));
        assert_eq!(added.len(), 2);

        // Delete the added lines (still unsaved!) -> markers disappear immediately.
        let reverted = gutter_markers_from_baseline(&head_base, "line1\nline2\nline3\n");
        assert!(reverted.is_empty());

        // Modify + add matches `git diff -U0`.
        let edited = "line1\nLINE2\nline3\nline4\n";
        let live_marks = gutter_markers_from_baseline(&head_base, edited);
        fs::write(&file, edited).unwrap();
        let git_marks = repo.gutter_markers(&file);
        assert_eq!(live_marks, git_marks);

        // Delete committed line matches `git diff -U0`.
        let deleted = "line1\nline3\n";
        let live_del = gutter_markers_from_baseline(&head_base, deleted);
        fs::write(&file, deleted).unwrap();
        let git_del = repo.gutter_markers(&file);
        assert_eq!(live_del, git_del);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn blame_file_and_file_history_return_commit_metadata() {
        let dir = temp_repo();
        let file = dir.join("blame_demo.rs");
        fs::write(&file, "fn a() {}\nfn b() {}\n").unwrap();
        let repo = GitRepo::discover(&dir).unwrap();
        repo.commit("first commit", true).unwrap();

        let blame = repo.blame_file(&file);
        assert_eq!(blame.len(), 2);
        let l0 = blame.get(&0).unwrap();
        assert_eq!(l0.summary, "first commit");
        assert!(l0
            .format_inline(l0.author_time + 120)
            .contains("2 minutes ago"));

        let history = repo.file_history(&file, 10);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].summary, "first commit");

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn wsl_git_command_discover_root_and_relative_path() {
        let wsl_dir = Path::new(r"\\wsl.localhost\Ubuntu\home\dev\repo\sub");
        let cmd = git_command_in(wsl_dir, &["status", "--porcelain"]);
        assert_eq!(cmd.get_program(), "wsl.exe");
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(
            args,
            vec![
                "-d",
                "Ubuntu",
                "--cd",
                "/home/dev/repo/sub",
                "--",
                "git",
                "status",
                "--porcelain"
            ]
        );

        let root = resolve_discover_root(wsl_dir, "/home/dev/repo");
        assert_eq!(root, PathBuf::from(r"\\wsl.localhost\Ubuntu\home\dev\repo"));

        let repo = GitRepo { root };
        let rel = repo
            .relative_path(Path::new(
                r"\\?\UNC\wsl.localhost\Ubuntu\home\dev\repo\src\main.rs",
            ))
            .unwrap();
        assert_eq!(rel, "src/main.rs");
    }

    #[test]
    fn gutter_hunks_from_baseline_captures_original_lines_for_modify_delete_and_add() {
        let base = GutterBaseline::Head("a\nb\nc\nd\ne\nf\n".to_string());
        // Modify `b` -> `B1`, `B2`; delete `d`; add `G` at end.
        let current = "a\nB1\nB2\nc\ne\nf\nG\n";
        let hunks = gutter_hunks_from_baseline(&base, current);
        assert_eq!(hunks.len(), 3);

        assert_eq!(hunks[0].kind, GutterMark::Modified);
        assert_eq!(hunks[0].new_start, 1);
        assert_eq!(hunks[0].new_count, 2);
        assert_eq!(hunks[0].old_lines, vec!["b"]);
        assert!(hunks[0].contains_line(1));
        assert!(hunks[0].contains_line(2));
        assert!(!hunks[0].contains_line(3));

        assert_eq!(hunks[1].kind, GutterMark::Deleted);
        assert_eq!(hunks[1].new_start, 4);
        assert_eq!(hunks[1].new_count, 0);
        assert_eq!(hunks[1].old_lines, vec!["d"]);
        assert!(hunks[1].contains_line(4));

        assert_eq!(hunks[2].kind, GutterMark::Added);
        assert_eq!(hunks[2].new_start, 6);
        assert_eq!(hunks[2].new_count, 1);
        assert!(hunks[2].old_lines.is_empty());
    }
}
