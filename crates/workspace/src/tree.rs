//! Lazy-loaded, virtualizable workspace file tree with CRUD operations.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::icons::{icon_for_path, FileIcon};

const IGNORED_DIRS: &[&str] = &[".git", "target", "node_modules", ".codegraph"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    pub path: PathBuf,
    pub rel_path: String,
    pub line: usize,
    pub col: usize,
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRow {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub is_root: bool,
    pub expanded: bool,
    pub icon: FileIcon,
}

#[derive(Debug, Clone)]
struct DirEntry {
    path: PathBuf,
    name: String,
    is_dir: bool,
}

/// Pure file-tree model for a workspace folder.
///
/// Only expanded directories are read from disk, and `visible_rows()` exposes
/// a flat slice ready for virtualized viewport rendering.
#[derive(Debug)]
pub struct FileTree {
    roots: Vec<PathBuf>,
    expanded: HashSet<PathBuf>,
    children: HashMap<PathBuf, Vec<DirEntry>>,
    rows: Vec<TreeRow>,
}

impl FileTree {
    pub fn open(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("not a directory: {}", root.display()),
            ));
        }
        let mut tree = Self {
            roots: vec![root.clone()],
            expanded: HashSet::from([root]),
            children: HashMap::new(),
            rows: Vec::new(),
        };
        tree.refresh();
        Ok(tree)
    }

    pub fn root(&self) -> &Path {
        &self.roots[0]
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    pub fn is_root(&self, path: &Path) -> bool {
        self.roots.iter().any(|r| r == path)
    }

    /// Adds another root folder to the workspace. Returns `Ok(true)` if added,
    /// or `Ok(false)` if that folder is already in the workspace.
    pub fn add_root(&mut self, root: impl Into<PathBuf>) -> io::Result<bool> {
        let root = root.into();
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("not a directory: {}", root.display()),
            ));
        }
        if self.roots.iter().any(|existing| existing == &root) {
            return Ok(false);
        }
        self.roots.push(root.clone());
        self.expanded.insert(root);
        self.refresh();
        Ok(true)
    }

    /// Removes a root folder from a multi-root workspace. Returns `true` if
    /// removed; refuses to remove the last remaining root.
    pub fn remove_root(&mut self, root: &Path) -> bool {
        if self.roots.len() <= 1 {
            return false;
        }
        let Some(pos) = self.roots.iter().position(|r| r == root) else {
            return false;
        };
        self.roots.remove(pos);
        self.expanded.retain(|p| !p.starts_with(root));
        self.children.retain(|p, _| !p.starts_with(root));
        self.refresh();
        true
    }

    pub fn root_name(&self) -> String {
        let first = self.roots[0]
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("WORKSPACE");
        if self.roots.len() == 1 {
            first.to_string()
        } else {
            format!("{first} (+{})", self.roots.len() - 1)
        }
    }

    pub fn relative_display(&self, path: &Path) -> String {
        for root in &self.roots {
            if let Ok(rel) = path.strip_prefix(root) {
                if self.roots.len() > 1 {
                    let prefix = root
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("workspace");
                    return format!("{prefix}/{}", rel.to_string_lossy());
                }
                return rel.to_string_lossy().into_owned();
            }
        }
        path.to_string_lossy().into_owned()
    }

    /// Flat slice of currently visible rows (for virtualized rendering).
    pub fn visible_rows(&self) -> &[TreeRow] {
        &self.rows
    }

    /// Returns the slice of rows overlapping `[first..first + count]`.
    pub fn visible_slice(&self, first: usize, count: usize) -> &[TreeRow] {
        if first >= self.rows.len() || count == 0 {
            return &[];
        }
        let end = (first + count).min(self.rows.len());
        &self.rows[first..end]
    }

    pub fn is_expanded(&self, path: &Path) -> bool {
        self.expanded.contains(path)
    }

    pub fn toggle_dir(&mut self, path: &Path) {
        if self.expanded.contains(path) {
            self.expanded.remove(path);
            self.children.retain(|p, _| !p.starts_with(path));
        } else {
            self.expanded.insert(path.to_path_buf());
            self.load_dir(path);
        }
        self.rebuild_rows();
    }

    pub fn expand_dir(&mut self, path: &Path) {
        if self.expanded.insert(path.to_path_buf()) {
            self.load_dir(path);
            self.rebuild_rows();
        }
    }

    /// Re-reads all currently expanded directories from disk.
    pub fn refresh(&mut self) {
        self.children.clear();
        let dirs: Vec<PathBuf> = self.expanded.iter().cloned().collect();
        for dir in dirs {
            if dir.is_dir() {
                self.load_dir(&dir);
            } else {
                self.expanded.remove(&dir);
            }
        }
        self.rebuild_rows();
    }

    pub fn create_file(&mut self, parent: &Path, name: &str) -> io::Result<PathBuf> {
        let name = validate_entry_name(name)?;
        let target = parent.join(name);
        if target.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("already exists: {}", target.display()),
            ));
        }
        fs::File::create(&target)?;
        self.expanded.insert(parent.to_path_buf());
        self.refresh();
        Ok(target)
    }

    pub fn create_dir(&mut self, parent: &Path, name: &str) -> io::Result<PathBuf> {
        let name = validate_entry_name(name)?;
        let target = parent.join(name);
        if target.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("already exists: {}", target.display()),
            ));
        }
        fs::create_dir(&target)?;
        self.expanded.insert(parent.to_path_buf());
        self.refresh();
        Ok(target)
    }

    pub fn rename(&mut self, old_path: &Path, new_name: &str) -> io::Result<PathBuf> {
        let new_name = validate_entry_name(new_name)?;
        let parent = old_path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "cannot rename root path")
        })?;
        let new_path = parent.join(new_name);
        if new_path.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("already exists: {}", new_path.display()),
            ));
        }
        fs::rename(old_path, &new_path)?;
        if self.expanded.remove(old_path) {
            self.expanded.insert(new_path.clone());
        }
        self.refresh();
        Ok(new_path)
    }

    pub fn delete(&mut self, path: &Path) -> io::Result<()> {
        if self.is_root(path) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to delete workspace root",
            ));
        }
        if path.is_dir() {
            fs::remove_dir_all(path)?;
        } else {
            fs::remove_file(path)?;
        }
        self.expanded.remove(path);
        self.refresh();
        Ok(())
    }

    /// Recursively collects workspace file paths (skipping ignored build/VCS
    /// folders and directory symlinks) up to `limit`, for `Ctrl+P` Quick Open.
    pub fn list_files(&self, limit: usize) -> Vec<PathBuf> {
        const MAX_VISITED_DIRS: usize = 10_000;
        let mut out = Vec::new();
        let mut stack: Vec<PathBuf> = self.roots.iter().rev().cloned().collect();
        let mut visited_dirs = 0usize;
        while let Some(dir) = stack.pop() {
            if visited_dirs >= MAX_VISITED_DIRS {
                break;
            }
            visited_dirs += 1;
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            let mut subdirs = Vec::new();
            let mut files = Vec::new();
            for entry in rd.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if ft.is_dir() {
                    if !IGNORED_DIRS.contains(&name) {
                        subdirs.push(path);
                    }
                } else if ft.is_file() {
                    files.push(path);
                }
            }
            files.sort();
            subdirs.sort();
            for f in files {
                out.push(f);
                if out.len() >= limit {
                    return out;
                }
            }
            for d in subdirs.into_iter().rev() {
                stack.push(d);
            }
        }
        out
    }

    /// Filters workspace files for Quick Open (`Ctrl+P`) using case-insensitive
    /// multi-term substring matching against relative paths.
    pub fn search_files(&self, query: &str, limit: usize) -> Vec<(String, PathBuf)> {
        let files = self.list_files(2_000);
        let trimmed = query.trim();
        let terms: Vec<String> = trimmed
            .split_whitespace()
            .map(|t| t.to_lowercase())
            .collect();

        let mut matched: Vec<(u8, String, PathBuf)> = files
            .into_iter()
            .filter_map(|path| {
                let rel = self.relative_display(&path);
                if terms.is_empty() {
                    return Some((0, rel, path));
                }
                let rel_lc = rel.to_lowercase();
                if !terms.iter().all(|t| rel_lc.contains(t)) {
                    return None;
                }
                let file_lc = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_lowercase();
                let q_lc = trimmed.to_lowercase();
                let rank = if file_lc.starts_with(&q_lc) {
                    0
                } else if file_lc.contains(&q_lc) {
                    1
                } else {
                    2
                };
                Some((rank, rel, path))
            })
            .collect();

        matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        matched
            .into_iter()
            .take(limit)
            .map(|(_, rel, path)| (rel, path))
            .collect()
    }

    /// Global case-insensitive text search across workspace files (skipping
    /// ignored build/VCS folders and binary/oversized files).
    pub fn search_text(&self, query: &str, max_matches: usize) -> Vec<SearchMatch> {
        self.search_text_with_options(query, false, max_matches)
            .unwrap_or_default()
    }

    /// Global text or regex search across all workspace roots.
    pub fn search_text_with_options(
        &self,
        query: &str,
        use_regex: bool,
        max_matches: usize,
    ) -> Result<Vec<SearchMatch>, String> {
        let needle = query.trim();
        if needle.is_empty() || max_matches == 0 {
            return Ok(Vec::new());
        }
        let compiled_re = if use_regex {
            Some(
                regex::RegexBuilder::new(needle)
                    .case_insensitive(true)
                    .build()
                    .map_err(|e| format!("Invalid regex: {e}"))?,
            )
        } else {
            None
        };
        let needle_lc = needle.to_lowercase();
        let mut results = Vec::new();

        for path in self.list_files(2_000) {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.len() > 2 * 1024 * 1024 {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            let rel_path = self.relative_display(&path);

            for (idx, line) in content.lines().enumerate() {
                let found_byte = if let Some(re) = &compiled_re {
                    re.find(line).map(|m| m.start())
                } else {
                    line.to_lowercase().find(&needle_lc)
                };
                if let Some(byte_pos) = found_byte {
                    let col = line[..byte_pos.min(line.len())].chars().count() + 1;
                    let preview = line.trim().chars().take(120).collect();
                    results.push(SearchMatch {
                        path: path.clone(),
                        rel_path: rel_path.clone(),
                        line: idx + 1,
                        col,
                        preview,
                    });
                    if results.len() >= max_matches {
                        return Ok(results);
                    }
                }
            }
        }
        Ok(results)
    }

    /// Replaces all occurrences of `query` (literal or regex) across workspace
    /// files, returning `(files_modified, total_replacements)`.
    pub fn replace_text(
        &self,
        query: &str,
        replacement: &str,
        use_regex: bool,
    ) -> Result<(usize, usize), String> {
        let needle = query.trim();
        if needle.is_empty() {
            return Ok((0, 0));
        }
        let re = if use_regex {
            regex::RegexBuilder::new(needle)
                .case_insensitive(true)
                .build()
                .map_err(|e| format!("Invalid regex: {e}"))?
        } else {
            regex::RegexBuilder::new(&regex::escape(needle))
                .case_insensitive(true)
                .build()
                .map_err(|e| format!("Invalid pattern: {e}"))?
        };

        let mut files_modified = 0usize;
        let mut total_replacements = 0usize;
        for path in self.list_files(2_000) {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.len() > 2 * 1024 * 1024 {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            let count = re.find_iter(&content).count();
            if count == 0 {
                continue;
            }
            let updated = re.replace_all(&content, replacement);
            if updated.as_ref() != content.as_str() && fs::write(&path, updated.as_bytes()).is_ok()
            {
                files_modified += 1;
                total_replacements += count;
            }
        }
        Ok((files_modified, total_replacements))
    }

    fn load_dir(&mut self, dir: &Path) {
        let Ok(read_dir) = fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<DirEntry> = read_dir
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_str()?.to_string();
                let path = e.path();
                let is_dir = path.is_dir();
                if is_dir && IGNORED_DIRS.contains(&name.as_str()) {
                    return None;
                }
                Some(DirEntry { path, name, is_dir })
            })
            .collect();
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        self.children.insert(dir.to_path_buf(), entries);
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        if self.roots.len() == 1 {
            let root = self.roots[0].clone();
            self.collect_rows(&root, 0);
        } else {
            let roots = self.roots.clone();
            for root in roots {
                let expanded = self.expanded.contains(&root);
                let name = root
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("workspace")
                    .to_string();
                let icon = icon_for_path(&root, true, expanded);
                self.rows.push(TreeRow {
                    path: root.clone(),
                    name,
                    depth: 0,
                    is_dir: true,
                    is_root: true,
                    expanded,
                    icon,
                });
                if expanded {
                    self.collect_rows(&root, 1);
                }
            }
        }
    }

    fn collect_rows(&mut self, dir: &Path, depth: usize) {
        let Some(entries) = self.children.get(dir).cloned() else {
            return;
        };
        for entry in entries {
            let expanded = entry.is_dir && self.expanded.contains(&entry.path);
            let icon = icon_for_path(&entry.path, entry.is_dir, expanded);
            self.rows.push(TreeRow {
                path: entry.path.clone(),
                name: entry.name,
                depth,
                is_dir: entry.is_dir,
                is_root: false,
                expanded,
                icon,
            });
            if expanded {
                self.collect_rows(&entry.path, depth + 1);
            }
        }
    }
}

fn validate_entry_name(name: &str) -> io::Result<&str> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid name: '{name}'"),
        ));
    }
    Ok(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("fastide-tree-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn multi_root_tree_lists_searches_and_removes_roots() {
        let a = make_temp_dir("proj-a");
        let b = make_temp_dir("proj-b");
        fs::write(a.join("alpha.rs"), "fn hello_alpha() {}\n").unwrap();
        fs::write(b.join("beta.rs"), "fn hello_beta() {}\n").unwrap();

        let mut tree = FileTree::open(&a).unwrap();
        assert_eq!(tree.roots().len(), 1);
        assert!(tree.add_root(&b).unwrap());
        assert!(!tree.add_root(&b).unwrap()); // duplicate ignored
        assert_eq!(tree.roots().len(), 2);

        let root_rows: Vec<&TreeRow> = tree.visible_rows().iter().filter(|r| r.is_root).collect();
        assert_eq!(root_rows.len(), 2);

        let files = tree.search_files("beta", 10);
        assert_eq!(files.len(), 1);
        assert!(files[0].0.ends_with("beta.rs"));

        let matches = tree.search_text("hello_", 10);
        assert_eq!(matches.len(), 2);

        assert!(tree.remove_root(&b));
        assert_eq!(tree.roots().len(), 1);
        assert!(!tree.remove_root(&a)); // refuses removing last root

        let re_matches = tree
            .search_text_with_options(r"hello_\w+", true, 10)
            .unwrap();
        assert_eq!(re_matches.len(), 1);
        let (files_mod, count) = tree.replace_text(r"hello_alpha", "hi_alpha", true).unwrap();
        assert_eq!((files_mod, count), (1, 1));
        assert!(fs::read_to_string(a.join("alpha.rs"))
            .unwrap()
            .contains("hi_alpha"));

        let _ = fs::remove_dir_all(&a);
        let _ = fs::remove_dir_all(&b);
    }
}
