use std::ops::Range;

use crate::{Buffer, EditError};

/// A selection: `anchor` is fixed, `head` is where the caret is.
/// An empty selection (`anchor == head`) is a plain cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    /// Column to return to on vertical moves (sticky column).
    goal_column: Option<usize>,
}

impl Selection {
    pub fn cursor(offset: usize) -> Self {
        Self {
            anchor: offset,
            head: offset,
            goal_column: None,
        }
    }

    pub fn new(anchor: usize, head: usize) -> Self {
        Self {
            anchor,
            head,
            goal_column: None,
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    LineEnd,
    WordLeft,
    WordRight,
    DocStart,
    DocEnd,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum CharClass {
    Space,
    Word,
    Punct,
}

fn class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Space
    } else if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

/// Where `motion` takes `from`. Also returns the sticky column to keep.
fn target(buf: &Buffer, from: Selection, motion: Motion) -> (usize, Option<usize>) {
    let o = from.head;
    match motion {
        Motion::Left => (buf.prev_boundary(o), None),
        Motion::Right => (buf.next_boundary(o), None),
        Motion::LineStart => (buf.line_start(o), None),
        Motion::LineEnd => (buf.line_end(o), None),
        Motion::DocStart => (0, None),
        Motion::DocEnd => (buf.len(), None),
        Motion::Up => {
            let start = buf.line_start(o);
            if start == 0 {
                return (0, from.goal_column);
            }
            let col = from.goal_column.unwrap_or_else(|| buf.column(o));
            let prev_start = buf.line_start(start - 1);
            (buf.offset_at_column(prev_start, col), Some(col))
        }
        Motion::Down => {
            let end = buf.line_end(o);
            if end >= buf.len() {
                return (buf.len(), from.goal_column);
            }
            let col = from.goal_column.unwrap_or_else(|| buf.column(o));
            (buf.offset_at_column(end + 1, col), Some(col))
        }
        Motion::WordRight => {
            let mut p = o;
            while buf.char_at(p).is_some_and(|c| class(c) == CharClass::Space) {
                p = buf.next_boundary(p);
            }
            if let Some(first) = buf.char_at(p) {
                let cls = class(first);
                while buf.char_at(p).is_some_and(|c| class(c) == cls) {
                    p = buf.next_boundary(p);
                }
            }
            (p, None)
        }
        Motion::WordLeft => {
            let mut p = o;
            while p > 0
                && buf
                    .char_at(buf.prev_boundary(p))
                    .is_some_and(|c| class(c) == CharClass::Space)
            {
                p = buf.prev_boundary(p);
            }
            if p > 0 {
                let cls = class(buf.char_at(buf.prev_boundary(p)).unwrap_or(' '));
                while p > 0
                    && buf
                        .char_at(buf.prev_boundary(p))
                        .is_some_and(|c| class(c) == cls)
                {
                    p = buf.prev_boundary(p);
                }
            }
            (p, None)
        }
    }
}

/// One or more selections, kept sorted and non-overlapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionSet {
    sels: Vec<Selection>,
}

impl Default for SelectionSet {
    fn default() -> Self {
        Self::new()
    }
}

impl SelectionSet {
    pub fn new() -> Self {
        Self {
            sels: vec![Selection::cursor(0)],
        }
    }

    pub fn from_selections(sels: impl IntoIterator<Item = Selection>) -> Self {
        let mut set = Self {
            sels: sels.into_iter().collect(),
        };
        if set.sels.is_empty() {
            set.sels.push(Selection::cursor(0));
        }
        set.normalize();
        set
    }

    pub fn as_slice(&self) -> &[Selection] {
        &self.sels
    }

    pub fn len(&self) -> usize {
        self.sels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sels.is_empty()
    }

    pub fn primary(&self) -> Selection {
        self.sels[0]
    }

    pub fn set_cursor(&mut self, offset: usize) {
        self.sels.clear();
        self.sels.push(Selection::cursor(offset));
    }

    pub fn set_selection(&mut self, anchor: usize, head: usize) {
        self.sels.clear();
        self.sels.push(Selection::new(anchor, head));
    }

    pub fn extend_primary_to(&mut self, head: usize) {
        let anchor = self.sels[0].anchor;
        self.sels.clear();
        self.sels.push(Selection::new(anchor, head));
    }

    pub fn select_all(&mut self, buf: &Buffer) {
        self.set_selection(0, buf.len());
    }

    /// Concatenates non-empty selections with `\n` (empty string when all are cursors).
    pub fn selected_text(&self, buf: &Buffer) -> String {
        let mut out = String::new();
        let mut first = true;
        for sel in &self.sels {
            if sel.is_empty() {
                continue;
            }
            if !first {
                out.push('\n');
            }
            first = false;
            if let Ok(text) = buf.slice(sel.range()) {
                out.push_str(&text);
            }
        }
        out
    }

    /// Selects the contiguous word/punctuation/space token around `offset`.
    pub fn select_word_at(&mut self, buf: &Buffer, offset: usize) {
        let len = buf.len();
        let o = offset.min(len);
        let probe = if o < len { o } else { buf.prev_boundary(o) };
        let Some(ch) = buf.char_at(probe) else {
            self.set_cursor(o);
            return;
        };
        let cls = class(ch);
        let mut start = probe;
        while start > 0 {
            let prev = buf.prev_boundary(start);
            if buf.char_at(prev).is_some_and(|c| class(c) == cls) {
                start = prev;
            } else {
                break;
            }
        }
        let mut end = buf.next_boundary(probe);
        while end < len && buf.char_at(end).is_some_and(|c| class(c) == cls) {
            end = buf.next_boundary(end);
        }
        self.set_selection(start, end);
    }

    /// Selects the entire line containing `offset` (including trailing `\n` if present).
    pub fn select_line_at(&mut self, buf: &Buffer, offset: usize) {
        let start = buf.line_start(offset);
        let end = buf.line_end(offset);
        let end = if end < buf.len() { end + 1 } else { end };
        self.set_selection(start, end);
    }

    /// Clamps every selection offset to valid UTF-8 boundaries within `buf`
    /// (useful after `Buffer::undo` / `Buffer::redo`).
    pub fn clamp(&mut self, buf: &Buffer) {
        let len = buf.len();
        let snap = |off: usize| -> usize {
            let mut o = off.min(len);
            if o < len && buf.slice(o..o).is_err() {
                o = buf.prev_boundary(o);
            }
            o
        };
        for s in &mut self.sels {
            s.anchor = snap(s.anchor);
            s.head = snap(s.head);
            s.goal_column = None;
        }
        self.normalize();
    }

    pub fn add(&mut self, sel: Selection) {
        self.sels.push(sel);
        self.normalize();
    }

    /// Collapses multi-cursor back to a single cursor at the primary head.
    pub fn collapse_to_primary(&mut self) {
        let head = self.sels[0].head;
        self.set_cursor(head);
    }

    /// Adds a cursor one line above the topmost selection (`Ctrl+Alt+Up`).
    pub fn add_cursor_above(&mut self, buf: &Buffer) {
        let top = self.sels[0];
        let (head, goal) = target(buf, top, Motion::Up);
        if head != top.head {
            let mut sel = Selection::cursor(head);
            sel.goal_column = goal;
            self.add(sel);
        }
    }

    /// Adds a cursor one line below the bottommost selection (`Ctrl+Alt+Down`).
    pub fn add_cursor_below(&mut self, buf: &Buffer) {
        let bottom = *self.sels.last().unwrap();
        let (head, goal) = target(buf, bottom, Motion::Down);
        if head != bottom.head {
            let mut sel = Selection::cursor(head);
            sel.goal_column = goal;
            self.add(sel);
        }
    }

    /// VSCode `Ctrl+D`: if the primary selection is empty, selects the word at
    /// the cursor; otherwise adds the next occurrence of the primary selected
    /// text (wrapping around the document).
    pub fn add_next_match(&mut self, buf: &Buffer) -> bool {
        let primary = self.sels[0];
        if primary.is_empty() {
            self.select_word_at(buf, primary.head);
            return !self.sels[0].is_empty();
        }
        let Ok(needle) = buf.slice(primary.range()) else {
            return false;
        };
        if needle.is_empty() {
            return false;
        }
        let text = buf.text();
        let search_from = self.sels.last().map(|s| s.range().end).unwrap_or(0);
        let found = text[search_from..]
            .find(&needle)
            .map(|rel| search_from + rel)
            .or_else(|| text[..primary.range().start].find(&needle));

        if let Some(start) = found {
            let end = start + needle.len();
            if self.sels.iter().any(|s| s.range() == (start..end)) {
                return false;
            }
            self.add(Selection::new(start, end));
            true
        } else {
            false
        }
    }

    /// Moves the primary selection's line(s) up or down (`Alt+Up` / `Alt+Down`).
    pub fn move_lines(&mut self, buf: &mut Buffer, up: bool) {
        let r = self.sels[0].range();
        let first_line = buf.line_index(r.start);
        let last_line = buf.line_index(r.end);
        let total = buf.line_count();

        if up {
            if first_line == 0 {
                return;
            }
            let Some(prev_range) = buf.line_range(first_line - 1) else {
                return;
            };
            let Some(block_start) = buf.line_start_offset(first_line) else {
                return;
            };
            let Some(last_range) = buf.line_range(last_line) else {
                return;
            };
            let Ok(prev_text) = buf.slice(prev_range.clone()) else {
                return;
            };
            let Ok(block_text) = buf.slice(block_start..last_range.end) else {
                return;
            };
            let replacement = format!("{block_text}\n{prev_text}");
            let delta = block_start - prev_range.start;
            buf.break_undo_group();
            if buf
                .replace(prev_range.start..last_range.end, &replacement)
                .is_ok()
            {
                let s = self.sels[0];
                self.set_selection(s.anchor - delta, s.head - delta);
            }
        } else {
            if last_line + 1 >= total {
                return;
            }
            let Some(block_start) = buf.line_start_offset(first_line) else {
                return;
            };
            let Some(last_range) = buf.line_range(last_line) else {
                return;
            };
            let Some(next_range) = buf.line_range(last_line + 1) else {
                return;
            };
            let Ok(block_text) = buf.slice(block_start..last_range.end) else {
                return;
            };
            let Ok(next_text) = buf.slice(next_range.clone()) else {
                return;
            };
            let replacement = format!("{next_text}\n{block_text}");
            let delta = next_text.len() + 1;
            buf.break_undo_group();
            if buf
                .replace(block_start..next_range.end, &replacement)
                .is_ok()
            {
                let s = self.sels[0];
                self.set_selection(s.anchor + delta, s.head + delta);
            }
        }
    }

    /// Duplicates the primary selection's line(s) up or down (`Shift+Alt+Up/Down`).
    pub fn copy_lines(&mut self, buf: &mut Buffer, up: bool) {
        let r = self.sels[0].range();
        let first_line = buf.line_index(r.start);
        let last_line = buf.line_index(r.end);
        let Some(block_start) = buf.line_start_offset(first_line) else {
            return;
        };
        let Some(last_range) = buf.line_range(last_line) else {
            return;
        };
        let Ok(block_text) = buf.slice(block_start..last_range.end) else {
            return;
        };
        let insertion = format!("\n{block_text}");
        buf.break_undo_group();
        if buf.insert(last_range.end, &insertion).is_ok() && !up {
            let delta = insertion.len();
            let s = self.sels[0];
            self.set_selection(s.anchor + delta, s.head + delta);
        }
    }

    /// Toggles line comments (`Ctrl+/`) on all lines touched by the primary selection.
    pub fn toggle_line_comment(&mut self, buf: &mut Buffer, prefix: &str) {
        let r = self.sels[0].range();
        let first_line = buf.line_index(r.start);
        let last_line = buf.line_index(r.end);
        let prefix_sp = format!("{prefix} ");

        let mut all_commented = true;
        for line in first_line..=last_line {
            if let Some(text) = buf.line_text(line) {
                let trimmed = text.trim_start();
                if !trimmed.is_empty() && !trimmed.starts_with(prefix) {
                    all_commented = false;
                    break;
                }
            }
        }

        buf.begin_group();
        for line in (first_line..=last_line).rev() {
            let Some(start) = buf.line_start_offset(line) else {
                continue;
            };
            let Some(text) = buf.line_text(line) else {
                continue;
            };
            let indent = text.len() - text.trim_start().len();
            if all_commented {
                let after = &text[indent..];
                if after.starts_with(&prefix_sp) {
                    let _ = buf.delete(start + indent..start + indent + prefix_sp.len());
                } else if after.starts_with(prefix) {
                    let _ = buf.delete(start + indent..start + indent + prefix.len());
                }
            } else if !text.trim().is_empty() {
                let _ = buf.insert(start + indent, &prefix_sp);
            }
        }
        buf.end_group();
        self.clamp(buf);
    }

    /// Indents (`Ctrl+]`) or outdents (`Ctrl+[`) lines touched by the primary selection.
    pub fn indent_lines(&mut self, buf: &mut Buffer, outdent: bool) {
        let r = self.sels[0].range();
        let first_line = buf.line_index(r.start);
        let last_line = buf.line_index(r.end);

        buf.begin_group();
        for line in (first_line..=last_line).rev() {
            let Some(start) = buf.line_start_offset(line) else {
                continue;
            };
            let Some(text) = buf.line_text(line) else {
                continue;
            };
            if outdent {
                let spaces = text.bytes().take(4).take_while(|&b| b == b' ').count();
                if spaces > 0 {
                    let _ = buf.delete(start..start + spaces);
                } else if text.starts_with('\t') {
                    let _ = buf.delete(start..start + 1);
                }
            } else {
                let _ = buf.insert(start, "    ");
            }
        }
        buf.end_group();
        self.clamp(buf);
    }

    /// Inserts a blank line below the primary cursor and moves there (`Ctrl+Enter`).
    pub fn insert_line_below(&mut self, buf: &mut Buffer) {
        let end = buf.line_end(self.sels[0].head);
        buf.break_undo_group();
        if buf.insert(end, "\n").is_ok() {
            self.set_cursor(end + 1);
        }
    }

    /// Inserts a blank line above the primary cursor and moves there (`Ctrl+Shift+Enter`).
    pub fn insert_line_above(&mut self, buf: &mut Buffer) {
        let start = buf.line_start(self.sels[0].head);
        buf.break_undo_group();
        if buf.insert(start, "\n").is_ok() {
            self.set_cursor(start);
        }
    }

    /// Moves every selection. With `extend`, only the head moves (Shift+arrow).
    pub fn move_all(&mut self, buf: &Buffer, motion: Motion, extend: bool) {
        for s in &mut self.sels {
            // Without extend, a non-empty selection collapses to its edge first.
            if !extend && !s.is_empty() && matches!(motion, Motion::Left | Motion::Right) {
                let r = s.range();
                let edge = if motion == Motion::Left {
                    r.start
                } else {
                    r.end
                };
                *s = Selection::cursor(edge);
                continue;
            }
            let (head, goal) = target(buf, *s, motion);
            s.head = head;
            s.goal_column = goal;
            if !extend {
                s.anchor = head;
            }
        }
        self.normalize();
    }

    /// Types `text` at every selection (replacing selected text) as one undo step.
    pub fn insert(&mut self, buf: &mut Buffer, text: &str) -> Result<(), EditError> {
        let ranges: Vec<Range<usize>> = self.sels.iter().map(Selection::range).collect();
        self.apply_edits(buf, ranges, text)
    }

    pub fn delete_backward(&mut self, buf: &mut Buffer) -> Result<(), EditError> {
        let ranges = self
            .sels
            .iter()
            .map(|s| {
                if s.is_empty() {
                    buf.prev_boundary(s.head)..s.head
                } else {
                    s.range()
                }
            })
            .collect();
        self.apply_edits(buf, ranges, "")
    }

    pub fn delete_forward(&mut self, buf: &mut Buffer) -> Result<(), EditError> {
        let ranges = self
            .sels
            .iter()
            .map(|s| {
                if s.is_empty() {
                    s.head..buf.next_boundary(s.head)
                } else {
                    s.range()
                }
            })
            .collect();
        self.apply_edits(buf, ranges, "")
    }

    /// `ranges` is sorted and non-overlapping (one per selection). Edits are
    /// applied last-to-first so earlier offsets stay valid.
    fn apply_edits(
        &mut self,
        buf: &mut Buffer,
        ranges: Vec<Range<usize>>,
        text: &str,
    ) -> Result<(), EditError> {
        // A single range keeps the buffer's own typing coalescing: wrapping it
        // in a group would make every keystroke its own undo step. Multiple
        // ranges stay one atomic step.
        let grouped = ranges.len() > 1;
        if grouped {
            buf.begin_group();
        }
        let mut result = Ok(());
        for r in ranges.iter().rev() {
            if let Err(e) = buf.replace(r.clone(), text) {
                result = Err(e);
                break;
            }
        }
        if grouped {
            buf.end_group();
        }
        result?;

        let mut delta: isize = 0;
        for (sel, r) in self.sels.iter_mut().zip(&ranges) {
            let new_pos = (r.start as isize + delta) as usize + text.len();
            delta += text.len() as isize - r.len() as isize;
            *sel = Selection::cursor(new_pos);
        }
        self.normalize();
        Ok(())
    }

    /// Sorts selections and merges those that overlap or share a cursor offset.
    fn normalize(&mut self) {
        self.sels.sort_by_key(|s| s.range().start);
        let mut out: Vec<Selection> = Vec::with_capacity(self.sels.len());
        for s in self.sels.drain(..) {
            if let Some(last) = out.last_mut() {
                let (lr, sr) = (last.range(), s.range());
                let touching =
                    sr.start < lr.end || (sr.start == lr.end && (sr.is_empty() || lr.is_empty()));
                if touching {
                    let start = lr.start.min(sr.start);
                    let end = lr.end.max(sr.end);
                    *last = if last.head >= last.anchor {
                        Selection::new(start, end)
                    } else {
                        Selection::new(end, start)
                    };
                    continue;
                }
            }
            out.push(s);
        }
        self.sels = out;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(buf: &Buffer, offsets: &[usize]) -> SelectionSet {
        let _ = buf;
        SelectionSet::from_selections(offsets.iter().map(|&o| Selection::cursor(o)))
    }

    fn heads(set: &SelectionSet) -> Vec<usize> {
        set.as_slice().iter().map(|s| s.head).collect()
    }

    #[test]
    fn left_right_respect_utf8() {
        let buf = Buffer::from_text("aéb");
        let mut set = at(&buf, &[0]);
        set.move_all(&buf, Motion::Right, false);
        set.move_all(&buf, Motion::Right, false);
        assert_eq!(heads(&set), vec![3]);
        set.move_all(&buf, Motion::Left, false);
        assert_eq!(heads(&set), vec![1]);
    }

    #[test]
    fn line_start_end() {
        let buf = Buffer::from_text("ab\ncde\nf");
        let mut set = at(&buf, &[4]);
        set.move_all(&buf, Motion::LineStart, false);
        assert_eq!(heads(&set), vec![3]);
        set.move_all(&buf, Motion::LineEnd, false);
        assert_eq!(heads(&set), vec![6]);
    }

    #[test]
    fn vertical_keeps_sticky_column() {
        let buf = Buffer::from_text("abcdef\nab\nabcdef");
        let mut set = at(&buf, &[5]);
        set.move_all(&buf, Motion::Down, false);
        assert_eq!(heads(&set), vec![9]); // clamped to end of short line
        set.move_all(&buf, Motion::Down, false);
        assert_eq!(heads(&set), vec![15]); // back to column 5
        set.move_all(&buf, Motion::Up, false);
        set.move_all(&buf, Motion::Up, false);
        assert_eq!(heads(&set), vec![5]);
    }

    #[test]
    fn word_motions() {
        let buf = Buffer::from_text("foo bar_baz  +qux");
        let mut set = at(&buf, &[0]);
        set.move_all(&buf, Motion::WordRight, false);
        assert_eq!(heads(&set), vec![3]);
        set.move_all(&buf, Motion::WordRight, false);
        assert_eq!(heads(&set), vec![11]);
        set.move_all(&buf, Motion::WordRight, false);
        assert_eq!(heads(&set), vec![14]);
        set.move_all(&buf, Motion::WordLeft, false);
        assert_eq!(heads(&set), vec![13]);
        set.move_all(&buf, Motion::WordLeft, false);
        assert_eq!(heads(&set), vec![4]);
    }

    #[test]
    fn extend_selects_and_collapse_on_arrow() {
        let buf = Buffer::from_text("hello");
        let mut set = at(&buf, &[1]);
        set.move_all(&buf, Motion::Right, true);
        set.move_all(&buf, Motion::Right, true);
        assert_eq!(set.as_slice()[0].range(), 1..3);
        set.move_all(&buf, Motion::Left, false);
        assert_eq!(set.as_slice()[0], Selection::cursor(1));
    }

    #[test]
    fn multi_cursor_insert_is_one_undo_step() {
        let mut buf = Buffer::from_text("a\nb\nc");
        let mut set = at(&buf, &[1, 3, 5]);
        set.insert(&mut buf, "!").unwrap();
        assert_eq!(buf.text(), "a!\nb!\nc!");
        assert_eq!(heads(&set), vec![2, 5, 8]);
        assert!(buf.undo());
        assert_eq!(buf.text(), "a\nb\nc");
        assert!(buf.redo());
        assert_eq!(buf.text(), "a!\nb!\nc!");
    }

    #[test]
    fn insert_replaces_selection() {
        let mut buf = Buffer::from_text("hello world");
        let mut set = SelectionSet::from_selections([Selection::new(0, 5)]);
        set.insert(&mut buf, "bye").unwrap();
        assert_eq!(buf.text(), "bye world");
        assert_eq!(heads(&set), vec![3]);
    }

    #[test]
    fn backspace_and_delete_multi_cursor() {
        let mut buf = Buffer::from_text("abc\ndef");
        let mut set = at(&buf, &[2, 6]);
        set.delete_backward(&mut buf).unwrap();
        assert_eq!(buf.text(), "ac\ndf");
        assert_eq!(heads(&set), vec![1, 4]);
        set.delete_forward(&mut buf).unwrap();
        assert_eq!(buf.text(), "a\nd");
    }

    #[test]
    fn backspace_at_start_is_noop() {
        let mut buf = Buffer::from_text("ab");
        let mut set = at(&buf, &[0]);
        set.delete_backward(&mut buf).unwrap();
        assert_eq!(buf.text(), "ab");
    }

    #[test]
    fn cursors_that_collide_are_merged() {
        let buf = Buffer::from_text("ab");
        let mut set = at(&buf, &[0, 1]);
        set.move_all(&buf, Motion::Left, false);
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn single_cursor_typing_through_selection_set_coalesces() {
        let mut buf = Buffer::from_text("");
        let mut set = at(&buf, &[0]);
        for c in "hello".chars() {
            set.insert(&mut buf, &c.to_string()).unwrap();
        }
        assert_eq!(buf.text(), "hello");
        assert!(buf.undo());
        assert_eq!(buf.text(), "");
        assert!(!buf.undo());
    }

    #[test]
    fn two_cursor_insert_is_one_undo_step() {
        let mut buf = Buffer::from_text("a\nb");
        let mut set = at(&buf, &[1, 3]);
        set.insert(&mut buf, "X").unwrap();
        assert_eq!(buf.text(), "aX\nbX");
        assert!(buf.undo());
        assert_eq!(buf.text(), "a\nb");
        assert!(!buf.undo());
    }

    #[test]
    fn select_all_word_line_and_selected_text() {
        let buf = Buffer::from_text("hello world\nsecond line");
        let mut set = SelectionSet::new();

        set.select_word_at(&buf, 7);
        assert_eq!(set.selected_text(&buf), "world");

        set.select_line_at(&buf, 2);
        assert_eq!(set.selected_text(&buf), "hello world\n");

        set.select_all(&buf);
        assert_eq!(set.selected_text(&buf), "hello world\nsecond line");

        set.set_cursor(3);
        set.extend_primary_to(5);
        assert_eq!(set.selected_text(&buf), "lo");
    }

    #[test]
    fn clamp_keeps_selections_valid_after_undo() {
        let mut buf = Buffer::from_text("a");
        let mut set = SelectionSet::new();
        set.set_cursor(1);
        set.insert(&mut buf, "ééé").unwrap();
        assert_eq!(set.primary().head, 7);
        assert!(buf.undo());
        set.clamp(&buf);
        assert_eq!(set.primary(), Selection::cursor(1));
    }

    #[test]
    fn vscode_multi_cursor_and_line_ops() {
        let mut buf = Buffer::from_text("foo bar\nfoo baz\nqux");
        let mut set = SelectionSet::new();

        // Ctrl+D selects word then next match
        assert!(set.add_next_match(&buf));
        assert_eq!(set.selected_text(&buf), "foo");
        assert!(set.add_next_match(&buf));
        assert_eq!(set.len(), 2);
        set.insert(&mut buf, "FOO").unwrap();
        assert_eq!(buf.text(), "FOO bar\nFOO baz\nqux");

        // Escape collapses to primary
        set.collapse_to_primary();
        assert_eq!(set.len(), 1);

        // Ctrl+Alt+Down adds cursor below
        set.set_cursor(0);
        set.add_cursor_below(&buf);
        assert_eq!(set.len(), 2);

        // Move line down & copy line down
        set.set_cursor(0);
        set.move_lines(&mut buf, false);
        assert_eq!(buf.text(), "FOO baz\nFOO bar\nqux");

        set.copy_lines(&mut buf, false);
        assert_eq!(buf.text(), "FOO baz\nFOO bar\nFOO bar\nqux");

        // Toggle line comment on & off
        set.set_cursor(0);
        set.toggle_line_comment(&mut buf, "//");
        assert_eq!(buf.line_text(0).as_deref(), Some("// FOO baz"));
        set.toggle_line_comment(&mut buf, "//");
        assert_eq!(buf.line_text(0).as_deref(), Some("FOO baz"));

        // Indent & outdent
        set.indent_lines(&mut buf, false);
        assert_eq!(buf.line_text(0).as_deref(), Some("    FOO baz"));
        set.indent_lines(&mut buf, true);
        assert_eq!(buf.line_text(0).as_deref(), Some("FOO baz"));
    }
}
