//! Selections and carets. There is always at least one.

use std::ops::Range;

use smallvec::{SmallVec, smallvec};

use crate::{
    change::ChangeSet,
    text::{Bias, Text},
};

/// A selected range, or a caret when it is empty. `head` is the end that moves.
#[derive(Clone, Copy, Debug, Default)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    /// The horizontal position to aim for when moving up and down, so the caret
    /// comes back out of a short line where it went in.
    pub goal: Option<f64>,
    /// Columns past the end of the line. Column mode can put a caret in the
    /// empty space after a short line; typing there fills the gap with spaces.
    pub overhang: u32,
}

impl PartialEq for Selection {
    fn eq(&self, other: &Self) -> bool {
        (self.anchor, self.head, self.overhang) == (other.anchor, other.head, other.overhang)
    }
}

impl Eq for Selection {}

impl Selection {
    pub fn new(anchor: usize, head: usize) -> Self {
        Self {
            anchor,
            head,
            ..Self::default()
        }
    }

    pub fn caret(offset: usize) -> Self {
        Self::new(offset, offset)
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }

    /// Moves the head, dragging the anchor along unless `extend` is set.
    pub fn moved_to(&self, head: usize, extend: bool) -> Self {
        Self::new(if extend { self.anchor } else { head }, head)
    }

    /// The same direction over a different range.
    pub fn with_range(&self, range: Range<usize>) -> Self {
        if self.is_reversed() {
            Self::new(range.end, range.start)
        } else {
            Self::new(range.start, range.end)
        }
    }

    /// The lines this selection covers. A selection that ends at the very start
    /// of a line does not count that line, so selecting three whole lines means
    /// three lines.
    pub fn lines(&self, text: &Text) -> Range<usize> {
        let first = text.line_of(self.start());
        let mut last = text.line_of(self.end());
        if last > first && self.end() == text.line_start(last) {
            last -= 1;
        }
        first..last + 1
    }
}

/// Every selection in a view, sorted and disjoint. One is primary: it is the
/// one the status bar describes and the view scrolls to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selections {
    list: SmallVec<[Selection; 1]>,
    primary: usize,
}

impl Default for Selections {
    fn default() -> Self {
        Self::single(Selection::caret(0))
    }
}

impl Selections {
    pub fn single(selection: Selection) -> Self {
        Self {
            list: smallvec![selection],
            primary: 0,
        }
    }

    /// Builds a set from unsorted, possibly overlapping selections. `primary`
    /// indexes into `list` as given.
    pub fn new(list: impl IntoIterator<Item = Selection>, primary: usize) -> Self {
        let mut tagged: Vec<(Selection, bool)> = list
            .into_iter()
            .enumerate()
            .map(|(index, selection)| (selection, index == primary))
            .collect();
        tagged.sort_by_key(|(selection, _)| (selection.start(), selection.end()));

        let mut merged: SmallVec<[Selection; 1]> = SmallVec::new();
        let mut primary = 0;
        for (selection, is_primary) in tagged {
            match merged.last_mut() {
                Some(last) if overlaps(last, &selection) => {
                    // The later one in direction of travel decides which way
                    // the merged selection points.
                    let range = last.start()..last.end().max(selection.end());
                    let keep = if selection.is_empty() {
                        *last
                    } else {
                        selection
                    };
                    let (goal, overhang) = (keep.goal, last.overhang.max(selection.overhang));
                    *last = keep.with_range(range);
                    last.goal = goal;
                    last.overhang = if last.is_empty() { overhang } else { 0 };
                }
                _ => merged.push(selection),
            }
            if is_primary {
                primary = merged.len() - 1;
            }
        }
        if merged.is_empty() {
            merged.push(Selection::caret(0));
        }
        Self {
            list: merged,
            primary,
        }
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Selection> {
        self.list.iter()
    }

    pub fn as_slice(&self) -> &[Selection] {
        &self.list
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// Never true: there is always a caret somewhere.
    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn is_single(&self) -> bool {
        self.list.len() == 1
    }

    pub fn primary(&self) -> Selection {
        self.list[self.primary]
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    pub fn has_ranges(&self) -> bool {
        self.list.iter().any(|selection| !selection.is_empty())
    }

    /// Applies `f` to every selection and tidies up the result.
    pub fn map(&self, mut f: impl FnMut(&Selection) -> Selection) -> Self {
        Self::new(self.list.iter().map(&mut f), self.primary)
    }

    /// Adds a selection and makes it primary.
    pub fn with_added(&self, selection: Selection) -> Self {
        let mut list: Vec<_> = self.list.to_vec();
        list.push(selection);
        let primary = list.len() - 1;
        Self::new(list, primary)
    }

    pub fn without(&self, index: usize) -> Self {
        if self.list.len() <= 1 {
            return self.clone();
        }
        let mut list: Vec<_> = self.list.to_vec();
        list.remove(index);
        let primary = if self.primary > index {
            self.primary - 1
        } else {
            self.primary.min(list.len() - 1)
        };
        Self::new(list, primary)
    }

    /// Follows the text through a change made somewhere else, such as in
    /// another view of the same document.
    pub fn mapped(&self, changes: &ChangeSet) -> Self {
        self.map(|selection| {
            if selection.is_empty() {
                let offset = changes.map(selection.head, Bias::Right);
                Selection::caret(offset)
            } else {
                selection.with_range(changes.map_range(&selection.range()))
            }
        })
    }

    /// Clamps every end to the document and to character boundaries. What is
    /// half selected, be it a character or a `\r\n`, is selected as a whole.
    pub fn clipped(&self, text: &Text) -> Self {
        let is_fine = |offset: usize| text.clip(offset, Bias::Left) == offset;
        let mut ends = self
            .list
            .iter()
            .flat_map(|selection| [selection.anchor, selection.head]);
        if ends.all(is_fine) {
            return self.clone();
        }
        self.map(|selection| {
            let start = text.clip(selection.start(), Bias::Left);
            let end = match selection.is_empty() {
                true => start,
                false => text.clip(selection.end(), Bias::Right),
            };
            Selection {
                goal: selection.goal,
                overhang: selection.overhang,
                ..selection.with_range(start..end)
            }
        })
    }
}

fn overlaps(a: &Selection, b: &Selection) -> bool {
    b.start() < a.end() || (b.start() == a.end() && (a.is_empty() || b.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_selections_merge_and_primary_survives() {
        let set = Selections::new(
            [
                Selection::new(10, 12),
                Selection::new(0, 5),
                Selection::new(7, 3),
            ],
            2,
        );
        assert_eq!(
            set.as_slice(),
            [Selection::new(7, 0), Selection::new(10, 12)]
        );
        assert_eq!(set.primary(), Selection::new(7, 0));
    }

    #[test]
    fn touching_ranges_stay_apart_but_a_caret_on_an_edge_is_absorbed() {
        let set = Selections::new([Selection::new(0, 3), Selection::new(3, 6)], 0);
        assert_eq!(set.len(), 2);
        let set = Selections::new([Selection::new(0, 3), Selection::caret(3)], 1);
        assert_eq!(set.as_slice(), [Selection::new(0, 3)]);
    }

    #[test]
    fn lines_ignore_a_trailing_line_start() {
        let text = Text::from("a\nb\nc\n");
        assert_eq!(Selection::new(0, 4).lines(&text), 0..2);
        assert_eq!(Selection::new(0, 5).lines(&text), 0..3);
        assert_eq!(Selection::caret(4).lines(&text), 2..3);
    }
}
