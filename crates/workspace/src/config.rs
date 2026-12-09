//! Shared cross-frontend configuration, path resolution, and atomic persistence helpers.

use std::path::{Path, PathBuf};

/// Returns the platform user config path `~/.config/fastide/<filename>`
/// (respecting `XDG_CONFIG_HOME`, `HOME`, `APPDATA`, and `USERPROFILE`).
pub fn user_config_path(filename: &str) -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg).join("fastide").join(filename));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Some(
            PathBuf::from(home)
                .join(".config")
                .join("fastide")
                .join(filename),
        );
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Some(PathBuf::from(appdata).join("fastide").join(filename));
    }
    std::env::var_os("USERPROFILE").map(|home| {
        PathBuf::from(home)
            .join(".config")
            .join("fastide")
            .join(filename)
    })
}

/// Writes `contents` atomically via a process-unique sibling temp file,
/// falling back to a direct write if atomic rename fails (e.g. cross-device).
pub fn write_text_atomic(path: &Path, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&tmp, contents).is_ok() {
        if std::fs::rename(&tmp, path).is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(&tmp);
    }
    std::fs::write(path, contents)
}

/// Canonicalizes a directory path, falling back to the input path on failure.
pub fn canonicalize_dir(path: PathBuf) -> PathBuf {
    path.canonicalize().unwrap_or(path)
}

/// Expands a user-entered path (`~`, `~/...`, `~\...`, relative to `base_dir`, or absolute).
pub fn expand_user_path(raw: &str, base_dir: Option<&Path>) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home_path = PathBuf::from(home);
        if trimmed == "~" {
            return home_path;
        }
        if let Some(rest) = trimmed
            .strip_prefix("~/")
            .or_else(|| trimmed.strip_prefix("~\\"))
        {
            return home_path.join(rest);
        }
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        path
    } else if let Some(base) = base_dir {
        base.join(path)
    } else {
        path
    }
}

/// Resolves initial workspace root directories and files to open on startup.
///
/// - Explicit CLI directories always take priority (deduplicated).
/// - Non-directory CLI paths become `initial_files` (resolved against `cwd` when relative if
///   `resolve_relative_files` is true).
/// - When no CLI directories are supplied:
///   - If `prefer_saved_workspace` is true (GUI), restores `saved_workspace` when no CLI files
///     were given, then falls back to `cwd`.
///   - If `prefer_saved_workspace` is false (TUI), prefers `cwd` first, then falls back to
///     `saved_workspace`.
pub fn resolve_startup_workspace_roots(
    cli_paths: Vec<PathBuf>,
    saved_workspace: Option<&Path>,
    cwd: Option<PathBuf>,
    prefer_saved_workspace: bool,
    resolve_relative_files: bool,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut workspace_roots = Vec::new();
    let mut initial_files = Vec::new();

    for path in cli_paths {
        if path.is_dir() {
            let dir = canonicalize_dir(path);
            if !workspace_roots.iter().any(|existing| existing == &dir) {
                workspace_roots.push(dir);
            }
        } else {
            let abs = if resolve_relative_files && !path.is_absolute() {
                if let Some(dir) = &cwd {
                    dir.join(&path)
                } else {
                    path
                }
            } else {
                path
            };
            if !prefer_saved_workspace && workspace_roots.is_empty() {
                if let Some(parent) = abs.parent() {
                    if parent.is_dir() {
                        workspace_roots.push(canonicalize_dir(parent.to_path_buf()));
                    }
                }
            }
            initial_files.push(abs);
        }
    }

    if workspace_roots.is_empty() {
        if prefer_saved_workspace {
            if initial_files.is_empty() {
                if let Some(ws) = saved_workspace.filter(|p| p.is_dir()) {
                    workspace_roots.push(canonicalize_dir(ws.to_path_buf()));
                }
            }
            if workspace_roots.is_empty() {
                if let Some(dir) = cwd.filter(|p| p.is_dir()) {
                    workspace_roots.push(canonicalize_dir(dir));
                }
            }
        } else {
            if let Some(dir) = cwd.filter(|p| p.is_dir()) {
                workspace_roots.push(canonicalize_dir(dir));
            }
            if workspace_roots.is_empty() && initial_files.is_empty() {
                if let Some(ws) = saved_workspace.filter(|p| p.is_dir()) {
                    workspace_roots.push(canonicalize_dir(ws.to_path_buf()));
                }
            }
        }
    }

    (workspace_roots, initial_files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_text_atomic_creates_parents_and_overwrites() {
        let dir = std::env::temp_dir().join(format!("fastide-cfg-atomic-{}", std::process::id()));
        let file = dir.join("nested").join("session.conf");
        write_text_atomic(&file, "first=1\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "first=1\n");
        write_text_atomic(&file, "second=2\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "second=2\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expand_user_path_resolves_relative_against_base() {
        let base = Path::new("/tmp/workspace");
        assert_eq!(
            expand_user_path("src/main.rs", Some(base)),
            PathBuf::from("/tmp/workspace/src/main.rs")
        );
        assert_eq!(
            expand_user_path("/abs/path", Some(base)),
            PathBuf::from("/abs/path")
        );
    }
}
