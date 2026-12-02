//! Headless text buffer for fastIde.
//!
//! A piece table: the original text and an append-only "added" buffer are never
//! mutated; the document is a sequence of pieces pointing into them. Edits only
//! split/replace pieces, so they never copy the document.
//!
//! All offsets are **byte offsets** and must lie on UTF-8 char boundaries.

mod buffer;
mod pieces;
mod selection;

pub use buffer::{Buffer, EditError};
pub use selection::{Motion, Selection, SelectionSet};
