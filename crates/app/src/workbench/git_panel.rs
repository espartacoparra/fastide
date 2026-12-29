//! Source Control panel: multi-repository list with per-repo branch header,
//! commit box, staged/unstaged lists with hover actions, plus the center diff
//! editor and empty states.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use git::{
    side_by_side_diff, DiffFileContents, DiffKind, DiffRow, GitEntry, GitGraphCommit, GitRepo,
    GitStatus,
};
use gpui::{
    div, px, rgb, AppContext, ClipboardItem, Context, CursorStyle, Div, Entity, Focusable,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement,
    Pixels, Point, StatefulInteractiveElement, Styled, Subscription, Window,
};

use super::{InputFocus, Workbench};
use crate::editor::{DiffLineKind, EditorView};
use crate::icons;
use crate::theme::UiTokens;

/// Editable multi-line commit message with a UTF-8-safe byte cursor and selection.
#[derive(Debug, Default, Clone)]
pub(super) struct CommitInput {
    text: String,
    cursor: usize,
    selection_anchor: Option<usize>,
}

impl CommitInput {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.selection_anchor = None;
    }

    fn clamp_boundary(&self, pos: usize) -> usize {
        let mut c = pos.min(self.text.len());
        while c > 0 && !self.text.is_char_boundary(c) {
            c -= 1;
        }
        c
    }

    fn clamped_cursor(&self) -> usize {
        self.clamp_boundary(self.cursor)
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.clamp_boundary(self.selection_anchor?);
        let cursor = self.clamped_cursor();
        if anchor == cursor {
            None
        } else if anchor < cursor {
            Some((anchor, cursor))
        } else {
            Some((cursor, anchor))
        }
    }

    pub fn selected_text(&self) -> Option<&str> {
        let (start, end) = self.selection_range()?;
        Some(&self.text[start..end])
    }

    pub fn select_all(&mut self) {
        if self.text.is_empty() {
            self.cursor = 0;
            self.selection_anchor = None;
        } else {
            self.selection_anchor = Some(0);
            self.cursor = self.text.len();
        }
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            self.selection_anchor = None;
            return false;
        };
        self.text.drain(start..end);
        self.cursor = start;
        self.selection_anchor = None;
        true
    }

    fn prepare_move(&mut self, extend: bool) {
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.clamped_cursor());
            }
        } else {
            self.selection_anchor = None;
        }
    }

    #[cfg(test)]
    pub fn display_with_cursor(&self) -> String {
        let c = self.clamped_cursor();
        format!("{}|{}", &self.text[..c], &self.text[c..])
    }

    pub fn render_multiline(&self, focused: bool, placeholder: &str, tokens: &UiTokens) -> Div {
        if self.text.is_empty() && !focused {
            return div().text_color(tokens.fg_muted).child(placeholder.to_string());
        }
        if !focused {
            return div().text_color(tokens.fg_primary).child(self.text.clone());
        }

        let sel = self.selection_range();
        let cursor = self.clamped_cursor();
        let mut col = div().flex().flex_col().w_full();
        let mut line_start = 0usize;

        for raw_line in self.text.split('\n') {
            let line_end = line_start + raw_line.len();
            let mut row = div().flex().flex_row().flex_wrap().items_center().min_h(px(16.0));

            let has_sel_here = sel.is_some_and(|(s, e)| e > line_start && s < line_end);
            if let (true, Some((s, e))) = (has_sel_here, sel) {
                let ls = s.max(line_start);
                let le = e.min(line_end);
                if ls > line_start {
                    row = row.child(self.text[line_start..ls].to_string());
                }
                if le > ls {
                    row = row.child(
                        div()
                            .bg(tokens.selected_bg)
                            .text_color(tokens.selected_fg)
                            .child(self.text[ls..le].to_string()),
                    );
                }
                if le < line_end {
                    row = row.child(self.text[le..line_end].to_string());
                }
            } else if cursor >= line_start && cursor <= line_end && sel.is_none() {
                if cursor > line_start {
                    row = row.child(self.text[line_start..cursor].to_string());
                }
                row = row.child(
                    div()
                        .w(px(1.5))
                        .h(px(14.0))
                        .bg(tokens.fg_primary),
                );
                if cursor < line_end {
                    row = row.child(self.text[cursor..line_end].to_string());
                }
            } else if !raw_line.is_empty() {
                row = row.child(raw_line.to_string());
            } else {
                row = row.child(" ");
            }

            col = col.child(row);
            line_start = line_end + 1;
        }

        col
    }

    pub fn insert(&mut self, s: &str) {
        self.delete_selection();
        let c = self.clamped_cursor();
        self.text.insert_str(c, s);
        self.cursor = c + s.len();
    }

    #[cfg(test)]
    pub fn move_left(&mut self) {
        self.move_left_ext(false);
    }

    pub fn move_left_ext(&mut self, extend: bool) {
        if !extend {
            if let Some((start, _)) = self.selection_range() {
                self.cursor = start;
                self.selection_anchor = None;
                return;
            }
        }
        self.prepare_move(extend);
        let c = self.clamped_cursor();
        if let Some((prev, _)) = self.text[..c].char_indices().next_back() {
            self.cursor = prev;
        }
    }

    #[cfg(test)]
    pub fn move_right(&mut self) {
        self.move_right_ext(false);
    }

    pub fn move_right_ext(&mut self, extend: bool) {
        if !extend {
            if let Some((_, end)) = self.selection_range() {
                self.cursor = end;
                self.selection_anchor = None;
                return;
            }
        }
        self.prepare_move(extend);
        let c = self.clamped_cursor();
        if let Some(ch) = self.text[c..].chars().next() {
            self.cursor = c + ch.len_utf8();
        }
    }

    pub fn move_word_left(&mut self) {
        self.move_word_left_ext(false);
    }

    pub fn move_word_left_ext(&mut self, extend: bool) {
        self.prepare_move(extend);
        let mut c = self.clamped_cursor();
        let bytes = &self.text[..c];
        let mut chars = bytes.char_indices().rev().peekable();
        while let Some(&(_, ch)) = chars.peek() {
            if ch.is_whitespace() {
                c = chars.next().unwrap().0;
            } else {
                break;
            }
        }
        while let Some(&(_, ch)) = chars.peek() {
            if !ch.is_whitespace() {
                c = chars.next().unwrap().0;
            } else {
                break;
            }
        }
        self.cursor = c;
    }

    #[cfg(test)]
    pub fn move_word_right(&mut self) {
        self.move_word_right_ext(false);
    }

    pub fn move_word_right_ext(&mut self, extend: bool) {
        self.prepare_move(extend);
        let base = self.clamped_cursor();
        let rest = &self.text[base..];
        let mut offset = 0;
        let mut chars = rest.char_indices().peekable();
        while let Some(&(_, ch)) = chars.peek() {
            if ch.is_whitespace() {
                let (i, ch) = chars.next().unwrap();
                offset = i + ch.len_utf8();
            } else {
                break;
            }
        }
        while let Some(&(_, ch)) = chars.peek() {
            if !ch.is_whitespace() {
                let (i, ch) = chars.next().unwrap();
                offset = i + ch.len_utf8();
            } else {
                break;
            }
        }
        self.cursor = base + offset;
    }

    #[cfg(test)]
    pub fn move_home(&mut self, whole_text: bool) {
        self.move_home_ext(whole_text, false);
    }

    pub fn move_home_ext(&mut self, whole_text: bool, extend: bool) {
        self.prepare_move(extend);
        if whole_text {
            self.cursor = 0;
            return;
        }
        let c = self.clamped_cursor();
        self.cursor = self.text[..c].rfind('\n').map_or(0, |nl| nl + 1);
    }

    #[cfg(test)]
    pub fn move_end(&mut self, whole_text: bool) {
        self.move_end_ext(whole_text, false);
    }

    pub fn move_end_ext(&mut self, whole_text: bool, extend: bool) {
        self.prepare_move(extend);
        if whole_text {
            self.cursor = self.text.len();
            return;
        }
        let c = self.clamped_cursor();
        self.cursor = self.text[c..]
            .find('\n')
            .map_or(self.text.len(), |rel| c + rel);
    }

    #[cfg(test)]
    pub fn move_up(&mut self) {
        self.move_up_ext(false);
    }

    pub fn move_up_ext(&mut self, extend: bool) {
        self.prepare_move(extend);
        let c = self.clamped_cursor();
        let line_start = self.text[..c].rfind('\n').map_or(0, |nl| nl + 1);
        if line_start == 0 {
            self.cursor = 0;
            return;
        }
        let col = self.text[line_start..c].chars().count();
        let prev_end = line_start - 1;
        let prev_start = self.text[..prev_end].rfind('\n').map_or(0, |nl| nl + 1);
        let prev_line = &self.text[prev_start..prev_end];
        let rel = prev_line
            .char_indices()
            .nth(col)
            .map_or(prev_line.len(), |(i, _)| i);
        self.cursor = prev_start + rel;
    }

    #[cfg(test)]
    pub fn move_down(&mut self) {
        self.move_down_ext(false);
    }

    pub fn move_down_ext(&mut self, extend: bool) {
        self.prepare_move(extend);
        let c = self.clamped_cursor();
        let line_start = self.text[..c].rfind('\n').map_or(0, |nl| nl + 1);
        let Some(nl_rel) = self.text[c..].find('\n') else {
            self.cursor = self.text.len();
            return;
        };
        let col = self.text[line_start..c].chars().count();
        let next_start = c + nl_rel + 1;
        let next_end = self.text[next_start..]
            .find('\n')
            .map_or(self.text.len(), |rel| next_start + rel);
        let next_line = &self.text[next_start..next_end];
        let rel = next_line
            .char_indices()
            .nth(col)
            .map_or(next_line.len(), |(i, _)| i);
        self.cursor = next_start + rel;
    }

    pub fn backspace(&mut self) {
        if self.delete_selection() {
            return;
        }
        let c = self.clamped_cursor();
        if let Some((prev, _)) = self.text[..c].char_indices().next_back() {
            self.text.drain(prev..c);
            self.cursor = prev;
        }
    }

    pub fn backspace_word(&mut self) {
        if self.delete_selection() {
            return;
        }
        let end = self.clamped_cursor();
        self.move_word_left();
        let start = self.clamped_cursor();
        if start < end {
            self.text.drain(start..end);
            self.cursor = start;
        }
    }

    pub fn delete(&mut self) {
        if self.delete_selection() {
            return;
        }
        let c = self.clamped_cursor();
        if let Some(ch) = self.text[c..].chars().next() {
            self.text.drain(c..c + ch.len_utf8());
        }
    }
}

/// Per-repository state tracked by the Source Control panel.
pub(super) struct RepoState {
    pub repo: GitRepo,
    pub display_name: String,
    pub status: GitStatus,
    pub commit_msg: CommitInput,
    pub expanded: bool,
    pub loading: bool,
    pub feedback: Option<(String, bool)>,
    pub confirm_discard: Option<String>,
}

impl RepoState {
    /// Creates a repository entry immediately without running any git
    /// subprocesses so the UI can list it while status loads in the background.
    pub fn new_pending(repo: GitRepo, workspace_root: Option<&Path>) -> Self {
        let display_name = repo.display_name(workspace_root);
        Self {
            repo,
            display_name,
            status: GitStatus::default(),
            commit_msg: CommitInput::default(),
            expanded: true,
            loading: true,
            feedback: None,
            confirm_discard: None,
        }
    }
}

/// Returns `true` only when the right-hand diff pane represents the editable
/// current working-tree file (not staged index, not a historical commit, not deleted).
pub(super) fn diff_is_editable(staged: bool, is_commit: bool, entry_code: char) -> bool {
    !staged && !is_commit && entry_code != 'D'
}

/// Computes 0-based per-line diff highlight maps for the left (original) and right (modified)
/// panes from a unified diff string.
pub(super) fn diff_line_highlights(
    unified_diff: &str,
) -> (HashMap<usize, DiffLineKind>, HashMap<usize, DiffLineKind>) {
    let mut left = HashMap::new();
    let mut right = HashMap::new();
    for row in side_by_side_diff(unified_diff) {
        match row.kind {
            DiffKind::Delete | DiffKind::Add => {
                if let Some(old) = &row.old {
                    left.insert(old.line_no.saturating_sub(1), DiffLineKind::Removed);
                }
                if let Some(new) = &row.new {
                    right.insert(new.line_no.saturating_sub(1), DiffLineKind::Added);
                }
            }
            DiffKind::Context | DiffKind::Hunk => {}
        }
    }
    (left, right)
}

/// Diff currently shown in the center editor area.
pub(super) struct GitDiffView {
    pub repo_root: PathBuf,
    pub entry: GitEntry,
    pub staged: bool,
    pub is_commit: bool,
    pub editable: bool,
    pub needs_focus: bool,
    pub left_editor: Option<Entity<EditorView>>,
    pub right_editor: Option<Entity<EditorView>>,
    pub last_left_scroll_rev: u64,
    pub last_right_scroll_rev: u64,
    pub _sync_subs: Vec<Subscription>,
}

/// Rows rendered per side-by-side diff before the view reports truncation.
const MAX_RENDERED_DIFF_ROWS: usize = 1_000;
/// Commits loaded into the Git Graph view.
const GIT_GRAPH_COMMIT_LIMIT: usize = 200;
/// Height of one commit row in the Git Graph list.
const GIT_GRAPH_ROW_HEIGHT: f32 = 24.0;
/// Width of one lane column in the Git Graph gutter.
const GIT_GRAPH_LANE_WIDTH: f32 = 12.0;
/// Widest gutter drawn; deeper lanes are clipped instead of widening every row.
const GIT_GRAPH_MAX_LANES: usize = 12;
/// Height of the commit detail pane under the Git Graph list.
const GIT_GRAPH_DETAIL_HEIGHT: f32 = 320.0;
/// Changed files listed for one commit before truncating.
const GIT_GRAPH_MAX_FILES: usize = 300;
/// Ref badges drawn per commit row before collapsing into a count.
const GIT_GRAPH_MAX_REF_BADGES: usize = 3;
/// Lane colors indexed by graph column, cycling like `git log --graph --color`.
const GIT_GRAPH_LANE_COLORS: [u32; 8] = [
    0x75beff, 0x89d185, 0xe2c08d, 0xc586c0, 0x4ec9b0, 0xf48771, 0xdcdcaa, 0x9cdcfe,
];

/// Number of lane columns the Git Graph gutter needs: the widest prefix, clamped.
fn git_graph_lane_count(commits: &[GitGraphCommit]) -> usize {
    commits
        .iter()
        .map(|commit| commit.graph_prefix.len() / 2)
        .max()
        .unwrap_or(1)
        .clamp(1, GIT_GRAPH_MAX_LANES)
}

/// Kind of one ref decoration; picks the badge tone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GitRefKind {
    Head,
    Tag,
    Remote,
    Branch,
}

/// Classifies a ref decoration: HEAD, tag, remote, or local branch.
fn git_ref_kind(name: &str) -> GitRefKind {
    if name.starts_with("HEAD") {
        GitRefKind::Head
    } else if name.starts_with("tag: ") {
        GitRefKind::Tag
    } else if name.starts_with("origin/") || name.starts_with("upstream/") {
        GitRefKind::Remote
    } else {
        GitRefKind::Branch
    }
}

/// Outlined badge for one ref decoration such as `HEAD -> main` or `tag: v1.0`.
fn git_ref_badge(name: &str, tokens: &UiTokens) -> Div {
    let color = match git_ref_kind(name) {
        GitRefKind::Head => tokens.info,
        GitRefKind::Tag => tokens.warning,
        GitRefKind::Remote => tokens.danger,
        GitRefKind::Branch => tokens.success,
    };
    div()
        .h(px(15.0))
        .px(px(4.0))
        .flex()
        .items_center()
        .flex_shrink_0()
        .whitespace_nowrap()
        .border_1()
        .border_color(color)
        .text_size(px(10.5))
        .text_color(color)
        .child(name.to_string())
}

/// Appends side-by-side diff rows to `body`, capped at `MAX_RENDERED_DIFF_ROWS`.
/// Shared by the working-tree diff editor and the Git Graph commit detail pane.
fn append_diff_rows<E: ParentElement>(mut body: E, rows: &[DiffRow], tokens: &UiTokens) -> E {
    let total_rows = rows.len();
    for (idx, row) in rows.iter().take(MAX_RENDERED_DIFF_ROWS).enumerate() {
        if row.kind == DiffKind::Hunk {
            body = body.child(
                div()
                    .id(("diff-hunk", idx))
                    .w_full()
                    .px(px(10.0))
                    .py(px(3.0))
                    .flex_shrink_0()
                    .bg(tokens.info.alpha(0.16))
                    .border_t_1()
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .text_color(tokens.accent)
                    .child(row.header.clone()),
            );
            continue;
        }

        let old_no = row
            .old
            .as_ref()
            .map(|c| c.line_no.to_string())
            .unwrap_or_default();
        let old_text = row.old.as_ref().map(|c| c.text.clone()).unwrap_or_default();
        let new_no = row
            .new
            .as_ref()
            .map(|c| c.line_no.to_string())
            .unwrap_or_default();
        let new_text = row.new.as_ref().map(|c| c.text.clone()).unwrap_or_default();

        let mut left = div()
            .flex()
            .flex_1()
            .flex_row()
            .h(px(18.0))
            .overflow_hidden()
            .child(
                div()
                    .w(px(46.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .pr(px(6.0))
                    .border_r_1()
                    .border_color(tokens.border_subtle)
                    .text_color(tokens.fg_muted)
                    .child(old_no),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .px(px(6.0))
                    .whitespace_nowrap()
                    .child(old_text),
            );
        if row.kind == DiffKind::Delete {
            left = left.bg(tokens.danger.alpha(0.2));
        }

        let mut right = div()
            .flex()
            .flex_1()
            .flex_row()
            .h(px(18.0))
            .overflow_hidden()
            .child(
                div()
                    .w(px(46.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .pr(px(6.0))
                    .border_r_1()
                    .border_color(tokens.border_subtle)
                    .text_color(tokens.fg_muted)
                    .child(new_no),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .px(px(6.0))
                    .whitespace_nowrap()
                    .child(new_text),
            );
        if row.kind == DiffKind::Add {
            right = right.bg(tokens.success.alpha(0.2));
        }

        body = body.child(
            div()
                .id(("diff-row", idx))
                .w_full()
                .flex()
                .flex_row()
                .h(px(18.0))
                .flex_shrink_0()
                .child(left)
                .child(div().w(px(2.0)).h_full().flex_shrink_0().bg(tokens.border_subtle))
                .child(right),
        );
    }
    if total_rows > MAX_RENDERED_DIFF_ROWS {
        body = body.child(div().p(px(8.0)).text_color(tokens.fg_muted).child(format!(
            "Diff truncated: showing first {MAX_RENDERED_DIFF_ROWS} of {total_rows} rows."
        )));
    }
    body
}

/// Tone for a porcelain status code: modified warning, added/untracked success,
/// renamed info, deleted and anything unexpected danger.
fn status_color(code: char, tokens: &UiTokens) -> gpui::Hsla {
    match code {
        'M' => tokens.warning,
        'A' | 'U' => tokens.success,
        'R' => tokens.info,
        _ => tokens.danger,
    }
}

fn status_label(code: char) -> &'static str {
    match code {
        'M' => "Modified",
        'A' => "Added",
        'U' => "Untracked",
        'D' => "Deleted",
        'R' => "Renamed",
        _ => "Conflict",
    }
}

impl Workbench {
    // ───────────────────────────── actions ─────────────────────────────

    pub(super) fn commit_git(&mut self, cx: &mut Context<Self>) {
        self.commit_git_repo(self.active_git_repo, cx);
    }

    pub(super) fn commit_git_repo(&mut self, repo_idx: usize, cx: &mut Context<Self>) {
        let Some(state) = self.git_repos.get_mut(repo_idx) else {
            return;
        };
        let repo = state.repo.clone();
        let repo_root = repo.root().to_path_buf();
        let message = state.commit_msg.text().to_string();
        state.confirm_discard = None;
        state.loading = true;
        self.active_git_repo = repo_idx;
        let gen = self.workspace_gen;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { repo.commit(&message, true) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen {
                    return;
                }
                if let Some(idx) = wb.git_repos.iter().position(|r| r.repo.root() == repo_root) {
                    match result {
                        Ok(summary) => {
                            wb.git_repos[idx].commit_msg.clear();
                            wb.git_repos[idx].feedback = Some((summary, false));
                            if wb
                                .git_diff
                                .as_ref()
                                .is_some_and(|d| d.repo_root == repo_root)
                            {
                                wb.git_diff = None;
                            }
                        }
                        Err(err) => {
                            wb.git_repos[idx].feedback = Some((err, true));
                        }
                    }
                    wb.refresh_git_repo(idx, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn handle_commit_input_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        let cmd = mods.control || mods.platform;

        if cmd && !mods.alt && key == "enter" {
            self.commit_git_repo(self.active_git_repo, cx);
            return true;
        }
        if cmd && !mods.alt && key.eq_ignore_ascii_case("a") {
            if let Some(state) = self.git_repos.get_mut(self.active_git_repo) {
                state.commit_msg.select_all();
                cx.notify();
            }
            return true;
        }
        if cmd && !mods.alt && key.eq_ignore_ascii_case("c") {
            if let Some(text) = self
                .git_repos
                .get(self.active_git_repo)
                .and_then(|state| state.commit_msg.selected_text())
                .map(str::to_string)
            {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            return true;
        }
        if cmd && !mods.alt && key.eq_ignore_ascii_case("x") {
            if let Some(state) = self.git_repos.get_mut(self.active_git_repo) {
                if let Some(text) = state.commit_msg.selected_text().map(str::to_string) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    state.commit_msg.delete_selection();
                    cx.notify();
                }
            }
            return true;
        }
        if cmd && !mods.alt && key.eq_ignore_ascii_case("v") {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                if let Some(state) = self.git_repos.get_mut(self.active_git_repo) {
                    state.commit_msg.insert(&normalized);
                }
                cx.notify();
            }
            return true;
        }

        if key == "escape" {
            self.focus_active_editor(window, cx);
            cx.notify();
            return true;
        }

        let Some(state) = self.git_repos.get_mut(self.active_git_repo) else {
            return false;
        };
        let input = &mut state.commit_msg;

        match key {
            "left" if !mods.alt && !mods.platform => {
                if mods.control {
                    input.move_word_left_ext(mods.shift);
                } else {
                    input.move_left_ext(mods.shift);
                }
                cx.notify();
                true
            }
            "right" if !mods.alt && !mods.platform => {
                if mods.control {
                    input.move_word_right_ext(mods.shift);
                } else {
                    input.move_right_ext(mods.shift);
                }
                cx.notify();
                true
            }
            "up" if !mods.control && !mods.alt && !mods.platform => {
                input.move_up_ext(mods.shift);
                cx.notify();
                true
            }
            "down" if !mods.control && !mods.alt && !mods.platform => {
                input.move_down_ext(mods.shift);
                cx.notify();
                true
            }
            "home" if !mods.alt && !mods.platform => {
                input.move_home_ext(mods.control, mods.shift);
                cx.notify();
                true
            }
            "end" if !mods.alt && !mods.platform => {
                input.move_end_ext(mods.control, mods.shift);
                cx.notify();
                true
            }
            "backspace" if !mods.alt && !mods.platform => {
                if mods.control {
                    input.backspace_word();
                } else {
                    input.backspace();
                }
                cx.notify();
                true
            }
            "delete" if !mods.alt && !mods.platform => {
                input.delete();
                cx.notify();
                true
            }
            "enter" if !mods.control && !mods.alt && !mods.platform => {
                input.insert("\n");
                cx.notify();
                true
            }
            _ => {
                if !mods.control && !mods.alt && !mods.platform {
                    if let Some(ch) = &event.keystroke.key_char {
                        if !ch.chars().all(char::is_control) {
                            input.insert(ch);
                            cx.notify();
                            return true;
                        }
                    }
                }
                false
            }
        }
    }

    fn git_run(
        &mut self,
        repo_idx: usize,
        cx: &mut Context<Self>,
        success_msg: Option<&'static str>,
        action: impl FnOnce(&GitRepo) -> Result<(), String> + Send + 'static,
    ) {
        let Some(state) = self.git_repos.get_mut(repo_idx) else {
            return;
        };
        let repo = state.repo.clone();
        let repo_root = repo.root().to_path_buf();
        state.confirm_discard = None;
        state.loading = true;
        self.active_git_repo = repo_idx;
        let gen = self.workspace_gen;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { action(&repo) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen {
                    return;
                }
                if let Some(idx) = wb.git_repos.iter().position(|r| r.repo.root() == repo_root) {
                    wb.git_repos[idx].feedback = match result {
                        Ok(()) => success_msg.map(|msg| (msg.to_string(), false)),
                        Err(e) => Some((e, true)),
                    };
                    wb.refresh_git_repo(idx, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn git_stage_all(&mut self, cx: &mut Context<Self>) {
        self.git_stage_all_repo(self.active_git_repo, cx);
    }

    pub(super) fn git_unstage_all(&mut self, cx: &mut Context<Self>) {
        self.git_unstage_all_repo(self.active_git_repo, cx);
    }

    fn git_stage_all_repo(&mut self, repo_idx: usize, cx: &mut Context<Self>) {
        self.git_run(repo_idx, cx, None, GitRepo::stage_all);
    }

    fn git_unstage_all_repo(&mut self, repo_idx: usize, cx: &mut Context<Self>) {
        self.git_run(repo_idx, cx, None, GitRepo::unstage_all);
    }

    fn git_stage_entry(&mut self, repo_idx: usize, entry: &GitEntry, cx: &mut Context<Self>) {
        let path = entry.path.clone();
        self.git_run(repo_idx, cx, None, move |repo| repo.stage(&path));
    }

    fn git_unstage_entry(&mut self, repo_idx: usize, entry: &GitEntry, cx: &mut Context<Self>) {
        let path = entry.path.clone();
        self.git_run(repo_idx, cx, None, move |repo| repo.unstage(&path));
    }

    /// Two-step discard: first click arms it, second click deletes the changes.
    fn git_discard_entry(&mut self, repo_idx: usize, entry: &GitEntry, cx: &mut Context<Self>) {
        let armed = self
            .git_repos
            .get(repo_idx)
            .is_some_and(|r| r.confirm_discard.as_deref() == Some(entry.path.as_str()));
        if armed {
            let entry = entry.clone();
            self.git_run(
                repo_idx,
                cx,
                Some("Changes discarded"),
                move |repo| repo.discard(&entry),
            );
        } else if let Some(state) = self.git_repos.get_mut(repo_idx) {
            state.confirm_discard = Some(entry.path.clone());
            cx.notify();
        }
    }

    pub(super) fn git_init(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.workspace_dir().map(Path::to_path_buf) else {
            return;
        };
        let gen = self.workspace_gen;
        self.git_loading = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { GitRepo::init(&dir).map(|_| ()) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen {
                    return;
                }
                match result {
                    Ok(()) => {
                        wb.git_init_feedback = Some(("Repository initialized".to_string(), false));
                        wb.rediscover_and_refresh_git(cx);
                    }
                    Err(err) => {
                        wb.git_loading = false;
                        wb.git_init_feedback = Some((err, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Builds a `GitDiffView` populated with paired `EditorView` entities:
    /// - Left pane (original) is always `read_only = true` (selectable & copyable).
    /// - Right pane is editable only for live Working Tree files (`diff_is_editable`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_git_diff_view(
        &self,
        repo_root: PathBuf,
        entry: GitEntry,
        staged: bool,
        is_commit: bool,
        contents: DiffFileContents,
        scroll_to_first_change: bool,
        cx: &mut Context<Self>,
    ) -> GitDiffView {
        let editable = diff_is_editable(staged, is_commit, entry.code);
        let full_path = repo_root.join(&entry.path);
        let (left_kinds, right_kinds) = diff_line_highlights(&contents.unified_diff);
        let left_first_change = left_kinds.keys().min().copied();
        let right_first_change = right_kinds.keys().min().copied();
        let left_scroll_line = left_first_change.or(right_first_change);
        let right_scroll_line = right_first_change.or(left_first_change);
        let theme = self.theme.clone();
        let font_scale = self.editor_font_scale;
        let font_family = self.ui_font_family.clone();
        let tab_size = self.settings.tab_size;
        let insert_spaces = self.settings.insert_spaces;
        let trim_ws = self.settings.trim_trailing_whitespace;

        // If the working-tree file is already open with unsaved edits in a tab,
        // seed the editable right pane from that tab so we never show stale disk text.
        let right_text = if editable {
            self.tabs
                .iter()
                .find(|tab| {
                    let v = tab.read(cx);
                    v.is_dirty() && v.file_path().is_some_and(|p| p == &full_path)
                })
                .map(|tab| tab.read(cx).buffer_text())
                .unwrap_or(contents.modified)
        } else {
            contents.modified
        };

        let left_path = Some(full_path.clone());
        let left_theme = theme.clone();
        let left_font_family = font_family.clone();
        let left_editor = cx.new(|cx| {
            let mut ed = EditorView::new_with_content(&contents.original, left_path, true, cx);
            ed.theme = left_theme;
            ed.font_scale = font_scale;
            ed.font_family = left_font_family;
            ed.tab_size = tab_size;
            ed.insert_spaces = insert_spaces;
            ed.diff_line_kinds = left_kinds;
            ed
        });

        let right_path = Some(full_path);
        let right_editor = cx.new(|cx| {
            let mut ed = EditorView::new_with_content(&right_text, right_path, !editable, cx);
            ed.theme = theme;
            ed.font_scale = font_scale;
            ed.font_family = font_family;
            ed.tab_size = tab_size;
            ed.insert_spaces = insert_spaces;
            ed.trim_trailing_whitespace_on_save = trim_ws;
            ed.diff_line_kinds = right_kinds;
            ed
        });

        if scroll_to_first_change {
            if let Some(line) = left_scroll_line {
                left_editor.update(cx, |ed, cx| ed.scroll_to_line(line, cx));
            }
            if let Some(line) = right_scroll_line {
                right_editor.update(cx, |ed, cx| ed.scroll_to_line(line, cx));
            }
        }

        // Synchronize vertical scrolling between left and right diff panes.
        // Only user-initiated scrolls bump `scroll_rev`; `sync_scroll_y` and
        // viewport clamping do not, so a shorter/empty pane never bounces `0.0`
        // back to the pane the user is scrolling.
        let left_sub = cx.observe(&left_editor, |wb, left, cx| {
            let (rev, y) = {
                let ed = left.read(cx);
                (ed.scroll_rev(), ed.scroll_y_px())
            };
            if let Some(diff) = wb.git_diff.as_mut() {
                if rev != diff.last_left_scroll_rev {
                    diff.last_left_scroll_rev = rev;
                    if let Some(right) = diff.right_editor.clone() {
                        right.update(cx, |e, cx| {
                            e.sync_scroll_y(y, cx);
                        });
                        diff.last_right_scroll_rev = right.read(cx).scroll_rev();
                    }
                }
            }
        });
        let right_sub = cx.observe(&right_editor, |wb, right, cx| {
            let (rev, y) = {
                let ed = right.read(cx);
                (ed.scroll_rev(), ed.scroll_y_px())
            };
            if let Some(diff) = wb.git_diff.as_mut() {
                if rev != diff.last_right_scroll_rev {
                    diff.last_right_scroll_rev = rev;
                    if let Some(left) = diff.left_editor.clone() {
                        left.update(cx, |e, cx| {
                            e.sync_scroll_y(y, cx);
                        });
                        diff.last_left_scroll_rev = left.read(cx).scroll_rev();
                    }
                }
            }
        });

        let initial_left_rev = left_editor.read(cx).scroll_rev();
        let initial_right_rev = right_editor.read(cx).scroll_rev();
        GitDiffView {
            repo_root,
            entry,
            staged,
            is_commit,
            editable,
            needs_focus: true,
            left_editor: Some(left_editor),
            right_editor: Some(right_editor),
            last_left_scroll_rev: initial_left_rev,
            last_right_scroll_rev: initial_right_rev,
            _sync_subs: vec![left_sub, right_sub],
        }
    }

    /// Saves the editable right-hand Working Tree diff editor (if active), syncs any
    /// matching open tab, and refreshes Git status & diff highlights.
    pub(super) fn save_diff_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((right_editor, path, repo_root)) = self.git_diff.as_ref().and_then(|d| {
            if !d.editable {
                return None;
            }
            let ed = d.right_editor.clone()?;
            let p = d.repo_root.join(&d.entry.path);
            Some((ed, p, d.repo_root.clone()))
        }) else {
            return false;
        };

        right_editor.update(cx, |e, cx| e.save_file(window, cx));
        let (saved_text, still_dirty) = {
            let v = right_editor.read(cx);
            (v.buffer_text(), v.is_dirty())
        };
        if still_dirty {
            return false;
        }

        // Keep any open tab for the same file in sync with the saved content.
        for tab in self.tabs.clone() {
            let matches = tab
                .read(cx)
                .file_path()
                .is_some_and(|p| p == &path);
            if matches {
                tab.update(cx, |e, cx| {
                    e.replace_document_text(&saved_text, true, cx);
                });
            }
        }

        self.refresh_git(cx);
        if let Some(repo_idx) = self
            .git_repos
            .iter()
            .position(|r| r.repo.root() == repo_root)
        {
            self.reload_git_diff_for(repo_idx, cx);
        }
        self.sync_title(window, cx);
        cx.notify();
        true
    }

    pub(super) fn show_git_diff(
        &mut self,
        repo_idx: usize,
        entry: &GitEntry,
        staged: bool,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.close_git_graph();
        self.leave_agents_overlay_for_diff(Some(window));
        if let Some(state) = self.git_repos.get_mut(repo_idx) {
            let repo = state.repo.clone();
            let repo_root = repo.root().to_path_buf();
            let entry_owned = entry.clone();
            let editable = diff_is_editable(staged, false, entry_owned.code);
            state.confirm_discard = None;
            self.git_diff = Some(GitDiffView {
                repo_root: repo_root.clone(),
                entry: entry_owned.clone(),
                staged,
                is_commit: false,
                editable,
                needs_focus: true,
                left_editor: None,
                right_editor: None,
                last_left_scroll_rev: 0,
                last_right_scroll_rev: 0,
                _sync_subs: Vec::new(),
            });
            self.diff_open = true;
            self.active_git_repo = repo_idx;
            self.git_diff_gen = self.git_diff_gen.wrapping_add(1);
            let diff_gen = self.git_diff_gen;
            let gen = self.workspace_gen;

            cx.spawn(async move |this, cx| {
                let entry_bg = entry_owned.clone();
                let contents = cx
                    .background_executor()
                    .spawn(async move { repo.diff_file_contents(&entry_bg, staged) })
                    .await;
                let _ = this.update(cx, |wb, cx| {
                    if wb.workspace_gen != gen || wb.git_diff_gen != diff_gen || !wb.diff_open {
                        return;
                    }
                    wb.git_diff = Some(wb.build_git_diff_view(
                        repo_root,
                        entry_owned,
                        staged,
                        false,
                        contents,
                        true,
                        cx,
                    ));
                    cx.notify();
                });
            })
            .detach();
        }
        self.input_focus = InputFocus::Editor;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Recomputes the open diff only if it belongs to `repo_idx`.
    pub(super) fn reload_git_diff_for(&mut self, repo_idx: usize, cx: &mut Context<Self>) {
        let Some(state) = self.git_repos.get(repo_idx) else {
            return;
        };
        let belongs = self
            .git_diff
            .as_ref()
            .is_some_and(|v| v.repo_root == state.repo.root());
        if !belongs {
            return;
        }
        self.reload_git_diff(cx);
    }

    /// Recomputes the open diff after the working tree changed.
    pub(super) fn reload_git_diff(&mut self, cx: &mut Context<Self>) {
        if !self.diff_open {
            return;
        }
        let Some(view) = self.git_diff.as_ref() else {
            return;
        };
        if view.is_commit || view.left_editor.is_none() || view.right_editor.is_none() {
            return;
        }
        // Do not clobber unsaved edits while the user is actively editing the right pane.
        if view
            .right_editor
            .as_ref()
            .is_some_and(|ed| ed.read(cx).is_dirty())
        {
            return;
        }
        let Some(state) = self
            .git_repos
            .iter()
            .find(|r| r.repo.root() == view.repo_root)
        else {
            self.git_diff = None;
            return;
        };
        let list = if view.staged {
            &state.status.staged
        } else {
            &state.status.unstaged
        };
        let Some(entry) = list.iter().find(|e| e.path == view.entry.path).cloned() else {
            self.git_diff = None;
            return;
        };
        let repo = state.repo.clone();
        let repo_root = view.repo_root.clone();
        let staged = view.staged;
        self.git_diff_gen = self.git_diff_gen.wrapping_add(1);
        let diff_gen = self.git_diff_gen;
        let gen = self.workspace_gen;

        cx.spawn(async move |this, cx| {
            let entry_bg = entry.clone();
            let contents = cx
                .background_executor()
                .spawn(async move { repo.diff_file_contents(&entry_bg, staged) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen || wb.git_diff_gen != diff_gen || !wb.diff_open {
                    return;
                }
                if wb
                    .git_diff
                    .as_ref()
                    .and_then(|d| d.right_editor.as_ref())
                    .is_some_and(|ed| ed.read(cx).is_dirty())
                {
                    return;
                }
                let same_open_diff = wb.git_diff.as_ref().is_some_and(|d| {
                    d.repo_root == repo_root
                        && d.entry.path == entry.path
                        && d.staged == staged
                        && !d.is_commit
                        && d.left_editor.is_some()
                        && d.right_editor.is_some()
                });
                if same_open_diff {
                    let (left_kinds, right_kinds) = diff_line_highlights(&contents.unified_diff);
                    let editable = diff_is_editable(staged, false, entry.code);
                    if let Some(diff) = wb.git_diff.as_mut() {
                        diff.entry = entry;
                        diff.editable = editable;
                        if let Some(left) = diff.left_editor.clone() {
                            let prev_y = left.read(cx).scroll_y_px();
                            left.update(cx, |ed, cx| {
                                ed.diff_line_kinds = left_kinds;
                                if ed.buffer_text() != contents.original {
                                    ed.replace_document_text(&contents.original, true, cx);
                                    ed.sync_scroll_y(prev_y, cx);
                                } else {
                                    cx.notify();
                                }
                            });
                        }
                        if let Some(right) = diff.right_editor.clone() {
                            let prev_y = right.read(cx).scroll_y_px();
                            right.update(cx, |ed, cx| {
                                ed.diff_line_kinds = right_kinds;
                                if !ed.is_dirty() && ed.buffer_text() != contents.modified {
                                    ed.replace_document_text(&contents.modified, true, cx);
                                    ed.sync_scroll_y(prev_y, cx);
                                } else {
                                    cx.notify();
                                }
                            });
                        }
                    }
                } else {
                    wb.git_diff = Some(wb.build_git_diff_view(
                        repo_root,
                        entry,
                        staged,
                        false,
                        contents,
                        false,
                        cx,
                    ));
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ───────────────────────────── git graph ─────────────────────────────

    /// Opens the Git Graph for the active repository, or reloads it when already open.
    pub(super) fn open_git_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_git_graph_for_repo(self.active_git_repo, window, cx);
    }

    /// Opens the Git Graph for a specific repository index in `self.git_repos`.
    pub(super) fn open_git_graph_for_repo(
        &mut self,
        repo_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.git_repos.get(repo_idx).is_none() {
            self.notice = Some("No Git repository open".to_string());
            cx.notify();
            return;
        }
        self.active_git_repo = repo_idx;
        self.diff_open = false;
        self.git_graph_open = true;
        self.leave_agents_overlay_for_diff(Some(window));
        self.load_git_graph(cx);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Header button: closes the Git Graph when open, otherwise opens it.
    pub(super) fn toggle_git_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_graph_open {
            self.close_git_graph();
            self.focus_active_editor(window, cx);
            cx.notify();
        } else {
            self.open_git_graph(window, cx);
        }
    }

    /// Hides the Git Graph and drops its commits and diff. In-flight loads are invalidated.
    pub(super) fn close_git_graph(&mut self) {
        self.git_graph_open = false;
        self.git_graph_loading = false;
        self.git_graph_gen = self.git_graph_gen.wrapping_add(1);
        self.git_graph_repo_root = None;
        self.git_graph_commits = Vec::new();
        self.reset_git_graph_detail();
    }

    /// Clears the selected commit, its files, and its diff; invalidates in-flight detail loads.
    fn reset_git_graph_detail(&mut self) {
        self.git_graph_detail_gen = self.git_graph_detail_gen.wrapping_add(1);
        self.git_graph_detail_loading = false;
        self.git_graph_selected = None;
        self.git_graph_files = Vec::new();
        self.git_graph_selected_file = None;
        self.git_graph_diff_rows = Vec::new();
    }

    /// Repository the Git Graph was opened for, looked up live so a removed repo is never used.
    fn git_graph_repo(&self) -> Option<GitRepo> {
        let root = self.git_graph_repo_root.as_deref()?;
        self.git_repos
            .iter()
            .find(|r| r.repo.root() == root)
            .map(|r| r.repo.clone())
    }

    /// Loads the newest commits for the Git Graph in the background.
    pub(super) fn load_git_graph(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.git_repos.get(self.active_git_repo) else {
            return;
        };
        let repo = state.repo.clone();
        self.git_graph_repo_root = Some(repo.root().to_path_buf());
        self.git_graph_loading = true;
        self.git_graph_commits = Vec::new();
        self.reset_git_graph_detail();
        self.git_graph_gen = self.git_graph_gen.wrapping_add(1);
        let graph_gen = self.git_graph_gen;
        let gen = self.workspace_gen;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let commits = cx
                .background_executor()
                .spawn(async move { repo.graph_log(GIT_GRAPH_COMMIT_LIMIT) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen || wb.git_graph_gen != graph_gen || !wb.git_graph_open {
                    return;
                }
                wb.git_graph_commits = commits;
                wb.git_graph_loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Selects a commit row, then loads its changed files and the first file's diff.
    pub(super) fn select_git_graph_commit(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(hash) = self.git_graph_commits.get(idx).map(|c| c.hash.clone()) else {
            return;
        };
        let Some(repo) = self.git_graph_repo() else {
            return;
        };
        self.reset_git_graph_detail();
        self.git_graph_selected = Some(idx);
        self.git_graph_detail_loading = true;
        let detail_gen = self.git_graph_detail_gen;
        let gen = self.workspace_gen;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (files, first_diff) = cx
                .background_executor()
                .spawn(async move {
                    let files = repo.commit_files(&hash);
                    let first_diff = files
                        .first()
                        .map(|file| (file.path.clone(), repo.commit_file_diff(&hash, &file.path)));
                    (files, first_diff)
                })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen
                    || wb.git_graph_detail_gen != detail_gen
                    || !wb.git_graph_open
                {
                    return;
                }
                wb.git_graph_files = files;
                if let Some((path, rows)) = first_diff {
                    wb.git_graph_selected_file = Some(path);
                    wb.git_graph_diff_rows = rows;
                }
                wb.git_graph_detail_loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Shows the side-by-side diff of one file changed by the selected commit.
    pub(super) fn select_git_graph_file(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(hash) = self
            .git_graph_selected
            .and_then(|idx| self.git_graph_commits.get(idx))
            .map(|c| c.hash.clone())
        else {
            return;
        };
        let Some(repo) = self.git_graph_repo() else {
            return;
        };
        self.git_graph_detail_gen = self.git_graph_detail_gen.wrapping_add(1);
        self.git_graph_detail_loading = true;
        self.git_graph_selected_file = Some(path.clone());
        self.git_graph_diff_rows = Vec::new();
        let detail_gen = self.git_graph_detail_gen;
        let gen = self.workspace_gen;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let rows = cx
                .background_executor()
                .spawn(async move { repo.commit_file_diff(&hash, &path) })
                .await;
            let _ = this.update(cx, |wb, cx| {
                if wb.workspace_gen != gen
                    || wb.git_graph_detail_gen != detail_gen
                    || !wb.git_graph_open
                {
                    return;
                }
                wb.git_graph_diff_rows = rows;
                wb.git_graph_detail_loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    // ───────────────────────────── rendering ─────────────────────────────

    fn git_icon_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: &'static str,
        color: gpui::Hsla,
    ) -> gpui::Stateful<Div> {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        div()
            .id(id)
            .w(px(20.0))
            .h(px(20.0))
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .cursor(CursorStyle::PointingHand)
            .text_color(color)
            .rounded(px(metrics.control_radius))
            .hover(|s| s.bg(tokens.hover_bg))
            .child(icons::icon(label, 14.0))
    }

    fn git_section_header(
        &self,
        title: String,
        actions: Vec<gpui::Stateful<Div>>,
    ) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let mut bar = div().flex().items_center().gap(px(2.0));
        for a in actions {
            bar = bar.child(a);
        }
        div()
            .h(px(26.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .bg(tokens.chrome_bg)
            .hover(|s| s.bg(tokens.hover_bg))
            .text_size(px(11.0))
            .text_color(tokens.fg_muted)
            .child(title)
            .child(bar)
    }

    fn git_row(
        &self,
        cx: &Context<Self>,
        repo_idx: usize,
        idx: usize,
        entry: &GitEntry,
        staged: bool,
    ) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let state = &self.git_repos[repo_idx];
        let selected = self.git_diff.as_ref().is_some_and(|d| {
            d.repo_root == state.repo.root() && d.staged == staged && d.entry.path == entry.path
        });
        let armed = !staged && state.confirm_discard.as_deref() == Some(entry.path.as_str());
        let color = status_color(entry.code, &tokens);
        let section: &'static str = if staged { "git-staged" } else { "git-changes" };
        let id_base = repo_idx * 100_000 + idx;

        let row_entry = entry.clone();
        let mut dir = entry.dir_name().to_string();
        if let Some(orig) = &entry.orig_path {
            dir = format!("← {orig}");
        }

        let mut actions = div().flex().items_center().flex_shrink_0();
        if entry.code != 'D' {
            let open_path = state.repo.root().join(&entry.path);
            actions = actions.child(
                self.git_icon_button(
                    (section, 10_000 + id_base),
                    icons::GO_TO_FILE,
                    tokens.fg_secondary,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, w, cx| {
                        cx.stop_propagation();
                        this.open_or_focus_file(open_path.clone(), w, cx);
                    }),
                ),
            );
        }
        if staged {
            let e = entry.clone();
            actions = actions.child(
                self.git_icon_button(
                    (section, 20_000 + id_base),
                    icons::REMOVE,
                    tokens.fg_secondary,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        cx.stop_propagation();
                        this.git_unstage_entry(repo_idx, &e, cx);
                    }),
                ),
            );
        } else {
            let discard_entry = entry.clone();
            let stage_entry = entry.clone();
            let discard_btn = if armed {
                div()
                    .id((section, 30_000 + id_base))
                    .h(px(20.0))
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .cursor(CursorStyle::PointingHand)
                    .bg(tokens.danger)
                    .text_size(px(11.0))
                    .text_color(rgb(0xffffff))
                    .child("Discard?")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            cx.stop_propagation();
                            this.git_discard_entry(repo_idx, &discard_entry, cx);
                        }),
                    )
            } else {
                self.git_icon_button(
                    (section, 30_000 + id_base),
                    icons::DISCARD,
                    tokens.fg_secondary,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        cx.stop_propagation();
                        this.git_discard_entry(repo_idx, &discard_entry, cx);
                    }),
                )
            };
            actions = actions.child(discard_btn).child(
                self.git_icon_button(
                    (section, 20_000 + id_base),
                    icons::ADD,
                    tokens.success,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        cx.stop_propagation();
                        this.git_stage_entry(repo_idx, &stage_entry, cx);
                    }),
                ),
            );
        }

        div()
            .id((section, id_base))
            .h(px(24.0))
            .pl(px(12.0))
            .pr(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .flex_shrink_0()
            .rounded(px(metrics.control_radius))
            .cursor(CursorStyle::PointingHand)
            .bg(if selected {
                tokens.selected_bg
            } else {
                tokens.chrome_bg
            })
            .hover(|s| s.bg(tokens.hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, w, cx| {
                    this.show_git_diff(repo_idx, &row_entry, staged, w, cx);
                }),
            )
            .child(
                div()
                    .w(px(12.0))
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(if selected {
                        tokens.selected_fg
                    } else {
                        color
                    })
                    .child(entry.code.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(13.0))
                            .text_color(if selected {
                                tokens.selected_fg
                            } else {
                                tokens.fg_primary
                            })
                            .child(entry.file_name().to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(tokens.fg_muted)
                            .child(dir),
                    ),
            )
            .child(actions)
    }

    pub(super) fn render_diff_editor(&self, cx: &Context<Self>) -> Div {
        let tokens = self.ui_tokens();
        let Some(view) = &self.git_diff else {
            return div().flex_1().min_h_0().w_full();
        };

        let right_dirty = view
            .right_editor
            .as_ref()
            .is_some_and(|ed| ed.read(cx).is_dirty());

        let body = if let (Some(left_ed), Some(right_ed)) =
            (view.left_editor.clone(), view.right_editor.clone())
        {
            let left_for_focus = left_ed.clone();
            let right_for_focus = right_ed.clone();
            div()
                .id("diff-editors")
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_row()
                .overflow_hidden()
                .child(
                    div()
                        .id("diff-pane-left")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, w, cx| {
                                this.input_focus = InputFocus::Editor;
                                let fh = left_for_focus.read(cx).focus_handle(cx);
                                w.focus(&fh, cx);
                            }),
                        )
                        .child(left_ed),
                )
                .child(div().w(px(2.0)).h_full().flex_shrink_0().bg(tokens.border_subtle))
                .child(
                    div()
                        .id("diff-pane-right")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, w, cx| {
                                this.input_focus = InputFocus::Editor;
                                let fh = right_for_focus.read(cx).focus_handle(cx);
                                w.focus(&fh, cx);
                            }),
                        )
                        .child(right_ed),
                )
        } else {
            div()
                .id("diff-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(tokens.fg_muted)
                .child("Loading diff…")
        };

        let right_header_label = if view.is_commit {
            format!("Commit (Read-only) — {}", view.entry.file_name())
        } else if view.staged {
            format!("Staged (Index · Read-only) — {}", view.entry.file_name())
        } else if view.editable {
            format!(
                "Working Tree (Editable · Ctrl+S){} — {}",
                if right_dirty { " ●" } else { "" },
                view.entry.file_name()
            )
        } else {
            format!("Working Tree (Read-only) — {}", view.entry.file_name())
        };
        let open_file_path = view.repo_root.join(&view.entry.path);
        let can_open_file = view.entry.code != 'D';

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(tokens.editor_bg)
            .child(
                div()
                    .h(px(35.0))
                    .w_full()
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .bg(tokens.chrome_bg)
                    .text_size(px(12.0))
                    .text_color(tokens.fg_primary)
                    .child(format!(
                        "{}{} · {}{}",
                        view.entry.file_name(),
                        if right_dirty { " ●" } else { "" },
                        status_label(view.entry.code),
                        if view.is_commit {
                            " (Commit)"
                        } else if view.staged {
                            " (Index)"
                        } else {
                            " (Working Tree)"
                        }
                    ))
                    .child(
                        div()
                            .id("diff-close")
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .text_size(px(14.0))
                            .text_color(tokens.fg_muted)
                            .hover(|s| s.bg(tokens.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, w, cx| {
                                    this.close_git_diff();
                                    this.focus_active_editor(w, cx);
                                    cx.notify();
                                }),
                            )
                            .child(icons::icon(icons::CLOSE, 12.0)),
                    ),
            )
            .child(
                div()
                    .h(px(24.0))
                    .w_full()
                    .flex()
                    .flex_row()
                    .flex_shrink_0()
                    .bg(tokens.chrome_bg)
                    .border_t_1()
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .text_size(px(11.0))
                    .text_color(tokens.fg_muted)
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .child(format!("Original (Read-only) — {}", view.entry.file_name())),
                    )
                    .child(div().w(px(2.0)).h_full().flex_shrink_0().bg(tokens.border_subtle))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(right_header_label),
                            )
                            .children(can_open_file.then(|| {
                                let target_path = open_file_path.clone();
                                div()
                                    .id("diff-open-in-editor")
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(3.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor(CursorStyle::PointingHand)
                                    .text_size(px(10.5))
                                    .text_color(tokens.accent)
                                    .hover(|s| s.bg(tokens.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _e, w, cx| {
                                            cx.stop_propagation();
                                            let cursor = this
                                                .git_diff
                                                .as_ref()
                                                .and_then(|d| d.right_editor.as_ref())
                                                .map(|ed| ed.read(cx).cursor_line_col());
                                            this.close_git_diff();
                                            this.open_or_focus_file(
                                                target_path.clone(),
                                                w,
                                                cx,
                                            );
                                            if let (Some((line, col)), Some(editor)) =
                                                (cursor, this.tabs.get(this.active_tab).cloned())
                                            {
                                                editor.update(cx, |e, cx| {
                                                    e.goto_line(line + 1, col + 1, w, cx);
                                                });
                                            }
                                            cx.notify();
                                        }),
                                    )
                                    .child(icons::icon(icons::GO_TO_FILE, 11.0))
                                    .child(self.ui_lang().t("Open File", "Abrir archivo"))
                            })),
                    ),
            )
            .child(body)
    }

    /// Central Git Graph view: header, lane-graph commit list, and the selected commit's detail.
    pub(super) fn render_git_graph(&self, cx: &Context<Self>) -> Div {
        let tokens = self.ui_tokens();
        let repo_name = self
            .git_graph_repo_root
            .as_deref()
            .map(|root| {
                self.git_repos
                    .iter()
                    .find(|r| r.repo.root() == root)
                    .map(|r| r.display_name.clone())
                    .unwrap_or_else(|| root.display().to_string())
            })
            .unwrap_or_default();
        let count_label = if self.git_graph_loading {
            "loading\u{2026}".to_string()
        } else {
            format!("{} commits", self.git_graph_commits.len())
        };

        let mut left_header = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .child("Git Graph");

        if self.git_repos.len() > 1 {
            for (repo_idx, repo_state) in self.git_repos.iter().enumerate() {
                let is_active = self.git_graph_repo_root.as_deref()
                    == Some(repo_state.repo.root())
                    || (self.git_graph_repo_root.is_none() && repo_idx == self.active_git_repo);
                left_header = left_header.child(
                    div()
                        .id(("git-graph-repo-pill", repo_idx))
                        .px(px(6.0))
                        .py(px(2.0))
                        .cursor(CursorStyle::PointingHand)
                        .bg(if is_active {
                            tokens.selected_bg
                        } else {
                            tokens.input_bg
                        })
                        .border_1()
                        .border_color(if is_active {
                            tokens.accent
                        } else {
                            tokens.border_subtle
                        })
                        .text_size(px(11.0))
                        .text_color(if is_active {
                            tokens.selected_fg
                        } else {
                            tokens.fg_muted
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, w, cx| {
                                this.open_git_graph_for_repo(repo_idx, w, cx);
                            }),
                        )
                        .child(repo_state.display_name.clone()),
                );
            }
        } else {
            left_header = left_header.child(div().text_color(tokens.fg_muted).child(repo_name));
        }

        left_header = left_header.child(
            div()
                .text_size(px(11.0))
                .text_color(tokens.fg_muted)
                .child(count_label),
        );

        let header = div()
            .h(px(35.0))
            .w_full()
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .bg(tokens.chrome_bg)
            .text_size(px(12.0))
            .text_color(tokens.fg_primary)
            .child(left_header)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("git-graph-refresh")
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .text_color(tokens.fg_muted)
                            .hover(|s| s.bg(tokens.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, _w, cx| this.load_git_graph(cx)),
                            )
                            .child(icons::icon(icons::REFRESH, 14.0)),
                    )
                    .child(
                        div()
                            .id("git-graph-close")
                            .w(px(22.0))
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .text_size(px(14.0))
                            .text_color(tokens.fg_muted)
                            .hover(|s| s.bg(tokens.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, w, cx| {
                                    this.close_git_graph();
                                    this.focus_active_editor(w, cx);
                                    cx.notify();
                                }),
                            )
                            .child(icons::icon(icons::CLOSE, 12.0)),
                    ),
            );

        let mut list = div()
            .id("git-graph-list")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_y_scroll();
        if self.git_graph_commits.is_empty() {
            let message = if self.git_graph_loading {
                "Loading commit history\u{2026}"
            } else {
                "No commits in this repository."
            };
            list = list.child(
                div()
                    .p(px(10.0))
                    .text_size(px(12.0))
                    .text_color(tokens.fg_muted)
                    .child(message),
            );
        } else {
            let lanes = git_graph_lane_count(&self.git_graph_commits);
            for (idx, commit) in self.git_graph_commits.iter().enumerate() {
                list = list.child(self.git_graph_row(cx, idx, commit, lanes));
            }
        }

        let mut view = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(tokens.editor_bg)
            .child(header)
            .child(list);
        if let Some(commit) = self
            .git_graph_selected
            .and_then(|idx| self.git_graph_commits.get(idx))
        {
            view = view.child(self.git_graph_detail(cx, commit));
        }
        view
    }

    /// One Git Graph row: lane gutter, short hash, ref badges, subject, author, and date.
    fn git_graph_row(
        &self,
        cx: &Context<Self>,
        idx: usize,
        commit: &GitGraphCommit,
        lanes: usize,
    ) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let selected = self.git_graph_selected == Some(idx);
        let glyphs: Vec<char> = commit.graph_prefix.chars().collect();

        // Git colors each lane column, so a column keeps one color from top to bottom.
        let mut gutter = div()
            .flex()
            .flex_row()
            .h_full()
            .w(px(GIT_GRAPH_LANE_WIDTH * lanes as f32))
            .flex_shrink_0();
        for col in 0..lanes {
            let color = rgb(GIT_GRAPH_LANE_COLORS[col % GIT_GRAPH_LANE_COLORS.len()]);
            let cell = div()
                .w(px(GIT_GRAPH_LANE_WIDTH))
                .h_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center();
            let cell = match glyphs.get(col * 2).copied() {
                Some('*') => cell.child(div().w(px(8.0)).h(px(8.0)).rounded_full().bg(color)),
                Some('|') => cell.child(div().w(px(2.0)).h_full().bg(color)),
                _ => cell,
            };
            gutter = gutter.child(cell);
        }

        let mut refs = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .flex_shrink_0();
        for name in commit.refs.iter().take(GIT_GRAPH_MAX_REF_BADGES) {
            refs = refs.child(git_ref_badge(name, &tokens));
        }
        if commit.refs.len() > GIT_GRAPH_MAX_REF_BADGES {
            refs = refs.child(
                div()
                    .text_size(px(10.0))
                    .text_color(tokens.fg_muted)
                    .child(format!("+{}", commit.refs.len() - GIT_GRAPH_MAX_REF_BADGES)),
            );
        }

        div()
            .id(("git-graph-row", idx))
            .h(px(GIT_GRAPH_ROW_HEIGHT))
            .w_full()
            .px(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .flex_shrink_0()
            .cursor(CursorStyle::PointingHand)
            .text_size(px(12.0))
            .bg(if selected {
                tokens.selected_bg
            } else {
                tokens.editor_bg
            })
            .hover(|s| s.bg(tokens.hover_bg))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _e, _w, cx| this.select_git_graph_commit(idx, cx)),
            )
            .child(gutter)
            .child(
                div()
                    .w(px(64.0))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .font_family(crate::editor::EditorView::mono_font_family())
                    .text_size(px(11.0))
                    .text_color(if selected {
                        tokens.selected_fg
                    } else {
                        tokens.accent
                    })
                    .child(commit.short_hash.clone()),
            )
            .child(refs)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(if selected {
                        tokens.selected_fg
                    } else {
                        tokens.fg_primary
                    })
                    .child(commit.subject.clone()),
            )
            .child(
                div()
                    .w(px(120.0))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(11.0))
                    .text_color(if selected {
                        tokens.selected_fg
                    } else {
                        tokens.fg_muted
                    })
                    .child(commit.author.clone()),
            )
            .child(
                div()
                    .w(px(90.0))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(11.0))
                    .text_color(if selected {
                        tokens.selected_fg
                    } else {
                        tokens.fg_muted
                    })
                    .child(commit.relative_date.clone()),
            )
    }

    /// Lower Git Graph pane: commit header, changed-file list, and the selected file's diff.
    fn git_graph_detail(&self, cx: &Context<Self>, commit: &GitGraphCommit) -> Div {
        let tokens = self.ui_tokens();

        let mut meta = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(11.0))
            .child(
                div()
                    .font_family(crate::editor::EditorView::mono_font_family())
                    .text_color(tokens.accent)
                    .child(commit.short_hash.clone()),
            )
            .child(
                div()
                    .text_color(tokens.fg_muted)
                    .child(commit.author.clone()),
            )
            .child(
                div()
                    .text_color(tokens.fg_muted)
                    .child(commit.relative_date.clone()),
            );
        for name in commit.refs.iter().take(GIT_GRAPH_MAX_REF_BADGES) {
            meta = meta.child(git_ref_badge(name, &tokens));
        }

        let header = div()
            .px(px(10.0))
            .py(px(4.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .flex_shrink_0()
            .bg(tokens.chrome_bg)
            .border_t_1()
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(12.0))
                    .text_color(tokens.fg_primary)
                    .child(commit.subject.clone()),
            )
            .child(meta);

        let mut files = div()
            .id("git-graph-files")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_y_scroll();
        if self.git_graph_files.is_empty() {
            files = files.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(11.0))
                    .text_color(tokens.fg_muted)
                    .child("No changed files"),
            );
        }
        for (idx, file) in self
            .git_graph_files
            .iter()
            .take(GIT_GRAPH_MAX_FILES)
            .enumerate()
        {
            let selected = self.git_graph_selected_file.as_deref() == Some(file.path.as_str());
            let code = file.status.chars().next().unwrap_or('M');
            let path = file.path.clone();
            files = files.child(
                div()
                    .id(("git-graph-file", idx))
                    .h(px(22.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .cursor(CursorStyle::PointingHand)
                    .bg(if selected {
                        tokens.selected_bg
                    } else {
                        tokens.chrome_bg
                    })
                    .hover(|s| s.bg(tokens.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            this.select_git_graph_file(path.clone(), cx)
                        }),
                    )
                    .child(
                        div()
                            .w(px(12.0))
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(status_color(code, &tokens))
                            .child(code.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(12.0))
                            .child(file.path.clone()),
                    ),
            );
        }
        if self.git_graph_files.len() > GIT_GRAPH_MAX_FILES {
            files = files.child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .text_size(px(11.0))
                    .text_color(tokens.fg_muted)
                    .child(format!(
                        "… and {} more files",
                        self.git_graph_files.len() - GIT_GRAPH_MAX_FILES
                    )),
            );
        }

        let files_col = div()
            .w(px(260.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .min_h_0()
            .border_r_1()
            .border_color(tokens.border_subtle)
            .bg(tokens.chrome_bg)
            .child(
                div()
                    .h(px(22.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .text_size(px(10.0))
                    .text_color(tokens.fg_muted)
                    .child(format!("CHANGED FILES ({})", self.git_graph_files.len())),
            )
            .child(files);

        let mut diff_body = div()
            .id("git-graph-diff")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .font_family(crate::editor::EditorView::mono_font_family())
            .text_size(px(12.0))
            .text_color(tokens.fg_primary);
        if self.git_graph_detail_loading {
            diff_body = diff_body.child(
                div()
                    .p(px(8.0))
                    .text_color(tokens.fg_muted)
                    .child("Loading diff…"),
            );
        } else if self.git_graph_selected_file.is_none() {
            diff_body = diff_body.child(
                div()
                    .p(px(8.0))
                    .text_color(tokens.fg_muted)
                    .child("Select a changed file to view its diff."),
            );
        } else if self.git_graph_diff_rows.is_empty() {
            diff_body = diff_body.child(
                div()
                    .p(px(8.0))
                    .text_color(tokens.fg_muted)
                    .child("No textual changes to show."),
            );
        } else {
            diff_body = append_diff_rows(diff_body, &self.git_graph_diff_rows, &tokens);
        }

        let diff_title = match self.git_graph_selected_file.as_deref() {
            Some(path) => format!("{path}  ·  parent → {}", commit.short_hash),
            None => format!("parent → {}", commit.short_hash),
        };
        let diff_col = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(22.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .bg(tokens.chrome_bg)
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .text_size(px(11.0))
                    .text_color(tokens.fg_primary)
                    .child(diff_title),
            )
            .child(diff_body);

        div()
            .h(px(GIT_GRAPH_DETAIL_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(tokens.editor_bg)
            .border_t_1()
            .border_color(tokens.border_subtle)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(files_col)
                    .child(diff_col),
            )
    }

    pub(super) fn render_right_sidebar(&self, cx: &Context<Self>) -> Div {
        let tokens = self.ui_tokens();
        let metrics = self.ui_metrics();
        let lang = self.ui_lang();
        let base = div()
            .h_full()
            .flex()
            .flex_col()
            .bg(tokens.chrome_bg)
            .text_color(tokens.fg_secondary)
            .overflow_hidden();
        let base = if self.right_maximized {
            base.flex_1().min_w_0()
        } else {
            base.w(px(self.right_width)).flex_shrink_0()
        };
        let mut panel = base.child(
                div()
                    .h(px(metrics.header_height))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(tokens.fg_muted)
                    .child(lang.t("SOURCE CONTROL", "CONTROL DE VERSIONES"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .children((!self.ignored_git_repos.is_empty()).then(|| {
                                let hidden_count = self.ignored_git_repos.len();
                                div()
                                    .id("git-restore-ignored")
                                    .px(px(5.0))
                                    .py(px(2.0))
                                    .cursor(CursorStyle::PointingHand)
                                    .text_size(px(10.0))
                                    .text_color(tokens.accent)
                                    .hover(|s| s.bg(tokens.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _e, _w, cx| {
                                            cx.stop_propagation();
                                            this.restore_all_git_repos(cx);
                                        }),
                                    )
                                    .child(format!(
                                        "{} ({hidden_count})",
                                        lang.t("Reopen", "Reabrir")
                                    ))
                            }))
                            .child(
                                div()
                                    .id("git-graph-toggle")
                                    .px(px(5.0))
                                    .py(px(2.0))
                                    .cursor(CursorStyle::PointingHand)
                                    .text_size(px(10.0))
                                    .text_color(if self.git_graph_open {
                                        tokens.accent
                                    } else {
                                        tokens.fg_secondary
                                    })
                                    .hover(|s| s.bg(tokens.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _e, w, cx| this.toggle_git_graph(w, cx)),
                                    )
                                    .child(lang.t("Graph", "Grafo")),
                            )
                            .child(
                                self.git_icon_button(
                                    "git-refresh",
                                    icons::REFRESH,
                                    tokens.fg_secondary,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _e, _w, cx| {
                                        this.rediscover_and_refresh_git(cx);
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                div()
                                    .id("git-maximize")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor(CursorStyle::PointingHand)
                                    .text_size(px(12.0))
                                    .text_color(if self.right_maximized {
                                        tokens.fg_primary
                                    } else {
                                        tokens.fg_secondary
                                    })
                                    .hover(|s| s.bg(tokens.hover_bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _e, _w, cx| {
                                            this.right_maximized = !this.right_maximized;
                                            if this.right_maximized {
                                                this.left_maximized = false;
                                            }
                                            cx.notify();
                                        }),
                                    )
                                    .child(icons::icon(
                                        if self.right_maximized {
                                            icons::SCREEN_NORMAL
                                        } else {
                                            icons::SCREEN_FULL
                                        },
                                        12.0,
                                    )),
                            ),
                    ),
            );

        if self.git_repos.is_empty() {
            if self.git_loading {
                return panel.child(
                    div()
                        .px(px(14.0))
                        .py(px(8.0))
                        .text_size(px(12.0))
                        .text_color(tokens.fg_muted)
                        .child("Scanning repositories..."),
                );
            }
            if let Some(closed_section) = self.render_closed_git_repos_section(cx) {
                return panel
                    .child(
                        div()
                            .mx(px(14.0))
                            .mt(px(16.0))
                            .mb(px(8.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                icons::icon(icons::SOURCE_CONTROL, 24.0)
                                    .text_color(tokens.fg_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .text_color(tokens.fg_primary)
                                    .child("Closed Git Repositories"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(tokens.fg_muted)
                                    .child(
                                        "You stopped tracking these repositories. Click any repository below to reopen it.",
                                    ),
                            ),
                    )
                    .child(closed_section);
            }
            let empty_state = div()
                .mx(px(14.0))
                .mt(px(16.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(icons::icon(icons::SOURCE_CONTROL, 28.0).text_color(tokens.fg_muted))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(tokens.fg_primary)
                        .child("Not a Git repository"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(tokens.fg_muted)
                        .child("This folder is not tracked by Git yet. Initialize one to see its changes here."),
                )
                .child(
                    div()
                        .id("git-init")
                        .mt(px(6.0))
                        .w_full()
                        .h(px(28.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(metrics.control_radius))
                        .cursor(CursorStyle::PointingHand)
                        .bg(tokens.accent)
                        .border_1()
                        .border_color(tokens.accent)
                        .text_color(tokens.accent_fg)
                        .text_size(px(12.0))
                        .hover(|s| s.border_color(tokens.accent_fg))
                        .child("Initialize Repository")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, _w, cx| this.git_init(cx)),
                        ),
                );
            return panel
                .child(empty_state)
                .children(self.git_init_feedback.as_ref().map(|(msg, is_err)| {
                    div()
                        .px(px(14.0))
                        .py(px(6.0))
                        .text_size(px(11.0))
                        .text_color(if *is_err {
                            tokens.danger
                        } else {
                            tokens.success
                        })
                        .child(msg.clone())
                }));
        }

        if let Some(closed_section) = self.render_closed_git_repos_section(cx) {
            panel = panel.child(closed_section);
        }

        let mut list = div()
            .id("git-list")
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .overflow_y_scroll();

        for (repo_idx, repo_state) in self.git_repos.iter().enumerate() {
            let status = &repo_state.status;
            let total_changes = status.staged.len() + status.unstaged.len();
            let sync = match (status.ahead, status.behind) {
                (0, 0) => String::new(),
                (a, b) => format!(" ↑{a} ↓{b}"),
            };
            let chevron = if repo_state.expanded {
                icons::CHEVRON_DOWN
            } else {
                icons::CHEVRON_RIGHT
            };

            let mut header = div()
                .id(("git-repo-header", repo_idx))
                .h(px(28.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .flex_shrink_0()
                .cursor(CursorStyle::PointingHand)
                .bg(tokens.chrome_bg)
                .border_t_1()
                .border_color(tokens.border_subtle)
                .hover(|s| s.bg(tokens.hover_bg))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, _w, cx| {
                        cx.stop_propagation();
                        this.active_git_repo = repo_idx;
                        this.active_menu = None;
                        this.git_repo_context_menu = Some((repo_idx, e.position));
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        if let Some(r) = this.git_repos.get_mut(repo_idx) {
                            r.expanded = !r.expanded;
                        }
                        this.active_git_repo = repo_idx;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(tokens.fg_muted)
                                .child(icons::icon(chevron, 12.0)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .text_color(tokens.fg_primary)
                                .child(repo_state.display_name.clone()),
                        )
                        .child(
                            div()
                                .id(("git-repo-graph", repo_idx))
                                .flex_shrink_0()
                                .px(px(4.0))
                                .py(px(1.0))
                                .cursor(CursorStyle::PointingHand)
                                .text_size(px(10.0))
                                .text_color(tokens.fg_muted)
                                .hover(|s| {
                                    s.bg(tokens.hover_bg)
                                        .text_color(tokens.fg_primary)
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _e, w, cx| {
                                        cx.stop_propagation();
                                        this.open_git_graph_for_repo(repo_idx, w, cx);
                                    }),
                                )
                                .child("Graph"),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(tokens.fg_muted)
                                .child(if repo_state.loading {
                                    div().child("loading...")
                                } else {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(icons::icon(icons::GIT_BRANCH, 11.0))
                                        .child(format!("{}{sync}", status.branch))
                                }),
                        ),
                );

            let mut right_bar = div().flex().items_center().gap(px(4.0)).flex_shrink_0();
            if total_changes > 0 {
                right_bar = right_bar.child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .bg(tokens.selected_bg)
                        .text_size(px(10.0))
                        .text_color(tokens.selected_fg)
                        .child(total_changes.to_string()),
                );
            }
            right_bar = right_bar.child(
                self.git_icon_button(
                    ("git-repo-refresh", repo_idx),
                    icons::REFRESH,
                    tokens.fg_secondary,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _e, _w, cx| {
                        cx.stop_propagation();
                        if let Some(r) = this.git_repos.get_mut(repo_idx) {
                            r.feedback = None;
                        }
                        this.refresh_git_repo(repo_idx, cx);
                        cx.notify();
                    }),
                ),
            );
            header = header.child(right_bar);
            list = list.child(header);

            if !repo_state.expanded {
                continue;
            }

            // Commit box for this repo
            let commit_focused =
                self.input_focus == InputFocus::GitCommit && self.active_git_repo == repo_idx;
            let commit_content = repo_state.commit_msg.render_multiline(
                commit_focused,
                "Message (Ctrl+Enter to commit)",
                &tokens,
            );
            list = list.child(
                div()
                    .id(("git-commit-input", repo_idx))
                    .rounded(px(metrics.control_radius))
                    .mx(px(10.0))
                    .mt(px(6.0))
                    .mb(px(6.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .min_h(px(34.0))
                    .flex_shrink_0()
                    .bg(tokens.input_bg)
                    .border_1()
                    .border_color(if commit_focused {
                        tokens.accent
                    } else {
                        tokens.border_subtle
                    })
                    .text_size(px(12.0))
                    .text_color(tokens.fg_primary)
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| {
                            this.active_git_repo = repo_idx;
                            this.input_focus = InputFocus::GitCommit;
                            w.focus(&this.focus_handle, cx);
                            cx.notify();
                        }),
                    )
                    .child(commit_content),
            );

            let (commit_label, can_commit) = if !status.staged.is_empty() {
                (format!("Commit ({})", status.staged.len()), true)
            } else if !status.unstaged.is_empty() {
                ("Commit All".to_string(), true)
            } else {
                ("Nothing to commit".to_string(), false)
            };
            let can_commit = can_commit && !repo_state.commit_msg.text().trim().is_empty();
            list = list.child(
                div()
                    .id(("git-commit-btn", repo_idx))
                    .mx(px(10.0))
                    .mb(px(8.0))
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .rounded(px(metrics.control_radius))
                    .cursor(if can_commit {
                        CursorStyle::PointingHand
                    } else {
                        CursorStyle::OperationNotAllowed
                    })
                    .bg(if can_commit {
                        tokens.accent
                    } else {
                        tokens.surface_elevated
                    })
                    .border_1()
                    .border_color(if can_commit {
                        tokens.accent
                    } else {
                        tokens.border_strong
                    })
                    .text_color(if can_commit {
                        tokens.accent_fg
                    } else {
                        tokens.fg_secondary
                    })
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_size(px(12.0))
                    .hover(move |s| {
                        if can_commit {
                            s.border_color(tokens.accent_fg)
                        } else {
                            s
                        }
                    })
                    .children(can_commit.then(|| icons::icon(icons::CHECK, 12.0)))
                    .child(commit_label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| this.commit_git_repo(repo_idx, cx)),
                    ),
            );

            if let Some((msg, is_err)) = &repo_state.feedback {
                list = list.child(
                    div()
                        .mx(px(10.0))
                        .mb(px(6.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .flex_shrink_0()
                        .border_l_2()
                        .border_color(if *is_err {
                            tokens.danger
                        } else {
                            tokens.success
                        })
                        .text_size(px(11.0))
                        .text_color(if *is_err {
                            tokens.danger
                        } else {
                            tokens.success
                        })
                        .child(msg.clone()),
                );
            }

            if status.is_clean() {
                list = list.child(
                    div()
                        .px(px(14.0))
                        .py(px(8.0))
                        .text_size(px(12.0))
                        .text_color(tokens.fg_muted)
                        .child("No changes. Working tree clean."),
                );
            }

            const MAX_RENDERED_GIT_ENTRIES: usize = 200;

            if !status.staged.is_empty() {
                let unstage_all = self
                    .git_icon_button(
                        ("git-unstage-all", repo_idx),
                        icons::REMOVE,
                        tokens.fg_secondary,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            this.git_unstage_all_repo(repo_idx, cx);
                        }),
                    );
                list = list.child(self.git_section_header(
                    format!("STAGED CHANGES ({})", status.staged.len()),
                    vec![unstage_all],
                ));
                for (idx, entry) in status
                    .staged
                    .iter()
                    .take(MAX_RENDERED_GIT_ENTRIES)
                    .enumerate()
                {
                    list = list.child(self.git_row(cx, repo_idx, idx, entry, true));
                }
                if status.staged.len() > MAX_RENDERED_GIT_ENTRIES {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(4.0))
                            .text_size(px(11.0))
                            .text_color(tokens.fg_muted)
                            .child(format!(
                                "… and {} more staged files",
                                status.staged.len() - MAX_RENDERED_GIT_ENTRIES
                            )),
                    );
                }
            }

            if !status.unstaged.is_empty() {
                let stage_all = self
                    .git_icon_button(
                        ("git-stage-all", repo_idx),
                        icons::ADD,
                        tokens.success,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, _w, cx| {
                            this.git_stage_all_repo(repo_idx, cx);
                        }),
                    );
                list = list.child(self.git_section_header(
                    format!("CHANGES ({})", status.unstaged.len()),
                    vec![stage_all],
                ));
                for (idx, entry) in status
                    .unstaged
                    .iter()
                    .take(MAX_RENDERED_GIT_ENTRIES)
                    .enumerate()
                {
                    list = list.child(self.git_row(cx, repo_idx, idx, entry, false));
                }
                if status.unstaged.len() > MAX_RENDERED_GIT_ENTRIES {
                    list = list.child(
                        div()
                            .px(px(12.0))
                            .py(px(4.0))
                            .text_size(px(11.0))
                            .text_color(tokens.fg_muted)
                            .child(format!(
                                "… and {} more changed files",
                                status.unstaged.len() - MAX_RENDERED_GIT_ENTRIES
                            )),
                    );
                }
            }
        }

        panel = panel.child(list);
        panel
    }

    pub(super) fn restore_git_repo(&mut self, root: &std::path::Path, cx: &mut Context<Self>) {
        if !self.ignored_git_repos.remove(root) {
            return;
        }
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.to_string_lossy().into_owned());
        self.save_session(cx);
        self.rediscover_and_refresh_git(cx);
        self.notice = Some(format!("Reopened repository: {name}"));
        cx.notify();
    }

    pub(super) fn restore_all_git_repos(&mut self, cx: &mut Context<Self>) {
        if self.ignored_git_repos.is_empty() {
            return;
        }
        self.ignored_git_repos.clear();
        self.save_session(cx);
        self.rediscover_and_refresh_git(cx);
        self.notice = Some("Reopened all closed Git repositories".to_string());
        cx.notify();
    }

    fn render_closed_git_repos_section(&self, cx: &Context<Self>) -> Option<Div> {
        if self.ignored_git_repos.is_empty() {
            return None;
        }
        let tokens = self.ui_tokens();
        let lang = self.ui_lang();
        let mut repos: Vec<PathBuf> = self.ignored_git_repos.iter().cloned().collect();
        repos.sort_by(|a, b| {
            let an = a
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let bn = b
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            an.cmp(&bn).then_with(|| a.cmp(b))
        });

        let expanded = self.closed_git_repos_expanded;
        let chevron = if expanded {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_RIGHT
        };

        let mut section = div()
            .w_full()
            .flex_shrink_0()
            .bg(tokens.input_bg)
            .border_t_1()
            .border_b_1()
            .border_color(tokens.border_subtle)
            .py(px(4.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .id("git-closed-repos-header")
                    .px(px(10.0))
                    .py(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|s| s.bg(tokens.hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _e, _w, cx| {
                            this.closed_git_repos_expanded = !this.closed_git_repos_expanded;
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                icons::icon(chevron, 12.0)
                                    .flex_shrink_0()
                                    .text_color(tokens.fg_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(tokens.fg_muted)
                                    .child(format!(
                                        "{} ({})",
                                        lang.t("CLOSED REPOSITORIES", "REPOSITORIOS CERRADOS"),
                                        repos.len()
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .id("git-reopen-all")
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(3.0))
                            .cursor(CursorStyle::PointingHand)
                            .text_size(px(10.5))
                            .text_color(tokens.accent)
                            .hover(|s| s.bg(tokens.hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _e, _w, cx| {
                                    cx.stop_propagation();
                                    this.restore_all_git_repos(cx);
                                }),
                            )
                            .child(lang.t("Reopen All", "Reabrir todos")),
                    ),
            );

        if expanded {
            let mut rows = div()
                .id("git-closed-repos-list")
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .overflow_y_scroll();
            if !self.git_repos.is_empty() {
                rows = rows.max_h(px(200.0));
            }
            for (idx, repo_path) in repos.into_iter().enumerate() {
                let name = repo_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| repo_path.to_string_lossy().into_owned());
                let path_for_click = repo_path.clone();
                rows = rows.child(
                    div()
                        .id(("git-reopen-repo", idx))
                        .h(px(26.0))
                        .flex_shrink_0()
                        .px(px(10.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|s| s.bg(tokens.hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, _w, cx| {
                                cx.stop_propagation();
                                this.restore_git_repo(&path_for_click, cx);
                            }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    icons::icon(icons::SOURCE_CONTROL, 12.0)
                                        .text_color(tokens.fg_muted),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_size(px(12.0))
                                        .text_color(tokens.fg_secondary)
                                        .child(name),
                                ),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(3.0))
                                .bg(tokens.surface_elevated)
                                .border_1()
                                .border_color(tokens.border_subtle)
                                .text_size(px(10.5))
                                .text_color(tokens.accent)
                                .flex_shrink_0()
                                .child(lang.t("+ Reopen", "+ Reabrir")),
                        ),
                );
            }
            section = section.child(rows);
        }

        Some(section)
    }

    pub(super) fn stop_tracking_git_repo(&mut self, repo_idx: usize, cx: &mut Context<Self>) {
        if repo_idx >= self.git_repos.len() {
            return;
        }
        let removed = self.git_repos.remove(repo_idx);
        let root = removed.repo.root().to_path_buf();
        self.ignored_git_repos.insert(root.clone());
        if self.git_diff.as_ref().is_some_and(|d| d.repo_root == root) {
            self.git_diff = None;
            self.diff_open = false;
        }
        if self.git_graph_repo_root.as_deref() == Some(root.as_path()) {
            self.close_git_graph();
        }
        if self.active_git_repo >= self.git_repos.len() {
            self.active_git_repo = 0;
        }
        self.save_session(cx);
        self.notice = Some(format!(
            "Stopped tracking repository: {}",
            removed.display_name
        ));
        cx.notify();
    }

    pub(super) fn render_git_repo_context_menu(
        &self,
        repo_idx: usize,
        pos: Point<Pixels>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let tokens = self.ui_tokens();
        let menu_w = 220.0_f32;
        let left = (f32::from(pos.x) - menu_w + 16.0).max(8.0);
        let top = f32::from(pos.y).max(36.0);

        let item = |id: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .h(px(26.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .cursor(CursorStyle::PointingHand)
                .text_size(px(12.0))
                .text_color(if danger {
                    tokens.danger
                } else {
                    tokens.fg_secondary
                })
                .hover(|s| s.bg(tokens.hover_bg))
                .child(label)
        };

        let sep = || {
            div()
                .h(px(1.0))
                .w_full()
                .my(px(4.0))
                .bg(tokens.border_subtle)
        };

        let repo_name = self
            .git_repos
            .get(repo_idx)
            .map(|r| r.display_name.clone())
            .unwrap_or_else(|| "Repository".to_string());

        div()
            .id("git-ctx-backdrop")
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| {
                    this.git_repo_context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _e, _w, cx| {
                    this.git_repo_context_menu = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("git-ctx-menu")
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(menu_w))
                    .py(px(4.0))
                    .flex()
                    .flex_col()
                    .bg(tokens.surface_elevated)
                    .border_1()
                    .border_color(tokens.border_strong)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .px(px(12.0))
                            .py(px(4.0))
                            .text_size(px(11.0))
                            .text_color(tokens.fg_muted)
                            .child(repo_name),
                    )
                    .child(sep())
                    .child(
                        item("git-ctx-refresh", "Refresh Status", false).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, _w, cx| {
                                cx.stop_propagation();
                                this.git_repo_context_menu = None;
                                this.refresh_git_repo(repo_idx, cx);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        item("git-ctx-checkout", "Checkout Branch...", false).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, w, cx| {
                                cx.stop_propagation();
                                this.git_repo_context_menu = None;
                                this.active_git_repo = repo_idx;
                                this.execute_command("git.checkout", w, cx);
                            }),
                        ),
                    )
                    .child(
                        item("git-ctx-create-branch", "Create Branch...", false).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, w, cx| {
                                cx.stop_propagation();
                                this.git_repo_context_menu = None;
                                this.active_git_repo = repo_idx;
                                this.execute_command("git.createBranch", w, cx);
                            }),
                        ),
                    )
                    .child(sep())
                    .child(item("git-ctx-fetch", "Fetch", false).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| {
                            cx.stop_propagation();
                            this.git_repo_context_menu = None;
                            this.active_git_repo = repo_idx;
                            this.execute_command("git.fetch", w, cx);
                        }),
                    ))
                    .child(item("git-ctx-pull", "Pull", false).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| {
                            cx.stop_propagation();
                            this.git_repo_context_menu = None;
                            this.active_git_repo = repo_idx;
                            this.execute_command("git.pull", w, cx);
                        }),
                    ))
                    .child(item("git-ctx-push", "Push", false).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| {
                            cx.stop_propagation();
                            this.git_repo_context_menu = None;
                            this.active_git_repo = repo_idx;
                            this.execute_command("git.push", w, cx);
                        }),
                    ))
                    .child(sep())
                    .child(item("git-ctx-stash", "Stash Changes", false).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| {
                            cx.stop_propagation();
                            this.git_repo_context_menu = None;
                            this.active_git_repo = repo_idx;
                            this.execute_command("git.stash", w, cx);
                        }),
                    ))
                    .child(item("git-ctx-stash-pop", "Pop Stash", false).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _e, w, cx| {
                            cx.stop_propagation();
                            this.git_repo_context_menu = None;
                            this.active_git_repo = repo_idx;
                            this.execute_command("git.stashPop", w, cx);
                        }),
                    ))
                    .child(sep())
                    .child(
                        item("git-ctx-stage-all", "Stage All Changes", false).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, _w, cx| {
                                cx.stop_propagation();
                                this.git_repo_context_menu = None;
                                this.git_stage_all_repo(repo_idx, cx);
                            }),
                        ),
                    )
                    .child(
                        item("git-ctx-unstage-all", "Unstage All Changes", false).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, _w, cx| {
                                cx.stop_propagation();
                                this.git_repo_context_menu = None;
                                this.git_unstage_all_repo(repo_idx, cx);
                            }),
                        ),
                    )
                    .child(sep())
                    .child(
                        item("git-ctx-stop-track", "Stop Tracking Repository", true).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _e, _w, cx| {
                                cx.stop_propagation();
                                this.git_repo_context_menu = None;
                                this.stop_tracking_git_repo(repo_idx, cx);
                            }),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod git_graph_tests {
    use super::{git_graph_lane_count, git_ref_kind, GitRefKind, GIT_GRAPH_MAX_LANES};
    use git::GitGraphCommit;

    fn commit_with_prefix(prefix: &str) -> GitGraphCommit {
        GitGraphCommit {
            hash: "a".repeat(40),
            short_hash: "aaaaaaa".to_string(),
            parents: Vec::new(),
            author: "tester".to_string(),
            relative_date: "now".to_string(),
            subject: "subject".to_string(),
            refs: Vec::new(),
            lane: 0,
            graph_prefix: prefix.to_string(),
            color_idx: 0,
        }
    }

    #[test]
    fn lane_count_follows_widest_prefix() {
        assert_eq!(git_graph_lane_count(&[]), 1);
        let commits = [commit_with_prefix("* "), commit_with_prefix("| * | ")];
        assert_eq!(git_graph_lane_count(&commits), 3);
    }

    #[test]
    fn lane_count_is_clamped_to_gutter_width() {
        let wide = "* ".repeat(GIT_GRAPH_MAX_LANES + 5);
        assert_eq!(
            git_graph_lane_count(&[commit_with_prefix(&wide)]),
            GIT_GRAPH_MAX_LANES
        );
    }

    #[test]
    fn ref_badges_are_colored_by_kind() {
        assert_eq!(git_ref_kind("HEAD -> main"), GitRefKind::Head);
        assert_eq!(git_ref_kind("tag: v1.0"), GitRefKind::Tag);
        assert_eq!(git_ref_kind("origin/main"), GitRefKind::Remote);
        assert_eq!(git_ref_kind("upstream/main"), GitRefKind::Remote);
        assert_eq!(git_ref_kind("feature/graph"), GitRefKind::Branch);
    }
}

#[cfg(test)]
mod tests {
    use super::CommitInput;

    #[test]
    fn commit_input_arrow_keys_and_inline_editing() {
        let mut input = CommitInput::default();
        input.insert("fix bug");
        assert_eq!(input.display_with_cursor(), "fix bug|");

        input.move_left();
        input.move_left();
        input.move_left();
        assert_eq!(input.display_with_cursor(), "fix |bug");

        input.insert("real ");
        assert_eq!(input.display_with_cursor(), "fix real |bug");

        input.move_right();
        input.backspace();
        assert_eq!(input.display_with_cursor(), "fix real |ug");

        input.delete();
        assert_eq!(input.display_with_cursor(), "fix real |g");

        input.move_home(false);
        assert_eq!(input.display_with_cursor(), "|fix real g");
        input.move_end(false);
        assert_eq!(input.display_with_cursor(), "fix real g|");
    }

    #[test]
    fn commit_input_multiline_up_down_and_utf8() {
        let mut input = CommitInput::default();
        input.insert("título\ncuerpo largo");
        assert_eq!(input.display_with_cursor(), "título\ncuerpo largo|");

        input.move_up();
        assert_eq!(input.display_with_cursor(), "título|\ncuerpo largo");

        input.move_left();
        input.move_left();
        assert_eq!(input.display_with_cursor(), "títu|lo\ncuerpo largo");

        input.move_down();
        assert_eq!(input.display_with_cursor(), "título\ncuer|po largo");

        input.move_word_left();
        assert_eq!(input.display_with_cursor(), "título\n|cuerpo largo");
        input.move_word_right();
        assert_eq!(input.display_with_cursor(), "título\ncuerpo| largo");

        input.clear();
        assert_eq!(input.display_with_cursor(), "|");
    }

    #[test]
    fn commit_input_selection_copy_cut_and_replace() {
        let mut input = CommitInput::default();
        input.insert("feat: título\ncuerpo");

        input.select_all();
        assert_eq!(input.selected_text(), Some("feat: título\ncuerpo"));

        input.insert("fix: nuevo");
        assert_eq!(input.text(), "fix: nuevo");
        assert_eq!(input.selected_text(), None);

        input.move_word_left_ext(true);
        assert_eq!(input.selected_text(), Some("nuevo"));

        assert!(input.delete_selection());
        assert_eq!(input.text(), "fix: ");
        assert_eq!(input.selected_text(), None);

        input.move_left_ext(true);
        input.move_left_ext(true);
        assert_eq!(input.selected_text(), Some(": "));
        input.backspace();
        assert_eq!(input.text(), "fix");
    }

    #[test]
    fn diff_is_editable_only_for_live_working_tree_files() {
        use super::diff_is_editable;

        assert!(diff_is_editable(false, false, 'M'));
        assert!(diff_is_editable(false, false, 'U'));
        assert!(diff_is_editable(false, false, 'A'));
        assert!(!diff_is_editable(false, false, 'D'));
        assert!(!diff_is_editable(true, false, 'M'));
        assert!(!diff_is_editable(false, true, 'M'));
    }

    #[test]
    fn diff_line_highlights_maps_removed_added_and_modified_lines() {
        use super::{diff_line_highlights, DiffLineKind};

        let diff = "@@ -1,3 +1,4 @@\n ctx\n-old_line\n+new_line\n+extra_line\n end\n";
        let (left, right) = diff_line_highlights(diff);
        assert_eq!(left.get(&1), Some(&DiffLineKind::Removed));
        assert_eq!(left.get(&0), None);
        assert_eq!(right.get(&1), Some(&DiffLineKind::Added));
        assert_eq!(right.get(&2), Some(&DiffLineKind::Added));
        assert_eq!(right.get(&0), None);
    }
}
