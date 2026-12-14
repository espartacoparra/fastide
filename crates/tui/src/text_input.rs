use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextInputOutcome {
    Changed,
    Handled,
    Ignored,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextInputState {
    pub text: String,
    pub cursor: usize,
    pub selection_anchor: Option<usize>,
}

impl TextInputState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_text(value: impl Into<String>) -> Self {
        let text = value.into();
        let cursor = text.len();
        Self {
            text,
            cursor,
            selection_anchor: None,
        }
    }

    pub fn set_text(&mut self, value: impl Into<String>) {
        self.text = value.into();
        self.cursor = self.text.len();
        self.selection_anchor = None;
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.selection_anchor = None;
    }

    pub fn cursor_chars(&self) -> usize {
        let pos = self.clamp_boundary(self.cursor);
        self.text[..pos].chars().count()
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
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

    pub fn selected_text(&self) -> &str {
        match self.selection_range() {
            Some((start, end)) => &self.text[start..end],
            None => "",
        }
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

    pub fn insert_str(&mut self, s: &str) {
        self.delete_selection();
        let pos = self.clamp_boundary(self.cursor);
        self.text.insert_str(pos, s);
        self.cursor = pos + s.len();
        self.selection_anchor = None;
    }

    pub fn insert_paste(&mut self, raw: &str) -> bool {
        let sanitized = sanitize_single_line(raw);
        if sanitized.is_empty() && self.selection_range().is_none() {
            return false;
        }
        self.insert_str(&sanitized);
        true
    }

    pub fn backspace(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let pos = self.clamp_boundary(self.cursor);
        if pos == 0 {
            return false;
        }
        let prev = self.prev_char_boundary(pos);
        self.text.replace_range(prev..pos, "");
        self.cursor = prev;
        true
    }

    pub fn delete(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let pos = self.clamp_boundary(self.cursor);
        if pos >= self.text.len() {
            return false;
        }
        let next = self.next_char_boundary(pos);
        self.text.replace_range(pos..next, "");
        self.cursor = pos;
        true
    }

    pub fn delete_word_left(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let pos = self.clamp_boundary(self.cursor);
        if pos == 0 {
            return false;
        }
        let prev = self.word_boundary_left(pos);
        self.text.replace_range(prev..pos, "");
        self.cursor = prev;
        true
    }

    pub fn delete_word_right(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let pos = self.clamp_boundary(self.cursor);
        if pos >= self.text.len() {
            return false;
        }
        let next = self.word_boundary_right(pos);
        self.text.replace_range(pos..next, "");
        self.cursor = pos;
        true
    }

    pub fn move_left(&mut self, extend: bool) {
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

    pub fn move_right(&mut self, extend: bool) {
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

    pub fn move_home(&mut self, extend: bool) {
        self.prepare_motion(extend);
        self.cursor = 0;
        self.finish_motion(extend);
    }

    pub fn move_end(&mut self, extend: bool) {
        self.prepare_motion(extend);
        self.cursor = self.text.len();
        self.finish_motion(extend);
    }

    pub fn move_word_left(&mut self, extend: bool) {
        self.prepare_motion(extend);
        let pos = self.clamp_boundary(self.cursor);
        self.cursor = self.word_boundary_left(pos);
        self.finish_motion(extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        self.prepare_motion(extend);
        let pos = self.clamp_boundary(self.cursor);
        self.cursor = self.word_boundary_right(pos);
        self.finish_motion(extend);
    }

    pub fn copy_selected_or_all(&self) -> Option<String> {
        let sel = self.selected_text();
        if !sel.is_empty() {
            Some(sel.to_string())
        } else if !self.text.is_empty() {
            Some(self.text.clone())
        } else {
            None
        }
    }

    pub fn cut_selected_or_all(&mut self) -> Option<String> {
        if let Some((start, end)) = self.selection_range() {
            let cut = self.text[start..end].to_string();
            self.text.replace_range(start..end, "");
            self.cursor = start;
            self.selection_anchor = None;
            Some(cut)
        } else if !self.text.is_empty() {
            let cut = std::mem::take(&mut self.text);
            self.cursor = 0;
            self.selection_anchor = None;
            Some(cut)
        } else {
            None
        }
    }

    pub fn handle_key(
        &mut self,
        key: KeyEvent,
        read_clip: impl FnOnce() -> String,
        write_clip: impl FnOnce(&str),
    ) -> TextInputOutcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        if ctrl && !alt {
            match key.code {
                KeyCode::Char('a') | KeyCode::Char('A') => {
                    self.select_all();
                    return TextInputOutcome::Handled;
                }
                KeyCode::Char('c') | KeyCode::Char('C') | KeyCode::Insert => {
                    if let Some(copied) = self.copy_selected_or_all() {
                        write_clip(&copied);
                    }
                    return TextInputOutcome::Handled;
                }
                KeyCode::Char('x') | KeyCode::Char('X') => {
                    return if let Some(cut) = self.cut_selected_or_all() {
                        write_clip(&cut);
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                KeyCode::Char('v') | KeyCode::Char('V') => {
                    let raw = read_clip();
                    return if self.insert_paste(&raw) {
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                KeyCode::Char('u') | KeyCode::Char('U') => {
                    return if !self.text.is_empty() {
                        self.clear();
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                KeyCode::Char('w') | KeyCode::Char('W') | KeyCode::Backspace => {
                    return if self.delete_word_left() {
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                KeyCode::Delete => {
                    return if self.delete_word_right() {
                        TextInputOutcome::Changed
                    } else {
                        TextInputOutcome::Handled
                    };
                }
                KeyCode::Left => {
                    self.move_word_left(shift);
                    return TextInputOutcome::Handled;
                }
                KeyCode::Right => {
                    self.move_word_right(shift);
                    return TextInputOutcome::Handled;
                }
                _ => return TextInputOutcome::Ignored,
            }
        }

        if alt {
            return TextInputOutcome::Ignored;
        }

        match key.code {
            KeyCode::Insert if shift => {
                let raw = read_clip();
                if self.insert_paste(&raw) {
                    TextInputOutcome::Changed
                } else {
                    TextInputOutcome::Handled
                }
            }
            KeyCode::Delete if shift => {
                if let Some(cut) = self.cut_selected_or_all() {
                    write_clip(&cut);
                    TextInputOutcome::Changed
                } else {
                    TextInputOutcome::Handled
                }
            }
            KeyCode::Left => {
                self.move_left(shift);
                TextInputOutcome::Handled
            }
            KeyCode::Right => {
                self.move_right(shift);
                TextInputOutcome::Handled
            }
            KeyCode::Home => {
                self.move_home(shift);
                TextInputOutcome::Handled
            }
            KeyCode::End => {
                self.move_end(shift);
                TextInputOutcome::Handled
            }
            KeyCode::Backspace => {
                if self.backspace() {
                    TextInputOutcome::Changed
                } else {
                    TextInputOutcome::Handled
                }
            }
            KeyCode::Delete => {
                if self.delete() {
                    TextInputOutcome::Changed
                } else {
                    TextInputOutcome::Handled
                }
            }
            KeyCode::Char(c) if !c.is_control() => {
                let mut buf = [0u8; 4];
                self.insert_str(c.encode_utf8(&mut buf));
                TextInputOutcome::Changed
            }
            _ => TextInputOutcome::Ignored,
        }
    }

    fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            return false;
        };
        self.text.replace_range(start..end, "");
        self.cursor = start;
        self.selection_anchor = None;
        true
    }

    fn prepare_motion(&mut self, extend: bool) {
        let pos = self.clamp_boundary(self.cursor);
        self.cursor = pos;
        if extend {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(pos);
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
        let pos = self.clamp_boundary(pos);
        self.text[..pos]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0)
    }

    fn next_char_boundary(&self, pos: usize) -> usize {
        let pos = self.clamp_boundary(pos);
        if pos >= self.text.len() {
            return self.text.len();
        }
        self.text[pos..]
            .chars()
            .next()
            .map(|c| pos + c.len_utf8())
            .unwrap_or(self.text.len())
    }

    fn word_boundary_left(&self, pos: usize) -> usize {
        let chars: Vec<(usize, char)> = self.text[..pos].char_indices().collect();
        let mut i = chars.len();
        while i > 0 && chars[i - 1].1.is_whitespace() {
            i -= 1;
        }
        if i == 0 {
            return 0;
        }
        let target_word = is_word_char(chars[i - 1].1);
        while i > 0 && !chars[i - 1].1.is_whitespace() && is_word_char(chars[i - 1].1) == target_word
        {
            i -= 1;
        }
        chars.get(i).map(|(idx, _)| *idx).unwrap_or(0)
    }

    fn word_boundary_right(&self, pos: usize) -> usize {
        let chars: Vec<(usize, char)> = self.text[pos..]
            .char_indices()
            .map(|(off, c)| (pos + off, c))
            .collect();
        let mut i = 0;
        while i < chars.len() && chars[i].1.is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            return self.text.len();
        }
        let target_word = is_word_char(chars[i].1);
        while i < chars.len() && !chars[i].1.is_whitespace() && is_word_char(chars[i].1) == target_word
        {
            i += 1;
        }
        chars.get(i).map(|(idx, _)| *idx).unwrap_or(self.text.len())
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub fn sanitize_single_line(raw: &str) -> String {
    raw.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn paste_replaces_selection_and_sanitizes_newlines() {
        let mut input = TextInputState::from_text("hello world");
        let mut clip = String::new();
        assert_eq!(
            input.handle_key(key(KeyCode::Char('a'), KeyModifiers::CONTROL), || String::new(), |s| clip = s.to_string()),
            TextInputOutcome::Handled
        );
        assert_eq!(input.selected_text(), "hello world");

        assert_eq!(
            input.handle_key(key(KeyCode::Char('v'), KeyModifiers::CONTROL), || "foo\r\nbar\nbaz".to_string(), |_| {}),
            TextInputOutcome::Changed
        );
        assert_eq!(input.as_str(), "foo bar baz");
        assert_eq!(input.cursor_chars(), 11);
    }

    #[test]
    fn shift_insert_and_word_navigation_and_delete_work() {
        let mut input = TextInputState::from_text("alpha beta");
        assert_eq!(
            input.handle_key(key(KeyCode::Left, KeyModifiers::CONTROL), || String::new(), |_| {}),
            TextInputOutcome::Handled
        );
        assert_eq!(input.cursor_chars(), 6);

        assert_eq!(
            input.handle_key(key(KeyCode::Insert, KeyModifiers::SHIFT), || "gamma ".to_string(), |_| {}),
            TextInputOutcome::Changed
        );
        assert_eq!(input.as_str(), "alpha gamma beta");

        assert_eq!(
            input.handle_key(key(KeyCode::Backspace, KeyModifiers::CONTROL), || String::new(), |_| {}),
            TextInputOutcome::Changed
        );
        assert_eq!(input.as_str(), "alpha beta");
    }

    #[test]
    fn copy_cut_and_select_work_with_utf8() {
        let mut input = TextInputState::from_text("café búsqueda");
        let mut clip = String::new();
        input.move_home(false);
        input.move_word_right(true);
        assert_eq!(input.selected_text(), "café");

        assert_eq!(
            input.handle_key(key(KeyCode::Char('c'), KeyModifiers::CONTROL), || String::new(), |s| clip = s.to_string()),
            TextInputOutcome::Handled
        );
        assert_eq!(clip, "café");

        assert_eq!(
            input.handle_key(key(KeyCode::Char('x'), KeyModifiers::CONTROL), || String::new(), |s| clip = s.to_string()),
            TextInputOutcome::Changed
        );
        assert_eq!(clip, "café");
        assert_eq!(input.as_str(), " búsqueda");
    }
}
