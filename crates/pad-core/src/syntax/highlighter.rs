//! Keeping a document highlighted while it changes.
//!
//! For every line the highlighter remembers the state it starts in. An edit
//! only has to be followed until some later line starts the way it did before.
//! Usually that is the very next line. When it is not, such as after typing
//! `/*` at the top of a large file, the rest is worked out in the background
//! a piece at a time.

use std::{
    collections::VecDeque,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use super::{
    Language, Registry, Style,
    lexer::{LINE_LIMIT, Lexer, LineInfo, StateId, StateTable, Token, bracket_balance},
};
use crate::{
    change::{ChangeSet, LineSpan},
    text::Text,
};

pub struct Highlighter {
    /// No other one has this number, so that it can tell its own jobs.
    number: u64,
    registry: Arc<Registry>,
    language: Arc<Language>,
    table: StateTable,
    lexer: Lexer,
    lines: Vec<LineInfo>,
    /// Lines that still have to be looked at. All others are right, as long as
    /// the line after each of these ranges turns out to start as it did.
    todo: VecDeque<Range<usize>>,
    revision: u64,
    cache: Vec<(usize, StateId, Arc<[Token]>)>,
    scratch: Vec<Token>,
}

impl Highlighter {
    pub fn new(registry: Arc<Registry>, language: Arc<Language>, text: &Text) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            number: NEXT.fetch_add(1, Ordering::Relaxed),
            registry,
            table: StateTable::new(language.clone()),
            language,
            lexer: Lexer::default(),
            lines: vec![LineInfo::default(); text.line_count()],
            todo: [0..text.line_count()].into(),
            revision: 0,
            cache: Vec::new(),
            scratch: Vec::new(),
        }
    }

    pub fn language(&self) -> &Arc<Language> {
        &self.language
    }

    /// Another number for each highlighter. A document gets a new one with each
    /// change of its language.
    pub fn number(&self) -> u64 {
        self.number
    }

    pub fn registry(&self) -> &Arc<Registry> {
        &self.registry
    }

    /// The language at the start of a line, which differs from the document's
    /// inside a code block or a script tag.
    pub fn language_at(&self, line: usize) -> &Arc<Language> {
        match self.lines.get(line) {
            Some(info) => self.table.language(info.state),
            None => &self.language,
        }
    }

    pub(super) fn style_of(&self, state: StateId) -> super::Style {
        self.table.style(state)
    }

    pub fn is_done(&self) -> bool {
        self.todo.is_empty()
    }

    /// The first line that has not been looked at since the last change.
    pub fn frontier(&self) -> usize {
        self.todo
            .front()
            .map_or(self.lines.len(), |range| range.start)
    }

    pub fn info(&self, line: usize) -> LineInfo {
        self.lines.get(line).copied().unwrap_or_default()
    }

    /// Follows an edit. Call [`Self::advance`] afterwards.
    pub fn apply_change(&mut self, changes: &ChangeSet) {
        if changes.is_empty() {
            return;
        }
        self.revision += 1;
        self.cache.clear();
        let spans = changes.spans();
        let moves = spans.iter().any(|span| span.delta() != 0);
        // The first line of a span still starts the way it did. New lines
        // borrow its state until they are looked at, so they are not drawn in
        // plain text for a moment in the middle of a comment.
        let fill = |lines: &[LineInfo], span: &LineSpan| {
            let info = LineInfo {
                state: lines[span.old.start].state,
                ..LineInfo::default()
            };
            std::iter::repeat_n(info, span.new.len())
        };
        match spans {
            _ if !moves => {}
            [span] => {
                let fill = fill(&self.lines, span);
                self.lines.splice(span.old.clone(), fill);
            }
            _ => {
                let length = self.lines.len() as isize;
                let delta = spans.last().map_or(0, LineSpan::shift_after);
                let mut lines = Vec::with_capacity((length + delta) as usize);
                let mut done = 0;
                for span in spans {
                    lines.extend_from_slice(&self.lines[done..span.old.start]);
                    lines.extend(fill(&self.lines, span));
                    done = span.old.end;
                }
                lines.extend_from_slice(&self.lines[done..]);
                self.lines = lines;
            }
        }

        let waiting = self.todo.iter().map(|range| {
            // The last line of an unfinished range may have moved with a span
            // that ends there, or the span may have swallowed the range.
            let start = changes.map_line(range.start);
            start..(changes.map_line(range.end - 1) + 1).max(start + 1)
        });
        let mut todo: Vec<_> = waiting
            .chain(spans.iter().map(|span| span.new.clone()))
            .collect();
        todo.sort_unstable_by_key(|range| range.start);
        self.todo.clear();
        for range in todo {
            match self.todo.back_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => self.todo.push_back(range),
            }
        }
    }

    /// Works forward until `line` is done or about `budget` bytes have been
    /// looked at. Returns whether everything is done.
    pub fn advance(&mut self, text: &Text, line: usize, budget: usize) -> bool {
        debug_assert_eq!(self.lines.len(), text.line_count());
        let mut spent = 0;
        let mut next = self.frontier();
        if next > line || self.is_done() {
            return self.is_done();
        }
        let mut contents = text.heads_from(next, LINE_LIMIT + 4);
        while let Some(range) = self.todo.front()
            && range.start <= line
            && spent < budget
        {
            let current = range.start;
            if current != next {
                contents = text.heads_from(current, LINE_LIMIT + 4);
                next = current;
            }
            let Some((content, rest)) = contents.next() else {
                break;
            };
            next += 1;
            spent += content.len() + 16;
            let after = self.lexer.line(
                &mut self.table,
                &self.registry,
                &content,
                self.lines[current].state,
                &mut self.scratch,
            );
            let (closes, opens) = bracket_balance(&content, &self.scratch, rest);
            self.finish_line(closes, opens, after);
        }
        self.is_done()
    }

    /// Notes what the first line still to do turned out to be.
    fn finish_line(&mut self, closes: u16, opens: u16, after: StateId) {
        let Some(range) = self.todo.front_mut() else {
            return;
        };
        let info = &mut self.lines[range.start];
        info.closes = closes;
        info.opens = opens;
        range.start += 1;
        let next = range.start;
        let waits = range.start < range.end;
        let Some(info) = self.lines.get_mut(next) else {
            self.todo.pop_front();
            return;
        };
        let changed = info.state != after;
        info.state = after;
        if waits {
            return;
        }
        // The edit has been caught up with. If the next line starts as before,
        // so does everything up to the next edit.
        self.todo.pop_front();
        if changed {
            match self.todo.front_mut() {
                Some(range) if range.start <= next => {}
                _ => self.todo.push_front(next..next + 1),
            }
        }
    }

    /// The colours of one line.
    pub fn tokens(&mut self, text: &Text, line: usize) -> Arc<[Token]> {
        let state = self.info(line).state;
        if let Some((_, _, tokens)) = self
            .cache
            .iter()
            .find(|(cached, from, _)| *cached == line && *from == state)
        {
            return tokens.clone();
        }
        self.lexer.line(
            &mut self.table,
            &self.registry,
            &text.line_head(line, LINE_LIMIT + 4),
            state,
            &mut self.scratch,
        );
        let tokens: Arc<[Token]> = self.scratch.as_slice().into();
        if self.cache.len() >= 512 {
            self.cache.drain(..256);
        }
        self.cache.push((line, state, tokens.clone()));
        tokens
    }

    /// How something typed at `offset` would be coloured. Right after a closing
    /// quote that is not as a string, although the string ends there.
    pub fn style_when_typed(&mut self, text: &Text, offset: usize) -> Style {
        let line = text.line_of(offset);
        let start = text.line_start(line);
        let state = self.info(line).state;
        if offset - start > LINE_LIMIT {
            return self.table.style(state);
        }
        let mut before = text.slice(start..offset).into_owned();
        let at = before.len() as u32;
        before.push('x');
        self.lexer.line(
            &mut self.table,
            &self.registry,
            &before,
            state,
            &mut self.scratch,
        );
        self.scratch
            .iter()
            .find(|token| token.start <= at && at < token.end)
            .map_or_else(|| self.table.style(state), |token| token.style)
    }

    /// Takes a piece of the remaining work to do elsewhere.
    pub fn job(&self, text: &Text, budget: usize) -> Option<LexJob> {
        let first = self.todo.front()?.start;
        Some(LexJob {
            registry: self.registry.clone(),
            table: self.table.clone(),
            text: text.clone(),
            first,
            state: self.lines[first].state,
            highlighter: self.number,
            revision: self.revision,
            budget,
        })
    }

    /// Adds the outcome of a job. Ignored if the document changed meanwhile, or
    /// got another language: the next job starts from where things stand now.
    pub fn accept(&mut self, result: LexResult) -> bool {
        let is_own = result.highlighter == self.number && result.revision == self.revision;
        if !is_own || self.is_done() || result.first != self.frontier() {
            return false;
        }
        let renamed = self.table.absorb(&result.table);
        let rename = |state: StateId| renamed[state.index()];
        let first = self.frontier();
        for (offset, line) in result.lines.iter().enumerate() {
            if self.is_done() || self.frontier() != first + offset {
                // Caught up with earlier work.
                break;
            }
            let after = result
                .lines
                .get(offset + 1)
                .map_or(result.after, |next| next.state);
            self.finish_line(line.closes, line.opens, rename(after));
        }
        true
    }
}

/// A piece of highlighting to do on another thread. It has its own snapshot of
/// everything, so nothing is shared and nothing can change under it.
pub struct LexJob {
    registry: Arc<Registry>,
    table: StateTable,
    text: Text,
    first: usize,
    state: StateId,
    highlighter: u64,
    revision: u64,
    budget: usize,
}

pub struct LexResult {
    table: StateTable,
    first: usize,
    lines: Vec<LineInfo>,
    after: StateId,
    highlighter: u64,
    revision: u64,
}

impl LexJob {
    pub fn run(mut self) -> LexResult {
        let mut lexer = Lexer::default();
        let mut tokens = Vec::new();
        let mut lines = Vec::new();
        let mut state = self.state;
        let mut spent = 0;
        for (content, rest) in self.text.heads_from(self.first, LINE_LIMIT + 4) {
            let after = lexer.line(
                &mut self.table,
                &self.registry,
                &content,
                state,
                &mut tokens,
            );
            let (closes, opens) = bracket_balance(&content, &tokens, rest);
            lines.push(LineInfo {
                state,
                closes,
                opens,
            });
            state = after;
            spent += content.len() + 16;
            if spent >= self.budget {
                break;
            }
        }
        LexResult {
            table: self.table,
            first: self.first,
            lines,
            after: state,
            highlighter: self.highlighter,
            revision: self.revision,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        change::{Edit, Transaction},
        testing::Rng,
    };

    fn highlighter(language: &str, text: &Text) -> Highlighter {
        let registry = Registry::builtin();
        let language = registry.by_name(language).unwrap();
        Highlighter::new(registry, language, text)
    }

    fn finish(highlighter: &mut Highlighter, text: &Text) {
        highlighter.advance(text, usize::MAX, usize::MAX);
        assert!(highlighter.is_done());
    }

    fn summary(highlighter: &mut Highlighter, text: &Text) -> Vec<(u16, u16, Vec<Token>)> {
        (0..text.line_count())
            .map(|line| {
                let info = highlighter.info(line);
                (
                    info.closes,
                    info.opens,
                    highlighter.tokens(text, line).to_vec(),
                )
            })
            .collect()
    }

    #[test]
    fn an_edit_that_changes_nothing_later_stops_at_once() {
        let source = "let a = 1;\n".repeat(1000);
        let mut text = Text::from(source);
        let mut highlighter = highlighter("rust", &text);
        finish(&mut highlighter, &text);
        let (_, changes) = Transaction::single(4..5, "b").apply(&mut text);
        highlighter.apply_change(&changes);
        assert!(!highlighter.is_done());
        // Two lines' worth of budget is plenty.
        assert!(highlighter.advance(&text, usize::MAX, 40));
    }

    #[test]
    fn incremental_highlighting_matches_starting_over() {
        let pieces = [
            "/*", "*/", "\"", "\n", "//", "fn f() {", "}", "r#\"", "\"#", "x", " ", "'a'", "é",
            "(", "]", "\\", "\r\n",
        ];
        let mut rng = Rng::new(11);
        for round in 0..60 {
            let mut source = String::new();
            for _ in 0..rng.below(120) {
                source.push_str(rng.pick(&pieces));
            }
            let mut text = Text::from(source.as_str());
            let mut incremental = highlighter("rust", &text);
            for step in 0..40 {
                // Sometimes the next edit arrives before the last was done.
                if rng.below(3) > 0 {
                    let budget = 1 + rng.below(200);
                    incremental.advance(&text, usize::MAX, budget);
                }
                if rng.below(4) == 0
                    && let Some(job) = incremental.job(&text, 1 + rng.below(300))
                {
                    let result = job.run();
                    assert!(incremental.accept(result));
                }
                let mut edits = Vec::new();
                let mut position = 0;
                for _ in 0..1 + rng.below(3) {
                    let start = position + rng.below(text.len() - position + 1);
                    let end = start + rng.below((text.len() - start + 1).min(12));
                    let start = text.clip(start, crate::Bias::Left).max(position);
                    let end = text.clip(end, crate::Bias::Right).max(start);
                    edits.push(Edit::new(start..end, *rng.pick(&pieces)));
                    position = end;
                    if position >= text.len() {
                        break;
                    }
                }
                edits.dedup_by(|b, a| b.range.start < a.range.end);
                let (_, changes) = Transaction::new(edits).apply(&mut text);
                incremental.apply_change(&changes);

                if rng.below(3) == 0 {
                    finish(&mut incremental, &text);
                    let mut fresh = highlighter("rust", &text);
                    finish(&mut fresh, &text);
                    assert_eq!(
                        summary(&mut incremental, &text),
                        summary(&mut fresh, &text),
                        "round {round}, step {step}: {text:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn work_done_in_the_background_lands_in_the_right_place() {
        let source = "# Title\n\n```rust\nfn main() { /* a\nb */ }\n```\n\ntext\n".repeat(300);
        let text = Text::from(source);
        let mut foreground = highlighter("markdown", &text);
        finish(&mut foreground, &text);

        let mut background = highlighter("markdown", &text);
        let mut jobs = 0;
        while let Some(job) = background.job(&text, 1000) {
            // Drawing goes on while the job runs, and finds states of its own.
            background.tokens(&text, jobs % text.line_count());
            assert!(background.accept(job.run()));
            jobs += 1;
        }
        assert!(jobs > 10);
        assert_eq!(
            summary(&mut background, &text),
            summary(&mut foreground, &text)
        );
    }

    #[test]
    fn results_for_another_language_are_refused() {
        let text = Text::from("/* one\ntwo */\nfn main() {}\n".repeat(50));
        for before in ["markdown", "rust"] {
            let before = highlighter(before, &text);
            let job = before.job(&text, usize::MAX).unwrap();
            let mut after = highlighter("rust", &text);
            assert!(!after.accept(job.run()));
            assert_eq!(after.frontier(), 0);
        }
    }

    #[test]
    fn results_for_an_older_text_are_refused() {
        let mut text = Text::from("a\nb\n".repeat(100));
        let mut highlighter = highlighter("rust", &text);
        let job = highlighter.job(&text, 100).unwrap();
        let (_, changes) = Transaction::single(0..0, "/*").apply(&mut text);
        highlighter.apply_change(&changes);
        assert!(!highlighter.accept(job.run()));
        assert_eq!(highlighter.frontier(), 0);
    }
}
