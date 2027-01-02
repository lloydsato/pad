//! Showing only the lines that match a search.

use std::ops::Range;

use crate::{search::Finder, text::Text};

/// What to show besides the lines that match.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Lines before and after each match.
    pub context: usize,
    /// Shows the lines that do not match instead.
    pub inverted: bool,
}

/// The outcome: ranges of lines, sorted and apart from each other.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub lines: Vec<Range<usize>>,
    /// How many lines matched, without the ones around them.
    pub matching: usize,
}

/// Finds the lines to show. Returns nothing if it was cancelled.
pub fn lines(
    text: &Text,
    finder: &Finder,
    options: Options,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<Shown>, String> {
    let content = text.to_string();
    let count = text.line_count();
    let mut shown = Shown::default();
    let mut push = |range: Range<usize>| {
        let wide = range.start.saturating_sub(options.context)
            ..range.end.saturating_add(options.context).min(count);
        match shown.lines.last_mut() {
            Some(last) if last.end >= wide.start => last.end = last.end.max(wide.end),
            _ if wide.is_empty() => {}
            _ => shown.lines.push(wide),
        }
    };
    let mut matching = 0;
    // The first line that is not decided yet.
    let mut next = 0;
    let mut rounds = 0_usize;
    while next < count {
        rounds += 1;
        if rounds.is_multiple_of(4096) && cancelled() {
            return Ok(None);
        }
        let Some(hit) = finder.find_at(&content, text.line_start(next))? else {
            break;
        };
        let first = text.line_of(hit.start).max(next);
        // A match that ends with a line break does not reach the line after it.
        let last = text
            .line_of(hit.end.saturating_sub(1).max(hit.start))
            .max(first);
        if options.inverted {
            push(next..first);
        } else {
            push(first..last + 1);
        }
        matching += last + 1 - first;
        next = last + 1;
    }
    if options.inverted {
        push(next..count);
        matching = count - matching;
    }
    shown.matching = matching;
    Ok(Some(shown))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::Query;

    fn shown(text: &str, find: &str, context: usize, inverted: bool) -> (Vec<Range<usize>>, usize) {
        let finder = Finder::new(&Query::regex(find)).unwrap();
        let options = Options { context, inverted };
        let shown = lines(&Text::from(text), &finder, options, &|| false);
        let shown = shown.unwrap().unwrap();
        (shown.lines, shown.matching)
    }

    #[test]
    fn keeps_lines_that_match() {
        let text = "error one\nfine\nfine\nerror two\nerror error\nfine";
        assert_eq!(shown(text, "error", 0, false), (vec![0..1, 3..5], 3));
        assert_eq!(shown(text, "error", 1, false), (vec![0..6], 3));
        assert_eq!(shown(text, "nothing", 3, false), (vec![], 0));
    }

    #[test]
    fn or_the_ones_that_do_not() {
        let text = "error one\nfine\nfine\nerror two\nerror error\nfine";
        assert_eq!(shown(text, "error", 0, true), (vec![1..3, 5..6], 3));
        assert_eq!(shown(text, "fine|error", 0, true), (vec![], 0));
        assert_eq!(shown(text, "nothing", 0, true), (vec![0..6], 6));
    }

    #[test]
    fn matches_over_several_lines_and_empty_lines() {
        assert_eq!(shown("a\nb\nc\nd", r"b\nc", 0, false), (vec![1..3], 2));
        // The line break belongs to the line it ends.
        assert_eq!(shown("a\nb\nc", r"a\n", 0, false), (vec![0..1], 1));
        assert_eq!(shown("a\n\nb\n", "^$", 0, false), (vec![1..2, 3..4], 2));
        assert_eq!(shown("", "^$", 0, false), (vec![0..1], 1));
    }

    #[test]
    fn stops_when_asked_to() {
        let text = Text::from("x\n".repeat(10_000));
        let finder = Finder::new(&Query::text("x")).unwrap();
        let result = lines(&text, &finder, Options::default(), &|| true);
        assert_eq!(result, Ok(None));
    }
}
