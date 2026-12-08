use std::fmt;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;

use memmap2::Mmap;

/// The immutable original text that pieces point into.
///
/// It is either an owned `String` (created from memory) or a read-only memory
/// map of a file. The mapping is never written to: saving must replace the file
/// rather than modify it in place, otherwise live readers would see the change.
#[derive(Clone)]
pub(crate) enum OriginalText {
    Owned(String),
    Mapped(Arc<Mmap>),
}

impl Default for OriginalText {
    fn default() -> Self {
        Self::Owned(String::new())
    }
}

impl fmt::Debug for OriginalText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Owned(text) => f.debug_tuple("Owned").field(text).finish(),
            Self::Mapped(map) => f
                .debug_struct("Mapped")
                .field("len", &map.len())
                .finish_non_exhaustive(),
        }
    }
}

impl OriginalText {
    pub fn owned(text: String) -> Self {
        Self::Owned(text)
    }

    /// Loads `path` into memory for normal files (`<= 4 MiB`), or memory-maps
    /// larger files without copying. UTF-8 is validated once here, so later
    /// slices can assume valid text.
    pub fn open(path: &Path) -> io::Result<Self> {
        const MMAP_THRESHOLD_BYTES: u64 = 4 * 1024 * 1024;
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        if len == 0 {
            return Ok(Self::Owned(String::new()));
        }
        if len <= MMAP_THRESHOLD_BYTES {
            drop(file);
            let text = std::fs::read_to_string(path)?;
            return Ok(Self::Owned(text));
        }
        #[allow(unsafe_code)]
        // SAFETY: the mapping is read-only (`Mmap::map` hands out only shared
        // access) and is never written through. Saving must replace the file
        // instead of writing in place, so no writer can mutate mapped pages
        // while they are borrowed.
        let map = unsafe { Mmap::map(&file)? };
        std::str::from_utf8(&map).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(Self::Mapped(Arc::new(map)))
    }

    /// Length in bytes.
    pub fn len(&self) -> usize {
        match self {
            Self::Owned(text) => text.len(),
            Self::Mapped(map) => map.len(),
        }
    }

    /// The byte at `offset`. Never validates UTF-8: used to walk char
    /// boundaries, where a single continuation byte is not valid text.
    pub fn byte(&self, offset: usize) -> u8 {
        match self {
            Self::Owned(text) => text.as_bytes()[offset],
            Self::Mapped(map) => map[offset],
        }
    }

    /// Returns the text in `start..end`.
    ///
    /// The range must be in bounds and on char boundaries; both are `Buffer`
    /// invariants. Invalid UTF-8 cannot occur because [`Self::open`] validated
    /// the whole map before it was handed out.
    pub fn slice(&self, start: usize, end: usize) -> &str {
        match self {
            Self::Owned(text) => &text[start..end],
            Self::Mapped(map) => std::str::from_utf8(&map[start..end]).expect("validated at open"),
        }
    }
}
