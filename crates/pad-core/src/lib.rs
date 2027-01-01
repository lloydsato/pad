//! The text engine behind Pad.
//!
//! Everything an editor does that is not drawing or talking to the operating
//! system lives here: the buffer, selections, undo, search, syntax
//! highlighting, folding, encodings. It has no UI dependency, so all of it can
//! be tested headlessly and reused.

#![forbid(unsafe_code)]

pub mod change;
pub mod chars;
mod codepages;
pub mod diff;
pub mod display;
pub mod document;
pub mod encoding;
pub mod history;
pub mod line_ending;
pub mod marks;
pub mod selection;
pub mod syntax;
pub mod text;

#[cfg(test)]
mod testing;

pub use change::{Change, ChangeSet, Edit, LineChange, Transaction};
pub use display::{CellMetrics, DisplayMap, Fold, Metrics, Row, WrapIndent};
pub use encoding::Encoding;
pub use line_ending::{LineEnding, LineEndingCounts};
pub use selection::{Selection, Selections};
pub use text::{Bias, Point, Text};
