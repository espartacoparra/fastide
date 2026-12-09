//! Lazy-loaded, virtualizable workspace file tree with CRUD operations.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::icons::{icon_for_path, FileIcon};

pub const QUICK_OPEN_FILE_LIMIT: usize = 50_000;

const IGNORED_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".codegraph",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".venv",
    "venv",
    "__pycache__",
    ".cache",
    ".turbo",
    ".parcel-cache",
    "coverage",
    ".svelte-kit",
    ".output",
    ".gradle",
    "vendor",
    ".idea",
];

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
        relative_display_for_roots(&self.roots, path)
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

    /// Expands every ancestor directory from the owning workspace root down to
    /// `target`'s parent so `target` becomes visible in `self.rows`, returning
    /// its visible row index if found.
    pub fn reveal_path(&mut self, target: &Path) -> Option<usize> {
        let canon_target = target.canonicalize().unwrap_or_else(|_| target.to_path_buf());
        let owning_root = self
            .roots
            .iter()
            .find(|r| {
                let cr = r.canonicalize().unwrap_or_else(|_| (*r).clone());
                canon_target.starts_with(&cr)
            })?
            .clone();
        let canon_root = owning_root
            .canonicalize()
            .unwrap_or_else(|_| owning_root.clone());
        let rel = canon_target.strip_prefix(&canon_root).ok()?;

        let mut cur = owning_root;
        let mut changed = false;
        if self.expanded.insert(cur.clone()) {
            self.load_dir(&cur);
            changed = true;
        }
        let comps: Vec<_> = rel.components().collect();
        if comps.len() > 1 {
            for comp in &comps[..comps.len() - 1] {
                cur = cur.join(comp.as_os_str());
                if cur.is_dir() && self.expanded.insert(cur.clone()) {
                    self.load_dir(&cur);
                    changed = true;
                }
            }
        }
        if changed {
            self.rebuild_rows();
        }
        self.rows.iter().position(|row| {
            row.path == target
                || row.path == canon_target
                || row.path.canonicalize().ok().as_deref() == Some(canon_target.as_path())
        })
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

    fn ensure_within_roots(&self, path: &Path) -> io::Result<PathBuf> {
        let canon = path.canonicalize()?;
        let in_root = self.roots.iter().any(|r| {
            r.canonicalize()
                .map(|cr| canon.starts_with(&cr))
                .unwrap_or(false)
        });
        if !in_root {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("path escapes workspace root: {}", path.display()),
            ));
        }
        Ok(canon)
    }

    pub fn create_file(&mut self, parent: &Path, name: &str) -> io::Result<PathBuf> {
        let name = validate_entry_name(name)?;
        let canon_parent = self.ensure_within_roots(parent)?;
        let target = canon_parent.join(name);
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
        let canon_parent = self.ensure_within_roots(parent)?;
        let target = canon_parent.join(name);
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
        self.ensure_within_roots(parent)?;
        let meta = fs::symlink_metadata(old_path)?;
        if !meta.file_type().is_symlink() {
            self.ensure_within_roots(old_path)?;
        }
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
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() {
            if let Some(parent) = path.parent() {
                self.ensure_within_roots(parent)?;
            }
            fs::remove_file(path)?;
        } else {
            self.ensure_within_roots(path)?;
            if meta.is_dir() {
                fs::remove_dir_all(path)?;
            } else {
                fs::remove_file(path)?;
            }
        }
        self.expanded.remove(path);
        self.refresh();
        Ok(())
    }

    pub fn copy_entry(&mut self, src: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
        let canon_src = self.ensure_within_roots(src)?;
        let canon_dest_dir = self.ensure_within_roots(dest_dir)?;
        if !canon_dest_dir.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "destination is not a directory",
            ));
        }
        let file_name = canon_src
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid source name"))?;
        let dest = unique_copy_path(&canon_dest_dir, file_name);
        if canon_src.is_dir() {
            if canon_dest_dir.starts_with(&canon_src) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "cannot copy directory into itself",
                ));
            }
            copy_dir_recursive(&canon_src, &dest)?;
        } else {
            fs::copy(&canon_src, &dest)?;
        }
        self.expanded.insert(dest_dir.to_path_buf());
        self.refresh();
        Ok(dest)
    }

    pub fn move_entry(&mut self, src: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
        if self.is_root(src) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to move workspace root",
            ));
        }
        let canon_src = self.ensure_within_roots(src)?;
        let canon_dest_dir = self.ensure_within_roots(dest_dir)?;
        if !canon_dest_dir.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "destination is not a directory",
            ));
        }
        if canon_src.is_dir() && canon_dest_dir.starts_with(&canon_src) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot move directory into itself",
            ));
        }
        let file_name = canon_src
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid source name"))?;
        let dest = canon_dest_dir.join(file_name);
        if dest == canon_src {
            return Ok(dest);
        }
        if dest.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("already exists: {}", dest.display()),
            ));
        }
        if fs::rename(&canon_src, &dest).is_err() {
            if canon_src.is_dir() {
                copy_dir_recursive(&canon_src, &dest)?;
                fs::remove_dir_all(&canon_src)?;
            } else {
                fs::copy(&canon_src, &dest)?;
                fs::remove_file(&canon_src)?;
            }
        }
        if self.expanded.remove(src) {
            self.expanded.insert(dest.clone());
        }
        self.expanded.insert(dest_dir.to_path_buf());
        self.refresh();
        Ok(dest)
    }

    pub fn list_dirs(&self, limit: usize) -> Vec<(String, PathBuf)> {
        const MAX_VISITED_DIRS: usize = 5_000;
        let mut out = Vec::new();
        let mut stack: Vec<PathBuf> = self.roots.iter().rev().cloned().collect();
        let mut visited = 0usize;
        while let Some(dir) = stack.pop() {
            if visited >= MAX_VISITED_DIRS || out.len() >= limit {
                break;
            }
            visited += 1;
            out.push((self.relative_display(&dir), dir.clone()));
            let Ok(rd) = fs::read_dir(&dir) else {
                continue;
            };
            let mut subdirs = Vec::new();
            for entry in rd.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() || !ft.is_dir() {
                    continue;
                }
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                    if !IGNORED_DIRS.contains(&name) {
                        subdirs.push(path);
                    }
                }
            }
            subdirs.sort();
            for d in subdirs.into_iter().rev() {
                stack.push(d);
            }
        }
        out
    }

    /// Recursively collects workspace file paths (skipping ignored build/VCS
    /// folders, `.gitignore` matches, and directory symlinks) up to `limit`,
    /// for `Ctrl+P` Quick Open.
    pub fn list_files(&self, limit: usize) -> Vec<PathBuf> {
        list_files_for_roots(&self.roots, limit)
    }

    /// Filters a pre-indexed list of workspace files for Quick Open (`Ctrl+P`)
    /// using case-insensitive multi-term substring and fuzzy matching,
    /// prioritizing filename matches over directory path matches.
    pub fn search_files_in(
        &self,
        files: &[PathBuf],
        query: &str,
        limit: usize,
    ) -> Vec<(String, PathBuf)> {
        filter_indexed_files(&self.roots, files, query, limit)
    }

    /// Filters workspace files for Quick Open (`Ctrl+P`) using case-insensitive
    /// multi-term substring and fuzzy matching against relative paths.
    pub fn search_files(&self, query: &str, limit: usize) -> Vec<(String, PathBuf)> {
        let files = self.list_files(QUICK_OPEN_FILE_LIMIT);
        self.search_files_in(&files, query, limit)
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
        let pattern = if use_regex {
            needle.to_string()
        } else {
            regex::escape(needle)
        };
        let compiled_re = regex::RegexBuilder::new(&pattern)
            .case_insensitive(true)
            .build()
            .map_err(|e| format!("Invalid regex: {e}"))?;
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
                if let Some(m) = compiled_re.find(line) {
                    let byte_pos = m.start();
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
                .case_insensitive(false)
                .build()
                .map_err(|e| format!("Invalid pattern: {e}"))?
        };

        let mut files_modified = 0usize;
        let mut total_replacements = 0usize;
        for path in self.list_files(2_000) {
            let Ok(smeta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if smeta.file_type().is_symlink() || smeta.len() > 2 * 1024 * 1024 {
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
            if updated.as_ref() != content.as_str()
                && atomic_write_file(&path, updated.as_bytes()).is_ok()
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
                let ft = e.file_type().ok()?;
                if ft.is_symlink() {
                    return None;
                }
                let name = e.file_name().to_str()?.to_string();
                let path = e.path();
                let is_dir = ft.is_dir();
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

fn unique_copy_path(dest_dir: &Path, name: &str) -> PathBuf {
    let direct = dest_dir.join(name);
    if !direct.exists() {
        return direct;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, Some(e)),
        _ => (name, None),
    };
    for idx in 1..1_000u32 {
        let suffix = if idx == 1 {
            " copy".to_string()
        } else {
            format!(" copy {idx}")
        };
        let candidate_name = match ext {
            Some(e) => format!("{stem}{suffix}.{e}"),
            None => format!("{stem}{suffix}"),
        };
        let cand = dest_dir.join(candidate_name);
        if !cand.exists() {
            return cand;
        }
    }
    dest_dir.join(format!("{name}.copy"))
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let target = dest.join(entry.file_name());
        if ft.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if ft.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn atomic_write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = std::process::id();
    for attempt in 0..8u32 {
        let tmp = parent.join(format!(".fastide-replace-{pid}-{nanos}-{attempt}.tmp"));
        if let Ok(mut f) = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
        {
            let res = f.write_all(bytes).and_then(|()| f.sync_all());
            drop(f);
            if res.is_ok() && fs::rename(&tmp, path).is_ok() {
                return Ok(());
            }
            let _ = fs::remove_file(&tmp);
            return Err(io::Error::other("atomic replace failed"));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create temp file for replace",
    ))
}

fn validate_entry_name(name: &str) -> io::Result<&str> {
    let trimmed = name.trim();
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or(trimmed)
        .to_ascii_uppercase();
    let is_windows_reserved = matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || is_windows_reserved
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid name: '{name}'"),
        ));
    }
    Ok(trimmed)
}

pub fn relative_display_for_roots(roots: &[PathBuf], path: &Path) -> String {
    for root in roots {
        if let Ok(rel) = path.strip_prefix(root) {
            if roots.len() > 1 {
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

#[derive(Default)]
struct RootIgnore {
    dir_names: HashSet<String>,
    file_or_dir_names: HashSet<String>,
    suffixes: Vec<String>,
    rel_prefixes: Vec<String>,
}

impl RootIgnore {
    fn from_root(root: &Path) -> Self {
        let mut ignore = Self::default();
        let Ok(content) = fs::read_to_string(root.join(".gitignore")) else {
            return ignore;
        };
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
                continue;
            }
            let dir_only = line.ends_with('/');
            let cleaned = line.trim_start_matches('/').trim_end_matches('/');
            if cleaned.is_empty() {
                continue;
            }
            if let Some(suffix) = cleaned.strip_prefix('*') {
                if !suffix.contains('*') && !suffix.contains('/') && !suffix.is_empty() {
                    ignore.suffixes.push(suffix.to_string());
                }
                continue;
            }
            if cleaned.contains('*') {
                continue;
            }
            if cleaned.contains('/') {
                ignore.rel_prefixes.push(cleaned.to_string());
            } else if dir_only {
                ignore.dir_names.insert(cleaned.to_string());
            } else {
                ignore.file_or_dir_names.insert(cleaned.to_string());
            }
        }
        ignore
    }

    fn is_ignored(&self, root: &Path, path: &Path, name: &str, is_dir: bool) -> bool {
        if is_dir && self.dir_names.contains(name) {
            return true;
        }
        if self.file_or_dir_names.contains(name) {
            return true;
        }
        if self.suffixes.iter().any(|s| name.ends_with(s)) {
            return true;
        }
        if !self.rel_prefixes.is_empty() {
            if let Ok(rel) = path.strip_prefix(root) {
                let rel_norm = rel.to_string_lossy().replace('\\', "/");
                if self.rel_prefixes.iter().any(|p| {
                    rel_norm == *p
                        || (rel_norm.starts_with(p.as_str())
                            && rel_norm.as_bytes().get(p.len()) == Some(&b'/'))
                }) {
                    return true;
                }
            }
        }
        false
    }
}

/// Recursively collects workspace file paths across `roots` using breadth-first
/// traversal (skipping ignored build/VCS folders, root `.gitignore` patterns,
/// and symlinks) up to `limit`. Safe to call from a background thread.
pub fn list_files_for_roots(roots: &[PathBuf], limit: usize) -> Vec<PathBuf> {
    const MAX_VISITED_DIRS: usize = 50_000;
    if limit == 0 || roots.is_empty() {
        return Vec::new();
    }
    let ignores: Vec<RootIgnore> = roots.iter().map(|r| RootIgnore::from_root(r)).collect();
    let mut out = Vec::new();
    let mut queue: VecDeque<(PathBuf, usize)> = roots
        .iter()
        .enumerate()
        .map(|(idx, r)| (r.clone(), idx))
        .collect();
    let mut visited_dirs = 0usize;

    while let Some((dir, root_idx)) = queue.pop_front() {
        if visited_dirs >= MAX_VISITED_DIRS {
            break;
        }
        visited_dirs += 1;
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        let root = &roots[root_idx];
        let ignore = &ignores[root_idx];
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
                if IGNORED_DIRS.contains(&name) || ignore.is_ignored(root, &path, name, true) {
                    continue;
                }
                subdirs.push(path);
            } else if ft.is_file() {
                if ignore.is_ignored(root, &path, name, false) {
                    continue;
                }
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
        for d in subdirs {
            queue.push_back((d, root_idx));
        }
    }
    out
}

fn is_word_boundary_prev(ch: char) -> bool {
    matches!(ch, '/' | '\\' | '_' | '-' | '.' | ' ')
}

fn contains_at_boundary(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        if abs == 0 {
            return true;
        }
        if let Some(prev) = haystack[..abs].chars().next_back() {
            if is_word_boundary_prev(prev) {
                return true;
            }
        }
        start = abs + needle.len().max(1);
        if start >= haystack.len() {
            break;
        }
    }
    false
}

/// Fuzzy subsequence score (lower is better). Rewards consecutive matches and
/// word-boundary hits, penalizes wide gaps and late starts.
fn fuzzy_subsequence_score(needle: &str, haystack: &str) -> Option<u32> {
    let mut n_chars = needle.chars();
    let mut target = n_chars.next()?;
    let mut penalty: u32 = 0;
    let mut prev_match_idx: Option<usize> = None;
    let mut prev_ch: Option<char> = None;

    for (idx, ch) in haystack.chars().enumerate() {
        if ch == target {
            if let Some(prev_idx) = prev_match_idx {
                let gap = idx.saturating_sub(prev_idx + 1);
                if gap > 0 {
                    penalty = penalty.saturating_add((gap as u32).min(20) * 2);
                    if !prev_ch.is_some_and(is_word_boundary_prev) {
                        penalty = penalty.saturating_add(4);
                    }
                }
            } else {
                // First matched character: reward start or boundary.
                if idx > 0 && !prev_ch.is_some_and(is_word_boundary_prev) {
                    penalty = penalty.saturating_add((idx as u32).min(20));
                }
            }
            prev_match_idx = Some(idx);
            match n_chars.next() {
                Some(next) => target = next,
                None => return Some(penalty.min(80)),
            }
        }
        prev_ch = Some(ch);
    }
    None
}

fn score_term(term: &str, file_lc: &str, rel_lc: &str) -> Option<(u32, bool)> {
    if file_lc == term {
        return Some((0, true));
    }
    if file_lc.starts_with(term) {
        return Some((10, true));
    }
    if contains_at_boundary(file_lc, term) {
        return Some((20, true));
    }
    if file_lc.contains(term) {
        return Some((35, true));
    }
    if let Some(fuzzy) = fuzzy_subsequence_score(term, file_lc) {
        return Some((55 + fuzzy, true));
    }
    if contains_at_boundary(rel_lc, term) {
        return Some((140, false));
    }
    if rel_lc.contains(term) {
        return Some((160, false));
    }
    if let Some(fuzzy) = fuzzy_subsequence_score(term, rel_lc) {
        return Some((220 + fuzzy, false));
    }
    None
}

/// Filters a pre-indexed file list for Quick Open (`Ctrl+P`) using
/// case-insensitive multi-term substring and fuzzy matching.
pub fn filter_indexed_files(
    roots: &[PathBuf],
    files: &[PathBuf],
    query: &str,
    limit: usize,
) -> Vec<(String, PathBuf)> {
    if limit == 0 {
        return Vec::new();
    }
    let trimmed = query.trim();
    let terms: Vec<String> = trimmed
        .split_whitespace()
        .map(|t| t.to_lowercase().replace('\\', "/"))
        .collect();

    if terms.is_empty() {
        return files
            .iter()
            .take(limit)
            .map(|path| (relative_display_for_roots(roots, path), path.clone()))
            .collect();
    }

    let q_lc = trimmed.to_lowercase().replace('\\', "/");

    let mut matched: Vec<(u32, usize, usize, String, PathBuf)> = files
        .iter()
        .filter_map(|path| {
            let rel = relative_display_for_roots(roots, path);
            let rel_lc = rel.to_lowercase().replace('\\', "/");
            let file_lc = rel_lc
                .rsplit_once('/')
                .map(|(_, f)| f)
                .unwrap_or(rel_lc.as_str());

            let mut total_score: u32 = 0;
            let mut any_file_hit = false;
            for term in &terms {
                let (s, hit_file) = score_term(term, file_lc, &rel_lc)?;
                total_score = total_score.saturating_add(s);
                any_file_hit |= hit_file;
            }

            // Reward full-query matches directly on the filename.
            if terms.len() == 1 {
                // Already reflected in score_term; give small bonus if stem matches exactly.
                let stem_lc = file_lc.rsplit_once('.').map(|(s, _)| s).unwrap_or(file_lc);
                if stem_lc == q_lc {
                    total_score = total_score.saturating_sub(5);
                }
            } else if any_file_hit {
                // Multi-term queries that also hit the filename beat directory-only hits.
                total_score = total_score.saturating_sub(25);
            }

            let depth = rel_lc.matches('/').count();
            let rel_len = rel.len();
            Some((total_score, depth, rel_len, rel, path.clone()))
        })
        .collect();

    matched.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
    });

    matched
        .into_iter()
        .take(limit)
        .map(|(_, _, _, rel, path)| (rel, path))
        .collect()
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

    #[test]
    fn search_handles_case_byte_expansion_and_literal_replace_preserves_case() {
        let root = make_temp_dir("utf8-search");
        fs::write(root.join("case.txt"), "Straße x\nFOO foo\n").unwrap();
        let tree = FileTree::open(&root).unwrap();

        // Must not panic when to_lowercase changes UTF-8 byte length (ẞ / İ)
        fs::write(root.join("sharp.txt"), "ẞx\nİy\n").unwrap();
        let hits = tree.search_text("x", 10);
        assert!(hits.iter().any(|h| h.rel_path.ends_with("sharp.txt")));

        let (_, count) = tree.replace_text("foo", "bar", false).unwrap();
        assert_eq!(count, 1);
        let updated = fs::read_to_string(root.join("case.txt")).unwrap();
        assert!(updated.contains("FOO bar"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_windows_reserved_and_escape_paths() {
        assert!(validate_entry_name("C:evil").is_err());
        assert!(validate_entry_name("NUL.txt").is_err());

        let root = make_temp_dir("containment");
        let outside = make_temp_dir("outside");
        let mut tree = FileTree::open(&root).unwrap();
        assert!(tree.create_file(&outside, "evil.txt").is_err());
        assert!(tree.delete(&outside).is_err());

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn copy_and_move_entries_work_and_block_self_nesting() {
        let root = make_temp_dir("copy-move");
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        let file = dir_a.join("hello.txt");
        fs::write(&file, "world").unwrap();

        let mut tree = FileTree::open(&root).unwrap();
        let copied_same = tree.copy_entry(&file, &dir_a).unwrap();
        assert!(copied_same.ends_with("hello copy.txt"));
        assert_eq!(fs::read_to_string(&copied_same).unwrap(), "world");

        let moved = tree.move_entry(&copied_same, &dir_b).unwrap();
        assert!(moved.ends_with("hello copy.txt"));
        assert!(!copied_same.exists());
        assert!(moved.exists());

        // Cannot move a directory into itself
        let sub = dir_a.join("sub");
        fs::create_dir_all(&sub).unwrap();
        assert!(tree.move_entry(&dir_a, &sub).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn quick_open_finds_deep_files_beyond_2000_and_skips_ignored() {
        let root = make_temp_dir("deep-search");
        // Create >2000 files in a sibling directory so the old 2000-file cap would truncate.
        let bulk = root.join("aaa_bulk");
        fs::create_dir_all(&bulk).unwrap();
        for i in 0..2_100 {
            fs::write(bulk.join(format!("file_{i:04}.txt")), "").unwrap();
        }
        // Create ignored directories and .gitignore entries.
        fs::write(root.join(".gitignore"), "generated/\n*.log\n").unwrap();
        fs::create_dir_all(root.join("dist")).unwrap();
        fs::write(root.join("dist/needle_deep.rs"), "").unwrap();
        fs::create_dir_all(root.join("generated")).unwrap();
        fs::write(root.join("generated/needle_deep.rs"), "").unwrap();
        fs::write(root.join("needle_deep.log"), "").unwrap();

        // Create a deeply nested target file (6 levels deep).
        let deep = root.join("zzz/a/b/c/d/e");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("needle_deep.rs"), "fn deep() {}\n").unwrap();

        let tree = FileTree::open(&root).unwrap();
        let hits = tree.search_files("needle_deep", 10);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].0.ends_with("zzz/a/b/c/d/e/needle_deep.rs"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn quick_open_ranks_filename_above_path_and_supports_multi_term_and_fuzzy() {
        let root = make_temp_dir("ranking");
        let dir_wb = root.join("crates/app/src/workbench");
        let dir_other = root.join("palette/nested");
        fs::create_dir_all(&dir_wb).unwrap();
        fs::create_dir_all(&dir_other).unwrap();
        fs::write(dir_wb.join("palette.rs"), "").unwrap();
        fs::write(dir_other.join("helpers.rs"), "").unwrap();

        let tree = FileTree::open(&root).unwrap();
        let indexed = tree.list_files(QUICK_OPEN_FILE_LIMIT);

        // Filename match ("palette.rs") must rank ahead of directory-only match ("palette/nested/helpers.rs").
        let hits = tree.search_files_in(&indexed, "palette", 10);
        assert_eq!(hits.len(), 2);
        assert!(hits[0].0.ends_with("palette.rs"));

        // Multi-term query across path + filename.
        let multi = tree.search_files_in(&indexed, "workbench pal", 10);
        assert_eq!(multi.len(), 1);
        assert!(multi[0].0.ends_with("workbench/palette.rs"));

        // Fuzzy subsequence query.
        let fuzzy = tree.search_files_in(&indexed, "wbpal", 10);
        assert_eq!(fuzzy.len(), 1);
        assert!(fuzzy[0].0.ends_with("workbench/palette.rs"));

        let _ = fs::remove_dir_all(&root);
    }
}
