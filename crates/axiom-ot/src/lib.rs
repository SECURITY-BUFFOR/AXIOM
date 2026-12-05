//! Server-side implementation of CodeMirror 6 change sets.
//!
//! The browser editor (`@codemirror/state`) describes edits as change sets and serialises them
//! with `ChangeSet.toJSON()`. This crate reads and writes that JSON form and implements the
//! same operations with the same results, so the collaboration server can apply, compose and
//! rebase the changes clients send:
//!
//! * [`ChangeSet::apply_str`]: apply to a document;
//! * [`ChangeSet::compose`]: one change set equivalent to two consecutive ones;
//! * [`ChangeSet::map`]: rebase a change set over a concurrent one (with insertion order bias);
//! * [`ChangeSet::map_pos`] / [`ChangeSet::map_pos_mode`]: move a position through a change;
//! * [`ChangeSet::invert`]: undo a change;
//! * [`Selection`] / [`SelectionRange`]: editor selections (`EditorSelection.toJSON()`) and
//!   their mapping through changes.
//!
//! All positions and lengths are counted in UTF-16 code units, as in JavaScript strings, and a
//! line break counts as one unit (`\n`). Inserted text is kept as UTF-16 internally, so positions
//! that fall between the two halves of a surrogate pair behave exactly like in the browser;
//! converting such a result back to a Rust `String` reports [`OtError::InvalidUtf16`].
//!
//! Two concurrent changes `a` and `b` made against the same document converge:
//! `a.compose(&b.map(&a, false)?)` and `b.compose(&a.map(&b, true)?)` produce the same document.

mod change;
mod core;
mod selection;

pub use change::{ChangeDesc, ChangeSet, ChangeSpec};
pub use selection::{Selection, SelectionRange};

/// How [`ChangeSet::map_pos_mode`] treats positions whose surroundings were deleted
/// (CodeMirror's `MapMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MapMode {
    /// Always map to a valid position, even when the context was deleted.
    #[default]
    Simple,
    /// Report deletion (`None`) when a deletion spans across the position.
    TrackDel,
    /// Report deletion when the character before the position is deleted.
    TrackBefore,
    /// Report deletion when the character after the position is deleted.
    TrackAfter,
}

/// Errors of change-set operations.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OtError {
    /// The JSON value is not a valid change set (or change description).
    #[error("invalid change set JSON: {0}")]
    InvalidJson(String),
    /// A document or change set has a different length than the change set requires.
    #[error("length mismatch: expected a document of length {expected}, got {actual}")]
    LengthMismatch {
        /// Length the operation requires.
        expected: usize,
        /// Length that was given.
        actual: usize,
    },
    /// A position or range lies outside the document.
    #[error("cannot map position {pos}: the document has only {len} UTF-16 units")]
    PositionOutOfRange {
        /// The offending position.
        pos: usize,
        /// Document length.
        len: usize,
    },
    /// A selection without ranges, or with a main index outside its ranges.
    #[error("a selection needs at least one range and a valid main index")]
    InvalidSelection,
    /// The resulting text contains an unpaired UTF-16 surrogate and cannot become a `String`.
    #[error("text contains an unpaired UTF-16 surrogate")]
    InvalidUtf16,
}

/// Anything positions can be mapped through: [`ChangeSet`] and [`ChangeDesc`].
pub trait MapPos {
    /// Maps `pos` (in the document before the change) to the document after it. `assoc < 0`
    /// keeps the position before insertions at that point, `assoc > 0` moves it after them.
    /// Returns `None` when `mode` asks to report a deletion that happened.
    fn map_pos_mode(&self, pos: usize, assoc: i32, mode: MapMode)
    -> Result<Option<usize>, OtError>;

    /// [`MapPos::map_pos_mode`] with [`MapMode::Simple`], which always yields a position.
    fn map_pos(&self, pos: usize, assoc: i32) -> Result<usize, OtError> {
        Ok(self
            .map_pos_mode(pos, assoc, MapMode::Simple)?
            .expect("simple mapping always yields a position"))
    }
}
