//! The text engine behind OpenPad++.
//!
//! Everything an editor does that is not drawing or talking to the operating
//! system lives here: the buffer, selections, undo, search, syntax
//! highlighting, folding, encodings. It has no UI dependency, so all of it can
//! be tested headlessly and reused.

#![forbid(unsafe_code)]

pub mod change;
pub mod chars;
mod codepages;
pub mod command;
pub mod diff;
pub mod display;
pub mod document;
pub mod editor;
pub mod editor_config;
pub mod encoding;
pub mod export;
pub mod files;
pub mod filter;
pub mod fuzzy;
pub mod handwritten;
pub mod history;
pub mod inspect;
pub mod line_ending;
pub mod links;
pub mod marks;
pub mod outline;
pub mod search;
pub mod selection;
pub mod session;
pub mod settings;
pub mod snippets;
pub mod spoken;
pub mod stats;
pub mod storage;
pub mod syntax;
pub mod table;
pub mod text;
pub mod theme;
pub mod transform;
pub mod words;

#[cfg(test)]
mod testing;

pub use change::{Change, ChangeSet, Edit, LineSpan, Transaction};
pub use display::{CellMetrics, DisplayMap, Fold, Metrics, Row, WrapIndent};
pub use encoding::Encoding;
pub use line_ending::{LineEnding, LineEndingCounts};
pub use selection::{Selection, Selections};
pub use text::{Bias, Point, Text};
