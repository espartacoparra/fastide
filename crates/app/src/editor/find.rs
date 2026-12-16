//! In-file find and replace: option state, match search, stepping between matches,
//! and replacement.

use gpui::{Context, Window};

use super::EditorView;

impl EditorView {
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

    pub fn replace_current(
        &mut self,
        query: &str,
        replacement: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only || self.find_matches.is_empty() {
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
        if self.read_only || self.find_matches.is_empty() {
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
}
