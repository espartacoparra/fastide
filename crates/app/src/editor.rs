use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::OnceLock;

use git::{
    gutter_markers_from_baseline, BlameLine, GutterBaseline, GutterMark, MAX_LIVE_DIFF_BYTES,
};
use gpui::{
    actions, div, px, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable,
    Font, FontFallbacks, FontFeatures, FontStyle, FontWeight, InteractiveElement, IntoElement,
    KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, Render, ScrollDelta, ScrollEvent, SharedString, Styled, UTF16Selection, Window,
};
use lsp_client::Diagnostic;
use syntax::Language;
use text_core::{Buffer, Motion, Selection, SelectionSet};

use crate::editor_element::{EditorElement, EditorLayout, LINE_HEIGHT_PX, TOP_PADDING_PX};
use crate::theme::hsla;
use theme::Theme;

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

impl gpui::EventEmitter<EditorEvent> for EditorView {}

pub struct EditorView {
    pub(crate) buffer: Buffer,
    pub(crate) selections: SelectionSet,
    pub(crate) file_path: Option<PathBuf>,
    pub(crate) language: Language,
    pub(crate) git_markers: HashMap<usize, GutterMark>,
    pub(crate) git_baseline: Option<GutterBaseline>,
    pub(crate) blame_lines: HashMap<usize, BlameLine>,
    git_markers_revision: u64,
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) find_matches: Vec<Range<usize>>,
    pub(crate) find_index: usize,
    pub(crate) find_case_sensitive: bool,
    pub(crate) find_whole_word: bool,
    pub(crate) find_regex: bool,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) scroll_y: Pixels,
    pub(crate) scroll_x: Pixels,
    pub(crate) marked_range: Option<Range<usize>>,
    pub(crate) last_layout: Option<EditorLayout>,
    pub(crate) font_scale: f32,
    pub(crate) word_wrap: bool,
    pub(crate) tab_size: usize,
    pub(crate) insert_spaces: bool,
    pub(crate) trim_trailing_whitespace_on_save: bool,
    pub(crate) edit_version: u64,
    pub(crate) theme: Theme,
    pub(crate) error_lens_enabled: bool,
    inline_completions: Vec<lsp_client::CompletionItem>,
    inline_selected: usize,
    hover_text: Option<String>,
    is_selecting: bool,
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
            git_markers: HashMap::new(),
            git_baseline: None,
            blame_lines: HashMap::new(),
            git_markers_revision: 0,
            diagnostics: Vec::new(),
            find_matches: Vec::new(),
            find_index: 0,
            find_case_sensitive: false,
            find_whole_word: false,
            find_regex: false,
            focus_handle,
            scroll_y: px(0.0),
            scroll_x: px(0.0),
            marked_range: None,
            last_layout: None,
            font_scale: 1.0,
            word_wrap: true,
            tab_size: 4,
            insert_spaces: true,
            trim_trailing_whitespace_on_save: false,
            edit_version: 0,
            theme: Theme::dark_plus(),
            error_lens_enabled: true,
            inline_completions: Vec::new(),
            inline_selected: 0,
            hover_text: None,
            is_selecting: false,
            status_message,
        }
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
        self.buffer.revision()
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
                cx.notify();
                return;
            }
        }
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
        if self.git_markers != markers {
            self.git_markers = markers;
            cx.notify();
            return true;
        }
        false
    }

    pub fn set_diagnostics(&mut self, diags: Vec<Diagnostic>, cx: &mut Context<Self>) {
        self.diagnostics = diags;
        cx.notify();
    }

    pub fn set_blame_lines(&mut self, blame: HashMap<usize, BlameLine>, cx: &mut Context<Self>) {
        self.blame_lines = blame;
        cx.notify();
    }

    pub fn set_find_options(
        &mut self,
        case_sensitive: bool,
        whole_word: bool,
        use_regex: bool,
        query: &str,
        cx: &mut Context<Self>,
    ) {
        self.find_case_sensitive = case_sensitive;
        self.find_whole_word = whole_word;
        self.find_regex = use_regex;
        self.update_find(query, cx);
    }

    pub fn update_find(&mut self, query: &str, cx: &mut Context<Self>) -> (usize, usize) {
        self.find_matches.clear();
        self.find_index = 0;
        if !query.is_empty() {
            let text = self.buffer.text();
            let bytes = text.as_bytes();
            let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
            if self.find_regex {
                if let Ok(re) = regex::RegexBuilder::new(query)
                    .case_insensitive(!self.find_case_sensitive)
                    .build()
                {
                    for m in re.find_iter(&text) {
                        let start = m.start();
                        let end = m.end();
                        if end <= start {
                            continue;
                        }
                        let word_ok = !self.find_whole_word
                            || ((start == 0 || !is_word(bytes[start - 1]))
                                && (end >= bytes.len() || !is_word(bytes[end])));
                        if word_ok && self.buffer.slice(start..end).is_ok() {
                            self.find_matches.push(start..end);
                        }
                        if self.find_matches.len() >= 2_000 {
                            break;
                        }
                    }
                }
            } else {
                let (haystack, needle) = if self.find_case_sensitive {
                    (text.clone(), query.to_string())
                } else {
                    (text.to_lowercase(), query.to_lowercase())
                };
                let mut pos = 0;
                while let Some(rel) = haystack[pos..].find(&needle) {
                    let start = pos + rel;
                    let end = (start + query.len()).min(text.len());
                    let word_ok = !self.find_whole_word
                        || ((start == 0 || !is_word(bytes[start - 1]))
                            && (end >= bytes.len() || !is_word(bytes[end])));
                    if word_ok && self.buffer.slice(start..end).is_ok() {
                        self.find_matches.push(start..end);
                    }
                    pos = start + needle.len().max(1);
                    if self.find_matches.len() >= 2_000 {
                        break;
                    }
                }
            }
        }
        cx.notify();
        (
            if self.find_matches.is_empty() { 0 } else { 1 },
            self.find_matches.len(),
        )
    }

    pub fn find_step(&mut self, backward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_matches.is_empty() {
            return;
        }
        if backward {
            self.find_index = if self.find_index == 0 {
                self.find_matches.len() - 1
            } else {
                self.find_index - 1
            };
        } else {
            self.find_index = (self.find_index + 1) % self.find_matches.len();
        }
        let range = self.find_matches[self.find_index].clone();
        self.selections.set_selection(range.start, range.end);
        self.ensure_cursor_visible();
        window.notify_text_selection_changed(&self.focus_handle);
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

    pub fn replace_current(
        &mut self,
        query: &str,
        replacement: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find_matches.is_empty() {
            return;
        }
        let range = self.find_matches[self.find_index % self.find_matches.len()].clone();
        self.buffer.break_undo_group();
        if self.buffer.replace(range.clone(), replacement).is_ok() {
            self.selections.set_cursor(range.start + replacement.len());
            self.update_find(query, cx);
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    pub fn replace_all(
        &mut self,
        query: &str,
        replacement: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find_matches.is_empty() {
            return;
        }
        self.buffer.begin_group();
        for range in self.find_matches.clone().into_iter().rev() {
            let _ = self.buffer.replace(range, replacement);
        }
        self.buffer.end_group();
        self.selections.clamp(&self.buffer);
        self.update_find(query, cx);
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn clear_find(&mut self, cx: &mut Context<Self>) {
        if !self.find_matches.is_empty() {
            self.find_matches.clear();
            self.find_index = 0;
            cx.notify();
        }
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
        self.marked_range = None;
        self.selections.move_lines(&mut self.buffer, up);
        self.status_message = None;
        self.ensure_cursor_visible();
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn copy_lines(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.selections.copy_lines(&mut self.buffer, up);
        self.status_message = None;
        self.ensure_cursor_visible();
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn toggle_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        self.marked_range = None;
        self.selections.indent_lines(&mut self.buffer, outdent);
        self.status_message = None;
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn insert_line_below(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.selections.insert_line_below(&mut self.buffer);
        self.status_message = None;
        self.ensure_cursor_visible();
        self.sync_window_title(window);
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn insert_line_above(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        self.scroll_y += px(delta as f32 * LINE_HEIGHT_PX);
        if let Some(layout) = &self.last_layout {
            self.scroll_y = self.clamped_scroll_y(layout.bounds.size.height);
        } else {
            self.scroll_y = self.scroll_y.max(px(0.0));
        }
        cx.notify();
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

    /// Replaces the typed identifier prefix at the cursor with `label`.
    pub fn accept_completion(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (range, _) = self.word_prefix_at_cursor();
        self.marked_range = None;
        self.inline_completions.clear();
        self.inline_selected = 0;
        self.buffer.break_undo_group();
        if self.buffer.replace(range.clone(), label).is_ok() {
            self.selections.set_cursor(range.start + label.len());
            self.edit_version = self.edit_version.wrapping_add(1);
            self.status_message = None;
            self.ensure_cursor_visible();
            self.sync_window_title(window);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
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
        if changed {
            cx.notify();
        }
        changed
    }

    pub fn show_hover(&mut self, text: String, cx: &mut Context<Self>) {
        self.hover_text = Some(text);
        cx.notify();
    }

    pub fn show_inline_completions(
        &mut self,
        mut items: Vec<lsp_client::CompletionItem>,
        cx: &mut Context<Self>,
    ) {
        items.truncate(12);
        self.inline_completions = items;
        self.inline_selected = 0;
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

    fn refresh_inline_completions(&mut self) {
        if self.selections.len() != 1 || !self.selections.primary().is_empty() {
            self.inline_completions.clear();
            self.inline_selected = 0;
            return;
        }
        let (_, prefix) = self.word_prefix_at_cursor();
        if prefix.len() >= 2 {
            let mut items = self.local_completions(&prefix);
            items.truncate(8);
            self.inline_completions = items;
            self.inline_selected = 0;
        } else {
            self.inline_completions.clear();
            self.inline_selected = 0;
        }
    }

    /// Instant local completions combining buffer identifiers + language-specific
    /// keywords, React/TS/JS APIs, HTML tags/attributes, and CSS properties.
    pub fn local_completions(&self, prefix: &str) -> Vec<lsp_client::CompletionItem> {
        let prefix_lc = prefix.to_ascii_lowercase();
        let mut seen = std::collections::HashSet::new();
        let mut items = Vec::new();

        let mut push = |label: &str, detail: &str| {
            if label.len() <= 1 || label == prefix {
                return;
            }
            if !prefix_lc.is_empty() && !label.to_ascii_lowercase().contains(&prefix_lc) {
                return;
            }
            if seen.insert(label.to_string()) {
                items.push(lsp_client::CompletionItem {
                    label: label.to_string(),
                    detail: Some(detail.to_string()),
                });
            }
        };

        // 1. Buffer words (always relevant in any language)
        let buf_text = self.buffer.text();
        let mut word_start: Option<usize> = None;
        for (idx, ch) in buf_text.char_indices() {
            let is_word = ch.is_alphanumeric() || matches!(ch, '_' | '$');
            match (word_start, is_word) {
                (None, true) if !ch.is_ascii_digit() => word_start = Some(idx),
                (Some(s), false) => {
                    push(&buf_text[s..idx], "identifier");
                    word_start = None;
                }
                _ => {}
            }
        }
        if let Some(s) = word_start {
            push(&buf_text[s..], "identifier");
        }

        // 2. Language-specific built-ins & snippets
        match self.language {
            Language::TypeScript
            | Language::TypeScriptReact
            | Language::JavaScript
            | Language::JavaScriptReact => {
                for &(kw, det) in TS_JS_COMPLETIONS {
                    push(kw, det);
                }
                if self.language.is_markup_or_jsx() {
                    for &(tag, det) in JSX_HTML_COMPLETIONS {
                        push(tag, det);
                    }
                }
            }
            Language::Html => {
                for &(tag, det) in JSX_HTML_COMPLETIONS {
                    push(tag, det);
                }
            }
            Language::Css => {
                for &(prop, det) in CSS_COMPLETIONS {
                    push(prop, det);
                }
            }
            Language::Rust => {
                for &(kw, det) in RUST_COMPLETIONS {
                    push(kw, det);
                }
            }
            _ => {}
        }

        // Rank prefix matches ahead of substring matches.
        items.sort_by(|a, b| {
            let a_starts = a.label.to_ascii_lowercase().starts_with(&prefix_lc);
            let b_starts = b.label.to_ascii_lowercase().starts_with(&prefix_lc);
            b_starts
                .cmp(&a_starts)
                .then_with(|| a.label.len().cmp(&b.label.len()))
                .then_with(|| a.label.cmp(&b.label))
        });
        items.truncate(40);
        items
    }

    /// Resolves a real installed monospace font family name.
    ///
    /// GPUI's `CosmicTextSystem` looks up font faces by exact family name, so the CSS
    /// generic `"monospace"` fails to match and silently falls back to a proportional UI
    /// font — which breaks terminal column/cursor alignment and TUI box-drawing.
    pub fn mono_font_family() -> SharedString {
        static FAMILY: OnceLock<SharedString> = OnceLock::new();
        FAMILY
            .get_or_init(|| {
                #[cfg(target_os = "linux")]
                {
                    if let Ok(out) = std::process::Command::new("fc-match")
                        .args(["-f", "%{family}", "monospace"])
                        .output()
                    {
                        if out.status.success() {
                            let raw = String::from_utf8_lossy(&out.stdout);
                            if let Some(first) = raw
                                .split(',')
                                .next()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                return SharedString::from(first.to_string());
                            }
                        }
                    }
                    SharedString::from("DejaVu Sans Mono")
                }
                #[cfg(target_os = "macos")]
                {
                    SharedString::from("Menlo")
                }
                #[cfg(target_os = "windows")]
                {
                    SharedString::from("Consolas")
                }
                #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
                {
                    SharedString::from("DejaVu Sans Mono")
                }
            })
            .clone()
    }

    pub fn mono_font() -> Font {
        let primary = Self::mono_font_family();
        let fallbacks = FontFallbacks::from_fonts(vec![
            "MesloLGS Nerd Font Mono".to_string(),
            "JetBrains Mono".to_string(),
            "Noto Sans Mono".to_string(),
            "DejaVu Sans Mono".to_string(),
            "Liberation Mono".to_string(),
            "PowerlineSymbols".to_string(),
            "Noto Color Emoji".to_string(),
        ]);
        Font {
            family: primary,
            features: FontFeatures::default(),
            fallbacks: Some(fallbacks),
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        }
    }

    pub(crate) fn clamped_scroll_y(&self, viewport_height: Pixels) -> Pixels {
        let line_h = LINE_HEIGHT_PX * self.font_scale;
        let content_height =
            px(TOP_PADDING_PX * 2.0) + px(line_h * self.buffer.line_count() as f32);
        let max_scroll = (content_height - viewport_height).max(px(0.0));
        self.scroll_y.clamp(px(0.0), max_scroll)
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
        if viewport_height <= px(0.0) {
            return;
        }
        let primary_line = self.buffer.line_index(self.selections.primary().head);
        let line_top = px(TOP_PADDING_PX + LINE_HEIGHT_PX * primary_line as f32);
        let line_bottom = line_top + px(LINE_HEIGHT_PX);

        if line_top < self.scroll_y {
            self.scroll_y = line_top;
        } else if line_bottom > self.scroll_y + viewport_height {
            self.scroll_y = line_bottom - viewport_height;
        }
        self.scroll_y = self.clamped_scroll_y(viewport_height);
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
        let step = self
            .last_layout
            .as_ref()
            .map(|l| (f32::from(l.bounds.size.height) / LINE_HEIGHT_PX).floor() as usize)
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
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.buffer.break_undo_group();
            self.insert_text(&text, window, cx);
        }
    }

    fn on_save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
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
        let Some(layout) = &self.last_layout else {
            return;
        };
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
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let delta = match event.delta {
            ScrollDelta::Lines(lines) => {
                gpui::point(px(lines.x * 24.0), px(lines.y * LINE_HEIGHT_PX * 3.0))
            }
            ScrollDelta::Pixels(pixels) => pixels,
        };
        self.scroll_y -= delta.y;
        self.scroll_x = (self.scroll_x - delta.x).max(px(0.0));
        if let Some(layout) = &self.last_layout {
            self.scroll_y = self.clamped_scroll_y(layout.bounds.size.height);
        } else {
            self.scroll_y = self.scroll_y.max(px(0.0));
        }
        cx.notify();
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

const TS_JS_COMPLETIONS: &[(&str, &str)] = &[
    ("const", "keyword"),
    ("let", "keyword"),
    ("function", "keyword"),
    ("return", "keyword"),
    ("async", "keyword"),
    ("await", "keyword"),
    ("import", "keyword"),
    ("export", "keyword"),
    ("export default", "snippet"),
    ("interface", "typescript"),
    ("type", "typescript"),
    ("enum", "typescript"),
    ("readonly", "typescript"),
    ("console.log", "method"),
    ("console.error", "method"),
    ("console.warn", "method"),
    ("Promise", "builtin"),
    ("Array", "builtin"),
    ("Object", "builtin"),
    ("Record", "typescript"),
    ("Partial", "typescript"),
    ("Required", "typescript"),
    ("Pick", "typescript"),
    ("Omit", "typescript"),
    ("useState", "react hook"),
    ("useEffect", "react hook"),
    ("useMemo", "react hook"),
    ("useCallback", "react hook"),
    ("useRef", "react hook"),
    ("useContext", "react hook"),
    ("useReducer", "react hook"),
    ("document.querySelector", "dom"),
    ("window", "global"),
    ("fetch", "web api"),
    ("JSON.stringify", "method"),
    ("JSON.parse", "method"),
    ("setTimeout", "global"),
    ("setInterval", "global"),
    ("addEventListener", "method"),
    ("preventDefault", "method"),
    ("stopPropagation", "method"),
];

const JSX_HTML_COMPLETIONS: &[(&str, &str)] = &[
    ("div", "html tag"),
    ("span", "html tag"),
    ("section", "html tag"),
    ("main", "html tag"),
    ("header", "html tag"),
    ("footer", "html tag"),
    ("nav", "html tag"),
    ("article", "html tag"),
    ("button", "html tag"),
    ("input", "html tag"),
    ("form", "html tag"),
    ("label", "html tag"),
    ("select", "html tag"),
    ("option", "html tag"),
    ("textarea", "html tag"),
    ("table", "html tag"),
    ("thead", "html tag"),
    ("tbody", "html tag"),
    ("ul", "html tag"),
    ("ol", "html tag"),
    ("li", "html tag"),
    ("img", "html tag"),
    ("script", "html tag"),
    ("style", "html tag"),
    ("link", "html tag"),
    ("meta", "html tag"),
    ("className", "jsx prop"),
    ("onClick", "jsx event"),
    ("onChange", "jsx event"),
    ("onSubmit", "jsx event"),
    ("onKeyDown", "jsx event"),
    ("placeholder", "attribute"),
    ("disabled", "attribute"),
    ("href", "attribute"),
    ("src", "attribute"),
    ("alt", "attribute"),
    ("children", "react prop"),
];

const CSS_COMPLETIONS: &[(&str, &str)] = &[
    ("display", "css property"),
    ("flex-direction", "css property"),
    ("justify-content", "css property"),
    ("align-items", "css property"),
    ("grid-template-columns", "css property"),
    ("gap", "css property"),
    ("padding", "css property"),
    ("margin", "css property"),
    ("width", "css property"),
    ("height", "css property"),
    ("background-color", "css property"),
    ("color", "css property"),
    ("border", "css property"),
    ("border-radius", "css property"),
    ("font-size", "css property"),
    ("font-weight", "css property"),
    ("font-family", "css property"),
    ("position", "css property"),
    ("overflow", "css property"),
    ("cursor", "css property"),
    ("transition", "css property"),
    ("box-shadow", "css property"),
    ("z-index", "css property"),
];

const RUST_COMPLETIONS: &[(&str, &str)] = &[
    ("fn", "keyword"),
    ("pub", "keyword"),
    ("struct", "keyword"),
    ("enum", "keyword"),
    ("impl", "keyword"),
    ("trait", "keyword"),
    ("match", "keyword"),
    ("Option", "std"),
    ("Result", "std"),
    ("Vec", "std"),
    ("String", "std"),
    ("HashMap", "std"),
    ("println!", "macro"),
    ("format!", "macro"),
    ("unwrap_or_default", "method"),
];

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
}
