//! Authenticated workspace filesystem and Git operations executed on HTTP worker threads.
//! All paths are strictly contained within the canonical workspace root to prevent path traversal
//! and symlink escapes.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use git::GitRepo;
use serde_json::{json, Value};

/// Maximum file size served to Remote Web clients (512 KiB).
pub(crate) const MAX_FILE_READ_BYTES: usize = 512 * 1024;
/// Maximum file size accepted from Remote Web save requests (1 MiB).
pub(crate) const MAX_FILE_WRITE_BYTES: usize = 1024 * 1024;
/// Maximum directory entries returned per directory listing.
const MAX_DIR_ENTRIES: usize = 1_000;

#[derive(Debug)]
pub(crate) struct ApiError {
    pub status: u16,
    pub reason: &'static str,
    pub body: Value,
}

impl ApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: 400,
            reason: "Bad Request",
            body: json!({ "error": msg.into() }),
        }
    }

    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self {
            status: 403,
            reason: "Forbidden",
            body: json!({ "error": msg.into() }),
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: 404,
            reason: "Not Found",
            body: json!({ "error": msg.into() }),
        }
    }

    pub fn conflict(msg: impl Into<String>, current_mtime_ms: Option<u64>) -> Self {
        Self {
            status: 409,
            reason: "Conflict",
            body: json!({
                "error": msg.into(),
                "conflict": true,
                "current_mtime_ms": current_mtime_ms,
            }),
        }
    }

    pub fn payload_too_large(msg: impl Into<String>) -> Self {
        Self {
            status: 413,
            reason: "Payload Too Large",
            body: json!({ "error": msg.into() }),
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: 500,
            reason: "Internal Server Error",
            body: json!({ "error": msg.into() }),
        }
    }
}

fn canonical_root(root: &Path) -> Result<PathBuf, ApiError> {
    let canon = root
        .canonicalize()
        .map_err(|_| ApiError::not_found("Workspace directory does not exist"))?;
    Ok(workspace::normalize_wsl_unc(&canon))
}

/// Validates and resolves `rel` relative to `root`, guaranteeing the resulting path stays inside
/// the canonical workspace root (blocking `..`, absolute paths, NUL bytes, and symlink escapes).
pub(crate) fn resolve_workspace_path(
    root: &Path,
    rel: &str,
    allow_missing_leaf: bool,
) -> Result<(PathBuf, PathBuf), ApiError> {
    if rel.contains('\0') {
        return Err(ApiError::bad_request("Invalid path"));
    }
    let trimmed = rel.trim_matches(|c| c == '/' || c == '\\');
    let canon_root = canonical_root(root)?;
    if trimmed.is_empty() {
        return Ok((canon_root.clone(), canon_root));
    }

    let rel_path = Path::new(trimmed);
    let mut clean_rel = PathBuf::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(part) => clean_rel.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ApiError::forbidden("Path escapes workspace root"));
            }
        }
    }

    let candidate = canon_root.join(&clean_rel);
    if candidate.exists() {
        let canon_target = workspace::normalize_wsl_unc(
            &candidate
                .canonicalize()
                .map_err(|_| ApiError::not_found("Path not found"))?,
        );
        if !canon_target.starts_with(&canon_root) {
            return Err(ApiError::forbidden("Path escapes workspace root"));
        }
        return Ok((canon_root, canon_target));
    }

    if !allow_missing_leaf {
        return Err(ApiError::not_found("Path not found"));
    }

    let parent = candidate
        .parent()
        .ok_or_else(|| ApiError::forbidden("Invalid parent directory"))?;
    let canon_parent = workspace::normalize_wsl_unc(
        &parent
            .canonicalize()
            .map_err(|_| ApiError::not_found("Parent directory does not exist"))?,
    );
    if !canon_parent.starts_with(&canon_root) {
        return Err(ApiError::forbidden("Path escapes workspace root"));
    }
    let file_name = candidate
        .file_name()
        .ok_or_else(|| ApiError::bad_request("Missing file name"))?;
    Ok((canon_root, canon_parent.join(file_name)))
}

fn rel_slash(root: &Path, target: &Path) -> String {
    target
        .strip_prefix(root)
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

fn file_mtime_ms(meta: &fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
}

fn language_for_path(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("rs") => "Rust",
        Some("ts" | "mts" | "cts") => "TypeScript",
        Some("tsx") => "TypeScript JSX",
        Some("js" | "mjs" | "cjs") => "JavaScript",
        Some("jsx") => "JavaScript JSX",
        Some("html" | "htm") => "HTML",
        Some("xml" | "svg") => "XML",
        Some("css") => "CSS",
        Some("scss") => "SCSS",
        Some("less") => "Less",
        Some("py") => "Python",
        Some("go") => "Go",
        Some("md") => "Markdown",
        Some("toml") => "TOML",
        Some("json" | "jsonc") => "JSON",
        Some("yml" | "yaml") => "YAML",
        Some("sh" | "bash") => "Shell",
        _ => "Plain Text",
    }
}

fn is_probably_binary(bytes: &[u8]) -> bool {
    let check_len = bytes.len().min(8 * 1024);
    bytes[..check_len].contains(&0)
}

pub(crate) fn list_directory(root: &Path, rel: &str) -> Result<Value, ApiError> {
    let (canon_root, dir_path) = resolve_workspace_path(root, rel, false)?;
    if !dir_path.is_dir() {
        return Err(ApiError::bad_request("Path is not a directory"));
    }

    let read_dir = fs::read_dir(&dir_path)
        .map_err(|e| ApiError::internal(format!("Failed to read directory: {e}")))?;

    struct EntryInfo {
        name: String,
        rel_path: String,
        is_dir: bool,
        size: u64,
        badge: &'static str,
    }

    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let item_path = item.path();
        // Verify symlinked entries don't escape the workspace root.
        let Ok(canon_item) = item_path.canonicalize() else {
            continue;
        };
        let canon_item = workspace::normalize_wsl_unc(&canon_item);
        if !canon_item.starts_with(&canon_root) {
            continue;
        }
        let Ok(meta) = fs::metadata(&canon_item) else {
            continue;
        };
        let is_dir = meta.is_dir();
        let size = if is_dir { 0 } else { meta.len() };
        let rel_path = rel_slash(&canon_root, &item_path);
        let badge = if is_dir {
            "DIR"
        } else {
            workspace::icon_for_path(&item_path, false, false).badge
        };
        entries.push(EntryInfo {
            name,
            rel_path,
            is_dir,
            size,
            badge,
        });
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });

    let truncated = entries.len() > MAX_DIR_ENTRIES;
    entries.truncate(MAX_DIR_ENTRIES);

    let items: Vec<Value> = entries
        .into_iter()
        .map(|e| {
            json!({
                "name": e.name,
                "path": e.rel_path,
                "is_dir": e.is_dir,
                "size": e.size,
                "badge": e.badge,
            })
        })
        .collect();

    Ok(json!({
        "path": rel_slash(&canon_root, &dir_path),
        "truncated": truncated,
        "entries": items,
    }))
}

pub(crate) fn read_workspace_file(root: &Path, rel: &str) -> Result<Value, ApiError> {
    if rel.trim().is_empty() {
        return Err(ApiError::bad_request("Missing file path"));
    }
    let (canon_root, file_path) = resolve_workspace_path(root, rel, false)?;
    if !file_path.is_file() {
        return Err(ApiError::bad_request("Path is not a regular file"));
    }

    let meta = fs::metadata(&file_path)
        .map_err(|e| ApiError::internal(format!("Failed to stat file: {e}")))?;
    let size = meta.len();
    let mtime_ms = file_mtime_ms(&meta);

    let file = fs::File::open(&file_path)
        .map_err(|e| ApiError::internal(format!("Failed to open file: {e}")))?;
    let mut buf = Vec::new();
    file.take((MAX_FILE_READ_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| ApiError::internal(format!("Failed to read file: {e}")))?;

    let truncated = buf.len() > MAX_FILE_READ_BYTES;
    if truncated {
        buf.truncate(MAX_FILE_READ_BYTES);
    }

    let name = file_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rel_path = rel_slash(&canon_root, &file_path);
    let language = language_for_path(&file_path);

    if is_probably_binary(&buf) {
        return Ok(json!({
            "path": rel_path,
            "abs_path": file_path.display().to_string(),
            "name": name,
            "size": size,
            "mtime_ms": mtime_ms,
            "language": language,
            "binary": true,
            "truncated": truncated,
            "content": "",
        }));
    }

    let content = match String::from_utf8(buf) {
        Ok(text) => text,
        Err(err) => {
            if truncated {
                // Truncation may have split a multi-byte UTF-8 sequence at the tail.
                let valid = err.utf8_error().valid_up_to();
                let bytes = err.into_bytes();
                if valid > 0 && valid + 4 >= bytes.len() {
                    String::from_utf8_lossy(&bytes[..valid]).into_owned()
                } else {
                    return Ok(json!({
                        "path": rel_path,
                        "abs_path": file_path.display().to_string(),
                        "name": name,
                        "size": size,
                        "mtime_ms": mtime_ms,
                        "language": language,
                        "binary": true,
                        "truncated": truncated,
                        "content": "",
                    }));
                }
            } else {
                return Ok(json!({
                    "path": rel_path,
                    "abs_path": file_path.display().to_string(),
                    "name": name,
                    "size": size,
                    "mtime_ms": mtime_ms,
                    "language": language,
                    "binary": true,
                    "truncated": false,
                    "content": "",
                }));
            }
        }
    };

    Ok(json!({
        "path": rel_path,
        "abs_path": file_path.display().to_string(),
        "name": name,
        "size": size,
        "mtime_ms": mtime_ms,
        "language": language,
        "binary": false,
        "truncated": truncated,
        "content": content,
    }))
}

pub(crate) fn write_workspace_file(
    root: &Path,
    rel: &str,
    content: &str,
    expected_mtime_ms: Option<u64>,
    force: bool,
) -> Result<(PathBuf, Value), ApiError> {
    if rel.trim().is_empty() {
        return Err(ApiError::bad_request("Missing file path"));
    }
    if content.len() > MAX_FILE_WRITE_BYTES {
        return Err(ApiError::payload_too_large("File exceeds 1 MiB save limit"));
    }

    let (canon_root, file_path) = resolve_workspace_path(root, rel, true)?;
    if file_path.is_dir() {
        return Err(ApiError::bad_request("Cannot overwrite a directory"));
    }

    if !force {
        if let (Some(expected), Ok(meta)) = (expected_mtime_ms, fs::metadata(&file_path)) {
            let current = file_mtime_ms(&meta);
            if current != Some(expected) {
                return Err(ApiError::conflict(
                    "File changed on disk since it was loaded",
                    current,
                ));
            }
        }
    }

    workspace::write_text_atomic(&file_path, content)
        .map_err(|e| ApiError::internal(format!("Failed to save file: {e}")))?;

    let meta = fs::metadata(&file_path).ok();
    let mtime_ms = meta.as_ref().and_then(file_mtime_ms);
    let size = meta.as_ref().map_or(content.len() as u64, fs::Metadata::len);
    let rel_path = rel_slash(&canon_root, &file_path);

    Ok((
        file_path,
        json!({
            "ok": true,
            "path": rel_path,
            "size": size,
            "mtime_ms": mtime_ms,
        }),
    ))
}

fn repo_key(canon_root: &Path, repo: &GitRepo) -> String {
    let repo_root = workspace::normalize_wsl_unc(repo.root());
    repo_root
        .strip_prefix(canon_root)
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

fn find_workspace_repo(root: &Path, target_repo_key: &str) -> Result<GitRepo, ApiError> {
    let canon_root = canonical_root(root)?;
    let repos = GitRepo::discover_all(&canon_root);
    let normalized = target_repo_key.trim_matches('/');
    repos
        .into_iter()
        .find(|repo| repo_key(&canon_root, repo) == normalized)
        .ok_or_else(|| ApiError::not_found("Git repository not found in workspace"))
}

pub(crate) fn git_status(root: &Path) -> Result<Value, ApiError> {
    let canon_root = canonical_root(root)?;
    let repos = GitRepo::discover_all(&canon_root);
    let list: Vec<Value> = repos
        .into_iter()
        .map(|repo| {
            let id = repo_key(&canon_root, &repo);
            let name = repo.display_name(Some(&canon_root));
            let st = repo.status();
            let map_entry = |e: &git::GitEntry| {
                json!({
                    "path": e.path,
                    "code": e.code.to_string(),
                    "orig_path": e.orig_path,
                    "file_name": e.file_name(),
                    "dir_name": e.dir_name(),
                })
            };
            let staged: Vec<Value> = st.staged.iter().map(map_entry).collect();
            let unstaged: Vec<Value> = st.unstaged.iter().map(map_entry).collect();
            json!({
                "id": id,
                "name": name,
                "branch": st.branch,
                "ahead": st.ahead,
                "behind": st.behind,
                "staged": staged,
                "unstaged": unstaged,
            })
        })
        .collect();

    Ok(json!({ "repos": list }))
}

pub(crate) fn git_diff(
    root: &Path,
    target_repo_key: &str,
    rel_path: &str,
    staged: bool,
) -> Result<Value, ApiError> {
    if rel_path.trim().is_empty() {
        return Err(ApiError::bad_request("Missing file path"));
    }
    let repo = find_workspace_repo(root, target_repo_key)?;
    let st = repo.status();
    let entries = if staged { &st.staged } else { &st.unstaged };
    let entry = entries
        .iter()
        .find(|e| e.path == rel_path)
        .ok_or_else(|| ApiError::not_found("Changed file not found in git status"))?;
    let diff = repo.diff_file(entry, staged);
    Ok(json!({
        "repo": target_repo_key,
        "path": entry.path,
        "code": entry.code.to_string(),
        "staged": staged,
        "diff": diff,
    }))
}

fn validate_git_rel_path(path: &str) -> Result<&str, ApiError> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(ApiError::bad_request("Invalid file path"));
    }
    for comp in Path::new(trimmed).components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(ApiError::forbidden("Invalid relative git path"));
        }
    }
    Ok(trimmed)
}

pub(crate) fn git_action(
    root: &Path,
    target_repo_key: &str,
    action: &str,
    path: Option<&str>,
    message: Option<&str>,
) -> Result<(PathBuf, Value), ApiError> {
    let repo = find_workspace_repo(root, target_repo_key)?;
    let result = match action {
        "stage" => {
            let p = validate_git_rel_path(
                path.ok_or_else(|| ApiError::bad_request("Missing path"))?,
            )?;
            repo.stage(p).map(|()| format!("Staged {p}"))
        }
        "unstage" => {
            let p = validate_git_rel_path(
                path.ok_or_else(|| ApiError::bad_request("Missing path"))?,
            )?;
            repo.unstage(p).map(|()| format!("Unstaged {p}"))
        }
        "stage_all" => repo.stage_all().map(|()| "Staged all changes".to_owned()),
        "unstage_all" => repo
            .unstage_all()
            .map(|()| "Unstaged all changes".to_owned()),
        "commit" => {
            let msg = message.unwrap_or("");
            repo.commit(msg, false)
        }
        _ => return Err(ApiError::bad_request("Unknown git action")),
    };

    match result {
        Ok(msg) => Ok((
            repo.root().to_path_buf(),
            json!({ "ok": true, "message": msg }),
        )),
        Err(err) => Err(ApiError::bad_request(err)),
    }
}
