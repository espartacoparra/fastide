use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use git::{
    gutter_hunks_from_baseline, gutter_markers_from_baseline, BlameLine, GutterBaseline,
    GutterHunk, GutterMark, MAX_LIVE_DIFF_BYTES,
};
use gpui::{
    actions, div, px, rgb, size, Bounds, ClipboardItem, Context, CursorStyle, EntityInputHandler,
    FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render,
    ScrollDelta, ScrollEvent, StatefulInteractiveElement, Styled, UTF16Selection, Window,
};
use lsp_client::Diagnostic;
use syntax::Language;
use text_core::{Buffer, Motion, Selection, SelectionSet};

use crate::editor_element::{
    EditorElement, EditorLayout, HORIZONTAL_SCROLLBAR_HEIGHT_PX, LINE_HEIGHT_PX,
    MIN_HORIZONTAL_THUMB_WIDTH_PX, TOP_PADDING_PX,
};
use crate::theme::hsla;
use theme::Theme;

mod completions;
mod find;
pub(crate) mod font;

actions!(
    editor,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Enter,
        Tab,
        Outdent,
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        LineStart,
        LineEnd,
        SelectLineStart,
        SelectLineEnd,
        DocStart,
        DocEnd,
        SelectDocStart,
        SelectDocEnd,
        PageUp,
        PageDown,
        SelectAll,
        Undo,
        Redo,
        Copy,
        Cut,
        Paste,
        Save,
    ]
);

pub const KEY_CONTEXT: &str = "Editor";

fn editor_keybindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("backspace", Backspace, Some(KEY_CONTEXT)),
        KeyBinding::new("delete", Delete, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-delete", DeleteWordRight, Some(KEY_CONTEXT)),
        KeyBinding::new("enter", Enter, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", Tab, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", Outdent, Some(KEY_CONTEXT)),
        KeyBinding::new("left", MoveLeft, Some(KEY_CONTEXT)),
        KeyBinding::new("right", MoveRight, Some(KEY_CONTEXT)),
        KeyBinding::new("up", MoveUp, Some(KEY_CONTEXT)),
        KeyBinding::new("down", MoveDown, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-left", SelectLeft, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-right", SelectRight, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-up", SelectUp, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-down", SelectDown, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-left", WordLeft, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-right", WordRight, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, Some(KEY_CONTEXT)),
        KeyBinding::new("home", LineStart, Some(KEY_CONTEXT)),
        KeyBinding::new("end", LineEnd, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-home", SelectLineStart, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-end", SelectLineEnd, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-home", DocStart, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-end", DocEnd, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-home", SelectDocStart, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-end", SelectDocEnd, Some(KEY_CONTEXT)),
        KeyBinding::new("pageup", PageUp, Some(KEY_CONTEXT)),
        KeyBinding::new("pagedown", PageDown, Some(KEY_CONTEXT)),
    ]
}

/// Registers low-level cursor motion & text-editing keys for `EditorView`.
/// Command-level shortcuts (save, undo, copy, chords, overrides) are resolved
/// by `crates/keymap` in `Workbench`.
pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys(editor_keybindings());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorEvent {
    Saved,
}

/// Per-line diff background highlight kind used when `EditorView` renders a diff pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Added,
    Removed,
}

impl gpui::EventEmitter<EditorEvent> for EditorView {}

pub struct EditorView {
    pub(crate) buffer: Buffer,
    pub(crate) selections: SelectionSet,
    pub(crate) file_path: Option<PathBuf>,
    pub(crate) language: Language,
    pub(crate) read_only: bool,
    pub(crate) diff_line_kinds: HashMap<usize, DiffLineKind>,
    pub(crate) git_markers: HashMap<usize, GutterMark>,
    pub(crate) git_hunks: Vec<GutterHunk>,
    pub(crate) git_baseline: Option<GutterBaseline>,
    pub(crate) blame_lines: HashMap<usize, BlameLine>,
    git_markers_revision: u64,
    git_peek_hunk: Option<usize>,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) find_matches: Vec<Range<usize>>,
    pub(crate) find_index: usize,
    pub(crate) find_case_sensitive: bool,
    pub(crate) find_whole_word: bool,
    pub(crate) find_regex: bool,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) scroll_y: Pixels,
    pub(crate) scroll_target_y: Pixels,
    pub(crate) scroll_animating: bool,
    scroll_rev: u64,
    pub(crate) scroll_x: Pixels,
    pub(crate) marked_range: Option<Range<usize>>,
    pub(crate) last_layout: Option<EditorLayout>,
    pub(crate) font_scale: f32,
    pub(crate) font_family: Option<String>,
    pub(crate) word_wrap: bool,
    pub(crate) tab_size: usize,
    pub(crate) insert_spaces: bool,
    pub(crate) trim_trailing_whitespace_on_save: bool,
    pub(crate) edit_version: u64,
    /// Offset added to the buffer revision so `edit_version()` stays monotonic across
    /// `reload_from_disk_if_clean`, which swaps in a freshly opened buffer.
    revision_base: u64,
    pub(crate) theme: Theme,
    pub(crate) error_lens_enabled: bool,
    inline_completions: Vec<lsp_client::CompletionItem>,
    inline_selected: usize,
    hover_text: Option<String>,
    is_selecting: bool,
    /// Pixel offset from the left edge of the horizontal scrollbar thumb while dragging it.
    h_scroll_drag: Option<f32>,
    /// Pixel offset from the top edge of the vertical scrollbar/minimap thumb while dragging it.
    v_scroll_drag: Option<f32>,
    status_message: Option<String>,
}

impl EditorView {
    pub fn new(file_path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (buffer, status_message) = match &file_path {
            Some(path) if path.exists() => match Buffer::from_file(path) {
                Ok(buf) => (buf, None),
                Err(err) => (Buffer::new(), Some(format!("Open failed: {err}"))),
            },
            Some(_) => (Buffer::new(), Some("New file".to_string())),
            None => (Buffer::new(), None),
        };
        let language = Language::from_path(file_path.as_deref());

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        Self {
            buffer,
            selections: SelectionSet::new(),
            file_path,
            language,
            read_only: false,
            diff_line_kinds: HashMap::new(),
            git_markers: HashMap::new(),
            git_hunks: Vec::new(),
            git_baseline: None,
            blame_lines: HashMap::new(),
            git_markers_revision: 0,
            git_peek_hunk: None,
            diagnostics: Vec::new(),
            find_matches: Vec::new(),
            find_index: 0,
            find_case_sensitive: false,
            find_whole_word: false,
            find_regex: false,
            focus_handle,
            scroll_y: px(0.0),
            scroll_target_y: px(0.0),
            scroll_animating: false,
            scroll_rev: 0,
            scroll_x: px(0.0),
            marked_range: None,
            last_layout: None,
            font_scale: 1.0,
            font_family: None,
            word_wrap: true,
            tab_size: 4,
            insert_spaces: true,
            trim_trailing_whitespace_on_save: false,
            edit_version: 0,
            revision_base: 0,
            theme: Theme::dark_plus(),
            error_lens_enabled: true,
            inline_completions: Vec::new(),
            inline_selected: 0,
            hover_text: None,
            is_selecting: false,
            h_scroll_drag: None,
            v_scroll_drag: None,
            status_message,
        }
    }

    /// Creates an `EditorView` from in-memory text (used for diff panes).
    /// Does not steal window focus on construction.
    pub fn new_with_content(
        text: &str,
        file_path: Option<PathBuf>,
        read_only: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let buffer = Buffer::from_text(text);
        let language = Language::from_path(file_path.as_deref());
        let focus_handle = cx.focus_handle();

        Self {
            buffer,
            selections: SelectionSet::new(),
            file_path,
            language,
            read_only,
            diff_line_kinds: HashMap::new(),
            git_markers: HashMap::new(),
            git_hunks: Vec::new(),
            git_baseline: None,
            blame_lines: HashMap::new(),
            git_markers_revision: 0,
            git_peek_hunk: None,
            diagnostics: Vec::new(),
            find_matches: Vec::new(),
            find_index: 0,
            find_case_sensitive: false,
            find_whole_word: false,
            find_regex: false,
            focus_handle,
            scroll_y: px(0.0),
            scroll_target_y: px(0.0),
            scroll_animating: false,
            scroll_rev: 0,
            scroll_x: px(0.0),
            marked_range: None,
            last_layout: None,
            font_scale: 1.0,
            font_family: None,
            word_wrap: false,
            tab_size: 4,
            insert_spaces: true,
            trim_trailing_whitespace_on_save: false,
            edit_version: 0,
            revision_base: 0,
            theme: Theme::dark_plus(),
            error_lens_enabled: false,
            inline_completions: Vec::new(),
            inline_selected: 0,
            hover_text: None,
            is_selecting: false,
            h_scroll_drag: None,
            v_scroll_drag: None,
            status_message: None,
        }
    }

    pub fn scroll_y_px(&self) -> Pixels {
        self.scroll_y
    }

    pub fn scroll_rev(&self) -> u64 {
        self.scroll_rev
    }

    /// Applies an external synchronized scroll offset (e.g. from the paired diff pane)
    /// without bumping `scroll_rev`, preventing clamp-induced feedback loops.
    pub fn sync_scroll_y(&mut self, y: Pixels, cx: &mut Context<Self>) -> Pixels {
        let clamped = if let Some(layout) = &self.last_layout {
            self.clamp_scroll_value(y, layout.bounds.size.height)
        } else {
            y.max(px(0.0))
        };
        if (f32::from(self.scroll_y) - f32::from(clamped)).abs() > 0.5 {
            self.scroll_y = clamped;
            self.scroll_target_y = clamped;
            self.scroll_animating = false;
            cx.notify();
        }
        self.scroll_y
    }

    /// Positions the viewport so 0-based `line` is visible near the top, keeping a few
    /// lines of context above it, and moves the cursor to `line` so keyboard navigation
    /// continues from the diff location instead of jumping back to line 0.
    pub fn scroll_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        const CONTEXT_LINES: usize = 3;
        let line_h = LINE_HEIGHT_PX * self.font_scale;
        let clamped_line = line.min(self.buffer.line_count().saturating_sub(1));
        let target_line = clamped_line.saturating_sub(CONTEXT_LINES);
        let target = px((TOP_PADDING_PX + line_h * target_line as f32).max(0.0));
        let clamped = if let Some(layout) = &self.last_layout {
            self.clamp_scroll_value(target, layout.bounds.size.height)
        } else {
            target
        };
        let offset = self.buffer.offset_at_line_col(clamped_line, 0);
        self.marked_range = None;
        self.selections.set_cursor(offset);
        self.scroll_y = clamped;
        self.scroll_target_y = clamped;
        self.scroll_animating = false;
        cx.notify();
    }

    /// Track and thumb bounds for the horizontal scrollbar, when the widest visible line
    /// exceeds the text viewport.
    fn horizontal_scrollbar_geometry(&self) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let layout = self.last_layout.as_ref()?;
        let bounds = layout.bounds;
        let viewport_width =
            (bounds.size.width - layout.gutter_width - layout.right_strip_width).max(px(0.0));
        let content_width = layout.content_width.max(viewport_width);
        if viewport_width <= px(0.0) || content_width <= viewport_width + px(1.0) {
            return None;
        }
        let track_height = px(HORIZONTAL_SCROLLBAR_HEIGHT_PX);
        if bounds.size.height <= track_height {
            return None;
        }
        let track_x = bounds.origin.x + layout.gutter_width;
        let track_y = bounds.origin.y + bounds.size.height - track_height;
        let thumb_width = (viewport_width * (viewport_width / content_width))
            .max(px(MIN_HORIZONTAL_THUMB_WIDTH_PX))
            .min(viewport_width);
        let max_scroll = (content_width - viewport_width).max(px(1.0));
        let scroll_frac = (self.scroll_x / max_scroll).clamp(0.0, 1.0);
        let thumb_x = track_x + (viewport_width - thumb_width) * scroll_frac;
        Some((
            Bounds::new(
                Point::new(track_x, track_y),
                size(viewport_width, track_height),
            ),
            Bounds::new(
                Point::new(thumb_x, track_y),
                size(thumb_width, track_height),
            ),
        ))
    }

    /// Updates `scroll_x` while dragging the horizontal scrollbar thumb.
    fn drag_horizontal_scrollbar(
        &mut self,
        mouse_x: f32,
        grab_offset: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(layout) = self.last_layout.as_ref() else {
            return;
        };
        let viewport_width =
            (layout.bounds.size.width - layout.gutter_width - layout.right_strip_width).max(px(0.0));
        let content_width = layout.content_width.max(viewport_width);
        if content_width <= viewport_width + px(1.0) {
            return;
        }
        let track_x = layout.bounds.origin.x + layout.gutter_width;
        let thumb_width = (viewport_width * (viewport_width / content_width))
            .max(px(MIN_HORIZONTAL_THUMB_WIDTH_PX))
            .min(viewport_width);
        let travel = (viewport_width - thumb_width).max(px(0.0));
        if travel <= px(0.0) {
            return;
        }
        let desired_left = mouse_x - grab_offset;
        let frac = ((desired_left - f32::from(track_x)) / f32::from(travel)).clamp(0.0, 1.0);
        let max_scroll = content_width - viewport_width;
        self.scroll_x = max_scroll * frac;
        cx.notify();
    }

    /// Returns `(strip_bounds, thumb_bounds)` for the right-hand minimap / vertical scrollbar.
    fn vertical_scrollbar_geometry(&self) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let layout = self.last_layout.as_ref()?;
        let bounds = layout.bounds;
        let strip_w = layout.right_strip_width;
        if strip_w <= px(0.0) || bounds.size.height <= px(0.0) {
            return None;
        }
        let strip_x = bounds.origin.x + bounds.size.width - strip_w;
        let content_height =
            px(TOP_PADDING_PX * 2.0) + layout.line_height * (layout.total_lines as f32);
        let strip = Bounds::new(
            Point::new(strip_x, bounds.origin.y),
            size(strip_w, bounds.size.height),
        );
        if content_height <= bounds.size.height {
            return Some((strip, strip));
        }
        let ratio = f32::from(bounds.size.height) / f32::from(content_height);
        let thumb_height = (bounds.size.height * ratio).max(px(28.0));
        let max_scroll = f32::from(content_height - bounds.size.height).max(1.0);
        let scroll_frac = (f32::from(self.scroll_y) / max_scroll).clamp(0.0, 1.0);
        let travel = f32::from(bounds.size.height - thumb_height).max(0.0);
        let thumb_y = bounds.origin.y + px(travel * scroll_frac);
        let thumb = Bounds::new(Point::new(strip_x, thumb_y), size(strip_w, thumb_height));
        Some((strip, thumb))
    }

    /// Updates `scroll_y` immediately while clicking or dragging the minimap / vertical scrollbar.
    fn drag_vertical_scrollbar(
        &mut self,
        mouse_y: f32,
        grab_offset: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(layout) = self.last_layout.as_ref() else {
            return;
        };
        let bounds = layout.bounds;
        let content_height =
            px(TOP_PADDING_PX * 2.0) + layout.line_height * (layout.total_lines as f32);
        if content_height <= bounds.size.height {
            return;
        }
        let ratio = f32::from(bounds.size.height) / f32::from(content_height);
        let thumb_height = (bounds.size.height * ratio).max(px(28.0));
        let travel = f32::from(bounds.size.height - thumb_height).max(0.0);
        if travel <= 0.0 {
            return;
        }
        let desired_top = mouse_y - grab_offset;
        let frac = ((desired_top - f32::from(bounds.origin.y)) / travel).clamp(0.0, 1.0);
        let max_scroll = f32::from(content_height - bounds.size.height).max(0.0);
        let next_y = px(max_scroll * frac);
        if (f32::from(self.scroll_y) - f32::from(next_y)).abs() > 0.5 {
            self.scroll_rev = self.scroll_rev.wrapping_add(1);
        }
        self.scroll_y = next_y;
        self.scroll_target_y = next_y;
        self.scroll_animating = false;
        cx.notify();
    }

    pub fn buffer_len(&self) -> usize {
        self.buffer.len()
    }

    pub fn buffer_text(&self) -> String {
        self.buffer.text()
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn diagnostic_at_cursor(&self) -> Option<&Diagnostic> {
        let (line, _) = self.cursor_line_col();
        let line0 = line.saturating_sub(1);
        self.diagnostics.iter().find(|d| d.line == line0)
    }

    pub fn set_font_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        self.font_scale = scale.clamp(0.6, 2.2);
        cx.notify();
    }

    pub fn edit_version(&self) -> u64 {
        self.revision_base.wrapping_add(self.buffer.revision())
    }

    /// Number of lines in the buffer.
    pub fn line_count(&self) -> usize {
        self.buffer.line_count()
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Re-reads the backing file from disk when the buffer has no unsaved edits.
    /// Returns `true` when the buffer was replaced. Dirty buffers, buffers without a
    /// file path, and files that can no longer be opened are left untouched.
    pub fn reload_from_disk_if_clean(&mut self, cx: &mut Context<Self>) -> bool {
        if self.buffer.is_dirty() {
            return false;
        }
        let Some(path) = self.file_path.clone() else {
            return false;
        };
        if !path.is_file() {
            return false;
        }
        let Ok(buffer) = Buffer::from_file(&path) else {
            return false;
        };
        // A fresh buffer restarts its revision counter; keep the reported version increasing so
        // remote clients holding an older `base_version` see a conflict instead of a false match.
        self.revision_base = self.edit_version().wrapping_add(1);
        self.buffer = buffer;
        self.selections.clamp(&self.buffer);
        // The buffer revision restarted, so force the live git markers to be recomputed.
        self.git_markers_revision = u64::MAX;
        self.sync_live_git_markers(cx);
        cx.notify();
        true
    }

    /// Replaces the entire buffer text (used by async formatters) while clamping
    /// selections safely and optionally persisting the formatted buffer to disk.
    pub fn replace_document_text(
        &mut self,
        new_text: &str,
        save_to_disk: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.read_only {
            return false;
        }
        let current = self.buffer.text();
        if current == new_text {
            return false;
        }
        let old_len = self.buffer.len();
        if self.buffer.replace(0..old_len, new_text).is_err() {
            return false;
        }
        self.selections.clamp(&self.buffer);
        if save_to_disk {
            if let Some(path) = self.file_path.clone() {
                let _ = self.buffer.save(&path);
            }
        }
        cx.notify();
        true
    }

    /// Whole-word rename across the current buffer (`F2` fallback when no LSP is active).
    pub fn rename_symbol_in_buffer(
        &mut self,
        new_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return 0;
        }
        let (_, old_name) = self.word_prefix_at_cursor();
        let old_name = if old_name.is_empty() {
            let head = self.selections.primary().head;
            self.selections.select_word_at(&self.buffer, head);
            self.selections.selected_text(&self.buffer)
        } else {
            old_name
        };
        if old_name.is_empty() || old_name == new_name {
            return 0;
        }
        let text = self.buffer.text();
        let bytes = text.as_bytes();
        let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
        let mut ranges = Vec::new();
        let mut pos = 0;
        while let Some(rel) = text[pos..].find(&old_name) {
            let start = pos + rel;
            let end = start + old_name.len();
            let left_ok = start == 0 || !is_word(bytes[start - 1]);
            let right_ok = end == bytes.len() || !is_word(bytes[end]);
            if left_ok && right_ok {
                ranges.push(start..end);
            }
            pos = end;
        }
        let count = ranges.len();
        if count > 0 {
            self.marked_range = None;
            self.buffer.begin_group();
            for r in ranges.into_iter().rev() {
                let _ = self.buffer.replace(r, new_name);
            }
            self.buffer.end_group();
            self.selections.clamp(&self.buffer);
            self.edit_version = self.edit_version.wrapping_add(1);
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
        count
    }

    pub fn set_git_baseline(
        &mut self,
        baseline: Option<GutterBaseline>,
        fallback_markers: Option<HashMap<usize, GutterMark>>,
        cx: &mut Context<Self>,
    ) {
        self.git_baseline = baseline;
        self.git_markers_revision = self.buffer.revision();
        if let Some(base) = &self.git_baseline {
            if self.buffer.len() <= MAX_LIVE_DIFF_BYTES {
                let text = self.buffer.text();
                self.git_markers = gutter_markers_from_baseline(base, &text);
                self.git_hunks = gutter_hunks_from_baseline(base, &text);
                if self
                    .git_peek_hunk
                    .is_some_and(|idx| idx >= self.git_hunks.len())
                {
                    self.git_peek_hunk = None;
                }
                cx.notify();
                return;
            }
        }
        self.git_hunks.clear();
        self.git_peek_hunk = None;
        if let Some(markers) = fallback_markers {
            self.git_markers = markers;
        } else {
            self.git_markers.clear();
        }
        cx.notify();
    }

    /// Recomputes live git gutter markers from the in-memory buffer when the
    /// buffer revision has changed since the last computation.
    pub fn sync_live_git_markers(&mut self, cx: &mut Context<Self>) -> bool {
        let rev = self.buffer.revision();
        if self.git_markers_revision == rev {
            return false;
        }
        self.git_markers_revision = rev;
        let Some(base) = &self.git_baseline else {
            return false;
        };
        if self.buffer.len() > MAX_LIVE_DIFF_BYTES {
            return false;
        }
        let text = self.buffer.text();
        let markers = gutter_markers_from_baseline(base, &text);
        let hunks = gutter_hunks_from_baseline(base, &text);
        if self.git_markers != markers || self.git_hunks != hunks {
            self.git_markers = markers;
            self.git_hunks = hunks;
            if self
                .git_peek_hunk
                .is_some_and(|idx| idx >= self.git_hunks.len())
            {
                self.git_peek_hunk = None;
            }
            cx.notify();
            return true;
        }
        false
    }

    /// Reverts a changed/deleted/added Git hunk back to its `HEAD` content.
    fn revert_git_hunk(&mut self, hunk_idx: usize, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(hunk) = self.git_hunks.get(hunk_idx).cloned() else {
            return;
        };
        let total_lines = self.buffer.line_count();
        let start_line = hunk.new_start.min(total_lines);
        let end_line = (hunk.new_start + hunk.new_count).min(total_lines);

        let start_byte = if start_line < total_lines {
            self.buffer.offset_at_line_col(start_line, 0)
        } else {
            self.buffer.len()
        };
        let end_byte = if end_line < total_lines {
            self.buffer.offset_at_line_col(end_line, 0)
        } else {
            self.buffer.len()
        };

        let mut replacement = String::new();
        if !hunk.old_lines.is_empty() {
            let needs_leading_nl = start_byte == self.buffer.len()
                && start_byte > 0
                && !self.buffer.text().ends_with('\n');
            if needs_leading_nl {
                replacement.push('\n');
            }
            replacement.push_str(&hunk.old_lines.join("\n"));
            if end_line < total_lines || self.buffer.text().ends_with('\n') {
                replacement.push('\n');
            }
        }

        self.buffer.break_undo_group();
        if self.buffer.replace(start_byte..end_byte, &replacement).is_err() {
            return;
        }
        self.selections
            .set_cursor((start_byte + replacement.len()).min(self.buffer.len()));
        self.marked_range = None;
        self.git_peek_hunk = None;
        self.edit_version = self.edit_version.wrapping_add(1);
        self.sync_live_git_markers(cx);
        cx.notify();
    }

    pub fn set_diagnostics(&mut self, diags: Vec<Diagnostic>, cx: &mut Context<Self>) {
        self.diagnostics = diags;
        cx.notify();
    }

    pub fn set_blame_lines(&mut self, blame: HashMap<usize, BlameLine>, cx: &mut Context<Self>) {
        self.blame_lines = blame;
        cx.notify();
    }

    /// Drops transient UI/layout caches when this editor tab becomes inactive
    /// so shaped lines, hover popups, and completions release memory promptly.
    pub fn release_inactive_caches(&mut self, clear_find_matches: bool) {
        self.last_layout = None;
        self.hover_text = None;
        self.inline_completions.clear();
        self.inline_completions.shrink_to_fit();
        self.inline_selected = 0;
        if clear_find_matches && !self.find_matches.is_empty() {
            self.find_matches.clear();
            self.find_matches.shrink_to_fit();
            self.find_index = 0;
        }
    }

    /// Immediately releases buffers, git baselines, diagnostics, and layout
    /// caches before this editor entity is dropped (e.g. when switching
    /// workspaces) so heap and mmap pages can be reclaimed without waiting for
    /// deferred entity cleanup.
    pub fn release_all_resources(&mut self) {
        self.buffer = Buffer::new();
        self.selections = SelectionSet::new();
        self.git_baseline = None;
        self.git_markers.clear();
        self.git_markers.shrink_to_fit();
        self.diagnostics.clear();
        self.diagnostics.shrink_to_fit();
        self.status_message = None;
        self.release_inactive_caches(true);
    }

    pub fn title(&self) -> String {
        self.file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled")
            .to_string()
    }

    pub fn file_path(&self) -> Option<&PathBuf> {
        self.file_path.as_ref()
    }

    pub fn is_dirty(&self) -> bool {
        self.buffer.is_dirty()
    }

    pub fn has_selection(&self) -> bool {
        self.selections.as_slice().iter().any(|s| !s.is_empty())
    }

    pub fn has_multiple_selections(&self) -> bool {
        self.selections.len() > 1
    }

    pub fn comment_prefix(&self) -> &'static str {
        match self
            .file_path
            .as_ref()
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
        {
            Some("py" | "toml" | "yml" | "yaml" | "sh" | "bash" | "zsh") => "#",
            Some("sql" | "lua") => "--",
            _ => "//",
        }
    }

    pub fn cursor_line_col(&self) -> (usize, usize) {
        let head = self.selections.primary().head;
        (
            self.buffer.line_index(head) + 1,
            self.buffer.column(head) + 1,
        )
    }

    pub fn status_message(&self) -> Option<&str> {
        self.status_message.as_deref()
    }

    pub fn language_label(&self) -> &'static str {
        match self
            .file_path
            .as_ref()
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
        {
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

    pub fn undo_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_undo(&Undo, window, cx);
    }

    pub fn redo_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_redo(&Redo, window, cx);
    }

    pub fn copy_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_copy(&Copy, window, cx);
    }

    pub fn cut_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_cut(&Cut, window, cx);
    }

    pub fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_paste(&Paste, window, cx);
    }

    pub fn select_all_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_select_all(&SelectAll, window, cx);
    }

    pub fn save_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.on_save(&Save, window, cx);
    }

    pub fn save_file_as(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && !parent.exists() {
                if let Err(err) = std::fs::create_dir_all(parent) {
                    self.status_message = Some(format!("Save failed: {err}"));
                    cx.notify();
                    return false;
                }
            }
        }
        if self.trim_trailing_whitespace_on_save {
            self.trim_trailing_whitespace(window, cx);
        }
        match self.buffer.save(&path) {
            Ok(()) => {
                self.file_path = Some(path);
                self.language = Language::from_path(self.file_path.as_deref());
                self.status_message = Some("Saved".to_string());
                self.sync_window_title(window);
                cx.emit(EditorEvent::Saved);
                cx.notify();
                true
            }
            Err(err) => {
                self.status_message = Some(format!("Save failed: {err}"));
                cx.notify();
                false
            }
        }
    }

    pub fn line_ending_label(&self) -> &'static str {
        if let Some(range) = self.buffer.line_range(0) {
            if let Ok(line) = self.buffer.slice(range) {
                if line.ends_with('\r') {
                    return "CRLF";
                }
            }
        }
        "LF"
    }

    /// Toggles the buffer between LF (`\n`) and CRLF (`\r\n`) as a single
    /// undoable edit, returning the new line-ending label.
    pub fn toggle_line_ending(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> &'static str {
        if self.read_only {
            return self.line_ending_label();
        }
        let current = self.line_ending_label();
        let text = self.buffer.text();
        let (converted, next_label) = if current == "CRLF" {
            (text.replace("\r\n", "\n"), "LF")
        } else {
            (text.replace("\r\n", "\n").replace('\n', "\r\n"), "CRLF")
        };
        if converted != text {
            self.marked_range = None;
            self.buffer.break_undo_group();
            let len = self.buffer.len();
            if self.buffer.replace(0..len, &converted).is_ok() {
                self.selections.clamp(&self.buffer);
                self.edit_version = self.edit_version.wrapping_add(1);
                self.sync_window_title(window);
                window.notify_text_input_changed(&self.focus_handle);
            }
        }
        self.status_message = Some(format!("Line endings: {next_label}"));
        cx.notify();
        next_label
    }

    pub fn delete_current_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let head = self.selections.primary().head;
        self.marked_range = None;
        self.buffer.break_undo_group();
        self.selections.select_line_at(&self.buffer, head);
        if self.selections.insert(&mut self.buffer, "").is_ok() {
            self.status_message = None;
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    pub fn add_next_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.buffer.break_undo_group();
        if self.selections.add_next_match(&self.buffer) {
            self.ensure_cursor_visible();
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
        }
    }

    pub fn add_cursor_above(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.buffer.break_undo_group();
        self.selections.add_cursor_above(&self.buffer);
        self.ensure_cursor_visible();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn add_cursor_below(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.buffer.break_undo_group();
        self.selections.add_cursor_below(&self.buffer);
        self.ensure_cursor_visible();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn collapse_cursors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.selections.collapse_to_primary();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn move_lines(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        self.selections.move_lines(&mut self.buffer, up);
        self.status_message = None;
        self.ensure_cursor_visible();
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn copy_lines(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        self.selections.copy_lines(&mut self.buffer, up);
        self.status_message = None;
        self.ensure_cursor_visible();
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn toggle_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let prefix = self.comment_prefix();
        self.marked_range = None;
        self.selections
            .toggle_line_comment(&mut self.buffer, prefix);
        self.status_message = None;
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn indent_lines(&mut self, outdent: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        self.selections.indent_lines(&mut self.buffer, outdent);
        self.status_message = None;
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn insert_line_below(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        self.selections.insert_line_below(&mut self.buffer);
        self.status_message = None;
        self.ensure_cursor_visible();
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn insert_line_above(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        self.selections.insert_line_above(&mut self.buffer);
        self.status_message = None;
        self.ensure_cursor_visible();
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn expand_line_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let head = self.selections.primary().head;
        self.marked_range = None;
        self.buffer.break_undo_group();
        self.selections.select_line_at(&self.buffer, head);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn goto_line(
        &mut self,
        line_1based: usize,
        col_1based: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line = line_1based.saturating_sub(1);
        let col = col_1based.saturating_sub(1);
        let offset = self.buffer.offset_at_line_col(line, col);
        self.marked_range = None;
        self.buffer.break_undo_group();
        self.selections.set_cursor(offset);
        self.ensure_cursor_visible();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    /// Selects every occurrence of the current selection (or word under cursor).
    pub fn select_all_occurrences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.buffer.break_undo_group();
        if self.selections.primary().is_empty() {
            let head = self.selections.primary().head;
            self.selections.select_word_at(&self.buffer, head);
        }
        let needle = self.selections.selected_text(&self.buffer);
        if needle.is_empty() {
            return;
        }
        let text = self.buffer.text();
        let mut first = true;
        let mut pos = 0;
        while let Some(rel) = text[pos..].find(&needle) {
            let start = pos + rel;
            let end = start + needle.len();
            if first {
                self.selections.set_selection(start, end);
                first = false;
            } else {
                self.selections.add(Selection::new(start, end));
            }
            pos = end;
        }
        self.ensure_cursor_visible();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    /// Places a cursor at the end of every line spanned by the current selection.
    pub fn add_cursors_to_line_ends(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.selections.primary().range();
        let start_line = self.buffer.line_index(range.start);
        let end_line = self.buffer.line_index(range.end);
        self.marked_range = None;
        self.buffer.break_undo_group();
        let mut first = true;
        for line in start_line..=end_line {
            let (Some(line_start), Some(line_text)) = (
                self.buffer.line_start_offset(line),
                self.buffer.line_text(line),
            ) else {
                continue;
            };
            let trimmed_len = line_text.trim_end_matches(['\r', '\n']).len();
            let offset = line_start + trimmed_len;
            if first {
                self.selections.set_cursor(offset);
                first = false;
            } else {
                self.selections.add(Selection::cursor(offset));
            }
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    /// Jumps to the matching `()`, `[]`, or `{}` bracket at or adjacent to the cursor.
    pub fn jump_to_matching_bracket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let bytes = text.as_bytes();
        if bytes.is_empty() {
            return;
        }
        let head = self.selections.primary().head.min(bytes.len());
        let pos = if head < bytes.len() && is_bracket(bytes[head]) {
            head
        } else if head > 0 && is_bracket(bytes[head - 1]) {
            head - 1
        } else {
            return;
        };

        let (open, close, forward) = match bytes[pos] {
            b'(' => (b'(', b')', true),
            b'[' => (b'[', b']', true),
            b'{' => (b'{', b'}', true),
            b')' => (b'(', b')', false),
            b']' => (b'[', b']', false),
            b'}' => (b'{', b'}', false),
            _ => return,
        };

        let mut depth = 0i32;
        let target = if forward {
            let mut found = None;
            for (i, &b) in bytes.iter().enumerate().skip(pos) {
                if b == open {
                    depth += 1;
                } else if b == close {
                    depth -= 1;
                    if depth == 0 {
                        found = Some(i);
                        break;
                    }
                }
            }
            found
        } else {
            let mut found = None;
            for i in (0..=pos).rev() {
                let b = bytes[i];
                if b == close {
                    depth += 1;
                } else if b == open {
                    depth -= 1;
                    if depth == 0 {
                        found = Some(i);
                        break;
                    }
                }
            }
            found
        };

        if let Some(dest) = target {
            self.marked_range = None;
            self.buffer.break_undo_group();
            self.selections.set_cursor(dest);
            self.ensure_cursor_visible();
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
        }
    }

    /// Toggles `/* ... */` around the current selection.
    pub fn toggle_block_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let range = self.selections.primary().range();
        let selected = self.buffer.slice(range.clone()).unwrap_or_default();
        let replacement =
            if selected.starts_with("/*") && selected.ends_with("*/") && selected.len() >= 4 {
                selected[2..selected.len() - 2].to_string()
            } else {
                format!("/*{selected}*/")
            };
        self.marked_range = None;
        self.buffer.break_undo_group();
        if self.buffer.replace(range.clone(), &replacement).is_ok() {
            self.selections
                .set_selection(range.start, range.start + replacement.len());
            self.status_message = None;
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    /// Adds or removes line comments explicitly (`Ctrl+K Ctrl+C` / `Ctrl+K Ctrl+U`).
    pub fn set_line_comment(&mut self, add: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let prefix = self.comment_prefix();
        let range = self.selections.primary().range();
        let start_line = self.buffer.line_index(range.start);
        let end_line = self.buffer.line_index(range.end);
        self.marked_range = None;
        self.buffer.begin_group();
        for line in (start_line..=end_line).rev() {
            let (Some(line_start), Some(text)) = (
                self.buffer.line_start_offset(line),
                self.buffer.line_text(line),
            ) else {
                continue;
            };
            let indent_len = text.len() - text.trim_start_matches([' ', '\t']).len();
            let rest = &text[indent_len..];
            if add {
                let insert_at = line_start + indent_len;
                let _ = self
                    .buffer
                    .replace(insert_at..insert_at, &format!("{prefix} "));
            } else if let Some(after) = rest.strip_prefix(prefix) {
                let remove_len = prefix.len() + usize::from(after.starts_with(' '));
                let del_start = line_start + indent_len;
                let _ = self.buffer.replace(del_start..del_start + remove_len, "");
            }
        }
        self.buffer.end_group();
        self.selections.clamp(&self.buffer);
        self.status_message = None;
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    /// Removes trailing spaces and tabs from every line in the buffer (`Ctrl+K Ctrl+X`).
    pub fn trim_trailing_whitespace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let count = self.buffer.line_count();
        self.marked_range = None;
        self.buffer.begin_group();
        for line in (0..count).rev() {
            let (Some(start), Some(raw)) = (
                self.buffer.line_start_offset(line),
                self.buffer.line_text(line),
            ) else {
                continue;
            };
            let without_nl = raw.trim_end_matches(['\r', '\n']);
            let trimmed = without_nl.trim_end_matches([' ', '\t']);
            if trimmed.len() < without_nl.len() {
                let _ = self
                    .buffer
                    .replace(start + trimmed.len()..start + without_nl.len(), "");
            }
        }
        self.buffer.end_group();
        self.selections.clamp(&self.buffer);
        self.status_message = Some("Trimmed trailing whitespace".to_string());
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    /// Transforms selected text to UPPERCASE or lowercase.
    pub fn transform_case(&mut self, upper: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let range = self.selections.primary().range();
        if range.is_empty() {
            return;
        }
        let text = self.buffer.slice(range.clone()).unwrap_or_default();
        let transformed = if upper {
            text.to_uppercase()
        } else {
            text.to_lowercase()
        };
        self.marked_range = None;
        self.buffer.break_undo_group();
        if self.buffer.replace(range.clone(), &transformed).is_ok() {
            self.selections
                .set_selection(range.start, range.start + transformed.len());
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    /// Joins the current line with the next line (or joins all selected lines).
    pub fn join_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let range = self.selections.primary().range();
        let start_line = self.buffer.line_index(range.start);
        let mut end_line = self.buffer.line_index(range.end);
        if end_line == start_line && end_line + 1 < self.buffer.line_count() {
            end_line += 1;
        }
        if start_line >= end_line {
            return;
        }
        self.marked_range = None;
        self.buffer.begin_group();
        for line in (start_line..end_line).rev() {
            let (Some(next_start), Some(next_raw)) = (
                self.buffer.line_start_offset(line + 1),
                self.buffer.line_text(line + 1),
            ) else {
                continue;
            };
            let next_indent = next_raw.len() - next_raw.trim_start_matches([' ', '\t']).len();
            let nl_start = next_start.saturating_sub(1);
            let _ = self.buffer.replace(nl_start..next_start + next_indent, " ");
        }
        self.buffer.end_group();
        self.selections.clamp(&self.buffer);
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    /// Sorts the selected lines (or all lines if no selection) ascending or descending.
    pub fn sort_lines(&mut self, descending: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let range = self.selections.primary().range();
        let (start_line, end_line) = if range.is_empty() {
            (0, self.buffer.line_count().saturating_sub(1))
        } else {
            (
                self.buffer.line_index(range.start),
                self.buffer.line_index(range.end),
            )
        };
        if start_line >= end_line {
            return;
        }
        let mut lines: Vec<String> = (start_line..=end_line)
            .filter_map(|l| {
                self.buffer
                    .line_text(l)
                    .map(|s| s.trim_end_matches(['\r', '\n']).to_string())
            })
            .collect();
        lines.sort_by(|a, b| {
            let ord = a
                .to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b));
            if descending {
                ord.reverse()
            } else {
                ord
            }
        });
        let (Some(block_start), Some(last_start), Some(last_raw)) = (
            self.buffer.line_start_offset(start_line),
            self.buffer.line_start_offset(end_line),
            self.buffer.line_text(end_line),
        ) else {
            return;
        };
        let block_end = last_start + last_raw.trim_end_matches(['\r', '\n']).len();
        let joined = lines.join("\n");
        self.marked_range = None;
        self.buffer.break_undo_group();
        if self.buffer.replace(block_start..block_end, &joined).is_ok() {
            self.selections
                .set_selection(block_start, block_start + joined.len());
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    /// Duplicates the current selection inline (or current line if empty).
    pub fn duplicate_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.selections.primary().is_empty() {
            self.copy_lines(false, window, cx);
            return;
        }
        let range = self.selections.primary().range();
        let selected = self.buffer.slice(range.clone()).unwrap_or_default();
        self.marked_range = None;
        self.buffer.break_undo_group();
        if self.buffer.replace(range.end..range.end, &selected).is_ok() {
            self.selections
                .set_selection(range.end, range.end + selected.len());
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    /// Scrolls the viewport by `delta` lines without moving the cursor (`Ctrl+Up`/`Down`).
    pub fn scroll_lines(&mut self, delta: isize, cx: &mut Context<Self>) {
        let line_h = LINE_HEIGHT_PX * self.font_scale;
        let base = if self.scroll_animating {
            self.scroll_target_y
        } else if let Some(layout) = &self.last_layout {
            self.clamped_scroll_y(layout.bounds.size.height)
        } else {
            self.scroll_y
        };
        let next = base + px(delta as f32 * line_h);
        self.scroll_target_y = if let Some(layout) = &self.last_layout {
            self.clamp_scroll_value(next, layout.bounds.size.height)
        } else {
            next.max(px(0.0))
        };
        self.start_smooth_scroll(cx);
    }

    /// Returns the identifier/tag prefix immediately before the primary cursor.
    pub fn word_prefix_at_cursor(&self) -> (Range<usize>, String) {
        let head = self.selections.primary().head;
        let mut start = head;
        while start > 0 {
            let prev = self.buffer.prev_boundary(start);
            if self
                .buffer
                .char_at(prev)
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '$'))
            {
                start = prev;
            } else {
                break;
            }
        }
        let text = self.buffer.slice(start..head).unwrap_or_default();
        (start..head, text)
    }

    pub fn dismiss_inline_completions(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        if !self.inline_completions.is_empty() {
            self.inline_completions.clear();
            self.inline_selected = 0;
            changed = true;
        }
        if self.hover_text.take().is_some() {
            changed = true;
        }
        if self.git_peek_hunk.take().is_some() {
            changed = true;
        }
        if changed {
            cx.notify();
        }
        changed
    }

    pub fn show_hover(&mut self, text: String, cx: &mut Context<Self>) {
        self.hover_text = Some(text);
        cx.notify();
    }

    pub fn apply_lsp_edits(
        &mut self,
        edits: &[lsp_client::TextEdit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if edits.is_empty() {
            return false;
        }
        let original = self.buffer.text();
        let updated = lsp_client::apply_text_edits(&original, edits);
        if updated == original {
            return false;
        }
        self.marked_range = None;
        self.buffer.break_undo_group();
        let len = self.buffer.len();
        if self.buffer.replace(0..len, &updated).is_ok() {
            self.selections.clamp(&self.buffer);
            self.edit_version = self.edit_version.wrapping_add(1);
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
            return true;
        }
        false
    }

    fn clamp_scroll_value(&self, value: Pixels, viewport_height: Pixels) -> Pixels {
        let line_h = LINE_HEIGHT_PX * self.font_scale;
        let content_height =
            px(TOP_PADDING_PX * 2.0) + px(line_h * self.buffer.line_count() as f32);
        let max_scroll = (content_height - viewport_height).max(px(0.0));
        value.clamp(px(0.0), max_scroll)
    }

    pub(crate) fn clamped_scroll_y(&self, viewport_height: Pixels) -> Pixels {
        self.clamp_scroll_value(self.scroll_y, viewport_height)
    }

    fn clamp_scroll_x(&self, value: Pixels) -> Pixels {
        let max_scroll = self
            .last_layout
            .as_ref()
            .map(|layout| {
                let viewport = (layout.bounds.size.width - layout.gutter_width).max(px(0.0));
                (layout.content_width.max(viewport) - viewport).max(px(0.0))
            })
            .unwrap_or(px(0.0));
        value.clamp(px(0.0), max_scroll)
    }

    fn start_smooth_scroll(&mut self, cx: &mut Context<Self>) {
        if self.scroll_animating {
            cx.notify();
            return;
        }
        self.scroll_animating = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(16))
                    .await;
                let keep_going = this
                    .update(cx, |ed, cx| {
                        if !ed.scroll_animating {
                            return false;
                        }
                        if let Some(layout) = &ed.last_layout {
                            ed.scroll_target_y = ed
                                .clamp_scroll_value(ed.scroll_target_y, layout.bounds.size.height);
                        } else {
                            ed.scroll_target_y = ed.scroll_target_y.max(px(0.0));
                        }
                        let (next, done) = step_smooth_scroll(
                            f32::from(ed.scroll_y),
                            f32::from(ed.scroll_target_y),
                        );
                        let prev_y = ed.scroll_y;
                        ed.scroll_y = px(next);
                        if let Some(layout) = &ed.last_layout {
                            ed.scroll_y = ed.clamped_scroll_y(layout.bounds.size.height);
                        } else {
                            ed.scroll_y = ed.scroll_y.max(px(0.0));
                        }
                        if (f32::from(ed.scroll_y) - f32::from(prev_y)).abs() > 0.5 {
                            ed.scroll_rev = ed.scroll_rev.wrapping_add(1);
                        }
                        if done {
                            ed.scroll_animating = false;
                        }
                        cx.notify();
                        !done
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn sync_window_title(&self, window: &mut Window) {
        let name = self
            .file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled");
        let dirty = if self.buffer.is_dirty() { "● " } else { "" };
        window.set_window_title(&format!("{dirty}{name} — fastIde"));
    }

    fn ensure_cursor_visible(&mut self) {
        let Some(layout) = &self.last_layout else {
            return;
        };
        let viewport_height = layout.bounds.size.height;
        let viewport_h = f32::from(viewport_height);
        if viewport_h <= 0.0 {
            return;
        }
        let line_h = LINE_HEIGHT_PX * self.font_scale;
        let content_h = TOP_PADDING_PX * 2.0 + line_h * self.buffer.line_count() as f32;
        let head = self.selections.primary().head;
        let primary_line = self.buffer.line_index(head);
        let current = f32::from(self.scroll_y);

        // Prefer the actual painted visual row when the cursor is within the
        // currently laid-out viewport (accurate even with soft word-wrap).
        let painted_visual_top = layout
            .visible_lines
            .iter()
            .find(|vl| {
                vl.line_index == primary_line
                    && head >= vl.byte_range.start
                    && head <= vl.byte_range.end
            })
            .or_else(|| {
                layout
                    .visible_lines
                    .iter()
                    .find(|vl| vl.line_index == primary_line)
            })
            .map(|vl| f32::from(vl.origin_y - layout.bounds.origin.y));

        let next = match painted_visual_top {
            Some(visual_top) => {
                compute_cursor_scroll_y_from_visual_top(current, visual_top, line_h, viewport_h, content_h)
            }
            None => compute_cursor_scroll_y(current, primary_line, line_h, viewport_h, content_h),
        };
        let next_clamped = self.clamp_scroll_value(px(next), viewport_height);
        if (f32::from(self.scroll_y) - f32::from(next_clamped)).abs() > 0.5 {
            self.scroll_rev = self.scroll_rev.wrapping_add(1);
        }
        self.scroll_y = next_clamped;
        self.scroll_target_y = self.scroll_y;
        self.scroll_animating = false;
    }

    fn move_cursor(
        &mut self,
        motion: Motion,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_range = None;
        self.buffer.break_undo_group();
        self.selections.move_all(&self.buffer, motion, extend);
        self.ensure_cursor_visible();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn page_scroll(&mut self, direction: isize, cx: &mut Context<Self>) {
        let line_h = LINE_HEIGHT_PX * self.font_scale;
        let step = self
            .last_layout
            .as_ref()
            .map(|l| (f32::from(l.bounds.size.height) / line_h).floor() as usize)
            .unwrap_or(20)
            .max(1);
        let motion = if direction < 0 {
            Motion::Up
        } else {
            Motion::Down
        };
        self.marked_range = None;
        self.buffer.break_undo_group();
        for _ in 0..step {
            self.selections.move_all(&self.buffer, motion, false);
        }
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn on_backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        // VSCode-style pair backspace: deleting `(|)`, `[|]`, `{|}`, `"|"`, `'|'`, `` `|` `` removes both.
        if self.selections.len() == 1 && self.selections.primary().is_empty() {
            let head = self.selections.primary().head;
            if head > 0 && head < self.buffer.len() {
                if let (Some(prev), Some(next)) =
                    (self.buffer.char_at(head - 1), self.buffer.char_at(head))
                {
                    if closing_pair(prev) == Some(next)
                        && self.buffer.replace(head - 1..head + 1, "").is_ok()
                    {
                        self.selections.set_cursor(head - 1);
                        self.status_message = None;
                        self.ensure_cursor_visible();
                        self.sync_window_title(window);
                        window.notify_text_input_changed(&self.focus_handle);
                        cx.notify();
                        return;
                    }
                }
            }
        }
        if self.selections.delete_backward(&mut self.buffer).is_ok() {
            self.status_message = None;
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn on_delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        if self.selections.delete_forward(&mut self.buffer).is_ok() {
            self.status_message = None;
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn on_delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        self.buffer.break_undo_group();
        if self.selections.primary().is_empty() {
            self.selections
                .move_all(&self.buffer, Motion::WordLeft, true);
        }
        if self.selections.insert(&mut self.buffer, "").is_ok() {
            self.status_message = None;
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn on_delete_word_right(
        &mut self,
        _: &DeleteWordRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        self.buffer.break_undo_group();
        if self.selections.primary().is_empty() {
            self.selections
                .move_all(&self.buffer, Motion::WordRight, true);
        }
        if self.selections.insert(&mut self.buffer, "").is_ok() {
            self.status_message = None;
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn on_enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if let Some(item) = self.inline_completions.get(self.inline_selected).cloned() {
            self.accept_completion(&item.label, window, cx);
            return;
        }
        if self.selections.len() == 1 && self.selections.primary().is_empty() {
            let head = self.selections.primary().head;
            let line = self.buffer.line_index(head);
            if let (Some(line_start), Some(line_text)) = (
                self.buffer.line_start_offset(line),
                self.buffer.line_text(line),
            ) {
                let col_bytes = head.saturating_sub(line_start).min(line_text.len());
                let indent: String = line_text
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                let before = line_text[..col_bytes].trim_end();
                let after = line_text[col_bytes..].trim_start_matches([' ', '\t']);

                let between_brackets = (before.ends_with('{') && after.starts_with('}'))
                    || (before.ends_with('(') && after.starts_with(')'))
                    || (before.ends_with('[') && after.starts_with(']'))
                    || (self.language.is_markup_or_jsx()
                        && before.ends_with('>')
                        && !before.ends_with("/>")
                        && after.starts_with("</"));

                if between_brackets {
                    let inserted = format!("\n{indent}    \n{indent}");
                    let cursor_target = head + 1 + indent.len() + 4;
                    self.marked_range = None;
                    self.buffer.break_undo_group();
                    if self.buffer.replace(head..head, &inserted).is_ok() {
                        self.selections.set_cursor(cursor_target);
                        self.status_message = None;
                        self.ensure_cursor_visible();
                        self.sync_window_title(window);
                        window.notify_text_input_changed(&self.focus_handle);
                        cx.notify();
                        return;
                    }
                }

                let extra = if before.ends_with('{')
                    || before.ends_with('(')
                    || before.ends_with('[')
                    || before.ends_with(':')
                    || before.ends_with("=>")
                    || (self.language.is_markup_or_jsx() && unclosed_opening_tag(before).is_some())
                {
                    "    "
                } else {
                    ""
                };

                let newline = format!("\n{indent}{extra}");
                self.insert_text(&newline, window, cx);
                return;
            }
        }
        self.insert_text("\n", window, cx);
    }

    fn on_tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if let Some(item) = self.inline_completions.get(self.inline_selected).cloned() {
            self.accept_completion(&item.label, window, cx);
            return;
        }
        if self.has_selection() {
            self.indent_lines(false, window, cx);
        } else {
            self.insert_text("    ", window, cx);
        }
    }

    fn on_outdent(&mut self, _: &Outdent, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.indent_lines(true, window, cx);
    }

    fn on_select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.buffer.break_undo_group();
        self.selections.select_all(&self.buffer);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn on_undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        if self.buffer.undo() {
            self.selections.clamp(&self.buffer);
            self.status_message = None;
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn on_redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        if self.buffer.redo() {
            self.selections.clamp(&self.buffer);
            self.status_message = None;
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn on_copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        let mut text = self.selections.selected_text(&self.buffer);
        if text.is_empty() {
            let line = self.buffer.line_index(self.selections.primary().head);
            text = self.buffer.line_text(line).unwrap_or_default();
        }
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn on_cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let mut text = self.selections.selected_text(&self.buffer);
        if text.is_empty() {
            let head = self.selections.primary().head;
            self.selections.select_line_at(&self.buffer, head);
            text = self.selections.selected_text(&self.buffer);
        }
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.marked_range = None;
            self.buffer.break_undo_group();
            if self.selections.insert(&mut self.buffer, "").is_ok() {
                self.status_message = None;
                self.ensure_cursor_visible();
                self.sync_window_title(window);
                window.notify_text_input_changed(&self.focus_handle);
                cx.notify();
            }
        }
    }

    fn on_paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.buffer.break_undo_group();
            self.insert_text(&text, window, cx);
        }
    }

    fn on_save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(path) = self.file_path.clone() else {
            self.status_message = Some("No file path — use Save As (Ctrl+Shift+S)".to_string());
            cx.notify();
            return;
        };
        if self.trim_trailing_whitespace_on_save {
            self.trim_trailing_whitespace(window, cx);
        }
        match self.buffer.save(&path) {
            Ok(()) => {
                self.status_message = Some("Saved".to_string());
                self.sync_window_title(window);
                cx.emit(EditorEvent::Saved);
            }
            Err(err) => {
                self.status_message = Some(format!("Save failed: {err}"));
            }
        }
        cx.notify();
    }

    fn insert_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.marked_range = None;
        self.hover_text = None;

        // VSCode-style auto-close pairs, selection wrapping, skip-over, and HTML/JSX closing tags.
        if text.len() == 1 && self.selections.len() == 1 {
            let ch = text.chars().next().unwrap();
            let primary = self.selections.primary();

            // 1. Wrap non-empty selection with (), [], {}, "", '', ``
            if !primary.is_empty() {
                if let Some(close) = closing_pair(ch) {
                    if ch != '\'' || self.language != Language::Rust {
                        let range = primary.range();
                        if let Ok(selected) = self.buffer.slice(range.clone()) {
                            let wrapped = format!("{ch}{selected}{close}");
                            self.buffer.break_undo_group();
                            if self.buffer.replace(range.clone(), &wrapped).is_ok() {
                                self.selections.set_selection(
                                    range.start + 1,
                                    range.start + 1 + selected.len(),
                                );
                                self.status_message = None;
                                self.ensure_cursor_visible();
                                self.sync_window_title(window);
                                window.notify_text_input_changed(&self.focus_handle);
                                cx.notify();
                                return;
                            }
                        }
                    }
                }
            } else {
                let head = primary.head;
                let next_char = self.buffer.char_at(head);

                // 2. Skip over existing closing bracket/quote
                if is_closing_delimiter(ch) && next_char == Some(ch) {
                    self.selections.set_cursor(head + 1);
                    self.ensure_cursor_visible();
                    window.notify_text_selection_changed(&self.focus_handle);
                    cx.notify();
                    return;
                }

                // 3. Auto-close bracket/quote when followed by whitespace, EOL, or closing delimiter
                if let Some(close) = closing_pair(ch) {
                    let allow_quote = ch != '\'' || self.language != Language::Rust;
                    let after_ok = match next_char {
                        None => true,
                        Some(nc) => {
                            nc.is_whitespace()
                                || matches!(nc, ')' | ']' | '}' | ',' | ';' | ':' | '>')
                        }
                    };
                    let prev_is_ident = head > 0
                        && self
                            .buffer
                            .char_at(self.buffer.prev_boundary(head))
                            .is_some_and(|p| p.is_alphanumeric() || p == '_' || p == '\\');
                    let is_quote = matches!(ch, '"' | '\'' | '`');
                    if allow_quote && after_ok && (!is_quote || !prev_is_ident) {
                        let pair = format!("{ch}{close}");
                        if self.buffer.replace(head..head, &pair).is_ok() {
                            self.selections.set_cursor(head + 1);
                            self.status_message = None;
                            self.ensure_cursor_visible();
                            self.sync_window_title(window);
                            window.notify_text_input_changed(&self.focus_handle);
                            cx.notify();
                            return;
                        }
                    }
                }

                // 4. HTML / JSX auto-closing tag on `>`
                if ch == '>' && self.language.is_markup_or_jsx() {
                    let line = self.buffer.line_index(head);
                    if let (Some(line_start), Some(line_text)) = (
                        self.buffer.line_start_offset(line),
                        self.buffer.line_text(line),
                    ) {
                        let col_bytes = head.saturating_sub(line_start).min(line_text.len());
                        let before = &line_text[..col_bytes];
                        if let Some(tag) = unclosed_opening_tag(&format!("{before}>")) {
                            let insert = format!("></{tag}>");
                            if self.buffer.replace(head..head, &insert).is_ok() {
                                self.selections.set_cursor(head + 1);
                                self.status_message = None;
                                self.ensure_cursor_visible();
                                self.sync_window_title(window);
                                window.notify_text_input_changed(&self.focus_handle);
                                cx.notify();
                                return;
                            }
                        }
                    }
                }
            }
        }

        if self.selections.insert(&mut self.buffer, text).is_ok() {
            self.edit_version = self.edit_version.wrapping_add(1);
            if text.len() == 1 {
                self.refresh_inline_completions();
            } else {
                self.inline_completions.clear();
            }
            self.status_message = None;
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        if let Some((track, thumb)) = self.horizontal_scrollbar_geometry() {
            let in_track = event.position.y >= track.origin.y
                && event.position.y <= track.origin.y + track.size.height
                && event.position.x >= track.origin.x
                && event.position.x <= track.origin.x + track.size.width;
            if in_track {
                let grab_offset =
                    if event.position.x >= thumb.origin.x
                        && event.position.x <= thumb.origin.x + thumb.size.width
                    {
                        f32::from(event.position.x - thumb.origin.x)
                    } else {
                        f32::from(thumb.size.width) * 0.5
                    };
                self.h_scroll_drag = Some(grab_offset);
                self.drag_horizontal_scrollbar(f32::from(event.position.x), grab_offset, cx);
                return;
            }
        }
        if let Some((strip, thumb)) = self.vertical_scrollbar_geometry() {
            let in_strip = event.position.x >= strip.origin.x
                && event.position.x <= strip.origin.x + strip.size.width
                && event.position.y >= strip.origin.y
                && event.position.y <= strip.origin.y + strip.size.height;
            if in_strip {
                let grab_offset = if event.position.y >= thumb.origin.y
                    && event.position.y <= thumb.origin.y + thumb.size.height
                {
                    f32::from(event.position.y - thumb.origin.y)
                } else {
                    f32::from(thumb.size.height) * 0.5
                };
                self.v_scroll_drag = Some(grab_offset);
                self.drag_vertical_scrollbar(f32::from(event.position.y), grab_offset, cx);
                return;
            }
        }
        let Some(layout) = &self.last_layout else {
            return;
        };
        // Clicking on a changed section in the gutter opens/toggles the inline Git Diff Peek.
        if !self.git_hunks.is_empty()
            && event.position.x >= layout.bounds.origin.x
            && event.position.x < layout.bounds.origin.x + layout.gutter_width
        {
            if let Some(vline) = layout.visible_lines.iter().find(|vl| {
                event.position.y >= vl.origin_y
                    && event.position.y < vl.origin_y + layout.line_height
            }) {
                let clicked_line = vline.line_index;
                if let Some(hunk_idx) = self
                    .git_hunks
                    .iter()
                    .position(|h| h.contains_line(clicked_line))
                {
                    self.git_peek_hunk = if self.git_peek_hunk == Some(hunk_idx) {
                        None
                    } else {
                        Some(hunk_idx)
                    };
                    cx.notify();
                    return;
                }
            }
        }
        self.git_peek_hunk = None;
        let offset = layout.byte_offset_for_point(event.position, self.buffer.len());
        self.marked_range = None;
        self.inline_completions.clear();
        self.buffer.break_undo_group();

        match event.click_count {
            2 => {
                self.selections.select_word_at(&self.buffer, offset);
                self.is_selecting = false;
            }
            3.. => {
                self.selections.select_line_at(&self.buffer, offset);
                self.is_selecting = false;
            }
            _ => {
                if event.modifiers.alt {
                    self.selections.add(Selection::cursor(offset));
                    self.is_selecting = false;
                } else if event.modifiers.shift {
                    self.selections.extend_primary_to(offset);
                    self.is_selecting = true;
                } else {
                    self.selections.set_cursor(offset);
                    self.is_selecting = true;
                }
            }
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(grab_offset) = self.h_scroll_drag {
            if event.pressed_button != Some(MouseButton::Left) {
                self.h_scroll_drag = None;
                return;
            }
            self.drag_horizontal_scrollbar(f32::from(event.position.x), grab_offset, cx);
            return;
        }
        if let Some(grab_offset) = self.v_scroll_drag {
            if event.pressed_button != Some(MouseButton::Left) {
                self.v_scroll_drag = None;
                return;
            }
            self.drag_vertical_scrollbar(f32::from(event.position.y), grab_offset, cx);
            return;
        }
        if !self.is_selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.is_selecting = false;
            return;
        }
        let Some(layout) = &self.last_layout else {
            return;
        };
        let offset = layout.byte_offset_for_point(event.position, self.buffer.len());
        self.selections.extend_primary_to(offset);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn on_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.is_selecting = false;
        self.h_scroll_drag = None;
        self.v_scroll_drag = None;
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let line_h = LINE_HEIGHT_PX * self.font_scale;
        match event.delta {
            ScrollDelta::Lines(lines) => {
                // Shift+wheel scrolls horizontally, matching common editor behavior.
                let shift_horizontal = event.modifiers.shift && lines.x == 0.0;
                let dx_lines = if shift_horizontal { lines.y } else { lines.x };
                let dy_lines = if shift_horizontal { 0.0 } else { lines.y };
                let dy = px(dy_lines * line_h * 2.5);
                let dx = px(dx_lines * 24.0);
                let base_y = if self.scroll_animating {
                    self.scroll_target_y
                } else if let Some(layout) = &self.last_layout {
                    let clamped = self.clamped_scroll_y(layout.bounds.size.height);
                    self.scroll_y = clamped;
                    clamped
                } else {
                    self.scroll_y
                };
                let target_y = base_y - dy;
                self.scroll_target_y = if let Some(layout) = &self.last_layout {
                    self.clamp_scroll_value(target_y, layout.bounds.size.height)
                } else {
                    target_y.max(px(0.0))
                };
                self.scroll_x = self.clamp_scroll_x(self.scroll_x - dx);
                if dy != px(0.0) {
                    self.start_smooth_scroll(cx);
                } else {
                    cx.notify();
                }
            }
            ScrollDelta::Pixels(pixels) => {
                // Precision trackpads already deliver smooth per-frame deltas.
                self.scroll_animating = false;
                let shift_horizontal = event.modifiers.shift && pixels.x == px(0.0);
                let dx = if shift_horizontal { pixels.y } else { pixels.x };
                let dy = if shift_horizontal { px(0.0) } else { pixels.y };
                let prev_y = if let Some(layout) = &self.last_layout {
                    self.clamped_scroll_y(layout.bounds.size.height)
                } else {
                    self.scroll_y.max(px(0.0))
                };
                self.scroll_y = prev_y - dy;
                self.scroll_x = self.clamp_scroll_x(self.scroll_x - dx);
                if let Some(layout) = &self.last_layout {
                    self.scroll_y = self.clamped_scroll_y(layout.bounds.size.height);
                } else {
                    self.scroll_y = self.scroll_y.max(px(0.0));
                }
                self.scroll_target_y = self.scroll_y;
                if (f32::from(self.scroll_y) - f32::from(prev_y)).abs() > 0.5 {
                    self.scroll_rev = self.scroll_rev.wrapping_add(1);
                }
                cx.notify();
            }
        }
    }
}

impl Focusable for EditorView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let start = utf16_to_byte(&self.buffer, range_utf16.start);
        let end = utf16_to_byte(&self.buffer, range_utf16.end);
        let lo = start.min(end);
        let hi = start.max(end);
        *adjusted_range = Some(byte_to_utf16(&self.buffer, lo)..byte_to_utf16(&self.buffer, hi));
        self.buffer.slice(lo..hi).ok()
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let primary = self.selections.primary();
        let range = primary.range();
        let start = byte_to_utf16(&self.buffer, range.start);
        let end = byte_to_utf16(&self.buffer, range.end);
        Some(UTF16Selection {
            range: start..end,
            reversed: primary.head < primary.anchor,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|r| byte_to_utf16(&self.buffer, r.start)..byte_to_utf16(&self.buffer, r.end))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.marked_range.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let replace_range = range_utf16
            .map(|r| utf16_to_byte(&self.buffer, r.start)..utf16_to_byte(&self.buffer, r.end))
            .or_else(|| self.marked_range.take());

        if let Some(range) = replace_range {
            let lo = range.start.min(range.end);
            let hi = range.start.max(range.end);
            self.selections.set_selection(lo, hi);
        }

        self.insert_text(text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let replace_range = range_utf16
            .map(|r| utf16_to_byte(&self.buffer, r.start)..utf16_to_byte(&self.buffer, r.end))
            .or_else(|| self.marked_range.take())
            .unwrap_or_else(|| self.selections.primary().range());

        let lo = replace_range.start.min(replace_range.end);
        let hi = replace_range.start.max(replace_range.end);

        if self.buffer.replace(lo..hi, new_text).is_err() {
            return;
        }

        if new_text.is_empty() {
            self.marked_range = None;
            self.selections.set_cursor(lo);
        } else {
            let marked_end = lo + new_text.len();
            self.marked_range = Some(lo..marked_end);
            if let Some(rel) = new_selected_range_utf16 {
                let rel_start = utf16_in_str_to_byte(new_text, rel.start);
                let rel_end = utf16_in_str_to_byte(new_text, rel.end);
                self.selections.set_selection(lo + rel_start, lo + rel_end);
            } else {
                self.selections.set_cursor(marked_end);
            }
        }

        self.status_message = None;
        self.ensure_cursor_visible();
        self.sync_window_title(window);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.last_layout.as_ref()?;
        let byte_offset = utf16_to_byte(&self.buffer, range_utf16.start);
        layout.caret_bounds_for_offset(byte_offset)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let layout = self.last_layout.as_ref()?;
        let byte_offset = layout.byte_offset_for_point(point, self.buffer.len());
        Some(byte_to_utf16(&self.buffer, byte_offset))
    }
}

impl Render for EditorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.clone();

        let mut viewport = div()
            .relative()
            .flex_1()
            .min_w_0()
            .size_full()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(EditorElement::new(cx.entity()));

        if !self.inline_completions.is_empty() {
            if let Some(layout) = &self.last_layout {
                let head = self.selections.primary().head;
                if let Some(caret) = layout.caret_bounds_for_offset(head) {
                    let popup_w = 280.0_f32;
                    let popup_h = (self.inline_completions.len() as f32 * 24.0 + 4.0).min(200.0);
                    let max_x = (f32::from(layout.bounds.size.width) - popup_w - 8.0).max(4.0);
                    let local_x =
                        (f32::from(caret.origin.x - layout.bounds.origin.x)).clamp(4.0, max_x);
                    let below_y =
                        f32::from(caret.origin.y - layout.bounds.origin.y + caret.size.height)
                            + 2.0;
                    let local_y = if below_y + popup_h > f32::from(layout.bounds.size.height) {
                        (f32::from(caret.origin.y - layout.bounds.origin.y) - popup_h - 2.0)
                            .max(4.0)
                    } else {
                        below_y
                    };

                    let mut popup = div()
                        .absolute()
                        .left(px(local_x))
                        .top(px(local_y))
                        .w(px(popup_w))
                        .bg(hsla(theme.palette_bg))
                        .border_1()
                        .border_color(hsla(theme.palette_border))
                        .flex()
                        .flex_col()
                        .py(px(2.0));

                    for (idx, item) in self.inline_completions.iter().enumerate() {
                        let selected = idx == self.inline_selected;
                        let label = item.label.clone();
                        let detail = item.detail.clone().unwrap_or_default();
                        popup = popup.child(
                            div()
                                .id(("inline-comp", idx))
                                .h(px(24.0))
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .cursor(gpui::CursorStyle::PointingHand)
                                .bg(if selected {
                                    hsla(theme.palette_selected_bg)
                                } else {
                                    hsla(theme.palette_bg)
                                })
                                .text_size(px(12.0))
                                .text_color(hsla(theme.editor_fg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _e, w, cx| {
                                        cx.stop_propagation();
                                        this.accept_completion(&label, w, cx);
                                    }),
                                )
                                .child(item.label.clone())
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(hsla(theme.muted_fg))
                                        .child(detail),
                                ),
                        );
                    }
                    viewport = viewport.child(popup);
                }
            }
        } else if let Some(hover) = &self.hover_text {
            if let Some(layout) = &self.last_layout {
                let head = self.selections.primary().head;
                if let Some(caret) = layout.caret_bounds_for_offset(head) {
                    let lines: Vec<String> =
                        hover.lines().take(12).map(ToString::to_string).collect();
                    let popup_w = 460.0_f32;
                    let popup_h = (lines.len() as f32 * 18.0 + 18.0).min(240.0);
                    let max_x = (f32::from(layout.bounds.size.width) - popup_w - 8.0).max(4.0);
                    let local_x =
                        (f32::from(caret.origin.x - layout.bounds.origin.x)).clamp(4.0, max_x);
                    let above_y =
                        f32::from(caret.origin.y - layout.bounds.origin.y) - popup_h - 4.0;
                    let local_y = if above_y >= 4.0 {
                        above_y
                    } else {
                        f32::from(caret.origin.y - layout.bounds.origin.y + caret.size.height) + 4.0
                    };

                    let mut card = div()
                        .id("editor-hover-popup")
                        .absolute()
                        .left(px(local_x))
                        .top(px(local_y))
                        .w(px(popup_w))
                        .max_h(px(240.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .bg(hsla(theme.palette_bg))
                        .border_1()
                        .border_color(hsla(theme.palette_border))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .overflow_hidden()
                        .text_size(px(12.0))
                        .text_color(hsla(theme.editor_fg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _e, _w, cx| {
                                cx.stop_propagation();
                                this.hover_text = None;
                                cx.notify();
                            }),
                        );
                    for line in lines {
                        card = card.child(line);
                    }
                    viewport = viewport.child(card);
                }
            }
        }

        // Inline Git Diff Peek card: shows the original code from HEAD before a change/deletion.
        if let Some(hunk_idx) = self.git_peek_hunk {
            if let (Some(hunk), Some(layout)) =
                (self.git_hunks.get(hunk_idx).cloned(), &self.last_layout)
            {
                let anchor_y = layout
                    .visible_lines
                    .iter()
                    .find(|vl| vl.line_index == hunk.new_start)
                    .map(|vl| f32::from(vl.origin_y - layout.bounds.origin.y + layout.line_height))
                    .unwrap_or(24.0);
                let avail_w = (f32::from(layout.bounds.size.width)
                    - f32::from(layout.gutter_width)
                    - f32::from(layout.right_strip_width)
                    - 20.0)
                    .max(260.0);
                let peek_w = avail_w.min(640.0);
                let local_x = f32::from(layout.gutter_width) + 8.0;
                let max_h = 240.0_f32;
                let view_h = f32::from(layout.bounds.size.height);
                let local_y = if anchor_y + max_h + 12.0 > view_h {
                    (anchor_y - f32::from(layout.line_height) - max_h - 6.0).max(8.0)
                } else {
                    anchor_y.max(8.0)
                };

                let (kind_label, accent_hex) = match hunk.kind {
                    GutterMark::Modified => ("Modified", 0x0c7d9du32),
                    GutterMark::Deleted => ("Deleted", 0x94151bu32),
                    GutterMark::Added => ("Added", 0x587c0cu32),
                };
                let range_label = if hunk.old_lines.is_empty() {
                    format!("Line {}", hunk.new_start + 1)
                } else if hunk.old_lines.len() == 1 {
                    format!("HEAD line {}", hunk.old_start + 1)
                } else {
                    format!(
                        "HEAD lines {}–{}",
                        hunk.old_start + 1,
                        hunk.old_start + hunk.old_lines.len()
                    )
                };

                let mut body = div()
                    .id("git-peek-body")
                    .max_h(px(190.0))
                    .overflow_y_scroll()
                    .py(px(4.0))
                    .flex()
                    .flex_col()
                    .text_size(px(12.0));
                if hunk.old_lines.is_empty() {
                    body = body.child(
                        div()
                            .px(px(10.0))
                            .py(px(6.0))
                            .text_color(hsla(theme.muted_fg))
                            .child("Added lines (no previous code in HEAD)."),
                    );
                } else {
                    let del_bg = gpui::Hsla::from(rgb(0x94151b)).opacity(0.22);
                    let del_fg = gpui::Hsla::from(rgb(0xf48771));
                    for (i, orig_line) in hunk.old_lines.iter().enumerate() {
                        body = body.child(
                            div()
                                .w_full()
                                .px(px(10.0))
                                .py(px(1.5))
                                .bg(del_bg)
                                .flex()
                                .items_start()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .w(px(36.0))
                                        .flex_shrink_0()
                                        .text_color(hsla(theme.line_number))
                                        .child(format!("{}", hunk.old_start + i + 1)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_color(del_fg)
                                        .child("-"),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_color(hsla(theme.editor_fg))
                                        .child(orig_line.clone()),
                                ),
                        );
                    }
                }

                let peek_card = div()
                    .id("editor-git-peek")
                    .absolute()
                    .left(px(local_x))
                    .top(px(local_y))
                    .w(px(peek_w))
                    .bg(hsla(theme.palette_bg))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(gpui::Hsla::from(rgb(accent_hex)))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .h(px(28.0))
                            .px(px(10.0))
                            .bg(hsla(theme.sidebar_bg))
                            .border_b_1()
                            .border_color(hsla(theme.panel_border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.0))
                                            .rounded(px(3.0))
                                            .bg(gpui::Hsla::from(rgb(accent_hex)).opacity(0.25))
                                            .text_size(px(10.5))
                                            .text_color(hsla(theme.editor_fg))
                                            .child(kind_label),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(hsla(theme.muted_fg))
                                            .child(range_label),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .children((!self.read_only).then(|| {
                                        div()
                                            .id("git-peek-revert")
                                            .px(px(7.0))
                                            .py(px(2.0))
                                            .rounded(px(3.0))
                                            .cursor(CursorStyle::PointingHand)
                                            .text_size(px(11.0))
                                            .text_color(hsla(theme.tab_active_top_border))
                                            .hover(|s| s.bg(hsla(theme.selection_bg)))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _e, _w, cx| {
                                                    cx.stop_propagation();
                                                    this.revert_git_hunk(hunk_idx, cx);
                                                }),
                                            )
                                            .child("Revert")
                                    }))
                                    .child(
                                        div()
                                            .id("git-peek-close")
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(3.0))
                                            .cursor(CursorStyle::PointingHand)
                                            .text_size(px(12.0))
                                            .text_color(hsla(theme.muted_fg))
                                            .hover(|s| s.bg(hsla(theme.selection_bg)))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _e, _w, cx| {
                                                    cx.stop_propagation();
                                                    this.git_peek_hunk = None;
                                                    cx.notify();
                                                }),
                                            )
                                            .child("×"),
                                    ),
                            ),
                    )
                    .child(body);

                viewport = viewport.child(peek_card);
            }
        }

        div()
            .id("editor-root")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .bg(hsla(theme.editor_bg))
            .on_action(cx.listener(Self::on_backspace))
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_delete_word_left))
            .on_action(cx.listener(Self::on_delete_word_right))
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_tab))
            .on_action(cx.listener(Self::on_outdent))
            .on_action(cx.listener(|this, _: &MoveLeft, w, cx| {
                this.inline_completions.clear();
                this.move_cursor(Motion::Left, false, w, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveRight, w, cx| {
                this.inline_completions.clear();
                this.move_cursor(Motion::Right, false, w, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveUp, w, cx| {
                if !this.inline_completions.is_empty() {
                    this.inline_selected = this.inline_selected.saturating_sub(1);
                    cx.notify();
                } else {
                    this.move_cursor(Motion::Up, false, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &MoveDown, w, cx| {
                if !this.inline_completions.is_empty() {
                    this.inline_selected =
                        (this.inline_selected + 1).min(this.inline_completions.len() - 1);
                    cx.notify();
                } else {
                    this.move_cursor(Motion::Down, false, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectLeft, w, cx| {
                this.move_cursor(Motion::Left, true, w, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectRight, w, cx| {
                this.move_cursor(Motion::Right, true, w, cx)
            }))
            .on_action(
                cx.listener(|this, _: &SelectUp, w, cx| this.move_cursor(Motion::Up, true, w, cx)),
            )
            .on_action(cx.listener(|this, _: &SelectDown, w, cx| {
                this.move_cursor(Motion::Down, true, w, cx)
            }))
            .on_action(cx.listener(|this, _: &WordLeft, w, cx| {
                this.move_cursor(Motion::WordLeft, false, w, cx)
            }))
            .on_action(cx.listener(|this, _: &WordRight, w, cx| {
                this.move_cursor(Motion::WordRight, false, w, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectWordLeft, w, cx| {
                this.move_cursor(Motion::WordLeft, true, w, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectWordRight, w, cx| {
                this.move_cursor(Motion::WordRight, true, w, cx)
            }))
            .on_action(cx.listener(|this, _: &LineStart, w, cx| {
                this.move_cursor(Motion::LineStart, false, w, cx)
            }))
            .on_action(cx.listener(|this, _: &LineEnd, w, cx| {
                this.move_cursor(Motion::LineEnd, false, w, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectLineStart, w, cx| {
                this.move_cursor(Motion::LineStart, true, w, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectLineEnd, w, cx| {
                this.move_cursor(Motion::LineEnd, true, w, cx)
            }))
            .on_action(cx.listener(|this, _: &DocStart, w, cx| {
                this.move_cursor(Motion::DocStart, false, w, cx)
            }))
            .on_action(
                cx.listener(|this, _: &DocEnd, w, cx| {
                    this.move_cursor(Motion::DocEnd, false, w, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &SelectDocStart, w, cx| {
                this.move_cursor(Motion::DocStart, true, w, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectDocEnd, w, cx| {
                this.move_cursor(Motion::DocEnd, true, w, cx)
            }))
            .on_action(cx.listener(|this, _: &PageUp, _w, cx| this.page_scroll(-1, cx)))
            .on_action(cx.listener(|this, _: &PageDown, _w, cx| this.page_scroll(1, cx)))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_save))
            .child(viewport)
    }
}

const UTF16_CHUNK: usize = 8192;

fn byte_to_utf16(buf: &Buffer, byte_offset: usize) -> usize {
    let target = byte_offset.min(buf.len());
    let mut pos = 0;
    let mut utf16 = 0;
    while pos < target {
        let mut end = (pos + UTF16_CHUNK).min(target);
        if end < buf.len() && buf.slice(end..end).is_err() {
            end = buf.prev_boundary(end);
        }
        if end <= pos {
            end = buf.next_boundary(pos).min(target);
        }
        if let Ok(chunk) = buf.slice(pos..end) {
            utf16 += chunk.encode_utf16().count();
        }
        pos = end;
    }
    utf16
}

fn utf16_to_byte(buf: &Buffer, utf16_offset: usize) -> usize {
    let len = buf.len();
    let mut pos = 0;
    let mut remaining = utf16_offset;
    while pos < len && remaining > 0 {
        let mut end = (pos + UTF16_CHUNK).min(len);
        if end < len && buf.slice(end..end).is_err() {
            end = buf.prev_boundary(end);
        }
        if end <= pos {
            end = buf.next_boundary(pos);
        }
        if let Ok(chunk) = buf.slice(pos..end) {
            for ch in chunk.chars() {
                let units = ch.len_utf16();
                if remaining < units {
                    return pos;
                }
                remaining -= units;
                pos += ch.len_utf8();
                if remaining == 0 {
                    return pos;
                }
            }
        } else {
            break;
        }
    }
    pos
}

fn is_bracket(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}')
}

fn closing_pair(ch: char) -> Option<char> {
    match ch {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' => Some('"'),
        '\'' => Some('\''),
        '`' => Some('`'),
        _ => None,
    }
}

fn is_closing_delimiter(ch: char) -> bool {
    matches!(ch, ')' | ']' | '}' | '"' | '\'' | '`')
}

/// If `before_cursor` ends with an opening HTML/JSX tag like `<div className="a">`
/// (and is not closing `</...`, self-closing `/>`, or a void HTML element), returns
/// the tag name.
fn unclosed_opening_tag(before_cursor: &str) -> Option<String> {
    let trimmed = before_cursor.trim_end();
    if !trimmed.ends_with('>') || trimmed.ends_with("/>") || trimmed.ends_with("-->") {
        return None;
    }
    let open_idx = trimmed.rfind('<')?;
    let inside = &trimmed[open_idx + 1..trimmed.len() - 1];
    if inside.is_empty()
        || inside.starts_with('/')
        || inside.starts_with('!')
        || inside.starts_with('?')
    {
        return None;
    }
    let tag: String = inside
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        .collect();
    if tag.is_empty() || !tag.chars().next().unwrap().is_ascii_alphabetic() {
        return None;
    }
    let void_tags = [
        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
        "source", "track", "wbr",
    ];
    if void_tags.contains(&tag.to_ascii_lowercase().as_str()) {
        return None;
    }
    Some(tag)
}

fn utf16_in_str_to_byte(s: &str, utf16_offset: usize) -> usize {
    let mut byte_idx = 0;
    let mut remaining = utf16_offset;
    for ch in s.chars() {
        let units = ch.len_utf16();
        if remaining < units {
            break;
        }
        remaining -= units;
        byte_idx += ch.len_utf8();
        if remaining == 0 {
            break;
        }
    }
    byte_idx
}

/// Number of context lines kept visible above/below the cursor while navigating.
const CURSOR_SCROLLOFF_LINES: f32 = 3.0;

fn cursor_scroll_margin(line_h: f32, viewport_h: f32) -> f32 {
    let max_margin = ((viewport_h - line_h).max(0.0)) * 0.4;
    (line_h * CURSOR_SCROLLOFF_LINES).min(max_margin)
}

fn compute_cursor_scroll_y_from_visual_top(
    current_scroll_y: f32,
    visual_top: f32,
    line_h: f32,
    viewport_h: f32,
    content_h: f32,
) -> f32 {
    let margin = cursor_scroll_margin(line_h, viewport_h);
    let top_threshold = TOP_PADDING_PX + margin;
    let bottom_threshold = viewport_h - margin;
    let visual_bottom = visual_top + line_h;

    let mut next = current_scroll_y;
    if visual_top < top_threshold {
        next -= top_threshold - visual_top;
    } else if visual_bottom > bottom_threshold {
        next += visual_bottom - bottom_threshold;
    }
    let max_scroll = (content_h - viewport_h).max(0.0);
    next.clamp(0.0, max_scroll)
}

fn compute_cursor_scroll_y(
    current_scroll_y: f32,
    primary_line: usize,
    line_h: f32,
    viewport_h: f32,
    content_h: f32,
) -> f32 {
    let visual_top = TOP_PADDING_PX + line_h * primary_line as f32 - current_scroll_y;
    compute_cursor_scroll_y_from_visual_top(
        current_scroll_y,
        visual_top,
        line_h,
        viewport_h,
        content_h,
    )
}

/// Advances smooth wheel scrolling one ~16ms frame toward `target`.
/// Returns `(next_scroll_y, done)`.
fn step_smooth_scroll(current: f32, target: f32) -> (f32, bool) {
    let diff = target - current;
    if diff.abs() <= 0.5 {
        return (target, true);
    }
    let step = (diff * 0.30).abs().max(0.5).copysign(diff);
    let next = current + step;
    if (target - next).abs() <= 0.5 || (target - next).signum() != diff.signum() {
        (target, true)
    } else {
        (next, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_byte_roundtrip_handles_multibyte_and_surrogates() {
        // 'a' (1B, 1 u16), 'é' (2B, 1 u16), '中' (3B, 1 u16), '🦀' (4B, 2 u16), 'z' (1B, 1 u16)
        let buf = Buffer::from_text("aé中🦀z");
        let expected = [(0usize, 0usize), (1, 1), (3, 2), (6, 3), (10, 5), (11, 6)];
        for (byte_off, utf16_off) in expected {
            assert_eq!(byte_to_utf16(&buf, byte_off), utf16_off);
            assert_eq!(utf16_to_byte(&buf, utf16_off), byte_off);
        }
        // Clamping past end returns buffer len.
        assert_eq!(utf16_to_byte(&buf, 999), buf.len());
    }

    #[test]
    fn all_editor_keybindings_parse() {
        let bindings = editor_keybindings();
        assert!(!bindings.is_empty());
    }

    #[test]
    fn cursor_scroll_reveals_text_early_when_moving_up_and_down() {
        let line_h = LINE_HEIGHT_PX * 1.25;
        let viewport_h = line_h * 20.0;
        let content_h = TOP_PADDING_PX * 2.0 + line_h * 200.0;

        // Scrolled down to line 50; moving cursor to line 52 (within 3-line top margin)
        // must immediately scroll up so lines above are revealed in time.
        let current = line_h * 50.0;
        let up_scroll = compute_cursor_scroll_y(current, 52, line_h, viewport_h, content_h);
        assert!(up_scroll < current);
        let visual_top = TOP_PADDING_PX + line_h * 52.0 - up_scroll;
        assert!(visual_top >= TOP_PADDING_PX + line_h * 3.0 - 0.1);

        // Moving cursor near bottom (line 68) scrolls down with bottom margin.
        let down_scroll = compute_cursor_scroll_y(current, 68, line_h, viewport_h, content_h);
        assert!(down_scroll > current);
        let visual_bottom = TOP_PADDING_PX + line_h * 69.0 - down_scroll;
        assert!(visual_bottom <= viewport_h - line_h * 3.0 + 0.1);
    }

    #[test]
    fn smooth_scroll_converges_monotonically_to_target() {
        let mut cur = 0.0_f32;
        let target = 150.0_f32;
        let mut steps = 0;
        loop {
            let (next, done) = step_smooth_scroll(cur, target);
            assert!(next > cur && next <= target);
            cur = next;
            steps += 1;
            if done {
                break;
            }
            assert!(steps < 60, "smooth scroll did not converge");
        }
        assert_eq!(cur, target);
    }

    #[test]
    fn smooth_scroll_exits_when_target_is_clamped_to_shrunk_max() {
        let shrunk_max = 100.0_f32;
        let target = 250.0_f32.clamp(0.0, shrunk_max);
        let (next, done) = step_smooth_scroll(100.0, target);
        assert!(done);
        assert_eq!(next, shrunk_max);
    }

    #[test]
    fn cursor_scroll_from_diff_line_does_not_jump_to_top() {
        let line_h = LINE_HEIGHT_PX;
        let viewport_h = line_h * 25.0;
        let content_h = TOP_PADDING_PX * 2.0 + line_h * 300.0;
        let diff_line = 180usize;
        let initial_scroll = TOP_PADDING_PX + line_h * (diff_line.saturating_sub(3)) as f32;

        // Moving down one line from the diff line keeps the viewport near the diff,
        // never jumping back to line 0.
        let after_down =
            compute_cursor_scroll_y(initial_scroll, diff_line + 1, line_h, viewport_h, content_h);
        assert!(
            (after_down - initial_scroll).abs() <= line_h + 0.1,
            "expected scroll near {initial_scroll}, got {after_down}"
        );
    }
}
