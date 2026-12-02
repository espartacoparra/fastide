//! Headless text buffer for fastIde.
//!
//! A piece table: the original text and an append-only "added" buffer are never
//! mutated; the document is a sequence of pieces pointing into them. Edits only
//! split/replace pieces, so they never copy the document.
//!
//! [`Buffer::from_file`] memory-maps a file instead of copying it, so opening a
//! large file does not load it into the heap. The mapping is read-only and is
//! validated as UTF-8 once at open time.
//!
//! All offsets are **byte offsets** and must lie on UTF-8 char boundaries.

mod buffer;
mod pieces;
mod selection;
mod source;

pub use buffer::{Buffer, EditError};
pub use selection::{Motion, Selection, SelectionSet};
