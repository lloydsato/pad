//! Where else the selected text is.

use std::{
    ops::Range,
    sync::{Arc, Weak},
    time::Duration,
};

use gpui::{AppContext, Context, Task};
use openpad_core::{
    Bias, Selections, Text, filter,
    search::{Finder, Query},
};

use super::{EditorView, element::FrameRow};
use crate::state::AppState;

/// In characters. Anything longer is hardly anywhere else.
const LONGEST: usize = 200;
const MOST_SELECTIONS: usize = 100;
/// How long a selection has to stay before the whole document is searched.
const PAUSE: Duration = Duration::from_millis(100);

pub(super) struct SameText {
    find: String,
    finder: Finder,
    /// Ranges of lines that have it, for the map.
    lines: Arc<[Range<usize>]>,
    /// The revision that the lines are of, or will be once they are found.
    revision: Option<u64>,
    /// The search goes on for as long as this is here.
    search: Option<(Arc<()>, Task<()>)>,
}

impl SameText {
    fn new(find: String) -> Option<Self> {
        let finder = Finder::new(&Query::text(&*find)).ok()?;
        Some(Self {
            find,
            finder,
            lines: Arc::new([]),
            revision: None,
            search: None,
        })
    }

    /// The places within stretches of lines, without what is selected already.
    fn places(
        &self,
        text: &Text,
        stretches: &[(usize, Range<usize>)],
        selections: &Selections,
    ) -> Vec<Range<usize>> {
        // Letters can take up more room in the other case.
        let reach = self.find.len() * 3;
        let mut places = Vec::new();
        for (line, seen) in stretches {
            let whole = text.line_range(*line);
            let from = seen.start.saturating_sub(reach).max(whole.start);
            let from = text.clip(from, Bias::Left);
            let to = text.clip((seen.end + reach).min(whole.end), Bias::Right);
            let content = text.slice(from..to);
            let found = self
                .finder
                .find_all(&content, 0..content.len(), usize::MAX, &|| false)
                .unwrap_or_default();
            places.extend(
                found
                    .matches
                    .into_iter()
                    .map(|place| from + place.start..from + place.end)
                    .filter(|place| {
                        !selections.iter().any(|selection| {
                            selection.start() < place.end && place.start < selection.end()
                        })
                    }),
            );
        }
        places
    }
}

/// What is selected, if all of it is the same and worth looking for.
fn selected(text: &Text, selections: &Selections) -> Option<String> {
    if selections.len() > MOST_SELECTIONS {
        return None;
    }
    let mut find: Option<(String, String)> = None;
    for selection in selections.iter() {
        let range = selection.range();
        if range.is_empty() || range.len() > LONGEST * 4 {
            return None;
        }
        let content = text.slice(range);
        if content.contains(['\n', '\r'])
            || content.trim().is_empty()
            || content.chars().count() > LONGEST
        {
            return None;
        }
        let folded = content.to_lowercase();
        match &find {
            None => find = Some((content.into_owned(), folded)),
            Some((_, first)) if *first == folded => {}
            Some(_) => return None,
        }
    }
    find.map(|(find, _)| find)
}

/// What can be seen of each line.
fn stretches(rows: &[FrameRow]) -> Vec<(usize, Range<usize>)> {
    let mut stretches: Vec<(usize, Range<usize>)> = Vec::new();
    for row in rows.iter().filter(|row| !row.row.filler) {
        // Of a very long row only the parts in view are there.
        let parts = || row.parts.iter().filter(|part| !part.range.is_empty());
        let (Some(first), Some(last)) = (parts().next(), parts().next_back()) else {
            continue;
        };
        let seen = first.range.start..last.range.end;
        match stretches.last_mut() {
            Some((line, stretch)) if *line == row.row.line => stretch.end = seen.end,
            _ => stretches.push((row.row.line, seen)),
        }
    }
    stretches
}

impl EditorView {
    /// The other places that are on screen. Asked for with every frame, so that
    /// it does not matter what has changed the selection or the text.
    pub(super) fn same_text_in(
        &mut self,
        text: &Text,
        rows: &[FrameRow],
        cx: &Context<Self>,
    ) -> Vec<Range<usize>> {
        let is_wanted =
            !self.is_field() && cx.settings().highlight_same_text && !self.is_match_selected();
        let find = is_wanted
            .then(|| selected(text, self.selections()))
            .flatten();
        if self.same_text.as_ref().map(|same| &same.find) != find.as_ref() {
            self.same_text = find.and_then(SameText::new);
        }
        self.same_text.as_ref().map_or_else(Vec::new, |same| {
            same.places(text, &stretches(rows), self.selections())
        })
    }

    /// Whether the selection is a match of the search that goes on. Those have
    /// marks of their own.
    fn is_match_selected(&self) -> bool {
        let current = self.selections().primary().range();
        self.matches
            .binary_search_by_key(&current.start, |range| range.start)
            .is_ok_and(|index| self.matches[index] == current)
    }

    /// All lines that have the selected text, as far as they are known by now.
    /// Asking for them is what starts the search.
    pub(super) fn same_text_lines(&mut self, cx: &mut Context<Self>) -> Arc<[Range<usize>]> {
        let document = &self.buffer.read(cx).document;
        let (revision, text) = (document.revision(), document.text().clone());
        let Some(same) = &mut self.same_text else {
            return Arc::new([]);
        };
        if same.revision != Some(revision) {
            same.revision = Some(revision);
            let finder = same.finder.clone();
            let wanted = Arc::new(());
            let is_wanted = Arc::downgrade(&wanted);
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PAUSE).await;
                let lines = cx
                    .background_spawn(async move { lines(&text, &finder, &is_wanted) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let same = this.same_text.as_mut();
                    if let Some(same) = same.filter(|same| same.revision == Some(revision)) {
                        same.lines = lines;
                        cx.notify();
                    }
                });
            });
            same.search = Some((wanted, task));
        }
        same.lines.clone()
    }
}

fn lines(text: &Text, finder: &Finder, is_wanted: &Weak<()>) -> Arc<[Range<usize>]> {
    let cancelled = || is_wanted.strong_count() == 0;
    match filter::lines(text, finder, filter::Options::default(), &cancelled) {
        Ok(Some(shown)) => shown.lines.into(),
        _ => Arc::new([]),
    }
}

#[cfg(test)]
mod tests {
    use openpad_core::Selection;

    use super::*;

    fn select(ranges: &[Range<usize>]) -> Selections {
        let list = ranges
            .iter()
            .map(|range| Selection::new(range.start, range.end));
        Selections::new(list, 0)
    }

    fn places(text: &str, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
        let text = Text::from(text);
        let selections = select(ranges);
        let Some(same) = selected(&text, &selections).and_then(SameText::new) else {
            return Vec::new();
        };
        let all: Vec<_> = (0..text.line_count())
            .map(|line| (line, text.line_range(line)))
            .collect();
        same.places(&text, &all, &selections)
    }

    #[test]
    fn finds_the_same_text_everywhere_else() {
        // In any case, and as part of other words.
        assert_eq!(
            places("klogg Klogg\nkloggers (klogg)", &[0..5]),
            [6..11, 12..17, 22..27]
        );
        // Not only words.
        assert_eq!(places("a->b->c", &[1..3]), [4..6]);
        assert_eq!(places("1.5 1x5 1.5", &[0..3]), [8..11]);
        assert_eq!(places("Straße STRASSE straße", &[0..7]), [16..23]);
    }

    #[test]
    fn leaves_out_what_is_selected() {
        assert_eq!(places("one one one", &[0..3, 4..7]), [8..11]);
        // Places that the selection reaches into would look torn.
        assert_eq!(places("aaaa aa", &[1..3]), [5..7]);
    }

    #[test]
    fn only_looks_for_what_makes_sense() {
        assert!(places("one two one two", &[0..0]).is_empty());
        assert!(places("one two one two", &[0..3, 4..7]).is_empty());
        assert!(places("a  b  c", &[1..3]).is_empty());
        assert!(places("one\none\none\none", &[0..7]).is_empty());
        let long = "x".repeat(LONGEST + 1);
        let twice = format!("{long} {long}");
        assert!(places(&twice, &[0..long.len()]).is_empty());
        assert_eq!(places(&twice, &[0..LONGEST]), [202..402]);
    }

    #[test]
    fn a_long_line_is_searched_where_it_is_seen() {
        let text = Text::from("word ".repeat(1000).as_str());
        let selections = select(&[0..4]);
        let same = SameText::new("word".into()).unwrap();
        // Starts and ends within a word, which still count.
        let seen = [(0, 502..513)];
        let places = same.places(&text, &seen, &selections);
        assert!(places.contains(&(500..504)) && places.contains(&(510..514)));
        assert!(places.len() < 10);
    }

    #[test]
    fn a_search_that_nobody_waits_for_ends() {
        let text = Text::from("a\n".repeat(10_000).as_str());
        let finder = Finder::new(&Query::text("a")).unwrap();
        let wanted = Arc::new(());
        let is_wanted = Arc::downgrade(&wanted);
        assert_eq!(*lines(&text, &finder, &is_wanted), [0..10_000]);
        drop(wanted);
        assert!(lines(&text, &finder, &is_wanted).is_empty());
    }
}
