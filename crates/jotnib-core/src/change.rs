//! Edits, and how positions move when they are applied.

use std::ops::Range;

use crate::text::{Bias, Text};

/// Replace `range` with `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Self {
        Self {
            range,
            text: text.into(),
        }
    }

    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Self::new(at..at, text)
    }

    pub fn delete(range: Range<usize>) -> Self {
        Self::new(range, "")
    }
}

/// A set of edits applied together. All ranges refer to the document as it was
/// before any of them, are sorted, and do not overlap.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Transaction {
    edits: Vec<Edit>,
}

impl Transaction {
    pub fn new(mut edits: Vec<Edit>) -> Self {
        edits.retain(|edit| !(edit.range.is_empty() && edit.text.is_empty()));
        // Stable, so several insertions at one place keep the order they were
        // given in.
        edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
        debug_assert!(
            edits
                .windows(2)
                .all(|pair| pair[0].range.end <= pair[1].range.start),
            "edits overlap: {edits:?}"
        );
        Self { edits }
    }

    pub fn single(range: Range<usize>, text: impl Into<String>) -> Self {
        Self::new(vec![Edit::new(range, text)])
    }

    pub fn edits(&self) -> &[Edit] {
        &self.edits
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// Applies the edits and returns what undoes them, along with a record of
    /// what moved where.
    pub fn apply(&self, text: &mut Text) -> (Transaction, ChangeSet) {
        let mut inverse = Vec::with_capacity(self.edits.len());
        let mut changes = Vec::with_capacity(self.edits.len());
        let mut delta = 0isize;
        for edit in &self.edits {
            let start = edit.range.start.strict_add_signed(delta);
            let new = start..start + edit.text.len();
            inverse.push(Edit::new(new.clone(), text.slice(edit.range.clone())));
            delta += edit.text.len() as isize - edit.range.len() as isize;
            changes.push(Change {
                old: edit.range.clone(),
                new,
            });
        }

        let old_lines = lines_of(text, &self.edits);

        // Editing a rope in place costs a few hundred nanoseconds per edit, so
        // past a certain count it is cheaper to stream the whole document.
        if self.edits.len() > 64 && self.edits.len() > text.len() / 4096 {
            text.rebuild(
                self.edits
                    .iter()
                    .map(|edit| (edit.range.clone(), edit.text.as_str())),
            );
        } else {
            for edit in self.edits.iter().rev() {
                text.replace(edit.range.clone(), &edit.text);
            }
        }

        let spans = line_spans(text, &changes, &old_lines);
        // Edits are sorted and disjoint, so their inverses are too.
        let inverse = Transaction { edits: inverse };
        (inverse, ChangeSet { changes, spans })
    }
}

/// The first and last line each edit touches.
fn lines_of(text: &Text, edits: &[Edit]) -> Vec<(usize, usize)> {
    // Edits come in order and often share a line, so look lines up only when
    // leaving the last one.
    let (mut line, mut end) = (0, None);
    let mut line_of = |offset: usize| {
        if end.is_none_or(|end| offset > end) {
            line = text.line_of(offset);
            end = Some(text.line_end(line));
        }
        line
    };
    edits
        .iter()
        .map(|edit| (line_of(edit.range.start), line_of(edit.range.end)))
        .collect()
}

/// Works out which lines became which. `text` is the document afterwards.
fn line_spans(text: &Text, changes: &[Change], old_lines: &[(usize, usize)]) -> Vec<LineSpan> {
    let mut spans: Vec<LineSpan> = Vec::new();
    for (change, &(first, last)) in changes.iter().zip(old_lines) {
        let delta = spans.last().map_or(0, LineSpan::shift_after);
        let expected = first.strict_add_signed(delta);
        // Removing what stood between a `\r` and a `\n` joins them into a single
        // line ending, which reaches one line further back.
        let back = expected.saturating_sub(text.line_of(change.new.start));
        let old = first - back..last + 1;
        let new = expected - back..text.line_of(change.new.end) + 1;
        match spans.last_mut() {
            Some(span) if old.start < span.old.end => {
                span.old.end = span.old.end.max(old.end);
                span.new.end = span.new.end.max(new.end);
            }
            _ => spans.push(LineSpan { old, new }),
        }
    }
    spans
}

/// One replaced range, in the coordinates before and after the transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// Old lines `old` became new lines `new`. Neither is ever empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineSpan {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

impl LineSpan {
    pub fn delta(&self) -> isize {
        self.new.len() as isize - self.old.len() as isize
    }

    /// How far the lines after this one moved, counting every span before it.
    pub fn shift_after(&self) -> isize {
        self.new.end as isize - self.old.end as isize
    }
}

/// What a transaction did, for anything that has to follow the text around:
/// selections, bookmarks, folds, search matches, highlighting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeSet {
    changes: Vec<Change>,
    spans: Vec<LineSpan>,
}

impl ChangeSet {
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    /// The lines that were touched, in order and apart from each other. All
    /// other lines are as they were, but may have moved.
    pub fn spans(&self) -> &[LineSpan] {
        &self.spans
    }

    /// Where a line ended up. Lines inside a span keep their distance from its
    /// end, so the last line an edit touched stays next to what follows it.
    pub fn map_line(&self, line: usize) -> usize {
        let index = self.spans.partition_point(|span| span.old.end <= line);
        match self.spans.get(index) {
            Some(span) if span.old.start <= line => {
                let from_end = span.old.end - line;
                (span.new.end - from_end.min(span.new.len())).max(span.new.start)
            }
            _ => match index.checked_sub(1) {
                Some(index) => line.strict_add_signed(self.spans[index].shift_after()),
                None => line,
            },
        }
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Where a position ended up. At an insertion `bias` picks the side; the
    /// edges of a replaced range stay at its edges; positions inside one go to
    /// the edge `bias` names.
    pub fn map(&self, offset: usize, bias: Bias) -> usize {
        let index = self
            .changes
            .partition_point(|change| change.old.end < offset);
        match self.changes.get(index) {
            Some(change) if change.old.start <= offset => {
                let side = if change.old.is_empty() {
                    bias
                } else if offset == change.old.start {
                    Bias::Left
                } else if offset == change.old.end {
                    Bias::Right
                } else {
                    bias
                };
                match side {
                    Bias::Left => change.new.start,
                    Bias::Right => self.map_past_insertions(index, offset),
                }
            }
            _ => self.shift(index, offset),
        }
    }

    pub fn map_range(&self, range: &Range<usize>) -> Range<usize> {
        let start = self.map(range.start, Bias::Right);
        let end = self.map(range.end, Bias::Left);
        start..end.max(start)
    }

    /// Several changes can end at `offset`; a right-biased position goes after
    /// all of them.
    fn map_past_insertions(&self, index: usize, offset: usize) -> usize {
        let last = self.changes[index..]
            .iter()
            .take_while(|change| change.old.start <= offset)
            .last()
            .unwrap_or(&self.changes[index]);
        last.new.end
    }

    fn shift(&self, index: usize, offset: usize) -> usize {
        match index.checked_sub(1).map(|i| &self.changes[i]) {
            Some(change) => offset - change.old.end + change.new.end,
            None => offset,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(source: &str, edits: Vec<Edit>) -> (Text, Transaction, ChangeSet) {
        let mut text = Text::from(source);
        let (inverse, changes) = Transaction::new(edits).apply(&mut text);
        (text, inverse, changes)
    }

    #[test]
    fn edits_apply_in_original_coordinates_and_undo_exactly() {
        let (mut text, inverse, _) = apply(
            "hello world",
            vec![
                Edit::new(6..11, "there"),
                Edit::insert(0, ">> "),
                Edit::delete(4..6),
            ],
        );
        assert_eq!(text, ">> hellthere");
        inverse.apply(&mut text);
        assert_eq!(text, "hello world");
    }

    #[test]
    fn positions_follow_the_text() {
        let (_, _, changes) = apply(
            "abcdef",
            vec![Edit::insert(1, "XX"), Edit::new(3..5, "YYY")],
        );
        // a XX bc YYY f
        assert_eq!(changes.map(0, Bias::Left), 0);
        assert_eq!(changes.map(1, Bias::Left), 1);
        assert_eq!(changes.map(1, Bias::Right), 3);
        assert_eq!(changes.map(2, Bias::Left), 4);
        assert_eq!(changes.map(3, Bias::Right), 5);
        assert_eq!(changes.map(4, Bias::Left), 5);
        assert_eq!(changes.map(4, Bias::Right), 8);
        assert_eq!(changes.map(5, Bias::Left), 8);
        assert_eq!(changes.map(6, Bias::Left), 9);
        assert_eq!(changes.map_range(&(1..3)), 3..5);
    }

    #[test]
    fn several_insertions_at_one_place_keep_their_order() {
        let (text, _, changes) = apply("ab", vec![Edit::insert(1, "1"), Edit::insert(1, "2")]);
        assert_eq!(text, "a12b");
        assert_eq!(changes.map(1, Bias::Left), 1);
        assert_eq!(changes.map(1, Bias::Right), 3);
    }

    #[test]
    fn line_changes_cover_joined_crlf() {
        let (text, _, changes) = apply("a\rX\nb", vec![Edit::delete(2..3)]);
        assert_eq!(text.line_count(), 2);
        assert_eq!(
            changes.spans(),
            [LineSpan {
                old: 0..2,
                new: 0..1
            }]
        );
    }

    /// Random edits against a plain `String`, checking text, undo, mapping and
    /// line bookkeeping all at once.
    #[test]
    fn random_transactions_agree_with_a_string() {
        let mut rng = crate::testing::Rng::new(7);
        let alphabet = ["a", "b", "\n", "\r", "\r\n", "é", "😀", " ", "xyz"];
        for round in 0..400 {
            let mut source: String = (0..rng.below(60)).map(|_| *rng.pick(&alphabet)).collect();
            if round % 20 == 0 {
                source = source.repeat(200);
            }
            let boundaries: Vec<usize> = source
                .char_indices()
                .map(|(i, _)| i)
                .chain([source.len()])
                .collect();
            let mut points: Vec<usize> = (0..rng.below(9) * 2)
                .map(|_| *rng.pick(&boundaries))
                .collect();
            points.sort_unstable();
            let edits: Vec<Edit> = points
                .chunks(2)
                .map(|pair| {
                    let text: String = (0..rng.below(4)).map(|_| *rng.pick(&alphabet)).collect();
                    Edit::new(pair[0]..pair[1], text)
                })
                .collect();

            let mut expected = String::new();
            let mut position = 0;
            for edit in &edits {
                expected.push_str(&source[position..edit.range.start]);
                expected.push_str(&edit.text);
                position = edit.range.end;
            }
            expected.push_str(&source[position..]);

            let mut text = Text::from(source.as_str());
            let old = text.clone();
            let (inverse, changes) = Transaction::new(edits).apply(&mut text);
            assert_eq!(text, expected.as_str());

            // Every line outside the spans is unchanged and where they say.
            let (mut old_line, mut new_line) = (0, 0);
            for span in changes.spans() {
                assert!(!span.old.is_empty() && !span.new.is_empty());
                assert_eq!(span.old.start - old_line, span.new.start - new_line);
                while old_line < span.old.start {
                    assert_eq!(old.line(old_line), text.line(new_line));
                    assert_eq!(changes.map_line(old_line), new_line);
                    (old_line, new_line) = (old_line + 1, new_line + 1);
                }
                (old_line, new_line) = (span.old.end, span.new.end);
                assert_eq!(changes.map_line(old_line - 1), new_line - 1);
            }
            assert_eq!(old.line_count() - old_line, text.line_count() - new_line);
            while old_line < old.line_count() {
                assert_eq!(old.line(old_line), text.line(new_line));
                assert_eq!(changes.map_line(old_line), new_line);
                (old_line, new_line) = (old_line + 1, new_line + 1);
            }

            inverse.apply(&mut text);
            assert_eq!(text, source.as_str());
        }
    }
}
