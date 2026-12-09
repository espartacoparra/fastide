//! TUI editor state wrapping `text_core::Buffer` and `SelectionSet`.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use git::{BlameLine, GutterBaseline, GutterMark};
use lsp_client::Diagnostic;
use syntax::Language;
use text_core::{Buffer, Motion, SelectionSet};

pub struct TuiEditor {
    pub buffer: Buffer,
    pub selections: SelectionSet,
    pub file_path: Option<PathBuf>,
    pub language: Language,
    pub scroll_y: usize,
    pub scroll_x: usize,
    pub git_markers: HashMap<usize, GutterMark>,
    pub git_baseline: Option<GutterBaseline>,
    pub blame_lines: HashMap<usize, BlameLine>,
    pub diagnostics: Vec<Diagnostic>,
    pub find_matches: Vec<Range<usize>>,
    pub find_index: usize,
    pub edit_version: u64,
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub status_message: Option<String>,
}

impl TuiEditor {
    pub fn open(file_path: Option<PathBuf>) -> Self {
        let (buffer, status_message) = match &file_path {
            Some(path) if path.exists() => match Buffer::from_file(path) {
                Ok(buf) => (buf, None),
                Err(err) => (Buffer::new(), Some(format!("Open failed: {err}"))),
            },
            Some(_) => (Buffer::new(), Some("New file".to_string())),
            None => (Buffer::new(), None),
        };
        let language = Language::from_path(file_path.as_deref());
        Self {
            buffer,
            selections: SelectionSet::new(),
            file_path,
            language,
            scroll_y: 0,
            scroll_x: 0,
            git_markers: HashMap::new(),
            git_baseline: None,
            blame_lines: HashMap::new(),
            diagnostics: Vec::new(),
            find_matches: Vec::new(),
            find_index: 0,
            edit_version: 0,
            tab_size: 4,
            insert_spaces: true,
            status_message,
        }
    }

    pub fn title(&self) -> String {
        match &self.file_path {
            Some(p) => p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Untitled")
                .to_string(),
            None => "Untitled".to_string(),
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.buffer.is_dirty()
    }

    pub fn file_path(&self) -> Option<&Path> {
        self.file_path.as_deref()
    }

    pub fn cursor_line_col(&self) -> (usize, usize) {
        let head = self.selections.primary().head.min(self.buffer.len());
        let line = self.buffer.line_index(head);
        let col = self.buffer.column(head);
        (line, col)
    }

    pub fn goto_line_col(&mut self, line: usize, col: usize) {
        let total = self.buffer.line_count();
        let target_line = line.min(total.saturating_sub(1));
        let offset = self.buffer.offset_at_line_col(target_line, col);
        self.buffer.break_undo_group();
        self.selections.set_cursor(offset);
    }

    pub fn move_cursor(&mut self, motion: Motion, extend: bool) {
        self.buffer.break_undo_group();
        self.selections.move_all(&self.buffer, motion, extend);
    }

    pub fn page_move(&mut self, rows: isize, extend: bool) {
        self.buffer.break_undo_group();
        let (line, col) = self.cursor_line_col();
        let total = self.buffer.line_count();
        let new_line = if rows < 0 {
            line.saturating_sub(rows.unsigned_abs())
        } else {
            (line + rows as usize).min(total.saturating_sub(1))
        };
        let offset = self.buffer.offset_at_line_col(new_line, col);
        if extend {
            self.selections.extend_primary_to(offset);
        } else {
            self.selections.set_cursor(offset);
        }
    }

    pub fn click_at(&mut self, line: usize, col: usize, extend: bool) {
        let total = self.buffer.line_count();
        let target_line = line.min(total.saturating_sub(1));
        let offset = self.buffer.offset_at_line_col(target_line, col);
        self.buffer.break_undo_group();
        if extend {
            self.selections.extend_primary_to(offset);
        } else {
            self.selections.set_cursor(offset);
        }
    }

    pub fn insert_text(&mut self, text: &str) {
        if self.selections.insert(&mut self.buffer, text).is_ok() {
            self.edit_version = self.edit_version.wrapping_add(1);
        }
    }

    pub fn insert_newline(&mut self) {
        // Preserve leading indentation of the current line.
        let head = self.selections.primary().head.min(self.buffer.len());
        let line_start = self.buffer.line_start(head);
        let line_prefix = self.buffer.slice(line_start..head).unwrap_or_default();
        let indent: String = line_prefix
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let mut insertion = String::with_capacity(1 + indent.len());
        insertion.push('\n');
        insertion.push_str(&indent);
        self.buffer.break_undo_group();
        self.insert_text(&insertion);
    }

    pub fn insert_tab(&mut self) {
        if self.insert_spaces {
            let spaces = " ".repeat(self.tab_size);
            self.insert_text(&spaces);
        } else {
            self.insert_text("\t");
        }
    }

    pub fn backspace(&mut self) {
        if self.selections.delete_backward(&mut self.buffer).is_ok() {
            self.edit_version = self.edit_version.wrapping_add(1);
        }
    }

    pub fn delete(&mut self) {
        if self.selections.delete_forward(&mut self.buffer).is_ok() {
            self.edit_version = self.edit_version.wrapping_add(1);
        }
    }

    pub fn undo(&mut self) -> bool {
        if self.buffer.undo() {
            let clamped = self.selections.primary().head.min(self.buffer.len());
            self.selections.set_cursor(clamped);
            self.edit_version = self.edit_version.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if self.buffer.redo() {
            let clamped = self.selections.primary().head.min(self.buffer.len());
            self.selections.set_cursor(clamped);
            self.edit_version = self.edit_version.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub fn select_all(&mut self) {
        self.selections.select_all(&self.buffer);
    }

    pub fn selected_text(&self) -> String {
        self.selections.selected_text(&self.buffer)
    }

    pub fn save(&mut self) -> Result<PathBuf, String> {
        let Some(path) = self.file_path.clone() else {
            return Err("No file path (use Save As from Command Palette)".to_string());
        };
        self.buffer
            .save(&path)
            .map_err(|e| format!("Save failed: {e}"))?;
        self.status_message = Some(format!("Saved {}", self.title()));
        Ok(path)
    }

    /// Replaces the full document buffer (used by async formatters), clamping
    /// selections safely and optionally persisting the formatted file to disk.
    pub fn replace_document_text(&mut self, new_text: &str, save_to_disk: bool) -> bool {
        if self.buffer.text() == new_text {
            return false;
        }
        let old_len = self.buffer.len();
        if self.buffer.replace(0..old_len, new_text).is_err() {
            return false;
        }
        self.selections.clamp(&self.buffer);
        self.edit_version = self.edit_version.wrapping_add(1);
        if save_to_disk {
            if let Some(path) = self.file_path.clone() {
                let _ = self.buffer.save(&path);
            }
        }
        true
    }

    pub fn save_as(&mut self, path: PathBuf) -> Result<(), String> {
        self.buffer
            .save(&path)
            .map_err(|e| format!("Save failed: {e}"))?;
        self.language = Language::from_path(Some(&path));
        self.file_path = Some(path);
        self.status_message = Some(format!("Saved {}", self.title()));
        Ok(())
    }

    pub fn update_find(&mut self, query: &str) -> (usize, usize) {
        self.find_matches.clear();
        self.find_index = 0;
        if query.is_empty() {
            return (0, 0);
        }
        let haystack = self.buffer.text();
        let needle = query.to_lowercase();
        let hay_lower = haystack.to_lowercase();
        if hay_lower.len() == haystack.len() {
            let mut start = 0;
            while let Some(pos) = hay_lower[start..].find(&needle) {
                let abs = start + pos;
                let end = abs + needle.len();
                self.find_matches.push(abs..end);
                start = end.max(abs + 1);
                if self.find_matches.len() >= 2_000 {
                    break;
                }
            }
        } else {
            let mut start = 0;
            while let Some(pos) = haystack[start..].find(query) {
                let abs = start + pos;
                let end = abs + query.len();
                self.find_matches.push(abs..end);
                start = end.max(abs + 1);
                if self.find_matches.len() >= 2_000 {
                    break;
                }
            }
        }
        if let Some(first) = self.find_matches.first().cloned() {
            self.selections.set_selection(first.start, first.end);
            (1, self.find_matches.len())
        } else {
            (0, 0)
        }
    }

    pub fn find_step(&mut self, backward: bool) {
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
    }

    pub fn replace_current(&mut self, query: &str, replacement: &str) -> usize {
        if self.find_matches.is_empty() {
            self.update_find(query);
        }
        if let Some(range) = self.find_matches.get(self.find_index).cloned() {
            self.buffer.break_undo_group();
            if self.buffer.replace(range.clone(), replacement).is_ok() {
                self.selections.set_cursor(range.start + replacement.len());
                self.edit_version = self.edit_version.wrapping_add(1);
                let (_, total) = self.update_find(query);
                return total;
            }
        }
        self.find_matches.len()
    }

    pub fn replace_all(&mut self, query: &str, replacement: &str) -> usize {
        self.update_find(query);
        let matches = self.find_matches.clone();
        let count = matches.len();
        if count == 0 {
            return 0;
        }
        self.buffer.begin_group();
        for range in matches.into_iter().rev() {
            let _ = self.buffer.replace(range, replacement);
        }
        self.buffer.end_group();
        self.edit_version = self.edit_version.wrapping_add(1);
        self.find_matches.clear();
        self.find_matches.shrink_to_fit();
        self.find_index = 0;
        let clamped = self.selections.primary().head.min(self.buffer.len());
        self.selections.set_cursor(clamped);
        count
    }

    pub fn clear_find(&mut self) {
        self.find_matches.clear();
        self.find_matches.shrink_to_fit();
        self.find_index = 0;
    }

    pub fn ensure_cursor_visible(&mut self, viewport_rows: usize, viewport_cols: usize) {
        let (line, col) = self.cursor_line_col();
        let rows = viewport_rows.max(1);
        let cols = viewport_cols.max(1);
        if line < self.scroll_y {
            self.scroll_y = line;
        } else if line >= self.scroll_y + rows {
            self.scroll_y = line + 1 - rows;
        }
        if col < self.scroll_x {
            self.scroll_x = col;
        } else if col >= self.scroll_x + cols {
            self.scroll_x = col + 1 - cols;
        }
    }

    pub fn release_inactive_caches(&mut self, clear_find: bool) {
        if clear_find && !self.find_matches.is_empty() {
            self.clear_find();
        }
    }
}
