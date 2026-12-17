use gpui::{div, px, App, ClipboardItem, Div, Hsla, KeyDownEvent, ParentElement, Styled};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextInputOutcome {
    Escape,
    Enter,
    EnterBackward,
    Tab,
    Changed,
    Handled,
    Ignored,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct TextInputState {
    pub text: String,
    pub cursor: usize,
    pub selection_anchor: Option<usize>,
    undo_stack: Vec<(String, usize)>,
    redo_stack: Vec<(String, usize)>,
}

impl TextInputState {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn from_text(value: impl Into<String>) -> Self {
        let text = value.into();
        let cursor = text.len();
        Self {
            text,
            cursor,
            selection_anchor: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub(super) fn set_text(&mut self, value: impl Into<String>) {
        self.text = value.into();
        self.cursor = self.text.len();
        self.selection_anchor = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub(super) fn as_str(&self) -> &str {
        &self.text
    }

    pub(super) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub(super) fn clear(&mut self) {
        if !self.text.is_empty() {
            self.record_undo();
        }
        self.text.clear();
        self.text.shrink_to_fit();
        self.cursor = 0;
        self.selection_anchor = None;
    }

    fn snapshot(&self) -> (String, usize) {
        (self.text.clone(), self.cursor)
    }

    fn record_undo(&mut self) {
        const MAX_UNDO: usize = 100;
        self.undo_stack.push(self.snapshot());
        if self.undo_stack.len() > MAX_UNDO {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub(super) fn undo(&mut self) -> bool {
        let Some((text, cursor)) = self.undo_stack.pop() else {
            return false;
        };
        let current = self.snapshot();
        self.redo_stack.push(current);
        self.text = text;
        self.cursor = self.clamp_boundary(cursor);
        self.selection_anchor = None;
        true
    }

    pub(super) fn redo(&mut self) -> bool {
        let Some((text, cursor)) = self.redo_stack.pop() else {
            return false;
        };
        let current = self.snapshot();
        self.undo_stack.push(current);
        self.text = text;
        self.cursor = self.clamp_boundary(cursor);
        self.selection_anchor = None;
        true
    }

    pub(super) fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        let a = self.clamp_boundary(anchor);
        let b = self.clamp_boundary(self.cursor);
        if a == b {
            None
        } else if a < b {
            Some((a, b))
        } else {
            Some((b, a))
        }
    }

    pub(super) fn selected_text(&self) -> &str {
        match self.selection_range() {
            Some((start, end)) => &self.text[start..end],
            None => "",
        }
    }

    pub(super) fn select_all(&mut self) {
        if self.text.is_empty() {
            self.cursor = 0;
            self.selection_anchor = None;
        } else {
            self.selection_anchor = Some(0);
            self.cursor = self.text.len();
        }
    }

    pub(super) fn insert_str(&mut self, s: &str) {
        if !s.is_empty() || self.selection_range().is_some() {
            self.record_undo();
        }
        self.delete_selection();
        let pos = self.clamp_boundary(self.cursor);
        self.text.insert_str(pos, s);
        self.cursor = pos + s.len();
        self.selection_anchor = None;
    }

    pub(super) fn backspace(&mut self) -> bool {
        if self.selection_range().is_some() {
            self.record_undo();
            return self.delete_selection();
        }
        let pos = self.clamp_boundary(self.cursor);
        if pos == 0 {
            return false;
        }
        self.record_undo();
        let prev = self.prev_char_boundary(pos);
        self.text.replace_range(prev..pos, "");
        self.cursor = prev;
        true
    }

    pub(super) fn delete(&mut self) -> bool {
        if self.selection_range().is_some() {
            self.record_undo();
            return self.delete_selection();
        }
        let pos = self.clamp_boundary(self.cursor);
        if pos >= self.text.len() {
            return false;
        }
        self.record_undo();
        let next = self.next_char_boundary(pos);
        self.text.replace_range(pos..next, "");
        self.cursor = pos;
        true
    }

    pub(super) fn delete_word_left(&mut self) -> bool {
        if self.selection_range().is_some() {
            self.record_undo();
            return self.delete_selection();
        }
        let pos = self.clamp_boundary(self.cursor);
        if pos == 0 {
            return false;
        }
        self.record_undo();
        let prev = self.word_boundary_left(pos);
        self.text.replace_range(prev..pos, "");
        self.cursor = prev;
        true
    }

    pub(super) fn delete_word_right(&mut self) -> bool {
        if self.selection_range().is_some() {
            self.record_undo();
            return self.delete_selection();
        }
        let pos = self.clamp_boundary(self.cursor);
        if pos >= self.text.len() {
            return false;
        }
        self.record_undo();
        let next = self.word_boundary_right(pos);
        self.text.replace_range(pos..next, "");
        self.cursor = pos;
        true
    }

    pub(super) fn move_left(&mut self, extend: bool) {
        if !extend {
            if let Some((start, _)) = self.selection_range() {
                self.cursor = start;
                self.selection_anchor = None;
                return;
            }
        }
        self.prepare_motion(extend);
        self.cursor = self.prev_char_boundary(self.cursor);
        self.finish_motion(extend);
    }

    pub(super) fn move_right(&mut self, extend: bool) {
        if !extend {
            if let Some((_, end)) = self.selection_range() {
                self.cursor = end;
                self.selection_anchor = None;
                return;
            }
        }
        self.prepare_motion(extend);
        self.cursor = self.next_char_boundary(self.cursor);
        self.finish_motion(extend);
    }

    pub(super) fn move_home(&mut self, extend: bool) {
        self.prepare_motion(extend);
        self.cursor = 0;
        self.finish_motion(extend);
    }

    pub(super) fn move_end(&mut self, extend: bool) {
        self.prepare_motion(extend);
        self.cursor = self.text.len();
        self.finish_motion(extend);
    }

    pub(super) fn move_word_left(&mut self, extend: bool) {
        self.prepare_motion(extend);
        let pos = self.clamp_boundary(self.cursor);
        self.cursor = self.word_boundary_left(pos);
        self.finish_motion(extend);
    }

    pub(super) fn move_word_right(&mut self, extend: bool) {
        self.prepare_motion(extend);
        let pos = self.clamp_boundary(self.cursor);
        self.cursor = self.word_boundary_right(pos);
        self.finish_motion(extend);
    }

    pub(super) fn copy_selected(&self, cx: &mut App) -> bool {
        let sel = self.selected_text();
        if sel.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(sel.to_string()));
        true
    }

    pub(super) fn cut_selected(&mut self, cx: &mut App) -> bool {
        if !self.copy_selected(cx) {
            return false;
        }
        self.record_undo();
        self.delete_selection()
    }

    pub(super) fn paste(&mut self, cx: &mut App) -> bool {
        let Some(raw) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return false;
        };
        let sanitized = sanitize_single_line_paste(&raw);
        if sanitized.is_empty() && self.selection_range().is_none() {
            return false;
        }
        self.insert_str(&sanitized);
        true
    }

    pub(super) fn handle_key(&mut self, event: &KeyDownEvent, cx: &mut App) -> TextInputOutcome {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let ctrl = mods.control || mods.platform;
        let shift = mods.shift;
        let alt = mods.alt;

        match key {
            "escape" => return TextInputOutcome::Escape,
            "tab" => return TextInputOutcome::Tab,
            "enter" => {
                return if shift {
                    TextInputOutcome::EnterBackward
                } else {
                    TextInputOutcome::Enter
                };
            }
            _ => {}
        }

        if ctrl && !alt {
            match key.to_ascii_lowercase().as_str() {
                "a" => {
                    self.select_all();
                    return TextInputOutcome::Handled;
                }
                "c" | "insert" => {
                    self.copy_selected(cx);
                    return TextInputOutcome::Handled;
                }
                "x" => {
                    return if self.cut_selected(cx) {
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                "v" => {
                    return if self.paste(cx) {
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                "u" => {
                    return if !self.text.is_empty() {
                        self.clear();
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                "w" => {
                    return if self.delete_word_left() {
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                "z" | "y" => {
                    let changed = if key.eq_ignore_ascii_case("y") || shift {
                        self.redo()
                    } else {
                        self.undo()
                    };
                    return if changed {
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                "home" => {
                    self.move_home(shift);
                    return TextInputOutcome::Handled;
                }
                "end" => {
                    self.move_end(shift);
                    return TextInputOutcome::Handled;
                }
                "left" => {
                    self.move_word_left(shift);
                    return TextInputOutcome::Handled;
                }
                "right" => {
                    self.move_word_right(shift);
                    return TextInputOutcome::Handled;
                }
                "backspace" => {
                    return if self.delete_word_left() {
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                "delete" => {
                    return if self.delete_word_right() {
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                _ => return TextInputOutcome::Ignored,
            }
        }

        if alt {
            if key.eq_ignore_ascii_case("backspace") {
                return if self.delete_word_left() {
                    TextInputOutcome::Changed
                } else {
                    TextInputOutcome::Handled
                };
            }
            if key.eq_ignore_ascii_case("delete") {
                return if self.delete_word_right() {
                    TextInputOutcome::Changed
                } else {
                    TextInputOutcome::Handled
                };
            }
            return TextInputOutcome::Ignored;
        }

        if shift && key == "insert" {
            return if self.paste(cx) {
                TextInputOutcome::Changed
            } else {
                TextInputOutcome::Handled
            };
        }
        if shift && key == "delete" {
            return if self.cut_selected(cx) {
                TextInputOutcome::Changed
            } else {
                TextInputOutcome::Handled
            };
        }

        match key {
            "left" => {
                self.move_left(shift);
                TextInputOutcome::Handled
            }
            "right" => {
                self.move_right(shift);
                TextInputOutcome::Handled
            }
            "home" => {
                self.move_home(shift);
                TextInputOutcome::Handled
            }
            "end" => {
                self.move_end(shift);
                TextInputOutcome::Handled
            }
            "backspace" => {
                if self.backspace() {
                    TextInputOutcome::Changed
                } else {
                    TextInputOutcome::Handled
                }
            }
            "delete" => {
                if self.delete() {
                    TextInputOutcome::Changed
                } else {
                    TextInputOutcome::Handled
                }
            }
            _ => {
                if let Some(ch) = &event.keystroke.key_char {
                    if !ch.chars().all(char::is_control) {
                        let clean = sanitize_single_line_paste(ch);
                        if !clean.is_empty() {
                            self.insert_str(&clean);
                            return TextInputOutcome::Changed;
                        }
                    }
                }
                TextInputOutcome::Ignored
            }
        }
    }

    pub(super) fn render_inline(
        &self,
        focused: bool,
        placeholder: &str,
        text_color: Hsla,
        placeholder_color: Hsla,
        sel_bg: Hsla,
        cursor_color: Hsla,
    ) -> Div {
        let row = div().flex().flex_row().items_center().overflow_hidden();

        if self.text.is_empty() {
            if focused {
                return row
                    .child(div().w(px(1.5)).h(px(14.0)).bg(cursor_color))
                    .child(
                        div()
                            .text_color(placeholder_color)
                            .child(placeholder.to_string()),
                    );
            }
            return row.child(
                div()
                    .text_color(placeholder_color)
                    .child(placeholder.to_string()),
            );
        }

        if let Some((start, end)) = self.selection_range() {
            let before = self.text[..start].to_string();
            let selected = self.text[start..end].to_string();
            let after = self.text[end..].to_string();
            let mut el = row.text_color(text_color);
            if !before.is_empty() {
                el = el.child(before);
            }
            el = el.child(div().bg(sel_bg).text_color(text_color).child(selected));
            if !after.is_empty() {
                el = el.child(after);
            }
            return el;
        }

        if !focused {
            return row.text_color(text_color).child(self.text.clone());
        }

        let pos = self.clamp_boundary(self.cursor);
        let before = self.text[..pos].to_string();
        let after = self.text[pos..].to_string();
        let mut el = row.text_color(text_color);
        if !before.is_empty() {
            el = el.child(before);
        }
        el = el.child(div().w(px(1.5)).h(px(14.0)).bg(cursor_color));
        if !after.is_empty() {
            el = el.child(after);
        }
        el
    }

    fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            self.selection_anchor = None;
            return false;
        };
        self.text.replace_range(start..end, "");
        self.cursor = start;
        self.selection_anchor = None;
        true
    }

    fn prepare_motion(&mut self, extend: bool) {
        self.cursor = self.clamp_boundary(self.cursor);
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.cursor);
            }
        } else {
            self.selection_anchor = None;
        }
    }

    fn finish_motion(&mut self, extend: bool) {
        if extend && self.selection_anchor == Some(self.cursor) {
            self.selection_anchor = None;
        }
    }

    fn clamp_boundary(&self, pos: usize) -> usize {
        let mut p = pos.min(self.text.len());
        while p > 0 && !self.text.is_char_boundary(p) {
            p -= 1;
        }
        p
    }

    fn prev_char_boundary(&self, pos: usize) -> usize {
        let p = self.clamp_boundary(pos);
        if p == 0 {
            return 0;
        }
        self.text[..p]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn next_char_boundary(&self, pos: usize) -> usize {
        let p = self.clamp_boundary(pos);
        if p >= self.text.len() {
            return self.text.len();
        }
        let ch = self.text[p..].chars().next();
        match ch {
            Some(c) => p + c.len_utf8(),
            None => self.text.len(),
        }
    }

    fn word_boundary_left(&self, pos: usize) -> usize {
        let mut idx = pos;
        let bytes = &self.text[..idx];
        let mut chars = bytes.char_indices().rev().peekable();
        while let Some(&(i, c)) = chars.peek() {
            if !c.is_whitespace() {
                break;
            }
            idx = i;
            chars.next();
        }
        while let Some(&(i, c)) = chars.peek() {
            if c.is_whitespace() || is_word_sep(c) {
                if idx == pos {
                    idx = i;
                }
                break;
            }
            idx = i;
            chars.next();
        }
        idx
    }

    fn word_boundary_right(&self, pos: usize) -> usize {
        let mut idx = pos;
        let rest = &self.text[idx..];
        let mut chars = rest.char_indices().peekable();
        while let Some(&(rel, c)) = chars.peek() {
            if !c.is_whitespace() {
                break;
            }
            idx = pos + rel + c.len_utf8();
            chars.next();
        }
        while let Some(&(rel, c)) = chars.peek() {
            if c.is_whitespace() || is_word_sep(c) {
                if idx == pos {
                    idx = pos + rel + c.len_utf8();
                }
                break;
            }
            idx = pos + rel + c.len_utf8();
            chars.next();
        }
        idx
    }
}

fn is_word_sep(c: char) -> bool {
    !c.is_alphanumeric() && c != '_'
}

fn sanitize_single_line_paste(raw: &str) -> String {
    raw.chars()
        .filter(|&c| c != '\r' && c != '\n' && !c.is_control())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_all_and_replace_with_typing() {
        let mut input = TextInputState::new();
        input.insert_str("hello world");
        assert_eq!(input.as_str(), "hello world");
        assert_eq!(input.cursor, 11);

        input.select_all();
        assert_eq!(input.selected_text(), "hello world");

        input.insert_str("rust");
        assert_eq!(input.as_str(), "rust");
        assert_eq!(input.cursor, 4);
        assert_eq!(input.selection_range(), None);
    }

    #[test]
    fn cursor_navigation_selection_and_word_delete_work_with_utf8() {
        let mut input = TextInputState::new();
        input.insert_str("café foo_bar");
        input.move_word_left(true);
        assert_eq!(input.selected_text(), "foo_bar");

        input.backspace();
        assert_eq!(input.as_str(), "café ");

        input.move_home(false);
        input.move_right(true);
        input.move_right(true);
        input.move_right(true);
        input.move_right(true);
        assert_eq!(input.selected_text(), "café");

        input.delete();
        assert_eq!(input.as_str(), " ");
    }

    #[test]
    fn single_line_paste_sanitizes_newlines() {
        assert_eq!(sanitize_single_line_paste("foo\r\nbar\nbaz"), "foobarbaz");
    }

    #[test]
    fn undo_and_redo_restore_text_and_cursor() {
        let mut input = TextInputState::new();
        input.insert_str("hello");
        input.insert_str(" world");
        assert_eq!(input.as_str(), "hello world");

        assert!(input.undo());
        assert_eq!(input.as_str(), "hello");
        assert_eq!(input.cursor, 5);
        assert!(input.undo());
        assert_eq!(input.as_str(), "");
        assert!(!input.undo());

        assert!(input.redo());
        assert_eq!(input.as_str(), "hello");
        assert!(input.redo());
        assert_eq!(input.as_str(), "hello world");
        assert!(!input.redo());

        input.backspace();
        assert_eq!(input.as_str(), "hello worl");
        assert!(input.undo());
        assert_eq!(input.as_str(), "hello world");
    }
}
