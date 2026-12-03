//! Pure Git adapter (zero UI framework dependencies): status, stage/unstage,
//! commit, unified diff, branch detection, and per-line gutter diff markers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitEntry {
    pub path: String,
    pub code: char,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatus {
    pub branch: String,
    pub staged: Vec<GitEntry>,
    pub unstaged: Vec<GitEntry>,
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
        Some(Self {
            root: PathBuf::from(root),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn status(&self) -> GitStatus {
        let branch = self.current_branch().unwrap_or_else(|| "HEAD".to_string());
        let mut staged = Vec::new();
        let mut unstaged = Vec::new();

        let Ok(out) = Command::new("git")
            .args(["status", "--porcelain=v1", "-uall"])
            .current_dir(&self.root)
            .output()
        else {
            return GitStatus {
                branch,
                staged,
                unstaged,
            };
        };

        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if line.len() < 4 {
                    continue;
                }
                let bytes = line.as_bytes();
                let x = bytes[0] as char;
                let y = bytes[1] as char;
                let path = line[3..].trim().to_string();
                if x == '?' && y == '?' {
                    unstaged.push(GitEntry { path, code: 'U' });
                    continue;
                }
                if x != ' ' {
                    staged.push(GitEntry {
                        path: path.clone(),
                        code: x,
                    });
                }
                if y != ' ' {
                    unstaged.push(GitEntry { path, code: y });
                }
            }
        }

        GitStatus {
            branch,
            staged,
            unstaged,
        }
    }

    pub fn stage(&self, rel_path: &str) -> Result<(), String> {
        self.run_ok(&["add", "--", rel_path])
    }

    pub fn unstage(&self, rel_path: &str) -> Result<(), String> {
        // `git reset HEAD -- <path>` also works on repos with commits; fallback to `rm --cached` for initial commits.
        if self.run_ok(&["reset", "HEAD", "--", rel_path]).is_ok() {
            return Ok(());
        }
        self.run_ok(&["rm", "--cached", "--", rel_path])
    }

    pub fn commit(&self, message: &str) -> Result<String, String> {
        let msg = message.trim();
        if msg.is_empty() {
            return Err("commit message is empty".to_string());
        }
        let out = Command::new("git")
            .args(["commit", "-m", msg])
            .current_dir(&self.root)
            .output()
            .map_err(|e| format!("git commit failed: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .unwrap_or("Committed")
                .to_string())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }

    pub fn diff_file(&self, rel_path: &str, staged: bool) -> String {
        let mut args = vec!["diff", "--no-color"];
        if staged {
            args.push("--cached");
        }
        args.push("--");
        args.push(rel_path);

        let Ok(out) = Command::new("git")
            .args(&args)
            .current_dir(&self.root)
            .output()
        else {
            return String::new();
        };
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if text.is_empty() && !staged {
            // Untracked file preview
            let full = self.root.join(rel_path);
            if let Ok(content) = std::fs::read_to_string(full) {
                return content
                    .lines()
                    .take(200)
                    .map(|l| format!("+{l}"))
                    .collect::<Vec<_>>()
                    .join("\n");
            }
        }
        text
    }

    /// Computes 0-based line gutter diff markers for `file_path` against `HEAD`.
    pub fn gutter_markers(&self, file_path: &Path) -> HashMap<usize, GutterMark> {
        let Ok(rel) = file_path.strip_prefix(&self.root) else {
            return HashMap::new();
        };
        let Some(rel_str) = rel.to_str() else {
            return HashMap::new();
        };
        let Ok(out) = Command::new("git")
            .args(["diff", "-U0", "--no-color", "HEAD", "--", rel_str])
            .current_dir(&self.root)
            .output()
        else {
            return HashMap::new();
        };
        if !out.status.success() {
            return HashMap::new();
        }
        parse_unified_zero_hunks(&String::from_utf8_lossy(&out.stdout))
    }

    fn current_branch(&self) -> Option<String> {
        let out = Command::new("git")
            .args(["symbolic-ref", "--short", "HEAD"])
            .current_dir(&self.root)
            .output()
            .ok()?;
        if out.status.success() {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
        let out = Command::new("git")
            .args(["rev-parse", "--short", "HEAD"])
            .current_dir(&self.root)
            .output()
            .ok()?;
        if out.status.success() {
            let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !sha.is_empty() {
                return Some(sha);
            }
        }
        None
    }

    fn run_ok(&self, args: &[&str]) -> Result<(), String> {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .output()
            .map_err(|e| format!("git failed: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }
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
            let row = new_start.saturating_sub(1);
            marks.insert(row, GutterMark::Deleted);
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
        run(&["init"]);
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

        repo.stage("hello.rs").unwrap();
        let st = repo.status();
        assert_eq!(st.staged.len(), 1);

        repo.unstage("hello.rs").unwrap();
        let st = repo.status();
        assert!(st.staged.is_empty());

        repo.stage("hello.rs").unwrap();
        repo.commit("initial commit").unwrap();
        let st = repo.status();
        assert!(st.staged.is_empty());
        assert!(st.unstaged.is_empty());

        // Modify line 2 and add line 4
        fs::write(&file, "line1\nLINE2\nline3\nline4\n").unwrap();
        let marks = repo.gutter_markers(&file);
        assert_eq!(marks.get(&1), Some(&GutterMark::Modified));
        assert_eq!(marks.get(&3), Some(&GutterMark::Added));

        let diff = repo.diff_file("hello.rs", false);
        assert!(diff.contains("+LINE2"));

        fs::remove_dir_all(&dir).unwrap();
    }
}
