//! Keeping a document highlighted while it changes.
//!
//! For every line the highlighter remembers the state it starts in. An edit
//! only has to be followed until some later line starts the way it did before.
//! Usually that is the very next line. When it is not, such as after typing
//! `/*` at the top of a large file, the rest is worked out in the background
//! a piece at a time.

use std::sync::Arc;

use super::{
    Language, Registry,
    lexer::{Lexer, LineInfo, StateId, StateTable, Token, bracket_balance},
};
use crate::{change::ChangeSet, text::Text};

pub struct Highlighter {
    registry: Arc<Registry>,
    language: Arc<Language>,
    table: StateTable,
    lexer: Lexer,
    lines: Vec<LineInfo>,
    /// Lines before this one are done, and this one's state is right.
    frontier: usize,
    /// Lines up to and including this one were edited since they were done.
    dirty_end: usize,
    /// Lines before this one were done before the last edits. They still are if
    /// the state after `dirty_end` turns out not to have changed.
    done_before: usize,
    revision: u64,
    cache: Vec<(usize, StateId, Arc<[Token]>)>,
    scratch: Vec<Token>,
}

impl Highlighter {
    pub fn new(registry: Arc<Registry>, language: Arc<Language>, text: &Text) -> Self {
        Self {
            registry,
            table: StateTable::new(language.clone()),
            language,
            lexer: Lexer::default(),
            lines: vec![LineInfo::default(); text.line_count()],
            frontier: 0,
            dirty_end: 0,
            done_before: 0,
            revision: 0,
            cache: Vec::new(),
            scratch: Vec::new(),
        }
    }

    pub fn language(&self) -> &Arc<Language> {
        &self.language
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
        self.frontier >= self.lines.len()
    }

    /// The first line that has not been looked at since the last change.
    pub fn frontier(&self) -> usize {
        self.frontier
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
        let lines = changes.lines();
        let (first, old_last, new_last) = (lines.first, lines.old_last, lines.new_last);
        // The first changed line still starts the way it did. New lines borrow
        // its state until they are looked at, so they are not drawn in plain
        // text for a moment in the middle of a comment.
        let state = self.info(first).state;
        self.lines.splice(
            first + 1..old_last + 1,
            std::iter::repeat_n(
                LineInfo {
                    state,
                    ..LineInfo::default()
                },
                new_last - first,
            ),
        );

        let shift = |line: usize| line.strict_add_signed(lines.delta());
        let pending = self.done_before > self.frontier;
        let done_before = self.done_before.max(self.frontier);
        if first >= done_before {
            return;
        }
        self.done_before = if done_before > old_last {
            shift(done_before)
        } else {
            first
        };
        self.dirty_end = match pending {
            true if self.dirty_end > old_last => shift(self.dirty_end),
            _ => new_last,
        };
        self.frontier = self.frontier.min(first);
    }

    /// Works forward until `line` is done or about `budget` bytes have been
    /// looked at. Returns whether everything is done.
    pub fn advance(&mut self, text: &Text, line: usize, budget: usize) -> bool {
        debug_assert_eq!(self.lines.len(), text.line_count());
        let mut spent = 0;
        let end = line.saturating_add(1).min(self.lines.len());
        if self.frontier >= end {
            return self.is_done();
        }
        let mut contents = text.lines_from(self.frontier);
        let mut next = self.frontier;
        while self.frontier < end && spent < budget {
            if self.frontier != next {
                // It caught up with work done earlier and skipped ahead.
                contents = text.lines_from(self.frontier);
                next = self.frontier;
            }
            let content = contents.next().unwrap_or_default();
            next += 1;
            spent += content.len() + 16;
            let state = self.lines[self.frontier].state;
            let after = self.lexer.line(
                &mut self.table,
                &self.registry,
                &content,
                state,
                &mut self.scratch,
            );
            let (closes, opens) = bracket_balance(&content, &self.scratch);
            self.finish_line(closes, opens, after);
        }
        self.is_done()
    }

    fn finish_line(&mut self, closes: u16, opens: u16, after: StateId) {
        let info = &mut self.lines[self.frontier];
        info.closes = closes;
        info.opens = opens;
        self.frontier += 1;
        let Some(next) = self.lines.get_mut(self.frontier) else {
            return;
        };
        let same = next.state == after;
        next.state = after;
        if same && self.frontier > self.dirty_end && self.frontier < self.done_before {
            self.frontier = self.done_before;
        }
        if self.frontier >= self.done_before {
            self.done_before = 0;
            self.dirty_end = 0;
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
            &text.line(line),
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

    /// Takes a piece of the remaining work to do elsewhere.
    pub fn job(&self, text: &Text, budget: usize) -> Option<LexJob> {
        (!self.is_done()).then(|| LexJob {
            registry: self.registry.clone(),
            table: self.table.clone(),
            text: text.clone(),
            first: self.frontier,
            state: self.lines[self.frontier].state,
            revision: self.revision,
            budget,
        })
    }

    /// Adds the outcome of a job. Ignored if the document changed meanwhile:
    /// the next job starts from where things stand now.
    pub fn accept(&mut self, result: LexResult) -> bool {
        if result.revision != self.revision || result.first != self.frontier {
            return false;
        }
        let renamed = self.table.absorb(&result.table);
        let rename = |state: StateId| renamed[state.index()];
        let first = self.frontier;
        for (offset, line) in result.lines.iter().enumerate() {
            if self.frontier != first + offset || self.is_done() {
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
    revision: u64,
    budget: usize,
}

pub struct LexResult {
    table: StateTable,
    first: usize,
    lines: Vec<LineInfo>,
    after: StateId,
    revision: u64,
}

impl LexJob {
    pub fn run(mut self) -> LexResult {
        let mut lexer = Lexer::default();
        let mut tokens = Vec::new();
        let mut lines = Vec::new();
        let mut state = self.state;
        let mut spent = 0;
        for content in self.text.lines_from(self.first) {
            let after = lexer.line(
                &mut self.table,
                &self.registry,
                &content,
                state,
                &mut tokens,
            );
            let (closes, opens) = bracket_balance(&content, &tokens);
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
