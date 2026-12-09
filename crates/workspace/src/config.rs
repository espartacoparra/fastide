//! Shared cross-frontend configuration, path resolution, and atomic persistence helpers.

use std::collections::{HashSet, VecDeque};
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

const IGNORED_FOLDER_SEARCH_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".cache",
    ".local",
    ".cargo",
    ".rustup",
    ".npm",
    ".nvm",
    ".pyenv",
    ".venv",
    "venv",
    "dist",
    "build",
    "__pycache__",
    ".Trash",
    "Library",
    "AppData",
    "Application Data",
    ".config",
    ".mozilla",
    ".vscode",
    ".idea",
];

fn is_path_like_query(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.starts_with('~')
        || trimmed.starts_with('.')
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return true;
    }
    let bytes = trimmed.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn search_directories_by_path(query_str: &str, base_dir: Option<&Path>, limit: usize) -> Vec<PathBuf> {
    let query = expand_user_path(query_str, base_dir);
    let (parent, fragment) = if query.is_dir() {
        (query, String::new())
    } else {
        let parent = query
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR.to_string()));
        let fragment = query
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.to_lowercase())
            .unwrap_or_default();
        (parent, fragment)
    };

    let Ok(read) = std::fs::read_dir(&parent) else {
        return Vec::new();
    };
    let mut scored: Vec<(u8, String, PathBuf)> = read
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter_map(|path| {
            let name = path.file_name()?.to_str()?.to_lowercase();
            if fragment.is_empty() {
                return Some((0, name, path));
            }
            if name == fragment {
                Some((0, name, path))
            } else if name.starts_with(&fragment) {
                Some((1, name, path))
            } else if name.contains(&fragment) {
                Some((2, name, path))
            } else {
                None
            }
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
    scored.truncate(limit);
    scored.into_iter().map(|(_, _, p)| p).collect()
}

/// Searches directories matching a user query — either by path (when `query_str`
/// contains a separator or starts with `/`, `\`, `~`, `.`, or a drive letter) or
/// by folder name across the workspace parent, workspace children, and home
/// directory (bounded BFS, skipping noisy build/dependency directories).
pub fn search_directories(
    query_str: &str,
    workspace_root: Option<&Path>,
    limit: usize,
) -> Vec<PathBuf> {
    if limit == 0 {
        return Vec::new();
    }
    let trimmed = query_str.trim();
    if is_path_like_query(trimmed) {
        return search_directories_by_path(trimmed, workspace_root, limit);
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(ws) = workspace_root {
        if let Some(parent) = ws.parent() {
            if parent.is_dir() {
                roots.push(parent.to_path_buf());
            }
        }
        if ws.is_dir() {
            roots.push(ws.to_path_buf());
        }
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home_path = PathBuf::from(home);
        if home_path.is_dir() {
            roots.push(home_path);
        }
    }

    search_directories_in_roots(trimmed, &roots, limit)
}

/// Bounded BFS directory name search over explicit `roots` (pure/deterministic
/// entry point also used by unit tests).
pub fn search_directories_in_roots(
    query_str: &str,
    roots: &[PathBuf],
    limit: usize,
) -> Vec<PathBuf> {
    if limit == 0 {
        return Vec::new();
    }
    let needle = query_str.trim().to_lowercase();
    let allow_hidden = needle.starts_with('.');
    let max_depth: usize = if needle.is_empty() { 1 } else { 3 };
    const MAX_VISITED_DIRS: usize = 2_500;

    let mut seen_roots = HashSet::new();
    let mut queue: VecDeque<(PathBuf, usize, usize)> = VecDeque::new();
    for (root_priority, root) in roots.iter().enumerate() {
        let canon = canonicalize_dir(root.clone());
        if canon.is_dir() && seen_roots.insert(canon.clone()) {
            queue.push_back((canon, 0, root_priority));
        }
    }

    let mut visited_dirs: usize = 0;
    let mut seen_matches: HashSet<PathBuf> = HashSet::new();
    let mut scored: Vec<(u8, usize, usize, String, PathBuf)> = Vec::new();

    while let Some((dir, depth, root_priority)) = queue.pop_front() {
        if depth >= max_depth || visited_dirs >= MAX_VISITED_DIRS {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let name_os = entry.file_name();
            let Some(name_str) = name_os.to_str() else {
                continue;
            };
            if !allow_hidden && name_str.starts_with('.') {
                continue;
            }
            if IGNORED_FOLDER_SEARCH_DIRS.contains(&name_str) {
                continue;
            }

            visited_dirs += 1;
            let path = entry.path();
            let name_lower = name_str.to_lowercase();
            let rank = if needle.is_empty() {
                Some(1u8)
            } else if name_lower == needle {
                Some(0u8)
            } else if name_lower.starts_with(&needle) {
                Some(1u8)
            } else if name_lower.contains(&needle) {
                Some(2u8)
            } else {
                None
            };

            if let Some(r) = rank {
                if seen_matches.insert(path.clone()) {
                    scored.push((r, depth + 1, root_priority, name_lower, path.clone()));
                }
            }

            if depth + 1 < max_depth && visited_dirs < MAX_VISITED_DIRS {
                queue.push_back((path, depth + 1, root_priority));
            }
        }
    }

    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
            .then_with(|| a.4.cmp(&b.4))
    });
    scored.truncate(limit);
    scored.into_iter().map(|(_, _, _, _, p)| p).collect()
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

    #[test]
    fn search_directories_in_roots_ranks_exact_prefix_substring_and_skips_ignored() {
        let base = std::env::temp_dir().join(format!(
            "fastide-dir-search-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("app")).unwrap();
        std::fs::create_dir_all(base.join("app-admin")).unwrap();
        std::fs::create_dir_all(base.join("my-app-web")).unwrap();
        std::fs::create_dir_all(base.join("nested").join("app-nested")).unwrap();
        std::fs::create_dir_all(base.join("node_modules").join("app-ignored")).unwrap();
        std::fs::create_dir_all(base.join(".hidden-app")).unwrap();
        std::fs::write(base.join("app-file.txt"), "not a dir").unwrap();

        let results = search_directories_in_roots("app", &[base.clone()], 12);
        let names: Vec<String> = results
            .iter()
            .filter_map(|p| p.file_name()?.to_str().map(ToString::to_string))
            .collect();

        assert_eq!(
            names,
            vec!["app", "app-admin", "app-nested", "my-app-web"],
            "exact > prefix (shallow before deep) > substring; ignored/hidden/files excluded"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn search_directories_path_query_matches_prefix_and_substring() {
        let base = std::env::temp_dir().join(format!(
            "fastide-dir-path-search-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("backend")).unwrap();
        std::fs::create_dir_all(base.join("my-backend")).unwrap();
        std::fs::create_dir_all(base.join("frontend")).unwrap();

        let q = format!("{}{}back", base.display(), std::path::MAIN_SEPARATOR);
        let results = search_directories(&q, None, 12);
        let names: Vec<String> = results
            .iter()
            .filter_map(|p| p.file_name()?.to_str().map(ToString::to_string))
            .collect();
        assert_eq!(names, vec!["backend", "my-backend"]);

        let _ = std::fs::remove_dir_all(&base);
    }
}
