//! Highlighter pens: text marked in one of a few colours, which stays marked
//! while the text around it changes.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::change::ChangeSet;

/// How many pens there are.
pub const PENS: u8 = 5;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub range: Range<usize>,
    /// Which pen, from 0 to [`PENS`].
    pub pen: u8,
}

/// Marks in order of position. Later marks are drawn over earlier ones, so
/// marking something again recolours it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Marks {
    list: Vec<Mark>,
}

impl Marks {
    pub fn new(mut list: Vec<Mark>) -> Self {
        list.retain(|mark| !mark.range.is_empty() && mark.pen < PENS);
        list.sort_by_key(|mark| (mark.range.start, mark.range.end));
        Self { list }
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Mark> {
        self.list.iter()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Marks text, taking whatever was marked there before off first.
    pub fn add(&mut self, ranges: impl IntoIterator<Item = Range<usize>>, pen: u8) {
        let mut ranges: Vec<_> = ranges.into_iter().filter(|r| !r.is_empty()).collect();
        ranges.sort_by_key(|range| (range.start, range.end));
        if ranges.is_empty() {
            return;
        }
        self.erase(&ranges, None);
        self.list
            .extend(ranges.into_iter().map(|range| Mark { range, pen }));
        self.list
            .sort_by_key(|mark| (mark.range.start, mark.range.end));
    }

    /// Cuts `ranges`, which are sorted, out of the marks. Returns whether any
    /// were there.
    pub fn erase(&mut self, ranges: &[Range<usize>], pen: Option<u8>) -> bool {
        let mut any = false;
        let mut kept = Vec::with_capacity(self.list.len());
        for mark in self.list.drain(..) {
            if pen.is_some_and(|pen| pen != mark.pen) {
                kept.push(mark);
                continue;
            }
            let first = ranges.partition_point(|range| range.end <= mark.range.start);
            let mut start = mark.range.start;
            for range in &ranges[first..] {
                if range.start >= mark.range.end {
                    break;
                }
                any = true;
                if range.start > start {
                    kept.push(Mark {
                        range: start..range.start,
                        pen: mark.pen,
                    });
                }
                start = start.max(range.end);
            }
            if start < mark.range.end {
                kept.push(Mark {
                    range: start..mark.range.end,
                    pen: mark.pen,
                });
            }
        }
        kept.sort_by_key(|mark| (mark.range.start, mark.range.end));
        self.list = kept;
        any
    }

    /// Takes off every mark of one pen, or of all of them.
    pub fn clear(&mut self, pen: Option<u8>) {
        match pen {
            Some(pen) => self.list.retain(|mark| mark.pen != pen),
            None => self.list.clear(),
        }
    }

    /// Whether all of `range` is marked with one pen.
    pub fn covers(&self, range: &Range<usize>, pen: u8) -> bool {
        let marks = self.in_range(range.clone()).filter(|mark| mark.pen == pen);
        let covered = marks.map(|mark| {
            let (start, end) = (mark.range.start, mark.range.end);
            end.min(range.end) - start.max(range.start)
        });
        !range.is_empty() && covered.sum::<usize>() == range.len()
    }

    /// Marks touching `range`.
    pub fn in_range(&self, range: Range<usize>) -> impl Iterator<Item = &Mark> {
        // Marks do not overlap each other, so both ends are sorted.
        let first = self
            .list
            .partition_point(|mark| mark.range.end <= range.start);
        self.list[first..]
            .iter()
            .take_while(move |mark| mark.range.start < range.end)
    }

    pub fn next(&self, offset: usize, pen: Option<u8>) -> Option<&Mark> {
        let wanted = |mark: &&Mark| pen.is_none_or(|pen| pen == mark.pen);
        self.list
            .iter()
            .filter(wanted)
            .find(|mark| mark.range.start > offset)
            .or_else(|| self.list.iter().find(wanted))
    }

    pub fn previous(&self, offset: usize, pen: Option<u8>) -> Option<&Mark> {
        let wanted = |mark: &&Mark| pen.is_none_or(|pen| pen == mark.pen);
        self.list
            .iter()
            .rev()
            .filter(wanted)
            .find(|mark| mark.range.start < offset)
            .or_else(|| self.list.iter().rev().find(wanted))
    }

    pub fn apply_change(&mut self, changes: &ChangeSet) {
        for mark in &mut self.list {
            mark.range = changes.map_range(&mark.range);
        }
        self.list.retain(|mark| !mark.range.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{change::Transaction, text::Text};

    fn ranges(marks: &Marks) -> Vec<(Range<usize>, u8)> {
        marks.iter().map(|m| (m.range.clone(), m.pen)).collect()
    }

    #[test]
    fn marking_over_a_mark_recolours_only_that_part() {
        let mut marks = Marks::default();
        marks.add([0..10], 0);
        marks.add([3..5], 2);
        assert_eq!(ranges(&marks), [(0..3, 0), (3..5, 2), (5..10, 0)]);
        assert!(marks.erase(&[4..7], None));
        assert_eq!(ranges(&marks), [(0..3, 0), (3..4, 2), (7..10, 0)]);
        marks.clear(Some(0));
        assert_eq!(ranges(&marks), [(3..4, 2)]);
    }

    #[test]
    fn marks_follow_their_text() {
        let mut text = Text::from("one two three");
        let mut marks = Marks::new(vec![Mark {
            range: 4..7,
            pen: 1,
        }]);
        let (_, changes) = Transaction::single(0..0, ">> ").apply(&mut text);
        marks.apply_change(&changes);
        assert_eq!(
            &text.slice(marks.iter().next().unwrap().range.clone()),
            "two"
        );
        // Typing at either edge does not stretch a mark.
        let (_, changes) = Transaction::single(10..10, "x").apply(&mut text);
        marks.apply_change(&changes);
        assert_eq!(
            &text.slice(marks.iter().next().unwrap().range.clone()),
            "two"
        );
        // Deleting the text takes the mark with it.
        let (_, changes) = Transaction::single(5..12, "").apply(&mut text);
        marks.apply_change(&changes);
        assert!(marks.is_empty());
    }

    #[test]
    fn stepping_through_marks_wraps_around() {
        let mut marks = Marks::default();
        marks.add([2..3, 8..9], 0);
        marks.add([5..6], 1);
        assert_eq!(marks.next(2, None).unwrap().range, 5..6);
        assert_eq!(marks.next(2, Some(0)).unwrap().range, 8..9);
        assert_eq!(marks.next(8, None).unwrap().range, 2..3);
        assert_eq!(marks.previous(2, None).unwrap().range, 8..9);
    }
}
