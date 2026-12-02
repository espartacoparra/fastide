use std::fmt;
use std::ops::Range;
use std::path::Path;

use crate::pieces::{Piece, PieceList, Source};
use crate::source::OriginalText;

/// Bytes [`Buffer::line_start`] and [`Buffer::line_end`] inspect per step while
/// walking through a piece. Bounding each step keeps a line lookup independent
/// of the piece size, which matters when a whole 1 GB file is one piece.
const SCAN_WINDOW: usize = 4096;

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
    original: OriginalText,
    added: String,
    pieces: PieceList,
    undo: Vec<Vec<Edit>>,
    redo: Vec<Vec<Edit>>,
    open_group: Option<Vec<Edit>>,
    /// Whether the next edit may extend the last undo step (typing runs).
    merge_next: bool,
}

impl Buffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_text(text: &str) -> Self {
        let mut b = Self::new();
        b.original = OriginalText::owned(text.to_owned());
        if !text.is_empty() {
            b.pieces.push_initial(Piece {
                source: Source::Original,
                start: 0,
                len: text.len(),
            });
        }
        b
    }

    /// Opens `path` as a lazily mapped, read-only buffer.
    ///
    /// The file is memory-mapped rather than read into the heap; it is
    /// validated as UTF-8 once here, so invalid files fail at open time.
    pub fn from_file(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let original = OriginalText::open(path.as_ref())?;
        let len = original.len();
        let mut b = Self::new();
        b.original = original;
        if len > 0 {
            b.pieces.push_initial(Piece {
                source: Source::Original,
                start: 0,
                len,
            });
        }
        Ok(b)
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

    /// Replaces `range` with `text`.
    ///
    /// Consecutive single-character typing or deleting extends the previous
    /// undo step; call [`Buffer::break_undo_group`] to force a new one.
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
        self.redo.clear();
        // Only a single-character edit is a typing unit; a paste or a
        // replacement must never absorb the typing that follows it.
        let typed = is_typing_unit(&edit);
        if let Some(group) = &mut self.open_group {
            group.push(edit);
            self.merge_next = false;
        } else {
            if !(self.merge_next && Self::merge_into_last(&mut self.undo, &edit)) {
                self.undo.push(vec![edit]);
            }
            self.merge_next = typed;
        }
        Ok(())
    }

    /// Applies `edit`'s geometry to the last edit of the last undo group when it
    /// is a simple continuation of a typing or deleting run.
    fn merge_into_last(undo: &mut [Vec<Edit>], edit: &Edit) -> bool {
        let Some(last) = undo.last_mut().and_then(|group| group.last_mut()) else {
            return false;
        };
        // Typing right after the previous insert: extend that insert.
        if last.removed.is_empty() && edit.removed.is_empty() {
            let Some(c) = single_char(&edit.inserted) else {
                return false;
            };
            if c == '\n' || edit.offset != last.offset + last.inserted.len() {
                return false;
            }
            last.inserted.push(c);
            return true;
        }
        // Backspace or forward-delete right next to the previous deletion.
        if last.inserted.is_empty() && edit.inserted.is_empty() {
            let Some(c) = single_char(&edit.removed).filter(|&c| c != '\n') else {
                return false;
            };
            if edit.offset + edit.removed.len() == last.offset {
                // Backspace: the new char sits just before the previous one.
                last.offset = edit.offset;
                last.removed.insert(0, c);
                return true;
            }
            if edit.offset == last.offset {
                // Forward delete: the new char sits at the same offset.
                last.removed.push(c);
                return true;
            }
        }
        false
    }

    /// Starts a group: every edit until [`Buffer::end_group`] undoes as one step
    /// (e.g. typing the same character at every cursor).
    pub fn begin_group(&mut self) {
        self.merge_next = false;
        if self.open_group.is_none() {
            self.open_group = Some(Vec::new());
        }
    }

    pub fn end_group(&mut self) {
        self.merge_next = false;
        if let Some(group) = self.open_group.take() {
            if !group.is_empty() {
                self.undo.push(group);
            }
        }
    }

    /// Stops the next edit from merging into the previous undo step. The UI
    /// calls this on cursor moves so a new typing run starts a new step.
    pub fn break_undo_group(&mut self) {
        self.merge_next = false;
    }

    pub fn undo(&mut self) -> bool {
        self.merge_next = false;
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
        self.merge_next = false;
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
    /// Bytes `from..to` (relative to the piece) of the text behind `p`. Reads
    /// only that window, which matters when the piece spans a whole file.
    fn piece_slice(&self, p: &Piece, from: usize, to: usize) -> &str {
        match p.source {
            Source::Original => self.original.slice(p.start + from, p.start + to),
            Source::Added => &self.added[p.start + from..p.start + to],
        }
    }

    fn piece_byte(&self, p: &Piece, inner: usize) -> u8 {
        match p.source {
            Source::Original => self.original.byte(p.start + inner),
            Source::Added => self.added.as_bytes()[p.start + inner],
        }
    }

    /// Largest char boundary (piece-relative) that is `<= inner`.
    fn floor_piece_boundary(&self, p: &Piece, inner: usize) -> usize {
        let mut i = inner.min(p.len);
        while i > 0 && i < p.len && self.piece_byte(p, i) & 0xC0 == 0x80 {
            i -= 1;
        }
        i
    }

    /// The contiguous text from `offset` to the end of its piece, at most
    /// [`SCAN_WINDOW`] bytes: callers walk the piece in windows, so a huge
    /// piece (a whole 1 GB file is one piece) is never scanned in one go.
    fn chunk_from(&self, offset: usize) -> &str {
        match self.pieces.piece_at(offset) {
            Some((p, inner)) => {
                let end = self.floor_piece_boundary(&p, (inner + SCAN_WINDOW).min(p.len));
                self.piece_slice(&p, inner, end)
            }
            None => "",
        }
    }

    /// The text ending at `offset` (from the start of its piece), at most
    /// [`SCAN_WINDOW`] bytes. See [`Buffer::chunk_from`].
    fn chunk_before(&self, offset: usize) -> &str {
        if offset == 0 {
            return "";
        }
        match self.pieces.piece_at(offset - 1) {
            Some((p, inner)) => {
                let end = inner + 1;
                let start = self.floor_piece_boundary(&p, end.saturating_sub(SCAN_WINDOW));
                self.piece_slice(&p, start, end)
            }
            None => "",
        }
    }

    fn byte_at(&self, offset: usize) -> Option<u8> {
        let (p, inner) = self.pieces.piece_at(offset)?;
        Some(self.piece_byte(&p, inner))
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
        match p.source {
            Source::Original => self.original.slice(p.start, p.start + p.len),
            Source::Added => &self.added[p.start..p.start + p.len],
        }
    }

    fn slice_unchecked(&self, range: Range<usize>) -> String {
        let mut out = String::with_capacity(range.len());
        self.pieces.for_each_in(range, |p, from, to| {
            out.push_str(self.piece_slice(p, from, to));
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

/// The single char in `s`, or `None` when it is empty or holds several chars.
fn single_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

/// Whether `edit` is one character typed or deleted, i.e. the kind of edit a
/// typing run may extend. A newline ends the run.
fn is_typing_unit(edit: &Edit) -> bool {
    let single = |s: &str| single_char(s).is_some_and(|c| c != '\n');
    (edit.removed.is_empty() && single(&edit.inserted))
        || (edit.inserted.is_empty() && single(&edit.removed))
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
    fn line_lookup_inside_a_long_line() {
        // A 20 KiB line with no newline forces several scan windows.
        let text = "x".repeat(20_000) + "\nsecond\n";
        let b = Buffer::from_text(&text);
        assert_eq!(b.line_start(15_000), 0);
        assert_eq!(b.line_end(15_000), 20_000);
        assert_eq!(b.line_start(20_001), 20_001);
        assert_eq!(b.line_end(20_001), 20_007);
        assert_eq!(b.line_count(), 3);
    }

    #[test]
    fn line_lookup_with_multibyte_text_across_windows() {
        let text = "é".repeat(3_000) + "\n";
        let b = Buffer::from_text(&text);
        let probe = 3_000; // char boundary, 1_500 chars into the line
        assert_eq!(b.line_start(probe), 0);
        assert_eq!(b.line_end(probe), 6_000);
        assert_eq!(b.column(probe), 1_500);
    }

    #[test]
    fn paste_does_not_absorb_following_typing() {
        let mut b = Buffer::from_text("");
        b.insert(0, "xyz").unwrap();
        b.insert(3, "a").unwrap();
        assert_eq!(b.text(), "xyza");
        assert!(b.undo());
        assert_eq!(b.text(), "xyz");
        assert!(b.undo());
        assert_eq!(b.text(), "");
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

    fn unique_path() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("text-core-test-{}-{n}.txt", std::process::id()))
    }

    fn write_temp(bytes: &[u8]) -> std::path::PathBuf {
        let path = unique_path();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn from_file_round_trips_utf8_with_trailing_newline() {
        let path = write_temp("héllo ñandú\n".as_bytes());
        let b = Buffer::from_file(&path).unwrap();
        assert_eq!(b.text(), "héllo ñandú\n");
        assert_eq!(b.len(), "héllo ñandú\n".len());
        assert_eq!(b.line_count(), 2);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn from_file_empty_file_is_empty_buffer() {
        let path = write_temp(b"");
        let b = Buffer::from_file(&path).unwrap();
        assert!(b.is_empty());
        assert_eq!(b.text(), "");
        assert_eq!(b.line_count(), 1);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn file_backed_edits_undo_to_file_text() {
        let path = write_temp("abc\ndef".as_bytes());
        let mut b = Buffer::from_file(&path).unwrap();
        b.insert(1, "X").unwrap();
        b.delete(0..2).unwrap();
        assert_ne!(b.text(), "abc\ndef");
        while b.undo() {}
        assert_eq!(b.text(), "abc\ndef");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn from_file_rejects_invalid_utf8() {
        let path = write_temp(&[0xFF, 0xFE]);
        assert!(Buffer::from_file(&path).is_err());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn from_file_missing_path_returns_err() {
        let path = unique_path();
        assert!(!path.exists());
        assert!(Buffer::from_file(&path).is_err());
    }
}
