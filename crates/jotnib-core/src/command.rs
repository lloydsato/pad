//! Everything that can be done to a document, as data.
//!
//! Menus, shortcuts, the command palette and macros all run the same
//! [`Command`] values. A macro is a list of them, which is why it can be read,
//! edited and shared as a text file.

use serde::{Deserialize, Serialize};

use crate::{
    line_ending::LineEnding,
    search::Query,
    transform::{Blanks, Case, Convert, Digest, Sort},
};

/// Somewhere a caret can go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    /// Stops at the humps of `camelCase` as well.
    SubwordLeft,
    SubwordRight,
    /// Of the row on screen. The start goes to the first letter, then to the
    /// edge.
    RowStart,
    RowEnd,
    LineStart,
    LineEnd,
    ParagraphUp,
    ParagraphDown,
    PageUp,
    PageDown,
    DocumentStart,
    DocumentEnd,
    MatchingBracket,
    NextBookmark,
    PreviousBookmark,
    /// Text marked with a pen, any or a given one.
    NextMark(Option<u8>),
    PreviousMark(Option<u8>),
    /// Lines changed since the file was opened or last committed.
    NextChange,
    PreviousChange,
    /// A line by number, counting from 1.
    Line(usize),
}

/// What to do to the lines a selection touches, or to all lines if nothing is
/// selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LineOperation {
    Sort(Sort),
    Reverse,
    Shuffle,
    RemoveDuplicates,
    RemoveConsecutiveDuplicates,
    /// Lines with nothing on them but blanks.
    RemoveEmpty,
    /// Several empty lines in a row become one.
    CollapseEmpty,
    Trim(Blanks),
    /// Turns indentation, or every tab, into spaces.
    TabsToSpaces {
        leading_only: bool,
    },
    SpacesToTabs,
    /// Breaks lines longer than this many columns, or than what is set.
    Wrap(Option<usize>),
}

/// What happens to lines that match a search, or that have a bookmark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LineAction {
    Copy,
    Cut,
    Remove,
    /// Removes all the others.
    Keep,
}

/// Numbers for the column editor: one per caret, or one per line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Sequence {
    pub start: i64,
    pub step: i64,
    /// How often each number is used before moving on.
    pub repeat: u32,
    /// At least this many digits, filled up with zeros.
    pub digits: u32,
    /// 10, or 2, 8 or 16. Or 26 for letters.
    pub base: u32,
    pub capitals: bool,
}

impl Default for Sequence {
    fn default() -> Self {
        Self {
            start: 1,
            step: 1,
            repeat: 1,
            digits: 1,
            base: 10,
            capitals: false,
        }
    }
}

impl Sequence {
    pub fn number(&self, index: usize) -> String {
        let steps = index as i64 / i64::from(self.repeat.max(1));
        let value = self.start.wrapping_add(self.step.wrapping_mul(steps));
        let mut rest = value.unsigned_abs();
        let mut digits = Vec::new();
        if self.base == 26 {
            // a, b, … z, aa, ab, …
            while rest > 0 {
                rest -= 1;
                digits.push(b'a' + (rest % 26) as u8);
                rest /= 26;
            }
        } else {
            let base = u64::from(self.base.clamp(2, 16));
            while rest > 0 || digits.is_empty() {
                digits.push(b"0123456789abcdef"[(rest % base) as usize]);
                rest /= base;
            }
            while digits.len() < self.digits as usize {
                digits.push(b'0');
            }
        }
        if value < 0 {
            digits.push(b'-');
        }
        let text: String = digits.into_iter().rev().map(char::from).collect();
        if self.capitals {
            text.to_uppercase()
        } else {
            text
        }
    }
}

/// How the text of several selections is arranged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Arrangement {
    /// Each takes the text of the one before it.
    RotateForward,
    RotateBackward,
    Sort(Sort),
    Reverse,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Command {
    // ----- typing -----------------------------------------------------------
    /// Text as typed: brackets close themselves and quotes wrap a selection.
    Type(String),
    /// Text exactly as given.
    Insert(String),
    /// A new line that continues the indentation, list or comment.
    NewLine,
    /// Just a line break.
    NewLinePlain,
    NewLineAbove,
    NewLineBelow,
    /// Tab: indents selected lines, otherwise inserts an indent or a tab.
    Tab,
    Indent,
    Outdent,
    /// Deletes the selection, or what a motion would pass over.
    Delete(Motion),
    /// Swaps the characters around the caret, as ⌃T does on a Mac.
    Transpose,

    // ----- clipboard --------------------------------------------------------
    Cut,
    Copy,
    /// Adds to what is on the clipboard.
    CopyAppend,
    Paste,
    /// Pastes without adjusting indentation or spreading over carets.
    PastePlain,

    // ----- history ----------------------------------------------------------
    Undo,
    Redo,

    // ----- moving and selecting ----------------------------------------------
    Move(Motion),
    /// Moves the end of the selection that is not anchored.
    Extend(Motion),
    SelectAll,
    SelectLine,
    SelectWord,
    SelectParagraph,
    /// From the caret to the bracket around it, then the next one out.
    SelectBrackets,
    /// Grows the selection to the next larger unit: word, quotes, brackets,
    /// block.
    Expand,
    Shrink,
    /// Switches which end of each selection moves.
    SwapEnds,
    /// Leaves a caret at the start or the end of each selection.
    Collapse {
        to_end: bool,
    },

    // ----- several carets ----------------------------------------------------
    /// Back to one caret, then back to no selection.
    Cancel,
    AddCaretAbove,
    AddCaretBelow,
    /// Selects the word at the caret, then adds the next place it occurs.
    SelectNext,
    SelectPrevious,
    /// Lets go of the last one added and takes the next.
    SkipNext,
    SelectAllOccurrences,
    RemoveLastCaret,
    /// A caret on every selected line.
    SplitIntoLines,
    /// Selects every match.
    SelectMatches {
        query: Query,
        #[serde(default)]
        in_selection: bool,
    },
    /// Keeps the selections whose text matches, or the ones that do not.
    FilterSelections {
        query: Query,
        keep: bool,
    },
    /// Cuts selections into pieces wherever the query matches.
    SplitSelections(Query),
    /// Pads with spaces so that all carets are in one column.
    AlignCarets,
    Arrange(Arrangement),
    InsertSequence(Sequence),

    // ----- lines ---------------------------------------------------------------
    DuplicateLines,
    DeleteLines,
    MoveLinesUp,
    MoveLinesDown,
    JoinLines,
    Lines(LineOperation),
    ConvertLineEndings(LineEnding),

    // ----- text ----------------------------------------------------------------
    ChangeCase(Case),
    Convert(Convert),
    /// Replaces the selection with its checksum.
    Hash(Digest),
    ToggleLineComment,
    ToggleBlockComment,

    // ----- search --------------------------------------------------------------
    FindNext(Query),
    FindPrevious(Query),
    /// Replaces the selected match and moves to the next one.
    Replace {
        query: Query,
        with: String,
        #[serde(default)]
        preserve_case: bool,
    },
    ReplaceAll {
        query: Query,
        with: String,
        #[serde(default)]
        preserve_case: bool,
        #[serde(default)]
        in_selection: bool,
    },
    /// Copies, cuts, removes or keeps every line that matches.
    MatchingLines {
        query: Query,
        action: LineAction,
        #[serde(default)]
        in_selection: bool,
    },
    BookmarkMatches {
        query: Query,
        #[serde(default)]
        in_selection: bool,
    },

    // ----- marks and bookmarks ----------------------------------------------------
    ToggleBookmark,
    ClearBookmarks,
    BookmarkedLines(LineAction),
    InvertBookmarks,
    /// Marks the selection with a pen, or takes that mark off again.
    ToggleMark(u8),
    /// Marks every match with a pen, or takes those marks off again.
    MarkMatches {
        query: Query,
        pen: u8,
        #[serde(default)]
        in_selection: bool,
    },
    ClearMarks(Option<u8>),

    // ----- folding ---------------------------------------------------------------
    Fold,
    Unfold,
    ToggleFold,
    FoldAll,
    UnfoldAll,
    /// Folds everything at this depth, counting from 1.
    FoldLevel(u8),

    // ----- changes ----------------------------------------------------------------
    /// Puts the lines around the caret back to how they were.
    RevertChange,
}

impl Command {
    /// Whether this may change the text, which a read-only document refuses.
    pub fn edits(&self) -> bool {
        !matches!(
            self,
            Self::Copy
                | Self::CopyAppend
                | Self::Move(_)
                | Self::Extend(_)
                | Self::SelectAll
                | Self::SelectLine
                | Self::SelectWord
                | Self::SelectParagraph
                | Self::SelectBrackets
                | Self::Expand
                | Self::Shrink
                | Self::SwapEnds
                | Self::Collapse { .. }
                | Self::Cancel
                | Self::AddCaretAbove
                | Self::AddCaretBelow
                | Self::SelectNext
                | Self::SelectPrevious
                | Self::SkipNext
                | Self::SelectAllOccurrences
                | Self::RemoveLastCaret
                | Self::SplitIntoLines
                | Self::SelectMatches { .. }
                | Self::FilterSelections { .. }
                | Self::SplitSelections(_)
                | Self::FindNext(_)
                | Self::FindPrevious(_)
                | Self::BookmarkMatches { .. }
                | Self::MatchingLines {
                    action: LineAction::Copy,
                    ..
                }
                | Self::ToggleBookmark
                | Self::ClearBookmarks
                | Self::BookmarkedLines(LineAction::Copy)
                | Self::InvertBookmarks
                | Self::ToggleMark(_)
                | Self::MarkMatches { .. }
                | Self::ClearMarks(_)
                | Self::Fold
                | Self::Unfold
                | Self::ToggleFold
                | Self::FoldAll
                | Self::UnfoldAll
                | Self::FoldLevel(_)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequences() {
        let numbers = |sequence: Sequence, count: usize| -> Vec<String> {
            (0..count).map(|index| sequence.number(index)).collect()
        };
        assert_eq!(numbers(Sequence::default(), 3), ["1", "2", "3"]);
        let sequence = Sequence {
            start: 8,
            step: 2,
            repeat: 2,
            digits: 3,
            ..Sequence::default()
        };
        assert_eq!(numbers(sequence, 4), ["008", "008", "010", "010"]);
        let hex = Sequence {
            start: 254,
            base: 16,
            capitals: true,
            ..Sequence::default()
        };
        assert_eq!(numbers(hex, 3), ["FE", "FF", "100"]);
        let letters = Sequence {
            start: 26,
            base: 26,
            ..Sequence::default()
        };
        assert_eq!(numbers(letters, 2), ["z", "aa"]);
        let down = Sequence {
            start: 1,
            step: -1,
            digits: 2,
            ..Sequence::default()
        };
        assert_eq!(numbers(down, 3), ["01", "00", "-01"]);
    }

    #[test]
    fn macros_read_like_a_list_of_steps() {
        let steps = vec![
            Command::SelectAll,
            Command::Type("hi".into()),
            Command::Move(Motion::LineEnd),
            Command::Move(Motion::Line(3)),
            Command::Lines(LineOperation::Sort(Sort::default())),
            Command::ReplaceAll {
                query: Query::regex("a+"),
                with: "b".into(),
                preserve_case: false,
                in_selection: false,
            },
        ];
        let json = serde_json::to_string(&steps).unwrap();
        assert!(json.starts_with(
            r#"["select-all",{"type":"hi"},{"move":"line-end"},{"move":{"line":3}},{"lines":{"sort""#
        ));
        assert_eq!(serde_json::from_str::<Vec<Command>>(&json).unwrap(), steps);

        // Left-out settings fall back to sensible ones.
        let written: Command =
            serde_json::from_str(r#"{"replace-all":{"query":{"find":"a"},"with":"b"}}"#).unwrap();
        assert!(written.edits());
    }
}
