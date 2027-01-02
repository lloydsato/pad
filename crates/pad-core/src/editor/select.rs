//! Selecting more, less, or several things at once.

use std::ops::Range;

use super::{
    Context, Editor, Outcome, Replacement, count, find::find_all, lines::line_endings_trimmed,
};
use crate::{
    change::Edit,
    chars::{self, CharClass},
    command::{Arrangement, Sequence},
    document::Document,
    history::EditKind,
    search::{Finder, Query},
    selection::{Selection, Selections},
    syntax::Style,
    text::{Bias, Text},
    transform::sort_lines,
};

impl Editor {
    /// The word a position is in, by the rules of the language there.
    pub(super) fn word_around(&self, document: &Document, offset: usize) -> Range<usize> {
        let text = document.text();
        let language = document.highlighter().language_at(text.line_of(offset));
        chars::word_at(text, offset, &language.word_chars)
    }

    pub(super) fn select_word(&mut self, document: &mut Document) -> Outcome {
        let words: Vec<Selection> = self
            .selections
            .iter()
            .map(|selection| {
                if selection.is_empty() {
                    let word = self.word_around(document, selection.head);
                    Selection::new(word.start, word.end)
                } else {
                    *selection
                }
            })
            .collect();
        self.selections = Selections::new(words, self.selections.primary_index());
        Outcome::caret()
    }

    /// Selects whole lines, and one more each time.
    pub(super) fn select_lines(&mut self, document: &mut Document) -> Outcome {
        let text = document.text();
        self.selections = self.selections.map(|selection| {
            let first = text.line_of(selection.start());
            let last = text.line_of(selection.end());
            let end = text.line_range_with_ending(last).end;
            Selection::new(text.line_start(first), end)
        });
        Outcome::caret()
    }

    pub(super) fn select_paragraph(&mut self, document: &mut Document) -> Outcome {
        let text = document.text();
        self.selections = self.selections.map(|selection| {
            let range = paragraph_around(text, selection.range());
            Selection::new(range.start, range.end)
        });
        Outcome::caret()
    }

    pub(super) fn select_brackets(&mut self, document: &mut Document) -> Outcome {
        let mut found = false;
        let (highlighter, text) = document.syntax();
        let grown: Vec<Selection> = self
            .selections
            .iter()
            .map(|selection| {
                let range = selection.range();
                let Some(pair) = highlighter.enclosing_brackets(text, range.clone()) else {
                    return *selection;
                };
                found = true;
                let next = if range == pair.inside() {
                    pair.around()
                } else {
                    pair.inside()
                };
                Selection::new(next.start, next.end)
            })
            .collect();
        if !found {
            return Outcome::failed("There are no brackets around this");
        }
        self.selections = Selections::new(grown, self.selections.primary_index());
        Outcome::caret()
    }

    /// Grows each selection to the smallest thing around it.
    pub(super) fn expand(&mut self, document: &mut Document) -> Outcome {
        let grown: Vec<Selection> = self
            .selections
            .clone()
            .iter()
            .map(|selection| {
                let range = self.larger(document, selection.range());
                Selection::new(range.start, range.end)
            })
            .collect();
        let grown = Selections::new(grown, self.selections.primary_index());
        if grown == self.selections {
            return Outcome::nothing();
        }
        self.expansions
            .push(std::mem::replace(&mut self.selections, grown));
        Outcome::caret()
    }

    fn larger(&self, document: &mut Document, range: Range<usize>) -> Range<usize> {
        let mut best = 0..document.text().len();
        let mut consider = |candidate: Range<usize>| {
            let holds = candidate.start <= range.start && range.end <= candidate.end;
            if holds && candidate.len() > range.len() && candidate.len() < best.len() {
                best = candidate;
            }
        };

        let word = self.word_around(document, range.start);
        let text = document.text();
        let is_word = text.chars_from(word.start).next().is_some_and(|c| {
            !matches!(
                chars::WordChars::default().class(c),
                CharClass::Space | CharClass::Newline
            )
        });
        if is_word {
            consider(word);
        }

        let first = text.line_of(range.start);
        let last = text.line_of(range.end);
        let line = text.line_start(first)..text.line_end(last);
        let content = text.slice(line.clone());
        let blank = content.len() - content.trim_start().len();
        consider(line.start + blank..line.start + content.trim_end().len().max(blank));
        consider(line.start..text.line_range_with_ending(last).end);
        consider(paragraph_around(text, range.clone()));

        let (highlighter, text) = document.syntax();
        if first == last {
            // A string without its quotes, then with them.
            let start = text.line_start(first);
            let tokens = highlighter.tokens(text, first);
            let in_string =
                |style: Style| matches!(style, Style::String | Style::Escape | Style::Regex);
            let mut at = 0;
            while at < tokens.len() {
                if !in_string(tokens[at].style) {
                    at += 1;
                    continue;
                }
                let from = at;
                while at + 1 < tokens.len()
                    && in_string(tokens[at + 1].style)
                    && tokens[at + 1].start == tokens[at].end
                {
                    at += 1;
                }
                let whole = start + tokens[from].start as usize..start + tokens[at].end as usize;
                at += 1;
                let content = text.slice(whole.clone());
                let quote = content.chars().next().filter(|c| "\"'`".contains(*c));
                if let Some(quote) = quote
                    && content.len() > 1
                    && content.ends_with(quote)
                {
                    consider(whole.start + 1..whole.end - 1);
                }
                consider(whole);
            }
        }
        let mut around = range.clone();
        for _ in 0..2 {
            if let Some(pair) = highlighter.enclosing_brackets(text, around.clone()) {
                consider(pair.inside());
                consider(pair.around());
                around = pair.around();
            }
        }
        best
    }

    /// First back to one caret, then to nothing selected.
    pub(super) fn cancel(&mut self) -> Outcome {
        let primary = self.selections.primary();
        if !self.selections.is_single() {
            self.selections = Selections::single(primary);
        } else if !primary.is_empty() || primary.overhang > 0 {
            self.selections = Selections::single(Selection::caret(primary.head));
        } else {
            return Outcome::nothing();
        }
        Outcome::caret()
    }

    /// Adds a caret a row above the first one or below the last.
    pub(super) fn add_caret(&mut self, document: &mut Document, direction: isize) -> Outcome {
        let text = document.text();
        let list = self.selections.as_slice();
        let from = if direction < 0 {
            list[0]
        } else {
            list[list.len() - 1]
        };
        let row = self.display.row_of(text, from.head);
        let (head, goal) = self
            .display
            .move_rows(text, from.head, from.goal, direction);
        let landed = self.display.row_of(text, head);
        if landed == row {
            return Outcome::nothing();
        }
        let mut added = Selection {
            goal: Some(goal),
            ..Selection::caret(head)
        };
        // A selection within one row is repeated as it is.
        if !from.is_empty() && self.display.row_of(text, from.anchor) == row {
            let x = self.display.x_of(text, from.anchor);
            let landed = self.display.row(text, landed);
            added.anchor = self.display.offset_at(text, &landed, x, Bias::Right);
        }
        self.selections = self.selections.with_added(added);
        Outcome::caret()
    }

    // ----- occurrences ----------------------------------------------------------------

    /// What to look for: the selected text, or the word at the caret.
    fn occurrence(&mut self, document: &Document) -> Option<(String, bool)> {
        if self.occurrence.is_none() {
            let primary = self.selections.primary();
            let text = document.text();
            self.occurrence = if primary.is_empty() {
                let word = self.word_around(document, primary.head);
                let word = text.slice(word).into_owned();
                (!word.trim().is_empty()).then_some((word, true))
            } else {
                Some((text.slice(primary.range()).into_owned(), false))
            };
        }
        self.occurrence.clone()
    }

    fn occurrence_finder(&mut self, document: &Document) -> Option<Finder> {
        let (find, whole_word) = self.occurrence(document)?;
        let query = Query {
            match_case: true,
            whole_word,
            ..Query::text(find)
        };
        Finder::new(&query).ok()
    }

    pub(super) fn select_next(
        &mut self,
        document: &mut Document,
        backwards: bool,
        skip: bool,
    ) -> Outcome {
        let was_caret = self.selections.iter().any(Selection::is_empty);
        let Some(finder) = self.occurrence_finder(document) else {
            return Outcome::nothing();
        };
        if was_caret {
            return self.select_word(document);
        }
        let text = document.text();
        let content = text.slice(0..text.len());
        let primary = self.selections.primary().range();
        let taken = |hit: &Range<usize>| {
            self.selections
                .iter()
                .any(|selection| selection.start() < hit.end && hit.start < selection.end())
        };
        let found = if backwards {
            let hits = find_all(&finder, &content, 0..content.len()).unwrap_or_default();
            let before = hits.partition_point(|hit| hit.end <= primary.start);
            let (before, after) = hits.split_at(before);
            let nearest = before.iter().rev().chain(after.iter().rev());
            nearest.into_iter().find(|hit| !taken(hit)).cloned()
        } else {
            let next_free = |mut from: usize, until: usize| {
                while let Ok(Some(hit)) = finder.find_at(&content, from) {
                    if hit.start >= until || hit.is_empty() {
                        return None;
                    }
                    if !taken(&hit) {
                        return Some(hit);
                    }
                    from = hit.end;
                }
                None
            };
            next_free(primary.end, usize::MAX).or_else(|| next_free(0, primary.start))
        };
        let Some(hit) = found else {
            return Outcome::failed("No more matches");
        };
        let current = self.selections.primary_index();
        if skip {
            self.selections = if self.selections.is_single() {
                Selections::single(Selection::new(hit.start, hit.end))
            } else {
                self.selections
                    .without(current)
                    .with_added(Selection::new(hit.start, hit.end))
            };
        } else {
            self.selections = self
                .selections
                .with_added(Selection::new(hit.start, hit.end));
        }
        self.reveal(document.text());
        Outcome::jump()
    }

    pub(super) fn select_all_occurrences(&mut self, document: &mut Document) -> Outcome {
        let Some(finder) = self.occurrence_finder(document) else {
            return Outcome::nothing();
        };
        let text = document.text();
        let content = text.slice(0..text.len());
        let hits = find_all(&finder, &content, 0..content.len()).unwrap_or_default();
        self.select_ranges(hits)
    }

    /// Selects ranges, keeping the one nearest to the old caret primary.
    fn select_ranges(&mut self, ranges: Vec<Range<usize>>) -> Outcome {
        if ranges.is_empty() {
            return Outcome::failed("No matches");
        }
        let head = self.selections.primary().start();
        let primary = ranges
            .partition_point(|range| range.end < head)
            .min(ranges.len() - 1);
        let number = count(ranges.len(), "match", "matches");
        self.selections = Selections::new(
            ranges
                .into_iter()
                .map(|range| Selection::new(range.start, range.end)),
            primary,
        );
        Outcome::caret().say(format!("Selected {number}"))
    }

    pub(super) fn select_matches(
        &mut self,
        document: &mut Document,
        query: &Query,
        in_selection: bool,
    ) -> Outcome {
        let hits = match self.matches(document, query, in_selection) {
            Ok(hits) => hits,
            Err(outcome) => return outcome,
        };
        self.select_ranges(hits)
    }

    pub(super) fn filter_selections(
        &mut self,
        document: &mut Document,
        query: &Query,
        keep: bool,
    ) -> Outcome {
        let finder = match Finder::new(query) {
            Ok(finder) => finder,
            Err(message) => return Outcome::failed(message),
        };
        let text = document.text();
        let kept: Vec<Selection> = self
            .selections
            .iter()
            .filter(|selection| finder.is_match(&text.slice(selection.range())) == keep)
            .copied()
            .collect();
        if kept.is_empty() {
            return Outcome::failed("That would leave nothing selected");
        }
        let number = count(kept.len(), "selection", "selections");
        self.selections = Selections::new(kept, 0);
        Outcome::caret().say(format!("Kept {number}"))
    }

    pub(super) fn split_selections(&mut self, document: &mut Document, query: &Query) -> Outcome {
        let hits = match self.matches(document, query, true) {
            Ok(hits) => hits,
            Err(outcome) => return outcome,
        };
        let mut pieces = Vec::new();
        for selection in self.selections.iter() {
            let range = selection.range();
            let first = hits.partition_point(|hit| hit.start < range.start);
            let mut start = range.start;
            for hit in hits[first..].iter().take_while(|hit| hit.end <= range.end) {
                pieces.push(Selection::new(start, hit.start));
                start = hit.end;
            }
            pieces.push(Selection::new(start, range.end));
        }
        self.selections = Selections::new(pieces, 0);
        Outcome::caret()
    }

    pub(super) fn split_into_lines(&mut self, document: &mut Document) -> Outcome {
        let text = document.text();
        let mut pieces = Vec::new();
        for selection in self.selections.iter() {
            let before = pieces.len();
            if !selection.is_empty() {
                let lines = selection.lines(text);
                let shown = lines.filter(|&line| !self.display.is_hidden_by_filter(line));
                pieces.extend(shown.map(|line| {
                    let whole = text.line_range(line);
                    Selection::new(
                        whole.start.max(selection.start()),
                        whole.end.min(selection.end()),
                    )
                }));
            }
            // Nothing to split, or none of its lines can be seen.
            if pieces.len() == before {
                pieces.push(*selection);
            }
        }
        let last = pieces.len() - 1;
        self.selections = Selections::new(pieces, last);
        Outcome::default()
    }

    // ----- columns ---------------------------------------------------------------------

    /// Selects a rectangle between two corners, each a row and a distance from
    /// the left. Rows that are too short get a caret in the empty space after
    /// them.
    pub fn select_column(&mut self, document: &mut Document, from: (usize, f64), to: (usize, f64)) {
        self.sync(document);
        document.history_mut().seal();
        let text = document.text();
        let last_row = self.display.row_count() - 1;
        let (first, last) = (
            from.0.min(to.0).min(last_row),
            from.0.max(to.0).min(last_row),
        );
        let space = self.display.metrics().width(" ");
        let list: Vec<Selection> = self
            .display
            .rows(text, first..last + 1)
            .iter()
            .filter(|row| !row.filler)
            .map(|row| {
                let anchor = self.display.offset_at(text, row, from.1, Bias::Right);
                let head = self.display.offset_at(text, row, to.1, Bias::Right);
                let end = self.display.row_end(text, row);
                let mut selection = Selection::new(anchor, head);
                if anchor == head && head == end && row.is_last {
                    let beyond = from.1.min(to.1).max(0.0) - self.display.x_in_row(text, row, end);
                    selection.overhang = (beyond / space).round().max(0.0) as u32;
                }
                selection
            })
            .collect();
        let primary = if to.0 < from.0 {
            0
        } else {
            list.len().max(1) - 1
        };
        self.expansions.clear();
        self.occurrence = None;
        self.selections = Selections::new(list, primary);
    }

    /// Whether the selections form a rectangle: one on each of several lines in
    /// a row, all starting in the same column.
    pub(super) fn is_column(&self, text: &Text) -> bool {
        let list = self.selections.as_slice();
        let column = |selection: &Selection| {
            self.cells_before(text, selection.start()) + selection.overhang as usize
        };
        let first = column(&list[0]);
        list.len() > 1
            && list.windows(2).all(|pair| {
                let line = text.line_of(pair[0].start());
                text.line_of(pair[0].end()) == line
                    && text.line_of(pair[1].start()) == line + 1
                    && column(&pair[1]) == first
            })
            && list
                .last()
                .is_some_and(|last| text.line_of(last.start()) == text.line_of(last.end()))
    }

    /// Adds spaces so that carets on different lines stand in one column. With
    /// several on each line, the first of every line line up, then the second,
    /// and so on.
    pub(super) fn align_carets(&mut self, document: &mut Document, cx: &Context) -> Outcome {
        let text = document.text();
        let mut lines: Vec<(usize, Vec<usize>)> = Vec::new();
        for selection in self.selections.iter() {
            let line = text.line_of(selection.start());
            match lines.last_mut() {
                Some((last, offsets)) if *last == line => offsets.push(selection.start()),
                _ => lines.push((line, vec![selection.start()])),
            }
        }
        if lines.len() < 2 {
            return Outcome::failed("Put a caret on each of several lines first");
        }
        let mut added = vec![0; lines.len()];
        let mut edits = Vec::new();
        for nth in 0..lines
            .iter()
            .map(|(_, offsets)| offsets.len())
            .max()
            .unwrap_or(0)
        {
            let columns: Vec<Option<(usize, usize)>> = lines
                .iter()
                .zip(&added)
                .map(|((_, offsets), added)| {
                    let offset = *offsets.get(nth)?;
                    Some((offset, self.cells_before(text, offset) + added))
                })
                .collect();
            let widest = columns.iter().flatten().map(|(_, column)| *column).max();
            let Some(widest) = widest else {
                break;
            };
            for (index, column) in columns.into_iter().enumerate() {
                if let Some((offset, column)) = column
                    && column < widest
                {
                    edits.push(Edit::insert(offset, " ".repeat(widest - column)));
                    added[index] += widest - column;
                }
            }
        }
        if edits.is_empty() {
            return Outcome::failed("These already line up");
        }
        self.apply_edits(document, edits, cx);
        Outcome::caret()
    }

    /// Puts the text of the selections in another order.
    pub(super) fn arrange(
        &mut self,
        document: &mut Document,
        arrangement: Arrangement,
        cx: &Context,
    ) -> Outcome {
        if self.selections.is_single() {
            return Outcome::failed("Select several things first");
        }
        let text = document.text();
        let owned: Vec<String> = self
            .selections
            .iter()
            .map(|selection| text.slice(selection.range()).into_owned())
            .collect();
        let mut pieces: Vec<&str> = owned.iter().map(String::as_str).collect();
        match arrangement {
            Arrangement::RotateForward => pieces.rotate_right(1),
            Arrangement::RotateBackward => pieces.rotate_left(1),
            Arrangement::Reverse => pieces.reverse(),
            Arrangement::Sort(sort) => sort_lines(&mut pieces, sort, |piece| piece),
        }
        let replacements = self
            .selections
            .iter()
            .zip(pieces)
            .map(|(selection, piece)| {
                Replacement::selected(selection.range(), piece, selection.is_reversed())
            })
            .collect();
        self.replace_selections(document, replacements, EditKind::Other, cx);
        Outcome::caret()
    }

    /// Puts a number at each caret, or at the start of each selected line if
    /// there is only one selection.
    pub(super) fn insert_sequence(
        &mut self,
        document: &mut Document,
        sequence: &Sequence,
        cx: &Context,
    ) -> Outcome {
        let text = document.text();
        let primary = self.selections.primary();
        if self.selections.is_single() && primary.lines(text).len() > 1 {
            let starts: Vec<Selection> = primary
                .lines(text)
                .map(|line| Selection::caret(text.line_start(line)))
                .collect();
            let starts = Selections::new(starts, 0);
            self.origin = Some(std::mem::replace(&mut self.selections, starts));
        }
        let replacements = self
            .selections
            .iter()
            .enumerate()
            .map(|(index, selection)| {
                let mut text = " ".repeat(selection.overhang as usize);
                text.push_str(&sequence.number(index));
                Replacement::typed(selection.range(), text)
            })
            .collect();
        self.replace_selections(document, replacements, EditKind::Other, cx);
        Outcome::caret()
    }
}

/// The run of lines with something on them that touches a range.
fn paragraph_around(text: &Text, range: Range<usize>) -> Range<usize> {
    let is_blank = |line: usize| text.line(line).trim().is_empty();
    let mut first = text.line_of(range.start);
    let mut last = text.line_of(range.end);
    if !is_blank(first) {
        while first > 0 && !is_blank(first - 1) {
            first -= 1;
        }
    }
    if !is_blank(last) {
        while last < text.last_line() && !is_blank(last + 1) {
            last += 1;
        }
    }
    line_endings_trimmed(text, first..last + 1)
}
