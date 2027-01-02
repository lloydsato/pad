//! Comparing texts line by line.

use std::{borrow::Cow, ops::Range};

use similar::{Algorithm, DiffOp};

use crate::{
    change::{ChangeSet, Edit},
    text::Text,
};

/// Lines that differ. Either side can be empty, for pure additions and
/// removals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub base: Range<usize>,
    pub current: Range<usize>,
}

impl Hunk {
    pub fn is_addition(&self) -> bool {
        self.base.is_empty()
    }

    pub fn is_removal(&self) -> bool {
        self.current.is_empty()
    }
}

/// Past this many lines a hunk is left coarse rather than compared again on
/// every keystroke.
const REFINE_LIMIT: usize = 4_000;

/// Finds the lines that differ between two texts.
pub fn hunks(base: &Text, current: &Text) -> Vec<Hunk> {
    let all = |text: &Text| 0..text.line_count();
    hunks_within(base, all(base), current, all(current), usize::MAX)
}

/// Differences that do not count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ignore {
    /// Spaces and tabs, wherever they are.
    pub blanks: bool,
    pub case: bool,
}

/// The same as [`hunks`], leaving out lines that differ only in ways that are
/// to be ignored.
pub fn hunks_ignoring(base: &Text, current: &Text, ignore: Ignore) -> Vec<Hunk> {
    let all = |text: &Text| 0..text.line_count();
    hunks_between(base, all(base), current, all(current), usize::MAX, ignore)
}

/// The same for some of the lines.
fn hunks_between(
    base: &Text,
    base_lines: Range<usize>,
    current: &Text,
    current_lines: Range<usize>,
    limit: usize,
    ignore: Ignore,
) -> Vec<Hunk> {
    let is_large = base_lines.len().max(current_lines.len()) > limit;
    if ignore == Ignore::default() || is_large {
        return hunks_within(base, base_lines, current, current_lines, limit);
    }
    let plain = |text: &Text, lines: &Range<usize>| -> Text {
        let mut result = String::new();
        let lines = text.lines_from(lines.start).take(lines.len());
        for (index, line) in lines.enumerate() {
            if index > 0 {
                result.push('\n');
            }
            let kept = line
                .chars()
                .filter(|c| !ignore.blanks || !c.is_whitespace());
            if ignore.case {
                result.extend(kept.flat_map(char::to_lowercase));
            } else {
                result.extend(kept);
            }
        }
        Text::from(result)
    };
    let (old, new) = (plain(base, &base_lines), plain(current, &current_lines));
    let found = hunks_within(
        &old,
        0..base_lines.len(),
        &new,
        0..current_lines.len(),
        limit,
    );
    let down = |lines: Range<usize>, by: usize| lines.start + by..lines.end + by;
    let found = found.into_iter().map(|hunk| Hunk {
        base: down(hunk.base, base_lines.start),
        current: down(hunk.current, current_lines.start),
    });
    found.collect()
}

/// The edit that makes lines of one text the same as lines of another, as when
/// a difference is carried over. Line endings are those of the text that is
/// changed.
pub fn carry_over(from: &Text, lines: Range<usize>, to: &Text, onto: Range<usize>) -> Edit {
    let ending = to
        .line_endings()
        .dominant()
        .or_else(|| from.line_endings().dominant())
        .unwrap_or_default()
        .as_str();
    let content: Vec<Cow<'_, str>> = from.lines_from(lines.start).take(lines.len()).collect();
    if onto.end < to.line_count() {
        let mut text = content.join(ending);
        if !content.is_empty() {
            text.push_str(ending);
        }
        return Edit::new(to.line_start(onto.start)..to.line_start(onto.end), text);
    }
    // At the end of the text the line break is in front of the lines instead
    // of after them.
    let text = content.join(ending);
    if onto.start == 0 {
        return Edit::new(0..to.len(), text);
    }
    let start = to.line_end(onto.start - 1);
    if content.is_empty() {
        return Edit::new(start..to.len(), text);
    }
    Edit::new(start..to.len(), format!("{ending}{text}"))
}

/// More than `limit` lines are not looked at any closer.
fn hunks_within(
    base: &Text,
    mut base_lines: Range<usize>,
    current: &Text,
    mut current_lines: Range<usize>,
    limit: usize,
) -> Vec<Hunk> {
    // Typing changes one line, and there is nothing to find out about that but
    // whether it is the same again.
    if base_lines.len() == 1 && current_lines.len() == 1 {
        let (old, new) = (base_lines.start, current_lines.start);
        let same_length = base.line_range(old).len() == current.line_range(new).len();
        if same_length && base.line(old) == current.line(new) {
            return Vec::new();
        }
        return vec![Hunk {
            base: base_lines,
            current: current_lines,
        }];
    }

    // Most of a file is usually the same, so walk in from both ends first.
    let same_start = base
        .lines_from(base_lines.start)
        .take(base_lines.len())
        .zip(
            current
                .lines_from(current_lines.start)
                .take(current_lines.len()),
        )
        .take_while(|(a, b)| a == b)
        .count();
    base_lines.start += same_start;
    current_lines.start += same_start;
    while !base_lines.is_empty()
        && !current_lines.is_empty()
        && base.line(base_lines.end - 1) == current.line(current_lines.end - 1)
    {
        base_lines.end -= 1;
        current_lines.end -= 1;
    }
    if base_lines.is_empty() && current_lines.is_empty() {
        return Vec::new();
    }
    let is_large = base_lines.len().max(current_lines.len()) > limit;
    if base_lines.is_empty() || current_lines.is_empty() || is_large {
        return vec![Hunk {
            base: base_lines,
            current: current_lines,
        }];
    }

    let collect = |text: &Text, lines: &Range<usize>| -> Vec<String> {
        text.lines_from(lines.start)
            .take(lines.len())
            .map(Cow::into_owned)
            .collect()
    };
    let old = collect(base, &base_lines);
    let new = collect(current, &current_lines);
    similar::capture_diff_slices(Algorithm::Histogram, &old, &new)
        .into_iter()
        .filter(|op| !matches!(op, DiffOp::Equal { .. }))
        .map(|op| {
            let (old, new) = (op.old_range(), op.new_range());
            Hunk {
                base: base_lines.start + old.start..base_lines.start + old.end,
                current: current_lines.start + new.start..current_lines.start + new.end,
            }
        })
        .collect()
}

/// Which lines differ between two texts, kept up to date while they are edited.
///
/// Lines outside the hunks are known to be the same, so an edit only needs the
/// hunk it falls in compared again.
#[derive(Clone, Debug, Default)]
pub struct Differences {
    hunks: Vec<Hunk>,
    /// For every hunk, whether it was edited since it was compared. Some of its
    /// lines may be the same then.
    rough: Vec<bool>,
}

impl Differences {
    /// Starts from everything that differs.
    pub fn new(hunks: Vec<Hunk>) -> Self {
        let rough = vec![false; hunks.len()];
        Self { hunks, rough }
    }

    pub fn hunks(&self) -> &[Hunk] {
        debug_assert!(!self.rough.contains(&true), "nobody compared the texts");
        &self.hunks
    }

    /// Follows an edit of the base.
    pub fn apply_change_to_base(&mut self, changes: &ChangeSet) {
        let turn = |hunks: &mut Vec<Hunk>| {
            for hunk in hunks {
                std::mem::swap(&mut hunk.base, &mut hunk.current);
            }
        };
        turn(&mut self.hunks);
        self.apply_change(changes);
        turn(&mut self.hunks);
    }

    /// Follows an edit, but leaves it to [`Self::compare`] to find out what
    /// differs in the lines it touched.
    pub fn apply_change(&mut self, changes: &ChangeSet) {
        let Some(first) = changes.spans().first() else {
            return;
        };
        let untouched = |hunk: &Hunk| hunk.current.end < first.old.start;
        let index = self.hunks.partition_point(untouched);
        let old = self.hunks.split_off(index).into_iter();
        let mut old = old.zip(self.rough.split_off(index)).peekable();
        let mut spans = changes.spans().iter().peekable();
        // Outside hunks the base and the old text run side by side, and so do
        // the old and the new text outside spans. These say how far apart.
        let distance = |hunk: &Hunk| hunk.base.end as isize - hunk.current.end as isize;
        let (mut to_base, mut to_new) = (self.hunks.last().map_or(0, distance), 0);
        loop {
            let Some(span) = spans.peek() else {
                for (hunk, rough) in old {
                    self.push(hunk.base, shift(&hunk.current, to_new, to_new), rough);
                }
                break;
            };
            if let Some((hunk, rough)) = old.next_if(|(hunk, _)| hunk.current.end < span.old.start)
            {
                to_base = distance(&hunk);
                self.push(hunk.base, shift(&hunk.current, to_new, to_new), rough);
                continue;
            }

            // Takes in everything that touches this edit.
            let mut edited = span.old.clone();
            let (base_before, new_before) = (to_base, to_new);
            to_new = span.shift_after();
            spans.next();
            loop {
                if let Some((hunk, _)) = old.next_if(|(hunk, _)| hunk.current.start <= edited.end) {
                    edited.start = edited.start.min(hunk.current.start);
                    edited.end = edited.end.max(hunk.current.end);
                    to_base = distance(&hunk);
                } else if let Some(span) = spans.next_if(|span| span.old.start <= edited.end) {
                    edited.end = edited.end.max(span.old.end);
                    to_new = span.shift_after();
                } else {
                    break;
                }
            }
            let base = shift(&edited, base_before, to_base);
            self.push(base, shift(&edited, new_before, to_new), true);
        }
    }

    fn push(&mut self, base: Range<usize>, current: Range<usize>, is_rough: bool) {
        self.hunks.push(Hunk { base, current });
        self.rough.push(is_rough);
    }

    /// Compares what was edited since the last time, in the texts as they are
    /// now. Returns where that was, from the end to the start, and what differs
    /// there.
    pub fn compare(
        &mut self,
        base: &Text,
        current: &Text,
        ignore: Ignore,
    ) -> Vec<(Hunk, Vec<Hunk>)> {
        let mut again = Vec::new();
        for index in (0..self.hunks.len()).rev() {
            if !self.rough[index] {
                continue;
            }
            let place = self.hunks[index].clone();
            let (old, new) = (place.base.clone(), place.current.clone());
            let found = hunks_between(base, old, current, new, REFINE_LIMIT, ignore);
            self.rough
                .splice(index..=index, found.iter().map(|_| false));
            self.hunks.splice(index..=index, found.iter().cloned());
            again.push((place, found));
        }
        again
    }
}

/// Which lines differ from some earlier version, kept up to date while typing.
#[derive(Clone, Debug, Default)]
pub struct DiffTracker {
    base: Text,
    differences: Differences,
}

impl DiffTracker {
    /// Starts from a text that is the same as its base.
    pub fn same(base: Text) -> Self {
        Self {
            base,
            differences: Differences::default(),
        }
    }

    pub fn new(base: Text, current: &Text) -> Self {
        let differences = Differences::new(hunks(&base, current));
        Self { base, differences }
    }

    pub fn base(&self) -> &Text {
        &self.base
    }

    pub fn hunks(&self) -> &[Hunk] {
        self.differences.hunks()
    }

    /// Follows an edit, but leaves it to [`Self::compare`] to find out what
    /// differs in the lines it touched.
    pub fn apply_change(&mut self, changes: &ChangeSet) {
        self.differences.apply_change(changes);
    }

    /// Compares what was edited since the last time. `text` is the document as
    /// it is now.
    pub fn compare(&mut self, text: &Text) {
        self.differences
            .compare(&self.base, text, Ignore::default());
    }

    /// The hunk covering a line, or a removal right above it.
    pub fn hunk_at(&self, line: usize) -> Option<&Hunk> {
        let hunks = self.hunks();
        let index = hunks.partition_point(|hunk| {
            hunk.current.end < line || (hunk.current.end == line && !hunk.is_removal())
        });
        hunks
            .get(index)
            .filter(|hunk| hunk.current.contains(&line) || hunk.current.start == line)
    }
}

fn shift(range: &Range<usize>, start: isize, end: isize) -> Range<usize> {
    range.start.strict_add_signed(start)..range.end.strict_add_signed(end)
}

/// Parts of two lines that differ, by byte range. Compares words, which reads
/// better than comparing letters.
pub fn line_differences(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    fn words(line: &str) -> Vec<&str> {
        let mut words = Vec::new();
        let mut start = 0;
        let mut previous: Option<bool> = None;
        for (index, c) in line.char_indices() {
            let word = c.is_alphanumeric() || c == '_';
            if previous.is_some_and(|previous| previous != word || !word) {
                words.push(&line[start..index]);
                start = index;
            }
            previous = Some(word);
        }
        if start < line.len() {
            words.push(&line[start..]);
        }
        words
    }
    fn push(ranges: &mut Vec<Range<usize>>, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        match ranges.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ => ranges.push(range),
        }
    }

    let (old_words, new_words) = (words(old), words(new));
    let offsets = |words: &[&str]| -> Vec<usize> {
        std::iter::once(0)
            .chain(words.iter().scan(0, |position, word| {
                *position += word.len();
                Some(*position)
            }))
            .collect()
    };
    let (old_at, new_at) = (offsets(&old_words), offsets(&new_words));
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    for op in similar::capture_diff_slices(Algorithm::Myers, &old_words, &new_words) {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (a, b) = (op.old_range(), op.new_range());
        push(&mut removed, old_at[a.start]..old_at[a.end]);
        push(&mut added, new_at[b.start]..new_at[b.end]);
    }
    (removed, added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        change::{Edit, Transaction},
        testing::Rng,
    };

    fn hunk(base: Range<usize>, current: Range<usize>) -> Hunk {
        Hunk { base, current }
    }

    #[test]
    fn differences_that_do_not_count() {
        let old = Text::from("if (a) {\n  One\n}\n");
        let new = Text::from("if (a)  {\n\tone\n}\nmore\n");
        let found = |blanks, case| hunks_ignoring(&old, &new, Ignore { blanks, case });
        assert_eq!(found(false, false).len(), 2);
        assert_eq!(found(true, false), [hunk(1..2, 1..2), hunk(3..3, 3..4)]);
        assert_eq!(found(true, true), [hunk(3..3, 3..4)]);
    }

    #[test]
    fn carrying_over_every_difference_makes_both_the_same() {
        let mut rng = Rng::new(77);
        let words = ["", "a", "b", "c", "d"];
        for _ in 0..3000 {
            let mut text = |ending: &str| {
                let count = rng.below(6);
                let lines: Vec<&str> = (0..=count).map(|_| words[rng.below(5)]).collect();
                Text::from(lines.join(ending))
            };
            let (old, new) = (text("\n"), text("\n"));
            // From the last to the first, so that lines keep their numbers.
            let mut result = old.clone();
            for hunk in hunks(&old, &new).iter().rev() {
                let edit = carry_over(&new, hunk.current.clone(), &result, hunk.base.clone());
                Transaction::new(vec![edit]).apply(&mut result);
            }
            assert_eq!(result, new, "{old:?}");
            // And the other way, one at a time, looking again after each.
            let mut result = new.clone();
            while let Some(hunk) = hunks(&old, &result).first().cloned() {
                let edit = carry_over(&old, hunk.base, &result, hunk.current);
                Transaction::new(vec![edit]).apply(&mut result);
            }
            assert_eq!(result, old, "{new:?}");
        }
        // The line endings of the text that is changed stay as they are.
        let (from, mut to) = (Text::from("x\ny\nz"), Text::from("x\r\nz"));
        let edit = carry_over(&from, 1..2, &to, 1..1);
        Transaction::new(vec![edit]).apply(&mut to);
        assert_eq!(to, "x\r\ny\r\nz");
    }

    #[test]
    fn finds_added_removed_and_changed_lines() {
        let base = Text::from("a\nb\nc\nd\ne");
        let current = Text::from("a\nB\nc\ne\nf");
        assert_eq!(
            hunks(&base, &current),
            [hunk(1..2, 1..2), hunk(3..4, 3..3), hunk(5..5, 4..5)]
        );
        assert_eq!(hunks(&base, &base), []);
    }

    #[test]
    fn typing_the_original_back_clears_the_hunk() {
        let mut text = Text::from("one\ntwo\nthree\n");
        let mut tracker = DiffTracker::same(text.clone());
        let (_, changes) = Transaction::single(4..7, "2").apply(&mut text);
        tracker.apply_change(&changes);
        tracker.compare(&text);
        assert_eq!(tracker.hunks(), [hunk(1..2, 1..2)]);
        assert!(tracker.hunk_at(1).is_some());
        assert!(tracker.hunk_at(2).is_none());
        let (_, changes) = Transaction::single(4..5, "two").apply(&mut text);
        tracker.apply_change(&changes);
        tracker.compare(&text);
        assert_eq!(tracker.hunks(), []);
    }

    /// Hunks must always account for every difference, whatever was edited in
    /// one text or the other.
    #[test]
    fn hunks_stay_true_through_random_edits() {
        let pieces = ["a\n", "b\n", "c", "\n", "", "D \r\n", "\r", "a\nB\nc\n"];
        let mut rng = Rng::new(5);
        for round in 0..600 {
            let text: String = (0..rng.below(30)).map(|_| *rng.pick(&pieces)).collect();
            let text = Text::from(text.as_str());
            let mut texts = [text.clone(), text];
            let mut differences = Differences::default();
            // The change marks only know edits of one text, and ignore nothing.
            let has_both = round % 2 == 0;
            let ignore = Ignore {
                blanks: has_both && rng.below(2) == 0,
                case: has_both && rng.below(2) == 0,
            };
            for step in 0..25 {
                let side = if has_both { rng.below(2) } else { 1 };
                let text = &mut texts[side];
                let mut edits = Vec::new();
                let mut position = 0;
                for _ in 0..1 + rng.below(3) {
                    let start = position + rng.below(text.len() - position + 1);
                    let end = start + rng.below((text.len() - start + 1).min(8));
                    edits.push(Edit::new(start..end, *rng.pick(&pieces)));
                    position = end;
                }
                edits.dedup_by(|b, a| b.range.start <= a.range.end);
                let (_, changes) = Transaction::new(edits).apply(text);
                match side {
                    0 => differences.apply_change_to_base(&changes),
                    _ => differences.apply_change(&changes),
                }
                // Several changes may come before anybody looks.
                if rng.below(3) == 0 {
                    continue;
                }
                let [base, text] = &texts;
                differences.compare(base, text, ignore);

                let mut rebuilt: Vec<String> = Vec::new();
                let mut line = 0;
                for hunk in differences.hunks() {
                    assert!(!(hunk.base.is_empty() && hunk.current.is_empty()));
                    while line < hunk.base.start {
                        rebuilt.push(base.line(line).into_owned());
                        line += 1;
                    }
                    assert_eq!(rebuilt.len(), hunk.current.start, "round {round}:{step}");
                    rebuilt.extend(hunk.current.clone().map(|l| text.line(l).into_owned()));
                    line = hunk.base.end;
                }
                while line < base.line_count() {
                    rebuilt.push(base.line(line).into_owned());
                    line += 1;
                }
                let rebuilt = Text::from(rebuilt.join("\n"));
                let actual = text.lines().map(Cow::into_owned).collect::<Vec<_>>();
                let actual = Text::from(actual.join("\n"));
                assert_eq!(rebuilt.line_count(), actual.line_count());
                let rest = hunks_ignoring(&rebuilt, &actual, ignore);
                assert_eq!(rest, [], "round {round}, step {step}");
            }
        }
    }

    #[test]
    fn large_changes_are_gone_after_undoing_them() {
        let text = |line: &str| Text::from(format!("first\n{}last", line.repeat(20_000)));
        let (base, other) = (text("a\n"), text("b\n"));
        let mut tracker = DiffTracker::same(base.clone());
        let mut current = base.clone();
        let edits = vec![Edit::new(6..base.len() - 4, "b\n".repeat(20_000))];
        let (undo, changes) = Transaction::new(edits).apply(&mut current);
        tracker.apply_change(&changes);
        tracker.compare(&current);
        assert_eq!(current, other);
        // Too large to look into, but not larger than it has to be.
        assert_eq!(tracker.hunks(), [hunk(1..20_001, 1..20_001)]);
        let (_, changes) = undo.apply(&mut current);
        tracker.apply_change(&changes);
        tracker.compare(&current);
        assert_eq!(tracker.hunks(), []);
    }

    #[test]
    fn changed_words_are_found_within_a_line() {
        let (removed, added) = line_differences("font_size = 13", "font_size = 14");
        assert_eq!(removed, vec![12..14]);
        assert_eq!(added, vec![12..14]);
        let (old, new) = ("é = foo(a)", "é = bar(a, b)");
        let (removed, added) = line_differences(old, new);
        assert_eq!(&old[removed[0].clone()], "foo");
        assert_eq!(&new[added[0].clone()], "bar");
        assert_eq!(&new[added[1].clone()], ", b");
    }
}
