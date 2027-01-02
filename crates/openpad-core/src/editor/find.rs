//! Commands that search.

use std::ops::Range;

use super::{Context, Editor, Outcome, count};
use crate::{
    change::Edit,
    command::LineAction,
    document::Document,
    history::EditKind,
    search::{Finder, Query, Template, starts_after},
    selection::{Selection, Selections},
};

pub(super) fn find_all(
    finder: &Finder,
    text: &str,
    range: Range<usize>,
) -> Result<Vec<Range<usize>>, String> {
    let found = finder.find_all(text, range, usize::MAX, &|| false)?;
    Ok(found.matches)
}

fn not_found(query: &Query) -> Outcome {
    let mut shown: String = query.find.chars().take(30).collect();
    if shown.len() < query.find.len() {
        shown.push('…');
    }
    Outcome::failed(format!("“{shown}” was not found"))
}

impl Editor {
    /// Every match, in the whole document or only inside what is selected, if
    /// anything is. Lines hidden by a filter do not count.
    pub(super) fn matches(
        &self,
        document: &Document,
        query: &Query,
        in_selection: bool,
    ) -> Result<Vec<Range<usize>>, Outcome> {
        if query.find.is_empty() {
            return Err(Outcome::nothing());
        }
        let finder = Finder::new(query).map_err(Outcome::failed)?;
        let text = document.text();
        let content = text.slice(0..text.len());
        let scope = self.scope(document, in_selection);
        let found = finder.find_within(&content, &scope, usize::MAX, &|| false);
        let hits = found.map_err(Outcome::failed)?.matches;
        if hits.is_empty() {
            return Err(not_found(query));
        }
        Ok(hits)
    }

    fn scope(&self, document: &Document, in_selection: bool) -> Vec<Range<usize>> {
        let text = document.text();
        if in_selection && self.selections.has_ranges() {
            self.selections
                .iter()
                .filter(|selection| !selection.is_empty())
                .flat_map(|selection| self.display.visible_ranges(text, selection.range()))
                .collect()
        } else {
            self.display.visible_ranges(text, 0..text.len())
        }
    }

    pub(super) fn find(
        &mut self,
        document: &mut Document,
        query: &Query,
        backwards: bool,
    ) -> Outcome {
        if query.find.is_empty() {
            return Outcome::nothing();
        }
        let finder = match Finder::new(query) {
            Ok(finder) => finder,
            Err(message) => return Outcome::failed(message),
        };
        let text = document.text();
        let content = text.slice(0..text.len());
        let current = self.selections.primary().range();
        let found = if backwards {
            find_all(&finder, &content, 0..content.len()).map(|hits| {
                let before =
                    hits.partition_point(|hit| hit.end <= current.start && *hit != current);
                match before {
                    0 => hits.last().map(|hit| (hit.clone(), true)),
                    before => Some((hits[before - 1].clone(), false)),
                }
            })
        } else {
            let after = |from: usize| finder.find_at(&content, from);
            after(current.end)
                .and_then(|hit| match hit {
                    // Standing on an empty match already, as `^` gives.
                    Some(hit) if hit == current && current.end < content.len() => {
                        after(text.next_grapheme(current.end))
                    }
                    Some(hit) if hit == current => Ok(None),
                    hit => Ok(hit),
                })
                .and_then(|hit| match hit {
                    Some(hit) => Ok(Some((hit, false))),
                    None => Ok(after(0)?.map(|hit| (hit, true))),
                })
        };
        match found {
            Ok(Some((hit, wrapped))) => {
                let is_same = hit == current;
                self.selections = Selections::single(Selection::new(hit.start, hit.end));
                self.reveal(document.text());
                let outcome = Outcome::jump();
                match (wrapped, backwards) {
                    (true, _) if is_same => outcome.say("This is the only match"),
                    (true, false) => outcome.say("Continued from the top"),
                    (true, true) => outcome.say("Continued from the bottom"),
                    _ => outcome,
                }
            }
            Ok(None) => not_found(query),
            Err(message) => Outcome::failed(message),
        }
    }

    pub(super) fn replace(
        &mut self,
        document: &mut Document,
        query: &Query,
        with: &str,
        preserve_case: bool,
        cx: &Context,
    ) -> Outcome {
        let finder = match Finder::new(query) {
            Ok(finder) => finder,
            Err(message) => return Outcome::failed(message),
        };
        let template = Template::new(with, query.mode, preserve_case, document.line_ending());
        let text = document.text();
        let content = text.slice(0..text.len());
        let current = self.selections.primary().range();
        let hit = match finder.replace_at(&content, current.start, &template) {
            Ok(hit) => hit.filter(|(hit, _)| *hit == current && !query.find.is_empty()),
            Err(message) => return Outcome::failed(message),
        };
        drop(content);
        if let Some((hit, replacement)) = hit {
            let end = hit.start + replacement.len();
            let edits = vec![Edit::new(hit, replacement)];
            self.apply(document, edits, EditKind::Other, cx, |_, _| {
                Selections::single(Selection::caret(end))
            });
        }
        self.find(document, query, false)
    }

    pub(super) fn replace_all(
        &mut self,
        document: &mut Document,
        query: &Query,
        with: &str,
        preserve_case: bool,
        in_selection: bool,
        cx: &Context,
    ) -> Outcome {
        if query.find.is_empty() {
            return Outcome::nothing();
        }
        let finder = match Finder::new(query) {
            Ok(finder) => finder,
            Err(message) => return Outcome::failed(message),
        };
        let template = Template::new(with, query.mode, preserve_case, document.line_ending());
        let scope = self.scope(document, in_selection);
        let text = document.text();
        let content = text.slice(0..text.len());
        let mut edits = match finder.replace_all(&content, &scope, &template) {
            Ok(edits) => edits,
            Err(message) => return Outcome::failed(message),
        };
        edits.retain(|edit| {
            let index = scope.partition_point(|range| range.end < edit.range.start);
            let range = scope.get(index);
            range.is_none_or(|range| !starts_after(&content, range, &edit.range))
        });
        drop(content);
        if edits.is_empty() {
            return match self.matches(document, query, in_selection) {
                Ok(_) => Outcome::failed("Every match says that already"),
                Err(outcome) => outcome,
            };
        }
        let number = count(edits.len(), "match", "matches");
        self.apply_edits(document, edits, cx);
        Outcome::caret().say(format!("Replaced {number}"))
    }

    /// The lines a query matches on, in order.
    fn lines_with(
        &self,
        document: &Document,
        query: &Query,
        in_selection: bool,
    ) -> Result<Vec<usize>, Outcome> {
        let text = document.text();
        let mut lines: Vec<usize> = Vec::new();
        for hit in self.matches(document, query, in_selection)? {
            for line in text.line_of(hit.start)..=text.line_of(hit.end) {
                if lines.last().is_none_or(|&last| line > last) {
                    lines.push(line);
                }
            }
        }
        Ok(lines)
    }

    pub(super) fn matching_lines(
        &mut self,
        document: &mut Document,
        query: &Query,
        action: LineAction,
        in_selection: bool,
        cx: &mut Context,
    ) -> Outcome {
        let among = match in_selection && self.selections.has_ranges() {
            true => self.blocks(document.text()),
            false => vec![0..document.text().line_count()],
        };
        match self.lines_with(document, query, in_selection) {
            Ok(lines) => self.act_on_lines(document, &lines, &among, action, cx),
            Err(outcome) => outcome,
        }
    }

    pub(super) fn bookmark_matches(
        &mut self,
        document: &mut Document,
        query: &Query,
        in_selection: bool,
    ) -> Outcome {
        let lines = match self.lines_with(document, query, in_selection) {
            Ok(lines) => lines,
            Err(outcome) => return outcome,
        };
        let number = count(lines.len(), "line", "lines");
        let all: Vec<usize> = document.bookmarks().chain(lines).collect();
        document.set_bookmarks(all);
        Outcome::default().say(format!("Bookmarked {number}"))
    }

    pub(super) fn mark_matches(
        &mut self,
        document: &mut Document,
        query: &Query,
        pen: u8,
        in_selection: bool,
    ) -> Outcome {
        match self.matches(document, query, in_selection) {
            Ok(mut hits) => {
                // There is nothing to see of a match of nothing.
                hits.retain(|hit| !hit.is_empty());
                if hits.is_empty() {
                    return Outcome::failed("There is no text in these matches to mark");
                }
                let number = count(hits.len(), "match", "matches");
                let marks = document.marks_mut();
                if hits.iter().all(|hit| marks.covers(hit, pen)) {
                    marks.erase(&hits, Some(pen));
                    return Outcome::default().say(format!("Unmarked {number}"));
                }
                marks.add(hits, pen);
                Outcome::default().say(format!("Marked {number}"))
            }
            Err(outcome) => outcome,
        }
    }
}
