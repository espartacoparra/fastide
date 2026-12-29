//! Git Graph backend: commit log with deterministic lane layout, per-commit
//! changed files, and side-by-side file diffs for a single commit.
//!
//! Lane layout is computed in pure Rust from parent links instead of parsing
//! `git log --graph`, so the output is identical on Linux and Windows.

use super::{myers_diff_ops, DiffCell, DiffKind, DiffOp, DiffRow, GitRepo, MAX_DIFF_BYTES};

/// Upper bound on commits returned by [`GitRepo::graph_log`].
const MAX_GRAPH_LOG_COMMITS: usize = 2_000;
/// Separates fields inside one `git log` record (ASCII unit separator).
const FIELD_SEP: char = '\x1f';
/// Terminates each `git log` record (ASCII record separator).
const RECORD_SEP: char = '\x1e';
/// Hash, short hash, parents, author, relative date, decorations, subject.
const GRAPH_LOG_FORMAT: &str = "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ar%x1f%D%x1f%s%x1e";
/// Unchanged lines kept around each changed block (matches `git diff -U3`).
const FILE_DIFF_CONTEXT: usize = 3;
/// Edit-distance cap for the line diff; beyond it the whole file shows as replaced.
const FILE_DIFF_MAX_EDIT: usize = 1_024;

/// One commit in the Git Graph, with its lane placement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitGraphCommit {
    /// Full commit hash.
    pub hash: String,
    /// Abbreviated hash chosen by git (`%h`).
    pub short_hash: String,
    /// Full parent hashes, first parent first. Empty for root commits.
    pub parents: Vec<String>,
    /// Author name (`%an`).
    pub author: String,
    /// Relative date such as `2 hours ago` (`%ar`).
    pub relative_date: String,
    /// Commit subject (`%s`).
    pub subject: String,
    /// Decorations split on `, ` (e.g. `HEAD -> main`, `origin/main`, `tag: v1.0`).
    pub refs: Vec<String>,
    /// Column index of this commit's dot inside `graph_prefix`.
    pub lane: usize,
    /// Two characters per lane column (`* `, `| * `, `* | `). The commit dot sits at `2 * lane`.
    pub graph_prefix: String,
    /// Palette index that stays stable along a lane. UIs take it modulo their palette length.
    pub color_idx: usize,
}

/// One file touched by a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitFileChange {
    /// Repository-relative path (the new path for renames and copies).
    pub path: String,
    /// First letter of git's status: `M`, `A`, `D`, `R`, `C`, or `T`.
    pub status: String,
}

impl GitRepo {
    /// Returns up to `limit` commits across all refs, newest first, with lane layout.
    pub fn graph_log(&self, limit: usize) -> Vec<GitGraphCommit> {
        if limit == 0 {
            return Vec::new();
        }
        let count = limit.min(MAX_GRAPH_LOG_COMMITS).to_string();
        let Some(out) = self.run(&[
            "log",
            "--all",
            "--date-order",
            "--no-color",
            "--no-show-signature",
            "-n",
            &count,
            GRAPH_LOG_FORMAT,
        ]) else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        parse_graph_log(&String::from_utf8_lossy(&out.stdout))
    }

    /// Lists the files changed by `hash`.
    pub fn commit_files(&self, hash: &str) -> Vec<CommitFileChange> {
        let Some(sha) = commit_hash_arg(hash) else {
            return Vec::new();
        };
        let Some(out) = self.run(&[
            "diff-tree",
            "--no-commit-id",
            "--name-status",
            "-r",
            "--root",
            sha,
        ]) else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        parse_name_status(&String::from_utf8_lossy(&out.stdout))
    }

    /// Side-by-side rows for `rel_path` as changed by `hash`.
    pub fn commit_file_diff(&self, hash: &str, rel_path: &str) -> Vec<DiffRow> {
        let Some(sha) = commit_hash_arg(hash) else {
            return Vec::new();
        };
        if rel_path.is_empty() {
            return Vec::new();
        }
        let old = blob_bytes(self, &format!("{sha}^:{rel_path}"));
        let new = blob_bytes(self, &format!("{sha}:{rel_path}"));
        if old.len() > MAX_DIFF_BYTES || new.len() > MAX_DIFF_BYTES {
            return notice_row("(file too large to preview)");
        }
        if old.contains(&0) || new.contains(&0) {
            return notice_row("(binary file)");
        }
        side_by_side_file_diff(&String::from_utf8_lossy(&old), &String::from_utf8_lossy(&new))
    }
}

/// Parses `git log` output in the `GRAPH_LOG_FORMAT` record layout and assigns lanes.
pub fn parse_graph_log(raw: &str) -> Vec<GitGraphCommit> {
    let mut commits: Vec<GitGraphCommit> = raw
        .split(RECORD_SEP)
        .filter_map(parse_graph_record)
        .collect();
    assign_graph_lanes(&mut commits);
    commits
}

fn parse_graph_record(record: &str) -> Option<GitGraphCommit> {
    let record = record.trim_matches(|c: char| c == '\n' || c == '\r');
    let mut fields = record.splitn(7, FIELD_SEP);
    let hash = fields.next()?.trim();
    let short_hash = fields.next()?.trim();
    let parents = fields.next()?;
    let author = fields.next()?.trim();
    let relative_date = fields.next()?.trim();
    let refs = fields.next()?;
    let subject = fields.next()?.trim();
    if hash.is_empty() {
        return None;
    }
    Some(GitGraphCommit {
        hash: hash.to_string(),
        short_hash: short_hash.to_string(),
        parents: parents.split_whitespace().map(str::to_string).collect(),
        author: author.to_string(),
        relative_date: relative_date.to_string(),
        subject: subject.to_string(),
        refs: parse_ref_decorations(refs),
        lane: 0,
        graph_prefix: String::new(),
        color_idx: 0,
    })
}

/// Splits git's `%D` decoration list. Ref names cannot contain spaces, so `, ` is unambiguous.
fn parse_ref_decorations(raw: &str) -> Vec<String> {
    raw.split(", ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// One open edge: the commit hash a lane waits for, plus its palette index.
#[derive(Clone)]
struct OpenLane {
    hash: String,
    color: usize,
}

/// Assigns `lane`, `color_idx`, and `graph_prefix` to commits given newest first.
///
/// A commit takes the leftmost lane already waiting for it (or a fresh lane). Its first
/// parent continues that lane and each extra parent opens a lane to the right. Lanes
/// waiting on the same commit close together on that commit's row.
pub fn assign_graph_lanes(commits: &mut [GitGraphCommit]) {
    let mut lanes: Vec<Option<OpenLane>> = Vec::new();
    let mut next_color = 0usize;

    for commit in commits.iter_mut() {
        let waiting: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.as_ref().is_some_and(|open| open.hash == commit.hash))
            .map(|(idx, _)| idx)
            .collect();

        let (lane, color) = match waiting.first() {
            Some(&idx) => (idx, lanes[idx].as_ref().map_or(0, |open| open.color)),
            None => {
                let idx = first_free_lane(&mut lanes, 0);
                next_color += 1;
                (idx, next_color - 1)
            }
        };

        commit.lane = lane;
        commit.color_idx = color;
        commit.graph_prefix = render_lane_prefix(&lanes, lane);

        for idx in waiting {
            lanes[idx] = None;
        }
        for (pos, parent) in commit.parents.iter().enumerate() {
            if pos == 0 {
                lanes[lane] = Some(OpenLane {
                    hash: parent.clone(),
                    color,
                });
            } else {
                let slot = first_free_lane(&mut lanes, lane + 1);
                lanes[slot] = Some(OpenLane {
                    hash: parent.clone(),
                    color: next_color,
                });
                next_color += 1;
            }
        }
        while matches!(lanes.last(), Some(None)) {
            lanes.pop();
        }
    }
}

/// Index of the first empty lane at or after `from`, appending one when none is free.
fn first_free_lane(lanes: &mut Vec<Option<OpenLane>>, from: usize) -> usize {
    if from > lanes.len() {
        lanes.resize(from, None);
    }
    match (from..lanes.len()).find(|&idx| lanes[idx].is_none()) {
        Some(idx) => idx,
        None => {
            lanes.push(None);
            lanes.len() - 1
        }
    }
}

/// One commit row: `*` in the commit's lane, `|` in other open lanes, blanks elsewhere.
/// Each column is two characters wide so the dot sits at `2 * lane`.
fn render_lane_prefix(lanes: &[Option<OpenLane>], lane: usize) -> String {
    let width = lanes.len().max(lane + 1);
    let mut out = String::with_capacity(width * 2);
    for col in 0..width {
        let glyph = if col == lane {
            '*'
        } else if lanes.get(col).is_some_and(|slot| slot.is_some()) {
            '|'
        } else {
            ' '
        };
        out.push(glyph);
        out.push(' ');
    }
    out
}

/// Parses `git diff-tree --name-status` output.
pub fn parse_name_status(raw: &str) -> Vec<CommitFileChange> {
    raw.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let status = fields.next()?.chars().next()?;
            // Renames and copies carry "old\tnew"; the last field is the path after the commit.
            let path = fields.next_back()?;
            Some(CommitFileChange {
                path: unquote_git_path(path),
                status: status.to_string(),
            })
        })
        .collect()
}

/// Undoes git's C-style quoting (`core.quotePath`) for one path field.
fn unquote_git_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'"' || bytes[bytes.len() - 1] != b'"' {
        return raw.to_string();
    }
    let inner = &bytes[1..bytes.len() - 1];
    let mut out = Vec::with_capacity(inner.len());
    let mut i = 0;
    while i < inner.len() {
        if inner[i] != b'\\' || i + 1 == inner.len() {
            out.push(inner[i]);
            i += 1;
            continue;
        }
        let esc = inner[i + 1];
        if (b'0'..=b'7').contains(&esc) {
            // Octal escapes encode one raw byte as up to three digits.
            let digits = inner[i + 1..]
                .iter()
                .take(3)
                .take_while(|d| (b'0'..=b'7').contains(*d))
                .count();
            let value = inner[i + 1..i + 1 + digits]
                .iter()
                .fold(0u32, |acc, d| acc * 8 + u32::from(d - b'0'));
            out.push(value as u8);
            i += 1 + digits;
            continue;
        }
        out.push(match esc {
            b'a' => 0x07,
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 0x0b,
            other => other,
        });
        i += 2;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// One aligned line of an old/new comparison, as 0-based indices into each side.
#[derive(Clone, Copy)]
struct AlignedLine {
    op: DiffOp,
    old: Option<usize>,
    new: Option<usize>,
}

/// Builds side-by-side rows from two file versions, grouped into hunks with three lines
/// of context like `git diff -U3`. Removed and added lines of a changed block pair up
/// row by row. Returns no rows when the texts are identical.
pub fn side_by_side_file_diff(old: &str, new: &str) -> Vec<DiffRow> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    if a == b {
        return Vec::new();
    }

    let ops = myers_diff_ops(&a, &b, FILE_DIFF_MAX_EDIT).unwrap_or_else(|| {
        // Too different for a bounded edit script: show the old side replaced wholesale.
        let mut ops = vec![DiffOp::Delete; a.len()];
        ops.extend(vec![DiffOp::Insert; b.len()]);
        ops
    });

    let mut lines = Vec::with_capacity(ops.len());
    let (mut oi, mut ni) = (0usize, 0usize);
    for op in ops {
        let (old_idx, new_idx) = match op {
            DiffOp::Equal => (Some(oi), Some(ni)),
            DiffOp::Delete => (Some(oi), None),
            DiffOp::Insert => (None, Some(ni)),
        };
        oi += usize::from(old_idx.is_some());
        ni += usize::from(new_idx.is_some());
        lines.push(AlignedLine {
            op,
            old: old_idx,
            new: new_idx,
        });
    }

    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if line.op == DiffOp::Equal {
            continue;
        }
        let start = idx.saturating_sub(FILE_DIFF_CONTEXT);
        let end = (idx + FILE_DIFF_CONTEXT).min(lines.len() - 1);
        match ranges.last_mut() {
            Some(last) if start <= last.1 + 1 => last.1 = last.1.max(end),
            _ => ranges.push((start, end)),
        }
    }

    let mut rows = Vec::new();
    for (start, end) in ranges {
        let block = &lines[start..=end];
        let old_before = lines[..start].iter().filter(|l| l.old.is_some()).count();
        let new_before = lines[..start].iter().filter(|l| l.new.is_some()).count();
        let old_count = block.iter().filter(|l| l.old.is_some()).count();
        let new_count = block.iter().filter(|l| l.new.is_some()).count();
        let old_start = if old_count == 0 { old_before } else { old_before + 1 };
        let new_start = if new_count == 0 { new_before } else { new_before + 1 };
        rows.push(DiffRow {
            kind: DiffKind::Hunk,
            header: format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@"),
            old: None,
            new: None,
        });

        let mut deleted = Vec::new();
        let mut inserted = Vec::new();
        for line in block {
            match line.op {
                DiffOp::Equal => {
                    flush_change_block(&mut rows, &mut deleted, &mut inserted);
                    rows.push(DiffRow {
                        kind: DiffKind::Context,
                        header: String::new(),
                        old: line.old.map(|i| cell_at(&a, i)),
                        new: line.new.map(|i| cell_at(&b, i)),
                    });
                }
                DiffOp::Delete => deleted.extend(line.old.map(|i| cell_at(&a, i))),
                DiffOp::Insert => inserted.extend(line.new.map(|i| cell_at(&b, i))),
            }
        }
        flush_change_block(&mut rows, &mut deleted, &mut inserted);
    }
    rows
}

/// 1-based [`DiffCell`] for line `idx` of `lines`.
fn cell_at(lines: &[&str], idx: usize) -> DiffCell {
    DiffCell {
        line_no: idx + 1,
        text: lines[idx].to_string(),
    }
}

/// Emits one changed block. Removed and added lines pair up row by row; leftovers stay
/// one-sided.
fn flush_change_block(
    rows: &mut Vec<DiffRow>,
    deleted: &mut Vec<DiffCell>,
    inserted: &mut Vec<DiffCell>,
) {
    let mut deleted = std::mem::take(deleted).into_iter();
    let mut inserted = std::mem::take(inserted).into_iter();
    loop {
        let old = deleted.next();
        let new = inserted.next();
        if old.is_none() && new.is_none() {
            break;
        }
        let kind = if new.is_some() {
            DiffKind::Add
        } else {
            DiffKind::Delete
        };
        rows.push(DiffRow {
            kind,
            header: String::new(),
            old,
            new,
        });
    }
}

/// Accepts only bare hex object names, so caller text can never become a git option.
fn commit_hash_arg(hash: &str) -> Option<&str> {
    let sha = hash.trim();
    let valid = !sha.is_empty() && sha.bytes().all(|b| b.is_ascii_hexdigit());
    valid.then_some(sha)
}

fn notice_row(text: &str) -> Vec<DiffRow> {
    vec![DiffRow {
        kind: DiffKind::Hunk,
        header: text.to_string(),
        old: None,
        new: None,
    }]
}

/// Raw blob bytes for `spec` (`<rev>:<path>`), or empty when git cannot resolve it.
fn blob_bytes(repo: &GitRepo, spec: &str) -> Vec<u8> {
    repo.run(&["show", spec])
        .filter(|out| out.status.success())
        .map(|out| out.stdout)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_command;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    const BASE_TS: i64 = 1_700_000_000;

    fn node(hash: &str, parents: &[&str]) -> GitGraphCommit {
        GitGraphCommit {
            hash: hash.to_string(),
            short_hash: hash.chars().take(7).collect(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            author: String::new(),
            relative_date: String::new(),
            subject: String::new(),
            refs: Vec::new(),
            lane: 0,
            graph_prefix: String::new(),
            color_idx: 0,
        }
    }

    fn assert_layout(commits: &[GitGraphCommit], expected: &[(&str, usize, usize, &str)]) {
        let actual: Vec<(&str, usize, usize, &str)> = commits
            .iter()
            .map(|c| {
                (
                    c.hash.as_str(),
                    c.lane,
                    c.color_idx,
                    c.graph_prefix.as_str(),
                )
            })
            .collect();
        assert_eq!(actual, expected);
    }

    /// One `git log` record in the exact layout produced by the graph log format.
    fn record(fields: &[&str]) -> String {
        format!("{}\x1e\n", fields.join("\x1f"))
    }

    fn cell(line_no: usize, text: &str) -> Option<DiffCell> {
        Some(DiffCell {
            line_no,
            text: text.to_string(),
        })
    }

    fn file(status: &str, path: &str) -> CommitFileChange {
        CommitFileChange {
            path: path.to_string(),
            status: status.to_string(),
        }
    }

    fn stamp(minute: i64) -> String {
        format!("{} +0000", BASE_TS + minute * 60)
    }

    /// Runs git in `dir` (optionally pinning author and committer dates) and returns trimmed stdout.
    fn git(dir: &Path, args: &[&str], date: Option<&str>) -> String {
        let mut cmd = git_command();
        cmd.args(args).current_dir(dir);
        if let Some(date) = date {
            cmd.env("GIT_AUTHOR_DATE", date)
                .env("GIT_COMMITTER_DATE", date);
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn temp_repo() -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fastide-graph-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"], None);
        git(&dir, &["symbolic-ref", "HEAD", "refs/heads/main"], None);
        git(&dir, &["config", "user.name", "fastIde Test"], None);
        git(&dir, &["config", "user.email", "test@fastide.local"], None);
        git(&dir, &["config", "commit.gpgsign", "false"], None);
        dir
    }

    /// Stages everything and commits at `minute` after the fixed base timestamp.
    fn commit_staged(dir: &Path, minute: i64, message: &str) -> String {
        git(dir, &["add", "-A"], None);
        git(dir, &["commit", "-q", "-m", message], Some(&stamp(minute)));
        git(dir, &["rev-parse", "HEAD"], None)
    }

    /// Applies `edits` (`Some` writes, `None` deletes), then commits them at `minute`.
    fn commit_at(
        dir: &Path,
        minute: i64,
        message: &str,
        edits: &[(&str, Option<&str>)],
    ) -> String {
        for (path, content) in edits {
            let full = dir.join(path);
            match content {
                Some(text) => fs::write(&full, text).unwrap(),
                None => fs::remove_file(&full).unwrap(),
            }
        }
        commit_staged(dir, minute, message)
    }

    // ---- Pure parsing ----------------------------------------------------

    #[test]
    fn parse_graph_log_reads_fields_merges_and_decorations() {
        let raw = [
            record(&[
                "mmmm0000",
                "mmmm0",
                "aaaa1111 bbbb2222",
                "Alice",
                "2 hours ago",
                "HEAD -> main, tag: v1.0",
                "Merge feature",
            ]),
            record(&[
                "aaaa1111",
                "aaaa1",
                "cccc3333",
                "Bob",
                "3 days ago",
                "origin/feature, feature",
                "Feature work",
            ]),
            record(&[
                "bbbb2222",
                "bbbb2",
                "",
                "Carol",
                "1 year ago",
                "",
                "Initial commit",
            ]),
        ]
        .concat();

        let commits = parse_graph_log(&raw);
        assert_eq!(commits.len(), 3);

        let merge = &commits[0];
        assert_eq!(merge.hash, "mmmm0000");
        assert_eq!(merge.short_hash, "mmmm0");
        assert_eq!(merge.parents, ["aaaa1111", "bbbb2222"]);
        assert_eq!(merge.author, "Alice");
        assert_eq!(merge.relative_date, "2 hours ago");
        assert_eq!(merge.subject, "Merge feature");
        assert_eq!(merge.refs, ["HEAD -> main", "tag: v1.0"]);

        assert_eq!(commits[1].parents, ["cccc3333"]);
        assert_eq!(commits[1].refs, ["origin/feature", "feature"]);

        assert!(commits[2].parents.is_empty());
        assert!(commits[2].refs.is_empty());

        assert_layout(
            &commits,
            &[
                ("mmmm0000", 0, 0, "* "),
                ("aaaa1111", 0, 0, "* | "),
                ("bbbb2222", 1, 1, "| * "),
            ],
        );
    }

    #[test]
    fn parse_graph_log_skips_malformed_records_and_tolerates_crlf() {
        let valid = record(&["dddd4444", "dddd4", "", "Dan", "now", "", "Only"]);
        let raw = format!(
            "not-a-record\x1e\r\n{}",
            valid.replace('\n', "\r\n")
        );

        let commits = parse_graph_log(&raw);
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].hash, "dddd4444");
        assert_eq!(commits[0].subject, "Only");
        assert!(commits[0].refs.is_empty());
    }

    #[test]
    fn parse_name_status_reads_statuses_renames_and_quoted_paths() {
        let raw = "M\tsrc/a.rs\nR100\told name.rs\tnew name.rs\nD\tgone.txt\nA\t\"caf\\303\\251.md\"\n\n";
        assert_eq!(
            parse_name_status(raw),
            vec![
                file("M", "src/a.rs"),
                file("R", "new name.rs"),
                file("D", "gone.txt"),
                file("A", "café.md"),
            ]
        );
    }

    #[test]
    fn unquote_git_path_decodes_c_style_escapes() {
        assert_eq!(unquote_git_path("plain/path.rs"), "plain/path.rs");
        assert_eq!(unquote_git_path("\"tab\\there\""), "tab\there");
        assert_eq!(unquote_git_path("\"quote\\\"d\""), "quote\"d");
        assert_eq!(unquote_git_path("\"caf\\303\\251\""), "café");
    }

    // ---- Lane layout -----------------------------------------------------

    #[test]
    fn lanes_stay_in_one_column_for_linear_history() {
        let mut commits = vec![node("c3", &["c2"]), node("c2", &["c1"]), node("c1", &[])];
        assign_graph_lanes(&mut commits);
        assert_layout(
            &commits,
            &[("c3", 0, 0, "* "), ("c2", 0, 0, "* "), ("c1", 0, 0, "* ")],
        );
    }

    #[test]
    fn lanes_follow_branch_and_merge_history() {
        // M merges A (first parent) and B (second parent); A and B both sit on base.
        let mut commits = vec![
            node("M", &["A", "B"]),
            node("A", &["base"]),
            node("B", &["base"]),
            node("base", &["root"]),
            node("root", &[]),
        ];
        assign_graph_lanes(&mut commits);
        assert_layout(
            &commits,
            &[
                ("M", 0, 0, "* "),
                ("A", 0, 0, "* | "),
                ("B", 1, 1, "| * "),
                ("base", 0, 0, "* | "),
                ("root", 0, 0, "* "),
            ],
        );
    }

    #[test]
    fn lanes_open_a_second_column_for_parallel_branch_heads() {
        let mut commits = vec![node("H1", &["base"]), node("H2", &["base"]), node("base", &[])];
        assign_graph_lanes(&mut commits);
        assert_layout(
            &commits,
            &[("H1", 0, 0, "* "), ("H2", 1, 1, "| * "), ("base", 0, 0, "* | ")],
        );
    }

    #[test]
    fn lanes_reuse_the_first_column_after_an_unrelated_root() {
        let mut commits = vec![node("R1", &[]), node("R2", &[])];
        assign_graph_lanes(&mut commits);
        assert_layout(&commits, &[("R1", 0, 0, "* "), ("R2", 0, 1, "* ")]);
    }

    #[test]
    fn lanes_open_one_column_per_extra_parent_of_an_octopus_merge() {
        let mut commits = vec![
            node("X", &["a", "b", "c"]),
            node("a", &["root"]),
            node("b", &["root"]),
            node("c", &["root"]),
            node("root", &[]),
        ];
        assign_graph_lanes(&mut commits);
        assert_layout(
            &commits,
            &[
                ("X", 0, 0, "* "),
                ("a", 0, 0, "* | | "),
                ("b", 1, 1, "| * | "),
                ("c", 2, 2, "| | * "),
                ("root", 0, 0, "* | | "),
            ],
        );
    }

    // ---- Side-by-side file diff -----------------------------------------

    #[test]
    fn side_by_side_file_diff_is_empty_for_identical_texts() {
        assert!(side_by_side_file_diff("same\n", "same\n").is_empty());
    }

    #[test]
    fn side_by_side_file_diff_groups_changes_with_three_lines_of_context() {
        let old: String = (1..=10).map(|i| format!("line{i}\n")).collect();
        let new = old.replace("line5\n", "changed\n");
        let rows = side_by_side_file_diff(&old, &new);

        assert_eq!(rows.len(), 8);
        assert_eq!(rows[0].kind, DiffKind::Hunk);
        assert_eq!(rows[0].header, "@@ -2,7 +2,7 @@");
        assert_eq!(rows[1].kind, DiffKind::Context);
        assert_eq!(rows[1].old, cell(2, "line2"));
        assert_eq!(rows[4].kind, DiffKind::Add);
        assert_eq!(rows[4].old, cell(5, "line5"));
        assert_eq!(rows[4].new, cell(5, "changed"));
        assert_eq!(rows[7].new, cell(8, "line8"));
    }

    #[test]
    fn side_by_side_file_diff_splits_distant_changes_into_separate_hunks() {
        let old: String = (1..=20).map(|i| format!("line{i}\n")).collect();
        let new = old
            .replace("line1\n", "first\n")
            .replace("line20\n", "last\n");
        let rows = side_by_side_file_diff(&old, &new);

        let hunks = rows.iter().filter(|r| r.kind == DiffKind::Hunk).count();
        assert_eq!(hunks, 2);
        assert_eq!(rows.len(), 10);
    }

    #[test]
    fn side_by_side_file_diff_keeps_sql_style_comment_lines() {
        // Deleted lines that start with "-- " must not be mistaken for diff headers.
        let rows = side_by_side_file_diff("-- note\nkeep\n", "keep\n");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].kind, DiffKind::Delete);
        assert_eq!(rows[1].old, cell(1, "-- note"));
    }

    #[test]
    fn side_by_side_file_diff_handles_empty_old_side_as_added_file() {
        let rows = side_by_side_file_diff("", "a\nb\n");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].header, "@@ -0,0 +1,2 @@");
        assert!(rows[1..].iter().all(|r| r.kind == DiffKind::Add && r.old.is_none()));
        assert_eq!(rows[2].new, cell(2, "b"));
    }

    #[test]
    fn side_by_side_file_diff_falls_back_to_full_replacement_for_huge_edits() {
        let old: String = (0..1_100).map(|i| format!("old{i}\n")).collect();
        let new: String = (0..1_100).map(|i| format!("new{i}\n")).collect();
        let rows = side_by_side_file_diff(&old, &new);

        assert_eq!(rows.len(), 1 + 1_100);
        assert!(rows[1..].iter().all(|r| r.kind == DiffKind::Add));
        assert_eq!(rows[1].old, cell(1, "old0"));
        assert_eq!(rows[1].new, cell(1, "new0"));
    }

    // ---- Git-backed behavior ---------------------------------------------

    #[test]
    fn graph_log_lists_commits_refs_and_lanes_from_a_temp_repo() {
        let dir = temp_repo();
        let c1 = commit_at(&dir, 1, "first", &[("a.txt", Some("1\n"))]);
        let c2 = commit_at(&dir, 2, "second", &[("a.txt", Some("2\n"))]);
        git(&dir, &["checkout", "-q", "-b", "feature"], None);
        let f1 = commit_at(&dir, 3, "feature work", &[("b.txt", Some("feature\n"))]);
        git(&dir, &["checkout", "-q", "main"], None);
        let c3 = commit_at(&dir, 4, "main work", &[("a.txt", Some("3\n"))]);
        git(
            &dir,
            &["merge", "--no-ff", "-q", "-m", "Merge feature", "feature"],
            Some(&stamp(5)),
        );
        let merge = git(&dir, &["rev-parse", "HEAD"], None);
        git(&dir, &["tag", "v1.0"], None);

        let repo = GitRepo::discover(&dir).unwrap();
        let log = repo.graph_log(50);

        let hashes: Vec<&str> = log.iter().map(|c| c.hash.as_str()).collect();
        assert_eq!(hashes, [merge.as_str(), &c3, &f1, &c2, &c1]);
        assert_eq!(log[0].parents, [c3.as_str(), f1.as_str()]);
        assert!(log[0].refs.contains(&"HEAD -> main".to_string()));
        assert!(log[0].refs.contains(&"tag: v1.0".to_string()));
        assert_eq!(log[2].refs, ["feature"]);
        assert!(log[1].refs.is_empty() && log[3].refs.is_empty() && log[4].refs.is_empty());
        assert_eq!(log[0].author, "fastIde Test");
        assert!(!log[0].relative_date.is_empty());
        assert!(log[0].hash.starts_with(&log[0].short_hash));

        let prefixes: Vec<&str> = log.iter().map(|c| c.graph_prefix.as_str()).collect();
        assert_eq!(prefixes, ["* ", "* | ", "| * ", "* | ", "* "]);
        let lanes: Vec<usize> = log.iter().map(|c| c.lane).collect();
        assert_eq!(lanes, [0, 0, 1, 0, 0]);

        assert_eq!(repo.graph_log(2).len(), 2);
        assert!(repo.graph_log(0).is_empty());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn graph_log_and_commit_lookups_are_empty_for_repository_without_commits() {
        let dir = temp_repo();
        let repo = GitRepo::discover(&dir).unwrap();
        assert!(repo.graph_log(10).is_empty());
        assert!(repo.commit_files("abc123").is_empty());
        assert!(repo.commit_file_diff("abc123", "a.txt").is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn commit_files_lists_added_modified_deleted_and_quoted_paths() {
        let dir = temp_repo();
        let root = commit_at(
            &dir,
            1,
            "root",
            &[
                ("keep.txt", Some("k\n")),
                ("gone.txt", Some("g\n")),
                ("edit me.txt", Some("e\n")),
            ],
        );
        let next = commit_at(
            &dir,
            2,
            "change",
            &[
                ("edit me.txt", Some("E\n")),
                ("gone.txt", None),
                ("new.txt", Some("n\n")),
            ],
        );
        let accents = commit_at(&dir, 3, "accent", &[("café.md", Some("c\n"))]);
        let repo = GitRepo::discover(&dir).unwrap();

        assert_eq!(
            repo.commit_files(&root),
            [
                file("A", "edit me.txt"),
                file("A", "gone.txt"),
                file("A", "keep.txt")
            ]
        );
        assert_eq!(
            repo.commit_files(&next),
            [
                file("M", "edit me.txt"),
                file("D", "gone.txt"),
                file("A", "new.txt")
            ]
        );
        assert_eq!(repo.commit_files(&accents), [file("A", "café.md")]);
        assert!(repo.commit_files("--all").is_empty());
        assert!(repo.commit_files("").is_empty());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn commit_files_reports_no_files_for_merge_commits_without_diff_merges_flags() {
        // Plumbing `diff-tree <merge>` prints nothing without `-m`/`-c`; this pins that
        // known limitation so a later change is deliberate.
        let dir = temp_repo();
        commit_at(&dir, 1, "base", &[("a.txt", Some("a\n"))]);
        git(&dir, &["checkout", "-q", "-b", "feature"], None);
        commit_at(&dir, 2, "feature", &[("b.txt", Some("b\n"))]);
        git(&dir, &["checkout", "-q", "main"], None);
        commit_at(&dir, 3, "main", &[("a.txt", Some("main\n"))]);
        git(
            &dir,
            &["merge", "--no-ff", "-q", "-m", "Merge feature", "feature"],
            Some(&stamp(4)),
        );
        let merge = git(&dir, &["rev-parse", "HEAD"], None);

        let repo = GitRepo::discover(&dir).unwrap();
        assert!(repo.commit_files(&merge).is_empty());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn commit_file_diff_builds_rows_for_modified_added_and_deleted_files() {
        let dir = temp_repo();
        let root = commit_at(
            &dir,
            1,
            "root",
            &[
                ("notes.txt", Some("one\ntwo\nthree\n")),
                ("gone.txt", Some("g\n")),
            ],
        );
        let edit = commit_at(
            &dir,
            2,
            "edit",
            &[("notes.txt", Some("one\n2\nthree\n")), ("gone.txt", None)],
        );
        let repo = GitRepo::discover(&dir).unwrap();

        let modified = repo.commit_file_diff(&edit, "notes.txt");
        assert_eq!(modified.len(), 4);
        assert_eq!(modified[0].kind, DiffKind::Hunk);
        assert_eq!(modified[0].header, "@@ -1,3 +1,3 @@");
        assert_eq!(modified[1].kind, DiffKind::Context);
        assert_eq!(modified[1].old, cell(1, "one"));
        assert_eq!(modified[2].kind, DiffKind::Add);
        assert_eq!(modified[2].old, cell(2, "two"));
        assert_eq!(modified[2].new, cell(2, "2"));
        assert_eq!(modified[3].old, cell(3, "three"));

        let deleted = repo.commit_file_diff(&edit, "gone.txt");
        assert_eq!(deleted.len(), 2);
        assert_eq!(deleted[0].header, "@@ -1,1 +0,0 @@");
        assert_eq!(deleted[1].kind, DiffKind::Delete);
        assert_eq!(deleted[1].old, cell(1, "g"));
        assert!(deleted[1].new.is_none());

        let added = repo.commit_file_diff(&root, "notes.txt");
        assert_eq!(added.len(), 4);
        assert_eq!(added[0].header, "@@ -0,0 +1,3 @@");
        assert!(added[1..].iter().all(|r| r.kind == DiffKind::Add && r.old.is_none()));

        assert!(repo.commit_file_diff("zz", "notes.txt").is_empty());
        assert!(repo.commit_file_diff(&edit, "").is_empty());
        assert!(repo.commit_file_diff(&edit, "missing.txt").is_empty());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn commit_file_diff_reports_binary_files_without_text_rows() {
        let dir = temp_repo();
        fs::write(dir.join("blob.bin"), b"\0binary\n").unwrap();
        let hash = commit_staged(&dir, 1, "binary");
        let repo = GitRepo::discover(&dir).unwrap();

        let rows = repo.commit_file_diff(&hash, "blob.bin");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, DiffKind::Hunk);
        assert_eq!(rows[0].header, "(binary file)");

        fs::remove_dir_all(&dir).unwrap();
    }
}
