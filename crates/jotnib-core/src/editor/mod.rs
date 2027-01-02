//! A view of a document: what is selected, what is folded, and how every
//! [`Command`] changes that or the text.
//!
//! Several editors can look at one [`Document`]. Each catches up with what the
//! others did through [`Editor::sync`].

mod find;
mod lines;
mod motion;
mod play;
mod select;
mod typing;

pub use lines::trailing_blanks;
pub use play::{Course, Place, Played, Times};

use std::{ops::Range, sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{
    change::{ChangeSet, Edit, Transaction},
    chars::WordStop,
    command::{Command, LineAction},
    display::{DisplayMap, Fold, Metrics},
    document::Document,
    history::EditKind,
    selection::{Selection, Selections},
    text::{Bias, Text},
    transform::{Convert, change_case, convert, digest},
};

/// Preferences that change what commands do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Typing `(` also types `)`, and typing a quote wraps what is selected.
    pub auto_close: bool,
    /// New lines start where the code around them suggests.
    pub auto_indent: bool,
    /// Return inside a list starts the next item.
    pub continue_lists: bool,
    /// Where moving by word stops. Platforms differ.
    pub word_stop: WordStop,
    /// Copying with nothing selected takes the whole line.
    pub copy_whole_line: bool,
    /// How many columns a line should have at most.
    pub line_length: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            auto_close: true,
            auto_indent: true,
            continue_lists: true,
            word_stop: if cfg!(target_os = "macos") {
                WordStop::End
            } else {
                WordStop::Start
            },
            copy_whole_line: true,
            line_length: 80,
        }
    }
}

/// What is on the clipboard, with what plain text cannot say about it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clip {
    pub text: String,
    pub shape: ClipShape,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClipShape {
    #[default]
    Plain,
    /// Whole lines, copied with nothing selected. Pasting puts them above the
    /// current line instead of into the middle of it.
    Lines,
    /// One piece from each of several selections.
    Pieces(Vec<String>),
    /// A rectangle.
    Column(Vec<String>),
}

impl Clip {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            shape: ClipShape::Plain,
        }
    }
}

/// What a command needs to know about the world.
pub struct Context<'a> {
    pub now: Duration,
    pub options: &'a Options,
    /// How many rows fit on screen.
    pub page_rows: usize,
    /// The clipboard. Commands that copy replace it and set `copied`.
    pub clip: Clip,
    pub copied: bool,
}

impl<'a> Context<'a> {
    pub fn new(options: &'a Options) -> Self {
        Self {
            now: Duration::ZERO,
            options,
            page_rows: 30,
            clip: Clip::default(),
            copied: false,
        }
    }

    fn copy(&mut self, clip: Clip) {
        self.clip = clip;
        self.copied = true;
    }
}

/// How far the view should follow the caret.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scroll {
    #[default]
    None,
    /// Just enough to see it.
    Caret,
    /// Into the middle if it was out of sight.
    Jump,
}

/// What the view should do after a command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub scroll: Scroll,
    /// Something worth telling the user, such as how many matches were
    /// replaced.
    pub message: Option<String>,
    /// The command could not do anything.
    pub failed: bool,
}

impl Outcome {
    fn caret() -> Self {
        Self {
            scroll: Scroll::Caret,
            ..Self::default()
        }
    }

    fn jump() -> Self {
        Self {
            scroll: Scroll::Jump,
            ..Self::default()
        }
    }

    fn say(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    fn failed(message: impl Into<String>) -> Self {
        Self {
            message: Some(message.into()),
            failed: true,
            ..Self::default()
        }
    }

    /// Nothing happened, and why is plain to see.
    fn nothing() -> Self {
        Self {
            failed: true,
            ..Self::default()
        }
    }
}

/// `1 line`, `2 lines`, `12,345 lines`.
pub fn count(number: usize, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        grouped(number),
        if number == 1 { one } else { many }
    )
}

/// A number with separators between its thousands.
pub fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut result = String::with_capacity(digits.len() * 4 / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            result.push(',');
        }
        result.push(digit);
    }
    result
}

pub struct Editor {
    selections: Selections,
    display: DisplayMap,
    /// The document revision this view has caught up with.
    revision: u64,
    /// Selections from before they were expanded, to shrink back to.
    expansions: Vec<Selections>,
    /// Where brackets and quotes closed themselves. Typing one of these moves
    /// past it instead.
    closers: Vec<usize>,
    /// What "select next" looks for: the text, and whether it has to be a whole
    /// word.
    occurrence: Option<(String, bool)>,
    /// What was selected before the current command moved the carets to where it
    /// needed them, for undoing it to go back to.
    origin: Option<Selections>,
}

/// New text for a selection, and what is selected within it afterwards.
struct Replacement {
    range: Range<usize>,
    text: String,
    anchor: usize,
    head: usize,
}

impl Replacement {
    /// Leaves the caret after the text.
    fn typed(range: Range<usize>, text: impl Into<String>) -> Self {
        let text = text.into();
        let end = text.len();
        Self {
            range,
            text,
            anchor: end,
            head: end,
        }
    }

    /// Leaves the text selected.
    fn selected(range: Range<usize>, text: impl Into<String>, reversed: bool) -> Self {
        let text = text.into();
        let (anchor, head) = if reversed {
            (text.len(), 0)
        } else {
            (0, text.len())
        };
        Self {
            range,
            text,
            anchor,
            head,
        }
    }
}

impl Editor {
    pub fn new(document: &Document, metrics: Arc<dyn Metrics>) -> Self {
        Self {
            selections: Selections::default(),
            display: DisplayMap::new(document.text(), metrics, document.indent().width),
            revision: document.revision(),
            expansions: Vec::new(),
            closers: Vec::new(),
            occurrence: None,
            origin: None,
        }
    }

    pub fn selections(&self) -> &Selections {
        &self.selections
    }

    pub fn display(&self) -> &DisplayMap {
        &self.display
    }

    pub fn display_mut(&mut self) -> &mut DisplayMap {
        &mut self.display
    }

    /// Selects something from outside, such as with the mouse.
    pub fn select(&mut self, document: &mut Document, selections: Selections) {
        self.sync(document);
        document.history_mut().seal();
        self.expansions.clear();
        self.occurrence = None;
        self.selections = selections.clipped(document.text());
        self.forget_closers(document.text());
    }

    /// Selects one range and opens whatever hides it.
    pub fn go_to(&mut self, document: &mut Document, range: Range<usize>) {
        self.select(
            document,
            Selections::single(Selection::new(range.start, range.end)),
        );
        self.reveal(document.text());
    }

    /// Catches up with changes made through another view.
    pub fn sync(&mut self, document: &Document) {
        if self.revision == document.revision() {
            return;
        }
        match document.changes_since(self.revision) {
            Some(changes) => {
                for applied in changes {
                    self.display.apply_change(&applied.text, &applied.changes);
                    self.selections = self.selections.mapped(&applied.changes);
                    for closer in &mut self.closers {
                        *closer = applied.changes.map(*closer, Bias::Right);
                    }
                }
            }
            None => {
                self.display.reset(document.text());
                self.closers.clear();
            }
        }
        // A change can also put a `\r` and a `\n` together around a caret.
        self.selections = self.selections.clipped(document.text());
        self.expansions.clear();
        self.revision = document.revision();
    }

    /// Opens folds and shows filtered lines that an end of a selection is in.
    fn reveal(&mut self, text: &Text) {
        let heads: Vec<usize> = self
            .selections
            .iter()
            .flat_map(|selection| [selection.head, selection.anchor])
            .collect();
        for offset in heads {
            self.display.reveal(text, text.line_of(offset));
        }
    }

    /// Runs a command.
    pub fn run(&mut self, document: &mut Document, command: &Command, cx: &mut Context) -> Outcome {
        self.sync(document);
        self.origin = None;
        if document.read_only && command.edits() {
            return Outcome::failed("This document is read-only");
        }
        let keeps_expansions = matches!(command, Command::Expand | Command::Shrink);
        let keeps_occurrence = matches!(
            command,
            Command::SelectNext
                | Command::SelectPrevious
                | Command::SkipNext
                | Command::RemoveLastCaret
        );
        if !keeps_expansions {
            self.expansions.clear();
        }
        if !keeps_occurrence {
            self.occurrence = None;
        }
        // Typing after moving the caret is a step of its own.
        if !command.edits() {
            document.history_mut().seal();
        }

        let outcome = match command {
            Command::Type(text) => self.type_text(document, text, cx),
            Command::Insert(text) => self.insert(document, text, EditKind::Typing, cx),
            Command::NewLine => self.new_line(document, cx),
            Command::NewLinePlain => {
                let ending = document.line_ending().as_str();
                self.insert(document, ending, EditKind::Other, cx)
            }
            Command::NewLineAbove => self.open_line(document, true, cx),
            Command::NewLineBelow => self.open_line(document, false, cx),
            Command::Tab => self.tab(document, cx),
            Command::Indent => self.indent(document, cx),
            Command::Outdent => self.outdent(document, cx),
            Command::Delete(motion) => self.delete(document, *motion, cx),
            Command::Transpose => self.transpose(document, cx),

            Command::Cut => self.cut(document, cx),
            Command::Copy => self.copy(document, cx),
            Command::CopyAppend => self.copy_append(document, cx),
            Command::Paste => self.paste(document, cx),
            Command::PastePlain => {
                let text = document.line_ending().normalize(&cx.clip.text).into_owned();
                self.insert(document, &text, EditKind::Other, cx)
            }

            Command::Undo | Command::Redo => {
                let selections = match command {
                    Command::Undo => document.undo(),
                    _ => document.redo(),
                };
                match selections {
                    Some(selections) => {
                        self.sync(document);
                        self.selections = selections.clipped(document.text());
                        self.closers.clear();
                        self.reveal(document.text());
                        Outcome::jump()
                    }
                    None => Outcome::nothing(),
                }
            }

            Command::Move(motion) => self.go(document, *motion, false, cx),
            Command::Extend(motion) => self.go(document, *motion, true, cx),
            Command::SelectAll => {
                let all = Selection::new(0, document.text().len());
                self.selections = Selections::single(all);
                Outcome::default()
            }
            Command::SelectLine => self.select_lines(document),
            Command::SelectWord => self.select_word(document),
            Command::SelectParagraph => self.select_paragraph(document),
            Command::SelectBrackets => self.select_brackets(document),
            Command::Expand => self.expand(document),
            Command::Shrink => match self.expansions.pop() {
                Some(selections) => {
                    self.selections = selections;
                    Outcome::caret()
                }
                None => Outcome::nothing(),
            },
            Command::SwapEnds => {
                self.selections = self
                    .selections
                    .map(|selection| Selection::new(selection.head, selection.anchor));
                Outcome::caret()
            }
            Command::Collapse { to_end } => {
                self.selections = self.selections.map(|selection| {
                    Selection::caret(if *to_end {
                        selection.end()
                    } else {
                        selection.start()
                    })
                });
                Outcome::caret()
            }

            Command::Cancel => self.cancel(),
            Command::AddCaretAbove => self.add_caret(document, -1),
            Command::AddCaretBelow => self.add_caret(document, 1),
            Command::SelectNext => self.select_next(document, false, false),
            Command::SelectPrevious => self.select_next(document, true, false),
            Command::SkipNext => self.select_next(document, false, true),
            Command::SelectAllOccurrences => self.select_all_occurrences(document),
            Command::RemoveLastCaret => {
                if self.selections.is_single() {
                    return Outcome::nothing();
                }
                self.selections = self.selections.without(self.selections.primary_index());
                Outcome::caret()
            }
            Command::SplitIntoLines => self.split_into_lines(document),
            Command::SelectMatches {
                query,
                in_selection,
            } => self.select_matches(document, query, *in_selection),
            Command::FilterSelections { query, keep } => {
                self.filter_selections(document, query, *keep)
            }
            Command::SplitSelections(query) => self.split_selections(document, query),
            Command::AlignCarets => self.align_carets(document, cx),
            Command::Arrange(arrangement) => self.arrange(document, *arrangement, cx),
            Command::InsertSequence(sequence) => self.insert_sequence(document, sequence, cx),

            Command::DuplicateLines => self.duplicate(document, cx),
            Command::DeleteLines => self.delete_lines(document, cx),
            Command::MoveLinesUp => self.move_lines(document, true, cx),
            Command::MoveLinesDown => self.move_lines(document, false, cx),
            Command::JoinLines => self.join_lines(document, cx),
            Command::Lines(operation) => self.line_operation(document, operation, cx),
            Command::ConvertLineEndings(ending) => self.convert_line_endings(document, *ending, cx),

            Command::ChangeCase(case) => {
                self.rewrite(document, cx, true, |text, _| Ok(change_case(text, *case)))
            }
            Command::Convert(how) => {
                let whole = matches!(
                    how,
                    Convert::JsonFormat
                        | Convert::JsonMinify
                        | Convert::XmlFormat
                        | Convert::XmlMinify
                );
                if !self.selections.has_ranges() && whole {
                    self.rewrite_document(document, cx, |text, indent| convert(text, *how, indent))
                } else if !self.selections.has_ranges() {
                    Outcome::failed("Select some text first")
                } else {
                    self.rewrite(document, cx, false, |text, indent| {
                        convert(text, *how, indent)
                    })
                }
            }
            Command::Hash(algorithm) => {
                if !self.selections.has_ranges() {
                    return Outcome::failed("Select some text first");
                }
                self.rewrite(document, cx, false, |text, _| {
                    Ok(digest(text.as_bytes(), *algorithm))
                })
            }
            Command::ToggleLineComment => self.toggle_line_comment(document, cx),
            Command::ToggleBlockComment => self.toggle_block_comment(document, cx),

            Command::FindNext(query) => self.find(document, query, false),
            Command::FindPrevious(query) => self.find(document, query, true),
            Command::Replace {
                query,
                with,
                preserve_case,
            } => self.replace(document, query, with, *preserve_case, cx),
            Command::ReplaceAll {
                query,
                with,
                preserve_case,
                in_selection,
            } => self.replace_all(document, query, with, *preserve_case, *in_selection, cx),
            Command::MatchingLines {
                query,
                action,
                in_selection,
            } => self.matching_lines(document, query, *action, *in_selection, cx),
            Command::BookmarkMatches {
                query,
                in_selection,
            } => self.bookmark_matches(document, query, *in_selection),

            Command::ToggleBookmark => {
                let lines: Vec<usize> = self
                    .selections
                    .iter()
                    .map(|selection| document.text().line_of(selection.head))
                    .collect();
                document.toggle_bookmarks(lines);
                Outcome::default()
            }
            Command::ClearBookmarks => {
                document.set_bookmarks([]);
                Outcome::default()
            }
            Command::InvertBookmarks => {
                let marked: Vec<usize> = document.bookmarks().collect();
                let all = 0..document.text().line_count();
                document.set_bookmarks(all.filter(|line| marked.binary_search(line).is_err()));
                Outcome::default()
            }
            Command::BookmarkedLines(action) => {
                let lines: Vec<usize> = document.bookmarks().collect();
                if lines.is_empty() {
                    return Outcome::failed("There are no bookmarks");
                }
                let all = 0..document.text().line_count();
                self.act_on_lines(document, &lines, &[all], *action, cx)
            }
            Command::ToggleMark(pen) => self.toggle_mark(document, *pen),
            Command::MarkMatches {
                query,
                pen,
                in_selection,
            } => self.mark_matches(document, query, *pen, *in_selection),
            Command::ClearMarks(pen) => {
                document.marks_mut().clear(*pen);
                Outcome::default()
            }

            Command::Fold => self.fold(document, Some(true)),
            Command::Unfold => self.fold(document, Some(false)),
            Command::ToggleFold => self.fold(document, None),
            Command::FoldAll => {
                let (highlighter, text) = document.syntax();
                let folds = highlighter.folds(text);
                self.display.fold(text, folds);
                self.leave_folds(document.text());
                Outcome::caret()
            }
            Command::UnfoldAll => {
                self.display.unfold(document.text(), |_| true);
                Outcome::caret()
            }
            Command::FoldLevel(level) => self.fold_level(document, *level),

            Command::RevertChange => self.revert_change(document, cx),
        };
        // A search may have found half of a line ending.
        self.selections = self.selections.clipped(document.text());
        self.forget_closers(document.text());
        outcome
    }

    // ----- applying edits ------------------------------------------------------

    /// Replaces something for every selection at once. Undoing it brings the
    /// selections back as they were.
    fn replace_selections(
        &mut self,
        document: &mut Document,
        replacements: Vec<Replacement>,
        kind: EditKind,
        cx: &Context,
    ) {
        debug_assert_eq!(replacements.len(), self.selections.len());
        let mut edits = Vec::with_capacity(replacements.len());
        let mut after = Vec::with_capacity(replacements.len());
        let mut done = 0;
        let mut delta = 0isize;
        for replacement in replacements {
            // Two carets in one word both delete it, but it is only there once.
            let start = replacement.range.start.max(done);
            let end = replacement.range.end.max(start);
            done = end;
            let at = start.strict_add_signed(delta);
            after.push(Selection::new(
                at + replacement.anchor,
                at + replacement.head,
            ));
            delta += replacement.text.len() as isize - (end - start) as isize;
            edits.push(Edit::new(start..end, replacement.text));
        }
        let after = Selections::new(after, self.selections.primary_index());
        self.apply(document, edits, kind, cx, |_, _| after);
    }

    /// Applies edits and lets the selections follow the text around.
    fn apply_edits(&mut self, document: &mut Document, edits: Vec<Edit>, cx: &Context) {
        let selections = self.selections.clone();
        self.apply(document, edits, EditKind::Other, cx, |_, changes| {
            selections.mapped(changes)
        });
    }

    fn apply(
        &mut self,
        document: &mut Document,
        edits: Vec<Edit>,
        kind: EditKind,
        cx: &Context,
        after: impl FnOnce(&Text, &ChangeSet) -> Selections,
    ) {
        let before = self
            .origin
            .take()
            .unwrap_or_else(|| self.selections.clone());
        let after = document.edit(Transaction::new(edits), before, kind, cx.now, after);
        self.sync(document);
        self.selections = after.clipped(document.text());
        self.reveal(document.text());
    }

    /// Puts other text in place of each selection and keeps it selected. With
    /// `words`, a caret stands for the word it is in.
    fn rewrite(
        &mut self,
        document: &mut Document,
        cx: &Context,
        words: bool,
        mut f: impl FnMut(&str, &str) -> Result<String, String>,
    ) -> Outcome {
        let text = document.text();
        let indent = document.indent().unit();
        let mut replacements = Vec::with_capacity(self.selections.len());
        for selection in self.selections.iter() {
            let range = if selection.is_empty() && words {
                self.word_around(document, selection.head)
            } else {
                selection.range()
            };
            let rewritten = match range.is_empty() {
                true => String::new(),
                false => match f(&text.slice(range.clone()), &indent) {
                    Ok(rewritten) => document.line_ending().normalize(&rewritten).into_owned(),
                    Err(message) => return Outcome::failed(message),
                },
            };
            replacements.push(if selection.is_empty() {
                // The caret stays where it was in the word.
                let inside = (selection.head - range.start).min(rewritten.len());
                let inside = rewritten.floor_char_boundary(inside);
                Replacement {
                    range,
                    text: rewritten,
                    anchor: inside,
                    head: inside,
                }
            } else {
                Replacement::selected(range, rewritten, selection.is_reversed())
            });
        }
        self.replace_selections(document, replacements, EditKind::Other, cx);
        Outcome::caret()
    }

    fn rewrite_document(
        &mut self,
        document: &mut Document,
        cx: &Context,
        f: impl FnOnce(&str, &str) -> Result<String, String>,
    ) -> Outcome {
        let text = document.text();
        let all = text.slice(0..text.len());
        let indent = document.indent().unit();
        match f(&all, &indent) {
            Ok(rewritten) => {
                let rewritten = document.line_ending().normalize(&rewritten).into_owned();
                let edits = vec![Edit::new(0..text.len(), rewritten)];
                self.apply(document, edits, EditKind::Other, cx, |_, _| {
                    Selections::default()
                });
                Outcome::caret()
            }
            Err(message) => Outcome::failed(message),
        }
    }

    // ----- clipboard --------------------------------------------------------------

    /// What copying would take, and the edits that cutting would make.
    fn clip(&self, document: &Document, cx: &Context) -> Option<(Clip, Vec<Edit>)> {
        let text = document.text();
        if !self.selections.has_ranges() {
            if !cx.options.copy_whole_line || text.is_empty() {
                return None;
            }
            let mut lines: Vec<usize> = self
                .selections
                .iter()
                .map(|selection| text.line_of(selection.head))
                .collect();
            lines.dedup();
            let mut copied = String::new();
            for &line in &lines {
                copied.push_str(&text.line(line));
                copied.push_str(document.line_ending().as_str());
            }
            return Some((
                Clip {
                    text: copied,
                    shape: ClipShape::Lines,
                },
                self::lines::removal(text, &lines),
            ));
        }

        let ranges: Vec<Vec<Range<usize>>> = self
            .selections
            .iter()
            .map(|selection| self.display.visible_ranges(text, selection.range()))
            .collect();
        let mut pieces: Vec<String> = ranges
            .iter()
            .map(|ranges| {
                ranges
                    .iter()
                    .map(|range| text.slice(range.clone()))
                    .collect()
            })
            .collect();
        let removed = ranges.into_iter().flatten().map(Edit::delete).collect();
        if pieces.len() == 1 {
            return Some((Clip::plain(pieces.remove(0)), removed));
        }
        let joined = pieces.join(document.line_ending().as_str());
        let shape = if self.is_column(text) {
            ClipShape::Column(pieces)
        } else {
            ClipShape::Pieces(pieces)
        };
        Some((
            Clip {
                text: joined,
                shape,
            },
            removed,
        ))
    }

    fn copy(&mut self, document: &mut Document, cx: &mut Context) -> Outcome {
        match self.clip(document, cx) {
            Some((clip, _)) => {
                cx.copy(clip);
                Outcome::default()
            }
            None => Outcome::nothing(),
        }
    }

    fn copy_append(&mut self, document: &mut Document, cx: &mut Context) -> Outcome {
        let Some((clip, _)) = self.clip(document, cx) else {
            return Outcome::nothing();
        };
        let mut text = std::mem::take(&mut cx.clip.text);
        if !text.is_empty() && !text.ends_with('\n') {
            text.push_str(document.line_ending().as_str());
        }
        text.push_str(&clip.text);
        let lines = text.lines().count();
        cx.copy(Clip::plain(text));
        Outcome::default().say(format!(
            "The clipboard now holds {}",
            count(lines, "line", "lines")
        ))
    }

    fn cut(&mut self, document: &mut Document, cx: &mut Context) -> Outcome {
        let Some((clip, edits)) = self.clip(document, cx) else {
            return Outcome::nothing();
        };
        cx.copy(clip);
        let selections = self.selections.clone();
        self.apply(document, edits, EditKind::Other, cx, |_, changes| {
            selections
                .mapped(changes)
                .map(|selection| Selection::caret(selection.head))
        });
        Outcome::caret()
    }

    fn paste(&mut self, document: &mut Document, cx: &mut Context) -> Outcome {
        if cx.clip.text.is_empty() {
            return Outcome::nothing();
        }
        document.history_mut().seal();
        let ending = document.line_ending();
        let text = document.text();
        match &cx.clip.shape {
            ClipShape::Pieces(pieces) | ClipShape::Column(pieces)
                if pieces.len() == self.selections.len() =>
            {
                let replacements = self
                    .selections
                    .iter()
                    .zip(pieces)
                    .map(|(selection, piece)| {
                        let mut text = " ".repeat(selection.overhang as usize);
                        text.push_str(&ending.normalize(piece));
                        Replacement::typed(selection.range(), text)
                    })
                    .collect();
                self.replace_selections(document, replacements, EditKind::Other, cx);
                return Outcome::caret();
            }
            ClipShape::Column(pieces) if self.selections.is_single() => {
                let pieces = pieces.clone();
                return self.paste_column(document, &pieces, cx);
            }
            ClipShape::Lines if !self.selections.has_ranges() => {
                let pasted = ending.normalize(&cx.clip.text).into_owned();
                let mut edits: Vec<Edit> = Vec::new();
                for selection in self.selections.iter() {
                    let start = text.line_start(text.line_of(selection.head));
                    if edits.last().is_none_or(|edit| edit.range.start != start) {
                        edits.push(Edit::insert(start, pasted.clone()));
                    }
                }
                self.apply_edits(document, edits, cx);
                return Outcome::caret();
            }
            _ => {}
        }
        let pasted = ending.normalize(&cx.clip.text).into_owned();
        // As many lines as carets: one for each.
        let lines: Vec<&str> = pasted.trim_end_matches(['\n', '\r']).lines().collect();
        if self.selections.len() > 1 && lines.len() == self.selections.len() {
            let replacements = self
                .selections
                .iter()
                .zip(lines)
                .map(|(selection, line)| {
                    let mut text = " ".repeat(selection.overhang as usize);
                    text.push_str(line);
                    Replacement::typed(selection.range(), text)
                })
                .collect();
            self.replace_selections(document, replacements, EditKind::Other, cx);
            return Outcome::caret();
        }
        self.insert(document, &pasted, EditKind::Other, cx)
    }

    /// Puts a rectangle back: each piece goes on a line of its own, all starting
    /// in the same column.
    fn paste_column(
        &mut self,
        document: &mut Document,
        pieces: &[String],
        cx: &Context,
    ) -> Outcome {
        let text = document.text();
        let selection = self.selections.primary();
        let first = text.line_of(selection.start());
        // What is selected goes, so the next line is the one after its end.
        let last = text.line_of(selection.end());
        let space = self.display.metrics().width(" ");
        let wanted = self.cells_before(text, selection.start()) + selection.overhang as usize;
        let mut edits = Vec::new();
        let mut appended = String::new();
        for (index, piece) in pieces.iter().enumerate() {
            let line = if index == 0 { first } else { last + index };
            if line >= text.line_count() {
                appended.push_str(document.line_ending().as_str());
                appended.push_str(&" ".repeat(wanted));
                appended.push_str(piece);
                continue;
            }
            let start = text.line_start(line);
            let content = text.line(line);
            let (mut at, mut column) = (content.len(), 0);
            let mut x = 0.0;
            for (offset, c) in content.char_indices() {
                column = (x / space).round() as usize;
                if column >= wanted {
                    at = offset;
                    break;
                }
                x = self.display.advance(x, c.encode_utf8(&mut [0; 4]));
                column = (x / space).round() as usize;
            }
            let mut inserted = " ".repeat(wanted.saturating_sub(column));
            inserted.push_str(piece);
            let range = if index == 0 {
                selection.range()
            } else {
                start + at..start + at
            };
            edits.push(Edit::new(range, inserted));
        }
        if !appended.is_empty() {
            match edits.last_mut() {
                Some(edit) if edit.range.end == text.len() => edit.text.push_str(&appended),
                _ => edits.push(Edit::insert(text.len(), appended)),
            }
        }
        self.apply(document, edits, EditKind::Other, cx, |_, changes| {
            let end = changes
                .changes()
                .first()
                .map_or(selection.start(), |change| change.new.end);
            Selections::single(Selection::caret(end))
        });
        Outcome::caret()
    }

    // ----- marks and changes ---------------------------------------------------------

    fn toggle_mark(&mut self, document: &mut Document, pen: u8) -> Outcome {
        let mut ranges = Vec::new();
        for selection in self.selections.iter() {
            let range = if selection.is_empty() {
                let at = selection.head..selection.head + 1;
                let inside = document
                    .marks()
                    .in_range(at)
                    .find(|mark| mark.pen == pen)
                    .map(|mark| mark.range.clone());
                inside.unwrap_or_else(|| self.word_around(document, selection.head))
            } else {
                selection.range()
            };
            if !range.is_empty() {
                ranges.push(range);
            }
        }
        if ranges.is_empty() {
            return Outcome::failed("Select some text to mark");
        }
        let marks = document.marks_mut();
        if ranges.iter().all(|range| marks.covers(range, pen)) {
            marks.erase(&ranges, Some(pen));
        } else {
            marks.add(ranges, pen);
        }
        Outcome::default()
    }

    fn revert_change(&mut self, document: &mut Document, cx: &Context) -> Outcome {
        document.compare();
        let text = document.text();
        let line = text.line_of(self.selections.primary().head);
        let found = [document.unsaved_changes(), document.session_changes()]
            .into_iter()
            .find_map(|changes| Some((changes.hunk_at(line)?.clone(), changes.base().clone())));
        let Some((hunk, base)) = found else {
            return Outcome::failed("Nothing has changed here");
        };
        let whole_lines = |text: &Text, lines: &Range<usize>| {
            let offset = |line: usize| match line {
                line if line >= text.line_count() => text.len(),
                line => text.line_start(line),
            };
            offset(lines.start)..offset(lines.end)
        };
        let mut range = whole_lines(text, &hunk.current);
        let mut old = base.slice(whole_lines(&base, &hunk.base)).into_owned();
        // Lines at the very end have no line ending of their own: theirs is the
        // one before them.
        if hunk.current.end >= text.line_count() && hunk.current.start > 0 {
            range.start = text.line_end(hunk.current.start - 1);
            if !hunk.base.is_empty() {
                old.insert_str(0, document.line_ending().as_str());
            }
        }
        let start = range.start;
        self.apply(
            document,
            vec![Edit::new(range, old)],
            EditKind::Other,
            cx,
            |text, _| Selections::single(Selection::caret(start.min(text.len()))),
        );
        Outcome::caret()
    }

    // ----- folding ----------------------------------------------------------------------

    /// Folds or unfolds at each caret, or whichever applies. What is selected
    /// over several lines is folded as it is.
    fn fold(&mut self, document: &mut Document, close: Option<bool>) -> Outcome {
        let (highlighter, text) = document.syntax();
        let mut changed = false;
        let selections = self.selections.map(|&selection| {
            let first = text.line_of(selection.start());
            let mut last = text.line_of(selection.end());
            // Up to the start of a line means without that line.
            if last > first && selection.end() == text.line_start(last) {
                last -= 1;
            }
            if last > first {
                let closes = close.unwrap_or(self.display.fold_at(first).is_none());
                if closes {
                    self.display.fold(text, [Fold { first, last }]);
                    changed = true;
                    return Selection::caret(text.line_end(first));
                }
                let is_in = |fold: &Fold| (first..=last).contains(&fold.first);
                changed |= self.display.unfold(text, is_in);
                return selection;
            }
            let line = self.display.visible_line(text.line_of(selection.head));
            let is_folded = self.display.fold_at(line).is_some();
            if is_folded && close != Some(true) {
                changed |= self.display.unfold(text, |fold| fold.first == line);
                return selection;
            }
            if close == Some(false) {
                return selection;
            }
            // The innermost block around the line that can still be folded.
            let fold = (0..=line).rev().take(20_000).find_map(|first| {
                if self.display.fold_at(first).is_some() {
                    return None;
                }
                let fold = highlighter.fold_at(text, first)?;
                (fold.last >= line).then_some(fold)
            });
            if let Some(fold) = fold {
                self.display.fold(text, [fold]);
                changed = true;
            }
            selection
        });
        self.selections = selections;
        self.leave_folds(document.text());
        if changed {
            Outcome::caret()
        } else {
            Outcome::nothing()
        }
    }

    /// Folds or unfolds at a line, for clicks in the margin.
    pub fn toggle_fold_at(&mut self, document: &mut Document, line: usize) -> bool {
        self.sync(document);
        let (highlighter, text) = document.syntax();
        if self.display.unfold(text, |fold| fold.first == line) {
            return true;
        }
        let Some(fold) = highlighter.fold_at(text, line) else {
            return false;
        };
        self.display.fold(text, [fold]);
        self.leave_folds(document.text());
        true
    }

    fn fold_level(&mut self, document: &mut Document, level: u8) -> Outcome {
        let (highlighter, text) = document.syntax();
        let mut ends: Vec<usize> = Vec::new();
        let mut folds = highlighter.folds(text);
        folds.sort_by_key(|fold| (fold.first, std::cmp::Reverse(fold.last)));
        folds.retain(|fold| {
            while ends.last().is_some_and(|&end| end < fold.first) {
                ends.pop();
            }
            ends.push(fold.last);
            ends.len() == level as usize
        });
        if folds.is_empty() {
            return Outcome::failed(format!("Nothing is nested {level} deep"));
        }
        self.display.unfold(text, |_| true);
        self.display.fold(text, folds);
        self.leave_folds(document.text());
        Outcome::caret()
    }

    /// Carets inside something that was just folded move to its visible line.
    fn leave_folds(&mut self, text: &Text) {
        let display = &self.display;
        self.selections = self.selections.map(|selection| {
            let out = |offset: usize| {
                let line = text.line_of(offset);
                if display.is_hidden(line) {
                    text.line_end(display.visible_line(line))
                } else {
                    offset
                }
            };
            let (anchor, head) = (out(selection.anchor), out(selection.head));
            if (anchor, head) == (selection.anchor, selection.head) {
                *selection
            } else {
                Selection::new(anchor, head)
            }
        });
    }

    /// Runs an action on whole lines, given in order. To keep them means to
    /// remove the others `among` which they are.
    fn act_on_lines(
        &mut self,
        document: &mut Document,
        lines: &[usize],
        among: &[Range<usize>],
        action: LineAction,
        cx: &mut Context,
    ) -> Outcome {
        let text = document.text();
        let number = count(lines.len(), "line", "lines");
        if matches!(action, LineAction::Copy | LineAction::Cut) {
            let mut copied = String::new();
            for &line in lines {
                copied.push_str(&text.line(line));
                copied.push_str(document.line_ending().as_str());
            }
            cx.copy(Clip::plain(copied));
        }
        let removed: Vec<usize> = match action {
            LineAction::Copy => return Outcome::default().say(format!("Copied {number}")),
            LineAction::Cut | LineAction::Remove => lines.to_vec(),
            LineAction::Keep => {
                let mut keep = lines.iter().copied().peekable();
                let others = among.iter().cloned().flatten();
                others
                    .filter(|&line| keep.next_if_eq(&line).is_none())
                    .collect()
            }
        };
        let edits = self::lines::removal(text, &removed);
        self.apply_edits(document, edits, cx);
        Outcome::caret().say(match action {
            LineAction::Cut => format!("Cut {number}"),
            LineAction::Keep => format!("Kept {number}"),
            _ => format!("Removed {number}"),
        })
    }
}

#[cfg(test)]
mod tests;
