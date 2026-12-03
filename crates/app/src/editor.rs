use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use git::GutterMark;
use gpui::{
    actions, div, px, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable,
    Font, FontFeatures, FontStyle, FontWeight, InteractiveElement, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    Render, ScrollDelta, ScrollEvent, SharedString, Styled, UTF16Selection, Window,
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
        Enter,
        Tab,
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
        KeyBinding::new("enter", Enter, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", Tab, Some(KEY_CONTEXT)),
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
    pub(crate) diagnostics: Vec<Diagnostic>,
    pub(crate) find_matches: Vec<Range<usize>>,
    pub(crate) find_index: usize,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) scroll_y: Pixels,
    pub(crate) scroll_x: Pixels,
    pub(crate) marked_range: Option<Range<usize>>,
    pub(crate) last_layout: Option<EditorLayout>,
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
            diagnostics: Vec::new(),
            find_matches: Vec::new(),
            find_index: 0,
            focus_handle,
            scroll_y: px(0.0),
            scroll_x: px(0.0),
            marked_range: None,
            last_layout: None,
            is_selecting: false,
            status_message,
        }
    }

    pub fn buffer_text(&self) -> String {
        self.buffer.text()
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn set_git_markers(&mut self, markers: HashMap<usize, GutterMark>, cx: &mut Context<Self>) {
        self.git_markers = markers;
        cx.notify();
    }

    pub fn set_diagnostics(&mut self, diags: Vec<Diagnostic>, cx: &mut Context<Self>) {
        self.diagnostics = diags;
        cx.notify();
    }

    pub fn update_find(&mut self, query: &str, cx: &mut Context<Self>) -> (usize, usize) {
        self.find_matches.clear();
        self.find_index = 0;
        if !query.is_empty() {
            let text = self.buffer.text();
            let q_lc = query.to_lowercase();
            let text_lc = text.to_lowercase();
            let mut pos = 0;
            while let Some(rel) = text_lc[pos..].find(&q_lc) {
                let start = pos + rel;
                let end = (start + query.len()).min(text.len());
                if self.buffer.slice(start..end).is_ok() {
                    self.find_matches.push(start..end);
                }
                pos = start + q_lc.len().max(1);
                if self.find_matches.len() >= 2_000 {
                    break;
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
            Some("ts" | "tsx") => "TypeScript",
            Some("js" | "jsx" | "mjs") => "JavaScript",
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

    pub fn mono_font() -> Font {
        Font {
            family: SharedString::from("monospace"),
            features: FontFeatures::default(),
            fallbacks: None,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        }
    }

    pub(crate) fn clamped_scroll_y(&self, viewport_height: Pixels) -> Pixels {
        let content_height =
            px(TOP_PADDING_PX * 2.0) + px(LINE_HEIGHT_PX * self.buffer.line_count() as f32);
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

    fn on_enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        self.insert_text("\n", window, cx);
    }

    fn on_tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.insert_text("    ", window, cx);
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
        let text = self.selections.selected_text(&self.buffer);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn on_cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.selections.selected_text(&self.buffer);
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
            self.status_message =
                Some("No file path (pass a path on the command line)".to_string());
            cx.notify();
            return;
        };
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
        if self.selections.insert(&mut self.buffer, text).is_ok() {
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
        let theme = Theme::dark_plus();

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
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_tab))
            .on_action(
                cx.listener(|this, _: &MoveLeft, w, cx| {
                    this.move_cursor(Motion::Left, false, w, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &MoveRight, w, cx| {
                this.move_cursor(Motion::Right, false, w, cx)
            }))
            .on_action(
                cx.listener(|this, _: &MoveUp, w, cx| this.move_cursor(Motion::Up, false, w, cx)),
            )
            .on_action(
                cx.listener(|this, _: &MoveDown, w, cx| {
                    this.move_cursor(Motion::Down, false, w, cx)
                }),
            )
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
            .child(
                div()
                    .flex_1()
                    .size_full()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_scroll(cx.listener(Self::on_scroll))
                    .child(EditorElement::new(cx.entity())),
            )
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
