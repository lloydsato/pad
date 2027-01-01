//! Where carets go.

use super::{Context, Editor, Outcome};
use crate::{
    chars::{self, WordStop},
    command::Motion,
    document::Document,
    selection::{Selection, Selections},
    text::Text,
};

impl Editor {
    pub(super) fn go(
        &mut self,
        document: &mut Document,
        motion: Motion,
        extend: bool,
        cx: &Context,
    ) -> Outcome {
        if matches!(motion, Motion::NextChange | Motion::PreviousChange) {
            document.compare();
        }
        let moved: Vec<Option<Selection>> = self
            .selections
            .clone()
            .iter()
            .map(|selection| self.moved(document, selection, motion, extend, cx))
            .collect();
        if moved.iter().all(Option::is_none) {
            return Outcome::failed(match motion {
                Motion::NextBookmark | Motion::PreviousBookmark => "There are no bookmarks",
                Motion::NextMark(_) | Motion::PreviousMark(_) => "Nothing is marked",
                Motion::NextChange | Motion::PreviousChange => "Nothing has changed",
                _ => "There is no bracket here",
            });
        }
        let old = self.selections.as_slice();
        let list: Vec<Selection> = moved
            .into_iter()
            .zip(old)
            .map(|(moved, old)| moved.unwrap_or(*old))
            .collect();
        self.selections = Selections::new(list, self.selections.primary_index());
        match motion {
            Motion::NextBookmark
            | Motion::PreviousBookmark
            | Motion::NextMark(_)
            | Motion::PreviousMark(_)
            | Motion::NextChange
            | Motion::PreviousChange
            | Motion::Line(_)
            | Motion::MatchingBracket => {
                self.reveal(document.text());
                Outcome::jump()
            }
            _ => Outcome::caret(),
        }
    }

    /// Where a selection ends up, or `None` if there is nowhere to go.
    fn moved(
        &self,
        document: &mut Document,
        selection: &Selection,
        motion: Motion,
        extend: bool,
        cx: &Context,
    ) -> Option<Selection> {
        let collapses = !extend && !selection.is_empty();
        // The arrow keys first let go of what is selected, towards the side
        // they point to.
        let rows = match motion {
            Motion::Left if collapses => return Some(Selection::caret(selection.start())),
            Motion::Right if collapses => return Some(Selection::caret(selection.end())),
            Motion::Up => Some(-1),
            Motion::Down => Some(1),
            Motion::PageUp => Some(-(cx.page_rows.max(2) as isize - 1)),
            Motion::PageDown => Some(cx.page_rows.max(2) as isize - 1),
            _ => None,
        };
        if let Some(rows) = rows {
            let (from, goal) = if !collapses {
                (selection.head, selection.goal)
            } else if rows < 0 {
                (selection.start(), None)
            } else {
                (selection.end(), None)
            };
            let (head, goal) = self.display.move_rows(document.text(), from, goal, rows);
            return Some(Selection {
                goal: Some(goal),
                ..selection.moved_to(head, extend)
            });
        }
        let head = self.target(document, selection.head, motion, cx)?;
        Some(selection.moved_to(head, extend))
    }

    /// Where a motion leads from a position. Only for motions that do not
    /// depend on a goal column.
    pub(super) fn target(
        &self,
        document: &mut Document,
        from: usize,
        motion: Motion,
        cx: &Context,
    ) -> Option<usize> {
        let word_chars = document
            .highlighter()
            .language_at(document.text().line_of(from))
            .word_chars
            .clone();
        let text = document.text();
        let line = text.line_of(from);
        let stop = cx.options.word_stop;
        let forward = |offset: usize| self.skip_hidden(text, offset, true);
        let backward = |offset: usize| self.skip_hidden(text, offset, false);
        Some(match motion {
            Motion::Left => backward(text.prev_grapheme(from)),
            Motion::Right => forward(text.next_grapheme(from)),
            Motion::WordLeft => backward(chars::prev_word(text, from, &word_chars, stop)),
            Motion::WordRight => forward(chars::next_word(text, from, &word_chars, stop)),
            Motion::SubwordLeft => {
                backward(chars::prev_word(text, from, &word_chars, WordStop::Subword))
            }
            Motion::SubwordRight => {
                forward(chars::next_word(text, from, &word_chars, WordStop::Subword))
            }
            Motion::RowStart => {
                let row = self.display.row(text, self.display.row_of(text, from));
                let content = text.slice(row.range.clone());
                let blank = content.len() - content.trim_start_matches([' ', '\t']).len();
                let first = row.range.start + blank;
                if row.is_first && from != first {
                    first
                } else {
                    row.range.start
                }
            }
            Motion::RowEnd => {
                let row = self.display.row(text, self.display.row_of(text, from));
                self.display.row_end(text, &row)
            }
            Motion::LineStart => text.line_start(line),
            Motion::LineEnd => text.line_end(line),
            Motion::ParagraphUp => backward(paragraph(text, line, -1)),
            Motion::ParagraphDown => forward(paragraph(text, line, 1)),
            Motion::DocumentStart => forward(0),
            Motion::DocumentEnd => backward(text.len()),
            Motion::Line(number) => text.line_start((number.max(1) - 1).min(text.last_line())),
            Motion::MatchingBracket => {
                let (highlighter, text) = document.syntax();
                match highlighter.matching_bracket(text, from) {
                    Some((pair, at)) if at == pair.open => pair.close + 1,
                    Some((pair, _)) => pair.open,
                    None => highlighter.enclosing_brackets(text, from..from)?.close,
                }
            }
            Motion::NextBookmark => {
                let next = document.bookmarks().find(|&marked| marked > line);
                text.line_start(next.or_else(|| document.bookmarks().next())?)
            }
            Motion::PreviousBookmark => {
                let previous = document.bookmarks().take_while(|&marked| marked < line);
                text.line_start(previous.last().or_else(|| document.bookmarks().last())?)
            }
            Motion::NextMark(pen) => document.marks().next(from, pen)?.range.start,
            Motion::PreviousMark(pen) => document.marks().previous(from, pen)?.range.start,
            Motion::NextChange | Motion::PreviousChange => {
                let hunks = match document.session_changes().hunks() {
                    [] => document.unsaved_changes().hunks(),
                    hunks => hunks,
                };
                let starts = || hunks.iter().map(|hunk| hunk.current.start);
                let found = if motion == Motion::NextChange {
                    starts()
                        .find(|&start| start > line)
                        .or_else(|| starts().next())
                } else {
                    starts()
                        .take_while(|&start| start < line)
                        .last()
                        .or_else(|| starts().next_back())
                };
                text.line_start(found?.min(text.last_line()))
            }
            Motion::Up | Motion::PageUp => {
                let rows = if motion == Motion::Up {
                    1
                } else {
                    cx.page_rows
                };
                let back = -(rows as isize);
                self.display.move_rows(text, from, None, back).0
            }
            Motion::Down | Motion::PageDown => {
                let rows = if motion == Motion::Down {
                    1
                } else {
                    cx.page_rows
                };
                self.display.move_rows(text, from, None, rows as isize).0
            }
        })
    }

    /// Keeps a caret out of folded and filtered lines by going on in the same
    /// direction until it can be seen.
    fn skip_hidden(&self, text: &Text, offset: usize, forward: bool) -> usize {
        let line = text.line_of(offset);
        if !self.display.is_hidden(line) {
            return offset;
        }
        let visible = self.display.visible_line(line);
        if visible > line {
            return text.line_start(visible);
        }
        if forward {
            let mut row = self.display.row_of(text, text.line_end(visible)) + 1;
            while row < self.display.row_count() {
                let next = self.display.row(text, row);
                if !next.filler {
                    return next.range.start;
                }
                row += 1;
            }
        }
        text.line_end(visible)
    }
}

/// The empty line before or after the paragraph a line is in.
fn paragraph(text: &Text, line: usize, direction: isize) -> usize {
    let is_blank = |line: usize| text.line(line).trim().is_empty();
    let last = text.last_line();
    let mut line = line;
    let mut seen_text = !is_blank(line);
    loop {
        let next = line.checked_add_signed(direction);
        match next {
            Some(next) if next <= last => line = next,
            _ if direction < 0 => return 0,
            _ => return text.len(),
        }
        match is_blank(line) {
            true if seen_text => return text.line_start(line),
            true => {}
            false => seen_text = true,
        }
    }
}
