//! Pure Git adapter (zero UI framework dependencies): status, stage/unstage,
//! commit, discard, unified diff, branch detection, and per-line gutter diff
//! markers. Talks to the system `git` binary.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

#[derive(Debug, Clone)]
pub struct GitRepo {
    root: PathBuf,
}

impl GitRepo {
    /// Discovers the enclosing Git repository root for `dir`, if any.
    pub fn discover(dir: &Path) -> Option<Self> {
        let out = Command::new("git")
            .args(["rev-parse", "--show-toplevel"])
            .current_dir(dir)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if root.is_empty() {
            return None;
        }
        let root = PathBuf::from(root);
        let root = root.canonicalize().unwrap_or(root);
        Some(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Runs `git init` in `dir` and returns the new repository.
    pub fn init(dir: &Path) -> Result<Self, String> {
        let out = Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir)
            .output()
            .map_err(|e| format!("failed to run git: {e}"))?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Self::discover(dir).ok_or_else(|| "git init succeeded but repo not found".to_string())
    }

    /// Repo-relative path for `abs` (canonicalizing symlinks), if inside the repo.
    pub fn relative_path(&self, abs: &Path) -> Option<String> {
        let abs = abs.canonicalize().unwrap_or_else(|_| abs.to_path_buf());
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

        let Some(out) = self.run(&["status", "--porcelain=v1", "-z", "-uall"]) else {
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

    pub fn diff_file(&self, entry: &GitEntry, staged: bool) -> String {
        if entry.code == 'U' && !staged {
            let full = self.root.join(&entry.path);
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
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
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
            if let Ok(content) = std::fs::read_to_string(file_path) {
                for i in 0..content.lines().count().min(20_000) {
                    marks.insert(i, GutterMark::Added);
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
        Command::new("git")
            .args(args)
            .current_dir(&self.root)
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

        if x == '?' && y == '?' {
            unstaged.push(GitEntry {
                path,
                code: 'U',
                orig_path: None,
            });
            continue;
        }
        if x == '!' {
            continue;
        }
        let conflict = x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D');
        if conflict {
            unstaged.push(GitEntry {
                path,
                code: 'C',
                orig_path: None,
            });
            continue;
        }
        if x != ' ' {
            staged.push(GitEntry {
                path: path.clone(),
                code: x,
                orig_path: orig_path.clone(),
            });
        }
        if y != ' ' {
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
}
