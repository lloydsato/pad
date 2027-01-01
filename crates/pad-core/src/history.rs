//! Undo and redo.
//!
//! Typing is undone a word at a time rather than a letter at a time or all at
//! once. Time is passed in, never read, so the same input always gives the
//! same history.

use std::time::Duration;

use crate::{change::Transaction, selection::Selections};

/// What an edit was, for deciding which edits are undone together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// Characters typed one after another.
    Typing,
    /// Backspace or forward delete, pressed repeatedly.
    Deleting,
    /// Anything else is a step of its own.
    Other,
}

/// Identifies a state of the document, for knowing whether it is the one that
/// was saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StateId(u64);

#[derive(Clone, Debug)]
struct Step {
    redo: Transaction,
    undo: Transaction,
}

#[derive(Clone, Debug)]
struct Entry {
    steps: Vec<Step>,
    before: Selections,
    after: Selections,
    kind: EditKind,
    /// The state this entry leads to.
    state: StateId,
    time: Duration,
    /// Whether the last thing typed was a space, so the next word starts a new
    /// entry.
    ends_in_space: bool,
    bytes: usize,
}

/// Typing pauses longer than this start a new entry.
const PAUSE: Duration = Duration::from_millis(1500);

/// Forget the oldest steps when they hold more text than this.
const BYTE_LIMIT: usize = 512 << 20;

#[derive(Clone, Debug, Default)]
pub struct History {
    entries: Vec<Entry>,
    /// How many of them are applied; the rest can be redone.
    applied: usize,
    /// The state before the first entry.
    oldest: StateId,
    next_state: u64,
    saved: Option<StateId>,
    bytes: usize,
    /// Nesting depth and start of a group that is undone as one.
    group: usize,
    group_started: bool,
    /// What was selected before the group, if it is not what was selected at its
    /// first change.
    group_origin: Option<Selections>,
    sealed: bool,
}

impl History {
    /// A history whose starting point counts as saved.
    pub fn new() -> Self {
        Self {
            saved: Some(StateId(0)),
            next_state: 1,
            ..Self::default()
        }
    }

    pub fn state(&self) -> StateId {
        match self.applied {
            0 => self.oldest,
            applied => self.entries[applied - 1].state,
        }
    }

    pub fn is_saved(&self) -> bool {
        self.saved == Some(self.state())
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.state());
        self.sealed = true;
    }

    /// Records that a given state is what is on disk. Saving happens in the
    /// background, and typing goes on while it does.
    pub fn mark_state_saved(&mut self, state: StateId) {
        self.saved = Some(state);
        self.sealed = true;
    }

    /// Nothing in the history is what is on disk any more.
    pub fn mark_unsaved(&mut self) {
        self.saved = None;
    }

    pub fn can_undo(&self) -> bool {
        self.applied > 0
    }

    /// How many steps can be undone.
    pub fn depth(&self) -> usize {
        self.applied
    }

    pub fn can_redo(&self) -> bool {
        self.applied < self.entries.len()
    }

    /// Makes the next edit start a new entry even if it continues the last.
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    /// Everything until the matching [`Self::end_group`] is undone together.
    pub fn begin_group(&mut self) {
        if self.group == 0 {
            self.group_started = false;
        }
        self.group += 1;
    }

    /// The same, and undoing it goes back to these selections.
    pub fn begin_group_from(&mut self, selections: Selections) {
        self.begin_group();
        if self.group == 1 {
            self.group_origin = Some(selections);
        }
    }

    pub fn end_group(&mut self) {
        self.group = self.group.saturating_sub(1);
        if self.group == 0 {
            self.sealed = true;
            self.group_origin = None;
        }
    }

    pub fn record(
        &mut self,
        redo: Transaction,
        undo: Transaction,
        before: Selections,
        after: Selections,
        kind: EditKind,
        time: Duration,
    ) {
        let dropped = self.entries.drain(self.applied..);
        self.bytes -= dropped.map(|entry| entry.bytes).sum::<usize>();

        let bytes = weight(&redo) + weight(&undo);
        let typed = redo.edits().last().map_or("", |edit| edit.text.as_str());
        let starts_word = typed.starts_with(|c: char| !c.is_whitespace());
        let ends_in_space = typed.ends_with(char::is_whitespace);
        let breaks_line = typed.contains(['\n', '\r']);
        let state = StateId(self.next_state);
        self.next_state += 1;

        let in_group = self.group > 0;
        let previous_was_saved = self.is_saved();
        if let Some(last) = self.entries.last_mut() {
            let continues = if in_group {
                self.group_started
            } else {
                !self.sealed
                    && !previous_was_saved
                    && kind == last.kind
                    && kind != EditKind::Other
                    && !breaks_line
                    && time.saturating_sub(last.time) < PAUSE
                    && last.after == before
                    && !(kind == EditKind::Typing && last.ends_in_space && starts_word)
            };
            if continues {
                last.steps.push(Step { redo, undo });
                last.after = after;
                last.state = state;
                last.time = time;
                last.ends_in_space = ends_in_space;
                last.bytes += bytes;
                self.bytes += bytes;
                return;
            }
        }
        self.sealed = false;
        self.group_started = in_group;
        self.bytes += bytes;
        self.entries.push(Entry {
            steps: vec![Step { redo, undo }],
            before: self.group_origin.take().unwrap_or(before),
            after,
            kind,
            state,
            time,
            ends_in_space,
            bytes,
        });
        self.applied = self.entries.len();
        self.trim();
    }

    fn trim(&mut self) {
        let mut drop = 0;
        while self.bytes > BYTE_LIMIT && drop + 1 < self.applied {
            self.bytes -= self.entries[drop].bytes;
            self.oldest = self.entries[drop].state;
            drop += 1;
        }
        self.entries.drain(..drop);
        self.applied -= drop;
    }

    /// The transactions that undo the last entry, in the order to apply them,
    /// and the selections to go back to.
    pub fn undo(&mut self) -> Option<(Vec<Transaction>, Selections)> {
        let entry = &self.entries[self.applied.checked_sub(1)?];
        self.applied -= 1;
        self.sealed = true;
        let steps = entry.steps.iter().rev().map(|step| step.undo.clone());
        Some((steps.collect(), entry.before.clone()))
    }

    pub fn redo(&mut self) -> Option<(Vec<Transaction>, Selections)> {
        let entry = self.entries.get(self.applied)?;
        self.applied += 1;
        self.sealed = true;
        let steps = entry.steps.iter().map(|step| step.redo.clone());
        Some((steps.collect(), entry.after.clone()))
    }
}

fn weight(transaction: &Transaction) -> usize {
    transaction
        .edits()
        .iter()
        .map(|edit| edit.text.len() + 48)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{selection::Selection, text::Text};

    struct Typist {
        text: Text,
        history: History,
        caret: usize,
        now: Duration,
    }

    impl Typist {
        fn new() -> Self {
            Self {
                text: Text::new(),
                history: History::new(),
                caret: 0,
                now: Duration::ZERO,
            }
        }

        fn type_text(&mut self, text: &str) {
            for c in text.chars() {
                self.now += Duration::from_millis(100);
                let redo = Transaction::single(self.caret..self.caret, c);
                let (undo, _) = redo.apply(&mut self.text);
                let before = Selections::single(Selection::caret(self.caret));
                self.caret += c.len_utf8();
                let after = Selections::single(Selection::caret(self.caret));
                self.history
                    .record(redo, undo, before, after, EditKind::Typing, self.now);
            }
        }

        fn undo(&mut self) -> String {
            let (steps, selections) = self.history.undo().unwrap();
            for step in steps {
                step.apply(&mut self.text);
            }
            self.caret = selections.primary().head;
            self.text.to_string()
        }

        fn redo(&mut self) -> String {
            let (steps, selections) = self.history.redo().unwrap();
            for step in steps {
                step.apply(&mut self.text);
            }
            self.caret = selections.primary().head;
            self.text.to_string()
        }
    }

    #[test]
    fn typing_is_undone_a_word_at_a_time() {
        let mut typist = Typist::new();
        typist.type_text("one two\nthree");
        assert_eq!(typist.undo(), "one two\n");
        assert_eq!(typist.undo(), "one two");
        assert_eq!(typist.undo(), "one ");
        assert_eq!(typist.redo(), "one two");
        assert_eq!(typist.undo(), "one ");
        assert_eq!(typist.undo(), "");
        assert!(!typist.history.can_undo());
    }

    #[test]
    fn a_pause_starts_a_new_step() {
        let mut typist = Typist::new();
        typist.type_text("ab");
        typist.now += Duration::from_secs(5);
        typist.type_text("cd");
        assert_eq!(typist.undo(), "ab");
    }

    #[test]
    fn going_back_to_the_saved_state_counts_as_saved() {
        let mut typist = Typist::new();
        typist.type_text("ab");
        assert!(!typist.history.is_saved());
        typist.history.mark_saved();
        assert!(typist.history.is_saved());
        // Typing on without a pause must not blend into the saved step.
        typist.type_text("c");
        assert!(!typist.history.is_saved());
        assert_eq!(typist.undo(), "ab");
        assert!(typist.history.is_saved());
        // Overwriting the redo history loses nothing but the redo history.
        typist.undo();
        typist.type_text("x");
        assert!(!typist.history.is_saved());
        assert!(!typist.history.can_redo());
    }

    #[test]
    fn a_save_that_finishes_late_marks_the_state_it_saved() {
        let mut typist = Typist::new();
        typist.type_text("ab");
        let state = typist.history.state();
        typist.type_text(" cd");
        typist.history.mark_state_saved(state);
        assert!(!typist.history.is_saved());
    }

    #[test]
    fn a_group_is_undone_as_one() {
        let mut typist = Typist::new();
        typist.type_text("a ");
        typist.history.begin_group();
        typist.type_text("b c\nd");
        typist.history.end_group();
        typist.type_text("e");
        assert_eq!(typist.undo(), "a b c\nd");
        assert_eq!(typist.undo(), "a ");
    }
}
