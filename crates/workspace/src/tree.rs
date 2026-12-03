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
    root: PathBuf,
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
            root: root.clone(),
            expanded: HashSet::from([root]),
            children: HashMap::new(),
            rows: Vec::new(),
        };
        tree.refresh();
        Ok(tree)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn root_name(&self) -> String {
        self.root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("WORKSPACE")
            .to_string()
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
        if path == self.root {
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
    /// folders) up to `limit`, for `Ctrl+P` Quick Open.
    pub fn list_files(&self, limit: usize) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            let mut subdirs = Vec::new();
            let mut files = Vec::new();
            for entry in rd.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if path.is_dir() {
                    if !IGNORED_DIRS.contains(&name) {
                        subdirs.push(path);
                    }
                } else {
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
                let rel = path
                    .strip_prefix(&self.root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();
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
        let needle = query.trim();
        if needle.is_empty() || max_matches == 0 {
            return Vec::new();
        }
        let needle_lc = needle.to_lowercase();
        let mut results = Vec::new();

        for path in self.list_files(2_000) {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            // Skip very large files (> 2 MB) during interactive global search.
            if meta.len() > 2 * 1024 * 1024 {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            let rel_path = path
                .strip_prefix(&self.root)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();

            for (idx, line) in content.lines().enumerate() {
                if let Some(byte_pos) = line.to_lowercase().find(&needle_lc) {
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
                        return results;
                    }
                }
            }
        }
        results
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
        let root = self.root.clone();
        self.collect_rows(&root, 0);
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
