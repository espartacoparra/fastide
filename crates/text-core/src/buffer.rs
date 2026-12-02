use std::fmt;
use std::ops::Range;

use crate::pieces::{Piece, PieceList, Source};

/// One reversible edit: at `offset`, `removed` was replaced by `inserted`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Edit {
    offset: usize,
    removed: String,
    inserted: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    OutOfBounds { offset: usize, len: usize },
    NotCharBoundary(usize),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { offset, len } => {
                write!(f, "offset {offset} out of bounds (len {len})")
            }
            Self::NotCharBoundary(o) => write!(f, "offset {o} is not a char boundary"),
        }
    }
}

impl std::error::Error for EditError {}

#[derive(Debug, Clone, Default)]
pub struct Buffer {
    original: String,
    added: String,
    pieces: PieceList,
    undo: Vec<Vec<Edit>>,
    redo: Vec<Vec<Edit>>,
    open_group: Option<Vec<Edit>>,
}

impl Buffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_text(text: &str) -> Self {
        let mut b = Self::new();
        b.original = text.to_owned();
        if !text.is_empty() {
            b.pieces.push_initial(Piece {
                source: Source::Original,
                start: 0,
                len: text.len(),
            });
        }
        b
    }

    /// Length in bytes.
    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn text(&self) -> String {
        self.slice_unchecked(0..self.len())
    }

    pub fn slice(&self, range: Range<usize>) -> Result<String, EditError> {
        self.check_range(&range)?;
        Ok(self.slice_unchecked(range))
    }

    /// Number of lines (a trailing newline starts a new, empty line).
    pub fn line_count(&self) -> usize {
        1 + self
            .pieces
            .iter()
            .map(|p| self.piece_str(p).bytes().filter(|&b| b == b'\n').count())
            .sum::<usize>()
    }

    pub fn insert(&mut self, offset: usize, text: &str) -> Result<(), EditError> {
        self.replace(offset..offset, text)
    }

    pub fn delete(&mut self, range: Range<usize>) -> Result<(), EditError> {
        self.replace(range, "")
    }

    /// Replaces `range` with `text` as a single undoable step.
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> Result<(), EditError> {
        self.check_range(&range)?;
        if range.is_empty() && text.is_empty() {
            return Ok(());
        }
        let edit = Edit {
            offset: range.start,
            removed: self.slice_unchecked(range),
            inserted: text.to_owned(),
        };
        self.apply(&edit);
        match &mut self.open_group {
            Some(group) => group.push(edit),
            None => self.undo.push(vec![edit]),
        }
        self.redo.clear();
        Ok(())
    }

    /// Starts a group: every edit until [`Buffer::end_group`] undoes as one step
    /// (e.g. typing the same character at every cursor).
    pub fn begin_group(&mut self) {
        if self.open_group.is_none() {
            self.open_group = Some(Vec::new());
        }
    }

    pub fn end_group(&mut self) {
        if let Some(group) = self.open_group.take() {
            if !group.is_empty() {
                self.undo.push(group);
            }
        }
    }

    pub fn undo(&mut self) -> bool {
        self.end_group();
        let Some(group) = self.undo.pop() else {
            return false;
        };
        for edit in group.iter().rev() {
            let inverse = Edit {
                offset: edit.offset,
                removed: edit.inserted.clone(),
                inserted: edit.removed.clone(),
            };
            self.apply(&inverse);
        }
        self.redo.push(group);
        true
    }

    pub fn redo(&mut self) -> bool {
        self.end_group();
        let Some(group) = self.redo.pop() else {
            return false;
        };
        for edit in &group {
            self.apply(edit);
        }
        self.undo.push(group);
        true
    }

    /// The contiguous text from `offset` to the end of its piece.
    fn chunk_from(&self, offset: usize) -> &str {
        match self.pieces.piece_at(offset) {
            Some((p, inner)) => &self.piece_str(&p)[inner..],
            None => "",
        }
    }

    /// The contiguous text ending at `offset` (from the start of its piece).
    fn chunk_before(&self, offset: usize) -> &str {
        if offset == 0 {
            return "";
        }
        match self.pieces.piece_at(offset - 1) {
            Some((p, inner)) => &self.piece_str(&p)[..=inner],
            None => "",
        }
    }

    fn byte_at(&self, offset: usize) -> Option<u8> {
        let (p, inner) = self.pieces.piece_at(offset)?;
        Some(self.piece_str(&p).as_bytes()[inner])
    }

    /// Next char boundary strictly after `offset` (clamped to `len`).
    pub fn next_boundary(&self, offset: usize) -> usize {
        let len = self.len();
        let mut o = offset.min(len);
        if o == len {
            return o;
        }
        o += 1;
        while o < len && self.is_continuation_byte(o) {
            o += 1;
        }
        o
    }

    /// Previous char boundary strictly before `offset` (0 at the start).
    pub fn prev_boundary(&self, offset: usize) -> usize {
        let mut o = offset.min(self.len());
        if o == 0 {
            return 0;
        }
        o -= 1;
        while o > 0 && self.is_continuation_byte(o) {
            o -= 1;
        }
        o
    }

    /// The char starting at `offset`, if any.
    pub fn char_at(&self, offset: usize) -> Option<char> {
        if offset >= self.len() {
            return None;
        }
        self.slice_unchecked(offset..self.next_boundary(offset))
            .chars()
            .next()
    }

    /// Offset of the start of the line containing `offset`.
    pub fn line_start(&self, offset: usize) -> usize {
        let mut o = offset.min(self.len());
        while o > 0 {
            let chunk = self.chunk_before(o);
            if let Some(i) = chunk.rfind('\n') {
                return o - chunk.len() + i + 1;
            }
            o -= chunk.len();
        }
        0
    }

    /// Offset of the end of the line containing `offset` (before the `\n`).
    pub fn line_end(&self, offset: usize) -> usize {
        let len = self.len();
        let mut o = offset.min(len);
        while o < len {
            let chunk = self.chunk_from(o);
            if let Some(i) = chunk.find('\n') {
                return o + i;
            }
            o += chunk.len();
        }
        len
    }

    /// Column of `offset` counted in chars from its line start.
    pub fn column(&self, offset: usize) -> usize {
        let start = self.line_start(offset);
        self.slice_unchecked(start..offset.min(self.len()))
            .chars()
            .count()
    }

    /// Offset of char column `col` on the line starting at `line_start`,
    /// clamped to the line end.
    pub fn offset_at_column(&self, line_start: usize, col: usize) -> usize {
        let end = self.line_end(line_start);
        let mut o = line_start;
        for _ in 0..col {
            if o >= end {
                break;
            }
            o = self.next_boundary(o);
        }
        o.min(end)
    }

    fn apply(&mut self, edit: &Edit) {
        let end = edit.offset + edit.removed.len();
        self.pieces.remove_range(edit.offset..end);
        self.insert_text(edit.offset, &edit.inserted);
    }

    fn insert_text(&mut self, offset: usize, text: &str) {
        if text.is_empty() {
            return;
        }
        let piece = Piece {
            source: Source::Added,
            start: self.added.len(),
            len: text.len(),
        };
        self.added.push_str(text);
        self.pieces.insert(offset, piece);
    }

    fn piece_str(&self, p: &Piece) -> &str {
        let src = match p.source {
            Source::Original => &self.original,
            Source::Added => &self.added,
        };
        &src[p.start..p.start + p.len]
    }

    fn slice_unchecked(&self, range: Range<usize>) -> String {
        let mut out = String::with_capacity(range.len());
        self.pieces.for_each_in(range, |p, from, to| {
            out.push_str(&self.piece_str(p)[from..to]);
        });
        out
    }

    fn check_range(&self, range: &Range<usize>) -> Result<(), EditError> {
        let len = self.len();
        for &o in [range.start, range.end].iter() {
            if o > len {
                return Err(EditError::OutOfBounds { offset: o, len });
            }
            if o < len && self.is_continuation_byte(o) {
                return Err(EditError::NotCharBoundary(o));
            }
        }
        if range.start > range.end {
            return Err(EditError::OutOfBounds {
                offset: range.start,
                len: range.end,
            });
        }
        Ok(())
    }

    fn is_continuation_byte(&self, offset: usize) -> bool {
        self.byte_at(offset).is_some_and(|b| b & 0xC0 == 0x80)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_buffer() {
        let b = Buffer::new();
        assert!(b.is_empty());
        assert_eq!(b.text(), "");
        assert_eq!(b.line_count(), 1);
    }

    #[test]
    fn insert_middle_start_end() {
        let mut b = Buffer::from_text("hello");
        b.insert(2, "XX").unwrap();
        assert_eq!(b.text(), "heXXllo");
        b.insert(0, ">").unwrap();
        b.insert(b.len(), "<").unwrap();
        assert_eq!(b.text(), ">heXXllo<");
    }

    #[test]
    fn delete_across_pieces() {
        let mut b = Buffer::from_text("hello world");
        b.insert(5, ",").unwrap();
        b.delete(3..8).unwrap();
        assert_eq!(b.text(), "helorld");
        assert_eq!(b.len(), 7);
    }

    #[test]
    fn undo_redo_roundtrip() {
        let mut b = Buffer::from_text("abc");
        b.insert(3, "def").unwrap();
        b.delete(0..2).unwrap();
        assert_eq!(b.text(), "cdef");
        assert!(b.undo());
        assert_eq!(b.text(), "abcdef");
        assert!(b.undo());
        assert_eq!(b.text(), "abc");
        assert!(!b.undo());
        assert!(b.redo());
        assert!(b.redo());
        assert_eq!(b.text(), "cdef");
        assert!(!b.redo());
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut b = Buffer::from_text("a");
        b.insert(1, "b").unwrap();
        b.undo();
        b.insert(1, "c").unwrap();
        assert!(!b.redo());
        assert_eq!(b.text(), "ac");
    }

    #[test]
    fn rejects_bad_offsets() {
        let mut b = Buffer::from_text("héllo");
        assert!(matches!(
            b.insert(99, "x"),
            Err(EditError::OutOfBounds { .. })
        ));
        assert_eq!(b.insert(2, "x"), Err(EditError::NotCharBoundary(2)));
        assert_eq!(b.text(), "héllo");
    }

    #[test]
    fn counts_lines() {
        let b = Buffer::from_text("a\nb\n");
        assert_eq!(b.line_count(), 3);
    }

    #[test]
    fn slice_returns_range() {
        let mut b = Buffer::from_text("hello world");
        b.insert(5, "!!").unwrap();
        assert_eq!(b.slice(3..9).unwrap(), "lo!! w");
    }

    /// Deterministic pseudo-random edits compared against a plain `String` model.
    #[test]
    fn matches_string_model() {
        let mut seed: u64 = 0x9E3779B97F4A7C15;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut b = Buffer::from_text("the quick brown fox");
        let mut model = String::from("the quick brown fox");
        let samples = ["a", "xyz", "\n", "é", "ñandú", ""];
        for _ in 0..2000 {
            let r = next();
            let boundaries: Vec<usize> = model
                .char_indices()
                .map(|(i, _)| i)
                .chain(std::iter::once(model.len()))
                .collect();
            let a = boundaries[(next() as usize) % boundaries.len()];
            let c = boundaries[(next() as usize) % boundaries.len()];
            let (lo, hi) = (a.min(c), a.max(c));
            match r % 3 {
                0 => {
                    let t = samples[(next() as usize) % samples.len()];
                    b.insert(lo, t).unwrap();
                    model.insert_str(lo, t);
                }
                1 => {
                    b.delete(lo..hi).unwrap();
                    model.replace_range(lo..hi, "");
                }
                _ => {
                    let t = samples[(next() as usize) % samples.len()];
                    b.replace(lo..hi, t).unwrap();
                    model.replace_range(lo..hi, t);
                }
            }
            assert_eq!(b.text(), model);
            assert_eq!(b.len(), model.len());
        }
        while b.undo() {}
        assert_eq!(b.text(), "the quick brown fox");
    }
}
