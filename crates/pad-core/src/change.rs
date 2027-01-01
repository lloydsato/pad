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

        let old_line_count = text.line_count();
        let old_lines = match (self.edits.first(), self.edits.last()) {
            (Some(first), Some(last)) => {
                text.line_of(first.range.start)..text.line_of(last.range.end)
            }
            _ => 0..0,
        };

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

        let lines = match (changes.first(), changes.last()) {
            (Some(first), Some(last)) => {
                // Removing the text between a `\r` and a `\n` joins them into a
                // single line ending, which reaches one line further back.
                let first_line = old_lines.start.min(text.line_of(first.new.start));
                LineChange {
                    first: first_line,
                    old_last: old_lines.end,
                    new_last: text.line_of(last.new.end),
                }
            }
            _ => LineChange::default(),
        };
        debug_assert_eq!(
            old_line_count - lines.old_last,
            text.line_count() - lines.new_last,
        );

        // Edits are sorted and disjoint, so their inverses are too.
        let inverse = Transaction { edits: inverse };
        (inverse, ChangeSet { changes, lines })
    }
}

/// One replaced range, in the coordinates before and after the transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// The lines touched by a transaction: old lines `first..=old_last` became new
/// lines `first..=new_last`. Everything after them only shifted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineChange {
    pub first: usize,
    pub old_last: usize,
    pub new_last: usize,
}

impl LineChange {
    pub fn delta(&self) -> isize {
        self.new_last as isize - self.old_last as isize
    }
}

/// What a transaction did, for anything that has to follow the text around:
/// selections, bookmarks, folds, search matches, highlighting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeSet {
    changes: Vec<Change>,
    lines: LineChange,
}

impl ChangeSet {
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    pub fn lines(&self) -> LineChange {
        self.lines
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
            changes.lines(),
            LineChange {
                first: 0,
                old_last: 1,
                new_last: 0
            }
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

            let lines = changes.lines();
            for line in 0..lines.first {
                assert_eq!(old.line(line), text.line(line));
            }
            for line in lines.old_last + 1..old.line_count() {
                let moved = line.strict_add_signed(lines.delta());
                assert_eq!(old.line(line), text.line(moved));
            }

            inverse.apply(&mut text);
            assert_eq!(text, source.as_str());
        }
    }
}
