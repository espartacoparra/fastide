use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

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

#[derive(Debug, Clone)]
pub struct Buffer {
    original: OriginalText,
    added: String,
    pieces: PieceList,
    undo: Vec<Vec<Edit>>,
    redo: Vec<Vec<Edit>>,
    open_group: Option<Vec<Edit>>,
    /// Whether the next edit may extend the last undo step (typing runs).
    merge_next: bool,
    /// Undo stack depth at the last saved/loaded state, or `None` if that state
    /// was discarded by editing after undoing past it.
    saved_undo_depth: Option<usize>,
    /// Monotonically incremented on every text mutation (`replace`, `undo`, `redo`).
    revision: u64,
}

impl Default for Buffer {
    fn default() -> Self {
        Self {
            original: OriginalText::default(),
            added: String::new(),
            pieces: PieceList::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            open_group: None,
            merge_next: false,
            saved_undo_depth: Some(0),
            revision: 0,
        }
    }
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

    /// Monotonic counter incremented on every text mutation (`replace`, `undo`, `redo`).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether the buffer differs from the last opened or saved state.
    pub fn is_dirty(&self) -> bool {
        if self.open_group.as_ref().is_some_and(|g| !g.is_empty()) {
            return true;
        }
        self.saved_undo_depth != Some(self.undo.len())
    }

    /// Atomically writes the buffer to `path` via a sibling temporary file and
    /// rename, then re-maps `path` as the new read-only backing store.
    ///
    /// Replacing the file instead of truncating in place keeps any active
    /// `mmap` pages valid until the swap completes. Undo/redo history is
    /// preserved because edits store owned strings.
    pub fn save(&mut self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        self.break_undo_group();
        self.end_group();

        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let existing_perms = fs::metadata(path).ok().map(|m| m.permissions());

        let (tmp_path, file) = create_temp_file(parent)?;
        let write_result = (|| -> io::Result<()> {
            if let Some(perms) = existing_perms {
                let _ = file.set_permissions(perms);
            }
            let mut writer = BufWriter::new(file);
            for piece in self.pieces.iter() {
                writer.write_all(self.piece_str(piece).as_bytes())?;
            }
            writer.flush()?;
            writer
                .into_inner()
                .map_err(|e| e.into_error())?
                .sync_all()?;
            fs::rename(&tmp_path, path)?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        let original = OriginalText::open(path)?;
        let len = original.len();
        self.original = original;
        self.added = String::new();
        self.pieces = PieceList::default();
        if len > 0 {
            self.pieces.push_initial(Piece {
                source: Source::Original,
                start: 0,
                len,
            });
        }
        self.saved_undo_depth = Some(self.undo.len());
        Ok(())
    }

    /// 0-based line index containing byte `offset`.
    pub fn line_index(&self, offset: usize) -> usize {
        let target = offset.min(self.len());
        let mut lines = 0;
        self.pieces.for_each_in(0..target, |p, from, to| {
            lines += self
                .piece_slice(p, from, to)
                .bytes()
                .filter(|&b| b == b'\n')
                .count();
        });
        lines
    }

    /// Byte offset where 0-based `line` begins, or `None` if out of range.
    pub fn line_start_offset(&self, line: usize) -> Option<usize> {
        if line == 0 {
            return Some(0);
        }
        let mut seen = 0usize;
        let mut pos = 0usize;
        for piece in self.pieces.iter() {
            let bytes = self.piece_str(piece).as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\n' {
                    seen += 1;
                    if seen == line {
                        return Some(pos + i + 1);
                    }
                }
                i += 1;
            }
            pos += piece.len;
        }
        None
    }

    /// Byte range (`start..end`, excluding trailing `\n`) of 0-based `line`.
    pub fn line_range(&self, line: usize) -> Option<Range<usize>> {
        let start = self.line_start_offset(line)?;
        let end = self.line_end(start);
        Some(start..end)
    }

    /// Text of 0-based `line` without trailing `\n`, or `None` if out of range.
    pub fn line_text(&self, line: usize) -> Option<String> {
        let range = self.line_range(line)?;
        Some(self.slice_unchecked(range))
    }

    /// Byte offset at 0-based `(line, char_col)`, clamped to the document and
    /// line bounds.
    pub fn offset_at_line_col(&self, line: usize, col: usize) -> usize {
        let start = match self.line_start_offset(line) {
            Some(off) => off,
            None => self.line_start(self.len()),
        };
        self.offset_at_column(start, col)
    }

    /// Returns up to `count` lines starting at 0-based `first_line`, each as
    /// `(line_index, byte_range_without_newline, line_text)`.
    pub fn lines_in_range(
        &self,
        first_line: usize,
        count: usize,
    ) -> Vec<(usize, Range<usize>, String)> {
        if count == 0 {
            return Vec::new();
        }
        let Some(mut start) = self.line_start_offset(first_line) else {
            return Vec::new();
        };
        let len = self.len();
        let mut out = Vec::with_capacity(count);
        for idx in 0..count {
            let end = self.line_end(start);
            let text = self.slice_unchecked(start..end);
            out.push((first_line + idx, start..end, text));
            if end >= len {
                break;
            }
            start = end + 1;
        }
        out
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
        if self.redo.capacity() > 16 {
            self.redo.shrink_to_fit();
        }
        if self.saved_undo_depth.is_some_and(|d| self.undo.len() < d) {
            self.saved_undo_depth = None;
        }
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
            self.prune_undo_history();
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
                self.prune_undo_history();
            }
        }
    }

    /// Keeps undo history bounded by byte budget so large pastes/deletes
    /// release old edit snapshots promptly without limiting tiny typing runs.
    /// Always keeps at least the most recent undo step.
    fn prune_undo_history(&mut self) {
        const MAX_UNDO_BYTES: usize = 8 * 1024 * 1024;

        let group_bytes = |group: &[Edit]| -> usize {
            group
                .iter()
                .map(|e| e.removed.capacity() + e.inserted.capacity())
                .sum()
        };

        let last_large = self
            .undo
            .last()
            .is_some_and(|g| group_bytes(g) >= 4096);
        if !last_large && !self.undo.len().is_multiple_of(64) {
            return;
        }

        let mut total_bytes: usize = self.undo.iter().map(|g| group_bytes(g)).sum();
        if total_bytes <= MAX_UNDO_BYTES {
            return;
        }
        let mut drop_count = 0usize;
        while self.undo.len().saturating_sub(drop_count) > 1 && total_bytes > MAX_UNDO_BYTES {
            total_bytes = total_bytes.saturating_sub(group_bytes(&self.undo[drop_count]));
            drop_count += 1;
        }
        if drop_count > 0 {
            self.undo.drain(..drop_count);
            if self.undo.capacity() > self.undo.len().saturating_mul(2).max(32) {
                self.undo.shrink_to_fit();
            }
            if let Some(depth) = self.saved_undo_depth {
                self.saved_undo_depth = depth.checked_sub(drop_count);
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
        self.revision = self.revision.wrapping_add(1);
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

fn create_temp_file(dir: &Path) -> io::Result<(PathBuf, File)> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    for _ in 0..64 {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!(".fastide-save-{pid}-{n}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to create unique temporary file for save",
    ))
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

    #[test]
    fn save_replaces_mapped_file_and_preserves_undo() {
        let path = write_temp(b"hello\nworld");
        let mut b = Buffer::from_file(&path).unwrap();
        assert!(!b.is_dirty());

        b.insert(5, " rust").unwrap();
        assert!(b.is_dirty());

        b.save(&path).unwrap();
        assert!(!b.is_dirty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello rust\nworld");
        assert_eq!(b.text(), "hello rust\nworld");

        // Undo still works across save, and marks buffer dirty again.
        assert!(b.undo());
        assert_eq!(b.text(), "hello\nworld");
        assert!(b.is_dirty());

        // Redo returns to saved state -> clean again.
        assert!(b.redo());
        assert_eq!(b.text(), "hello rust\nworld");
        assert!(!b.is_dirty());

        // Editing after undoing past save discards the saved state.
        assert!(b.undo());
        b.insert(0, "!").unwrap();
        assert!(b.is_dirty());

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn line_queries_and_lines_in_range() {
        let mut b = Buffer::from_text("first\nsécond\n\nlast");
        b.insert(5, "!").unwrap(); // "first!\nsécond\n\nlast"
        assert_eq!(b.line_count(), 4);
        assert_eq!(b.line_index(0), 0);
        assert_eq!(b.line_index(6), 0);
        assert_eq!(b.line_index(7), 1);
        assert_eq!(b.line_index(b.len()), 3);

        assert_eq!(b.line_start_offset(0), Some(0));
        assert_eq!(b.line_start_offset(1), Some(7));
        assert_eq!(b.line_start_offset(2), Some(15));
        assert_eq!(b.line_start_offset(3), Some(16));
        assert_eq!(b.line_start_offset(4), None);

        assert_eq!(b.line_text(0).as_deref(), Some("first!"));
        assert_eq!(b.line_text(1).as_deref(), Some("sécond"));
        assert_eq!(b.line_text(2).as_deref(), Some(""));
        assert_eq!(b.line_text(3).as_deref(), Some("last"));
        assert_eq!(b.line_text(4), None);

        assert_eq!(b.offset_at_line_col(1, 2), 10); // after "sé" (1 + 2 bytes)
        assert_eq!(b.offset_at_line_col(99, 99), b.len());

        let slice = b.lines_in_range(1, 2);
        assert_eq!(
            slice,
            vec![
                (1, 7..14, "sécond".to_string()),
                (2, 15..15, "".to_string()),
            ]
        );
    }
}
