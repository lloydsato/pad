//! A document: its text and everything that has to follow the text around.

use std::{borrow::Cow, collections::VecDeque, ops::Range, sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{
    change::{ChangeSet, Edit, Transaction},
    diff::{self, DiffTracker},
    encoding::Encoding,
    history::{EditKind, History, StateId},
    line_ending::{LineEnding, LineEndingCounts},
    marks::Marks,
    selection::Selections,
    syntax::{Highlighter, Language, Registry},
    text::{Bias, Text},
};

/// What one level of indentation is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Indent {
    /// Columns per level, and between tab stops.
    pub width: usize,
    pub tabs: bool,
}

impl Default for Indent {
    fn default() -> Self {
        Self {
            width: 4,
            tabs: false,
        }
    }
}

impl Indent {
    /// One level, as text.
    pub fn unit(&self) -> Cow<'static, str> {
        if self.tabs {
            "\t".into()
        } else {
            " ".repeat(self.width).into()
        }
    }

    /// Blank space that reaches a column from the start of a line.
    pub fn to_column(&self, column: usize) -> String {
        if self.tabs {
            let mut text = "\t".repeat(column / self.width);
            text.push_str(&" ".repeat(column % self.width));
            text
        } else {
            " ".repeat(column)
        }
    }

    /// Works out what a document uses, by looking at how much further in lines
    /// are than the line before them.
    pub fn detect(text: &Text) -> Option<Self> {
        let (mut tabs, mut spaces) = (0usize, 0usize);
        let mut steps = [0usize; 9];
        let mut previous = 0;
        for line in text.lines().take(4_000) {
            let content = line.trim_start_matches([' ', '\t']);
            if content.is_empty() {
                continue;
            }
            let blank = &line[..line.len() - content.len()];
            if blank.starts_with('\t') {
                tabs += 1;
                continue;
            }
            // The ` * ` of a block comment says nothing.
            if content.starts_with('*') {
                continue;
            }
            let width = blank.len();
            if width > 0 {
                spaces += 1;
            }
            let step = width.abs_diff(previous);
            // Nobody indents by five or six on purpose.
            if matches!(step, 2 | 3 | 4 | 8) {
                steps[step] += 1;
            }
            previous = width;
        }
        if tabs == 0 && spaces == 0 {
            return None;
        }
        if tabs > spaces {
            return Some(Self {
                width: 4,
                tabs: true,
            });
        }
        let width = (2..=8)
            .filter(|&width| steps[width] > 0)
            .max_by_key(|&width| (steps[width], std::cmp::Reverse(width)))?;
        Some(Self { width, tabs: false })
    }
}

/// What a line's bar in the gutter says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineStatus {
    /// Changed since the file was last saved.
    Unsaved,
    /// Changed since the file was opened, and saved.
    Saved,
}

/// An applied change and the text it led to.
#[derive(Clone, Debug)]
pub struct Applied {
    pub changes: Arc<ChangeSet>,
    pub text: Text,
}

/// Views that fall further behind than this start over.
const KEPT_CHANGES: usize = 512;

pub struct Document {
    text: Text,
    revision: u64,
    recent: VecDeque<Applied>,
    history: History,
    highlighter: Highlighter,
    marks: Marks,
    /// Offsets of line starts.
    bookmarks: Vec<usize>,
    unsaved: DiffTracker,
    session: DiffTracker,
    /// Nesting depth of changes that belong together.
    batch: usize,
    indent: Indent,
    line_ending: LineEnding,
    /// How many of each there are in the text.
    line_endings: LineEndingCounts,
    encoding: Encoding,
    /// Whether the encoding or line endings were changed since the last save.
    format_changed: bool,
    pub read_only: bool,
}

impl Document {
    pub fn new(text: Text, registry: Arc<Registry>, language: Arc<Language>) -> Self {
        let indent = Indent::detect(&text).unwrap_or_else(|| {
            let default = Indent::default();
            Indent {
                width: language.tab_size.unwrap_or(default.width),
                tabs: language.insert_tabs.unwrap_or(default.tabs),
            }
        });
        let line_endings = text.line_endings();
        Self {
            highlighter: Highlighter::new(registry, language, &text),
            unsaved: DiffTracker::same(text.clone()),
            session: DiffTracker::same(text.clone()),
            batch: 0,
            text,
            revision: 0,
            recent: VecDeque::new(),
            history: History::new(),
            marks: Marks::default(),
            bookmarks: Vec::new(),
            indent,
            line_ending: line_endings.dominant().unwrap_or_default(),
            line_endings,
            encoding: Encoding::Utf8,
            format_changed: false,
            read_only: false,
        }
    }

    /// Plain text, for notes and tests.
    pub fn plain(text: impl Into<Text>) -> Self {
        Self::new(text.into(), Registry::builtin(), Language::plain())
    }

    pub fn text(&self) -> &Text {
        &self.text
    }

    /// Goes up by one with every change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// What happened since a revision, or `None` if that is too long ago.
    pub fn changes_since(&self, revision: u64) -> Option<impl Iterator<Item = &Applied>> {
        let behind = self.revision.checked_sub(revision)? as usize;
        let skip = self.recent.len().checked_sub(behind)?;
        Some(self.recent.iter().skip(skip))
    }

    // ----- editing -------------------------------------------------------------

    /// Applies an edit and remembers how to undo it. `after` says what is
    /// selected once it is done, which redoing it goes back to.
    pub fn edit(
        &mut self,
        transaction: Transaction,
        before: Selections,
        kind: EditKind,
        now: Duration,
        after: impl FnOnce(&Text, &ChangeSet) -> Selections,
    ) -> Selections {
        if transaction.is_empty() {
            return after(&self.text, &ChangeSet::default());
        }
        let undo = self.apply(&transaction);
        let changes = self.last_changes();
        let after = after(&self.text, &changes);
        self.history
            .record(transaction, undo, before, after.clone(), kind, now);
        after
    }

    fn last_changes(&self) -> Arc<ChangeSet> {
        self.recent
            .back()
            .expect("something was just applied")
            .changes
            .clone()
    }

    fn apply(&mut self, transaction: &Transaction) -> Transaction {
        let before = self.text.clone();
        let (undo, changes) = transaction.apply(&mut self.text);
        self.revision += 1;
        let mut edits = changes.changes().iter().peekable();
        while let Some(change) = edits.next() {
            let (mut old, mut new) = (change.old.clone(), change.new.clone());
            // Two edits can share a line ending.
            while let Some(next) = edits.next_if(|next| next.old.start < old.end + 2) {
                (old.end, new.end) = (next.old.end, next.new.end);
            }
            let gone = endings_around(&before, &old);
            let new = endings_around(&self.text, &new);
            self.line_endings = self.line_endings.without(gone).with(new);
        }
        self.highlighter.apply_change(&changes);
        self.marks.apply_change(&changes);
        self.unsaved.apply_change(&changes);
        self.session.apply_change(&changes);
        if self.batch == 0 {
            self.compare();
        }
        if !self.bookmarks.is_empty() {
            for offset in &mut self.bookmarks {
                let moved = changes.map(*offset, Bias::Right);
                *offset = self.text.line_start(self.text.line_of(moved));
            }
            self.bookmarks.dedup();
        }
        self.recent.push_back(Applied {
            changes: Arc::new(changes),
            text: self.text.clone(),
        });
        if self.recent.len() > KEPT_CHANGES {
            self.recent.pop_front();
        }
        undo
    }

    /// Many changes follow, and which lines differ from earlier versions does
    /// not matter until the matching [`Self::end_batch`].
    pub fn begin_batch(&mut self) {
        self.batch += 1;
    }

    pub fn end_batch(&mut self) {
        self.batch -= 1;
        if self.batch == 0 {
            self.compare();
        }
    }

    /// Finds out which lines differ from earlier versions in the middle of a
    /// batch.
    pub fn compare(&mut self) {
        self.unsaved.compare(&self.text);
        self.session.compare(&self.text);
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Undoes one step and returns the selections from before it.
    pub fn undo(&mut self) -> Option<Selections> {
        let (steps, selections) = self.history.undo()?;
        self.apply_all(&steps);
        Some(selections)
    }

    pub fn redo(&mut self) -> Option<Selections> {
        let (steps, selections) = self.history.redo()?;
        self.apply_all(&steps);
        Some(selections)
    }

    fn apply_all(&mut self, steps: &[Transaction]) {
        self.begin_batch();
        for step in steps {
            self.apply(step);
        }
        self.end_batch();
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn history_mut(&mut self) -> &mut History {
        &mut self.history
    }

    // ----- saving ----------------------------------------------------------------

    /// Whether there is anything to save.
    pub fn is_modified(&self) -> bool {
        self.format_changed || !self.history.is_saved()
    }

    /// What is about to be saved. Hand it back to [`Self::saved`] when the file
    /// has been written; typing may have gone on in the meantime.
    pub fn save_point(&self) -> SavePoint {
        SavePoint {
            state: self.history.state(),
            text: self.text.clone(),
            encoding: self.encoding,
            line_ending: self.line_ending,
        }
    }

    pub fn saved(&mut self, point: SavePoint) {
        self.history.mark_state_saved(point.state);
        self.unsaved = DiffTracker::new(point.text, &self.text);
        self.format_changed =
            self.encoding != point.encoding || self.line_ending != point.line_ending;
    }

    /// Marks the document as different from what is on disk, such as after the
    /// file was deleted or when unsaved text is brought back from last time.
    pub fn mark_unsaved(&mut self, on_disk: Option<Text>) {
        self.history.mark_unsaved();
        if let Some(on_disk) = on_disk {
            self.unsaved = DiffTracker::new(on_disk, &self.text);
        }
    }

    /// Replaces everything with what is on disk now. Only the lines that differ
    /// are touched, so carets, folds and bookmarks stay where they were, and it
    /// can be undone.
    pub fn reload(&mut self, text: Text, selections: &Selections, now: Duration) {
        let transaction = difference(&self.text, &text);
        self.history.seal();
        self.edit(
            transaction,
            selections.clone(),
            EditKind::Other,
            now,
            |_, changes| selections.mapped(changes),
        );
        self.history.mark_saved();
        self.unsaved = DiffTracker::same(self.text.clone());
        self.format_changed = false;
        if let Some(line_ending) = self.line_endings.dominant() {
            self.line_ending = line_ending;
        }
    }

    /// Lines changed since the file was last saved.
    pub fn unsaved_changes(&self) -> &DiffTracker {
        &self.unsaved
    }

    /// Lines changed since the file was opened, or since the version set with
    /// [`Self::compare_with`].
    pub fn session_changes(&self) -> &DiffTracker {
        &self.session
    }

    /// Measures changes from another version, such as the last commit.
    pub fn compare_with(&mut self, base: Text) {
        self.session = DiffTracker::new(base, &self.text);
    }

    pub fn line_status(&self, line: usize) -> Option<LineStatus> {
        let within = |tracker: &DiffTracker| {
            tracker
                .hunk_at(line)
                .is_some_and(|hunk| hunk.current.contains(&line))
        };
        if within(&self.unsaved) {
            Some(LineStatus::Unsaved)
        } else if within(&self.session) {
            Some(LineStatus::Saved)
        } else {
            None
        }
    }

    // ----- format ------------------------------------------------------------------

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// Chooses what the document is saved as. The text stays as it is.
    pub fn set_encoding(&mut self, encoding: Encoding) {
        self.format_changed |= encoding != self.encoding;
        self.encoding = encoding;
    }

    /// Notes what the document was read as.
    pub fn opened_as(&mut self, encoding: Encoding) {
        self.encoding = encoding;
    }

    /// What Return inserts.
    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    /// How many of each there are in the text. Takes no time, however long it
    /// is.
    pub fn line_endings(&self) -> LineEndingCounts {
        self.line_endings
    }

    /// Changes what Return inserts without touching existing lines. Converting
    /// those is an edit: see `Command::ConvertLineEndings`.
    pub fn set_line_ending(&mut self, line_ending: LineEnding) {
        self.line_ending = line_ending;
    }

    pub fn indent(&self) -> Indent {
        self.indent
    }

    pub fn set_indent(&mut self, indent: Indent) {
        self.indent = Indent {
            width: indent.width.clamp(1, 32),
            ..indent
        };
    }

    // ----- syntax ------------------------------------------------------------------

    pub fn language(&self) -> &Arc<Language> {
        self.highlighter.language()
    }

    pub fn set_language(&mut self, language: Arc<Language>) {
        let registry = self.highlighter.registry().clone();
        self.renew_language(registry, language);
    }

    /// The same, when there may be other languages to find inside of it, too.
    pub fn renew_language(&mut self, registry: Arc<Registry>, language: Arc<Language>) {
        let is_same = Arc::ptr_eq(&language, self.highlighter.language())
            && Arc::ptr_eq(&registry, self.highlighter.registry());
        if !is_same {
            self.highlighter = Highlighter::new(registry, language, &self.text);
        }
    }

    pub fn highlighter(&self) -> &Highlighter {
        &self.highlighter
    }

    /// The highlighter together with the text, which most of its methods need.
    pub fn syntax(&mut self) -> (&mut Highlighter, &Text) {
        (&mut self.highlighter, &self.text)
    }

    // ----- bookmarks and marks --------------------------------------------------------

    pub fn bookmarks(&self) -> impl Iterator<Item = usize> + '_ {
        self.bookmarks
            .iter()
            .map(|&offset| self.text.line_of(offset))
    }

    pub fn has_bookmarks(&self) -> bool {
        !self.bookmarks.is_empty()
    }

    pub fn is_bookmarked(&self, line: usize) -> bool {
        !self.bookmarks.is_empty()
            && self
                .bookmarks
                .binary_search(&self.text.line_start(line))
                .is_ok()
    }

    /// Adds bookmarks to lines, or takes them off if every line has one.
    pub fn toggle_bookmarks(&mut self, lines: impl IntoIterator<Item = usize> + Clone) {
        let all = lines
            .clone()
            .into_iter()
            .all(|line| self.is_bookmarked(line));
        for line in lines {
            let offset = self.text.line_start(line);
            match self.bookmarks.binary_search(&offset) {
                Ok(index) if all => {
                    self.bookmarks.remove(index);
                }
                Err(index) if !all => self.bookmarks.insert(index, offset),
                _ => {}
            }
        }
    }

    pub fn set_bookmarks(&mut self, lines: impl IntoIterator<Item = usize>) {
        let last = self.text.last_line();
        self.bookmarks = lines
            .into_iter()
            .filter(|&line| line <= last)
            .map(|line| self.text.line_start(line))
            .collect();
        self.bookmarks.sort_unstable();
        self.bookmarks.dedup();
    }

    pub fn marks(&self) -> &Marks {
        &self.marks
    }

    pub fn marks_mut(&mut self) -> &mut Marks {
        &mut self.marks
    }

    /// The lines of a range of offsets, as [`Range<usize>`].
    pub fn lines_of(&self, range: &Range<usize>) -> Range<usize> {
        self.text.line_of(range.start)..self.text.line_of(range.end) + 1
    }
}

/// The line endings in a range and right next to it: a `\r` and a `\n` can come
/// together there, or be separated.
fn endings_around(text: &Text, range: &Range<usize>) -> LineEndingCounts {
    let start = text.clip(range.start.saturating_sub(1), Bias::Left);
    let end = text.clip(range.end + 1, Bias::Right);
    LineEndingCounts::of_chunks(text.chunks(start..end))
}

/// See [`Document::save_point`].
#[derive(Clone, Debug)]
pub struct SavePoint {
    state: StateId,
    pub text: Text,
    pub encoding: Encoding,
    pub line_ending: LineEnding,
}

/// The smallest whole-line edit that turns one text into another.
pub fn difference(old: &Text, new: &Text) -> Transaction {
    if old == new {
        return Transaction::default();
    }
    let edits = diff::hunks(old, new)
        .into_iter()
        .map(|hunk| {
            let range = |text: &Text, lines: &Range<usize>| {
                let end = match lines.end {
                    end if end >= text.line_count() => text.len(),
                    end => text.line_start(end),
                };
                text.line_start(lines.start).min(text.len())..end
            };
            let (from, to) = (range(old, &hunk.base), range(new, &hunk.current));
            Edit::new(from, new.slice(to).into_owned())
        })
        .collect();
    let transaction = Transaction::new(edits);
    // Lines are compared without their endings, so a file that differs in
    // those, or only at its very end, needs replacing as a whole.
    let mut check = old.clone();
    transaction.apply(&mut check);
    if check == *new {
        transaction
    } else {
        Transaction::single(0..old.len(), new.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{selection::Selection, testing::Rng};

    fn caret(offset: usize) -> Selections {
        Selections::single(Selection::caret(offset))
    }

    fn insert(document: &mut Document, at: usize, text: &str) {
        document.edit(
            Transaction::single(at..at, text),
            caret(at),
            EditKind::Other,
            Duration::ZERO,
            |_, _| caret(at + text.len()),
        );
    }

    /// Line endings are only counted around what was edited.
    #[test]
    fn line_endings_stay_counted() {
        let mut rng = Rng::new(5);
        let pieces = ["a", "é", "\r", "\n", "\r\n", "one two"];
        for _ in 0..300 {
            let source: String = (0..rng.below(20)).map(|_| *rng.pick(&pieces)).collect();
            let mut document = Document::plain(source.as_str());
            for _ in 0..10 {
                let text = document.text();
                let (mut edits, mut position) = (Vec::new(), 0);
                while position < text.len() && rng.below(4) > 0 {
                    let a = text.clip(position + rng.below(3), Bias::Right);
                    let b = text.clip(a + rng.below(4), Bias::Right);
                    let insert: String = (0..rng.below(3)).map(|_| *rng.pick(&pieces)).collect();
                    edits.push(Edit::new(a..b, insert));
                    position = b;
                }
                document.edit(
                    Transaction::new(edits),
                    caret(0),
                    EditKind::Other,
                    Duration::ZERO,
                    |_, _| caret(0),
                );
                let text = document.text();
                assert_eq!(document.line_endings(), text.line_endings(), "{text:?}");
            }
        }
    }

    #[test]
    fn indentation_is_detected() {
        let detect = |text: &str| Indent::detect(&Text::from(text));
        assert_eq!(
            detect("a\n  b\n    c\n  d\n"),
            Some(Indent {
                width: 2,
                tabs: false
            })
        );
        assert_eq!(
            detect("a\n\tb\n\t\tc\n"),
            Some(Indent {
                width: 4,
                tabs: true
            })
        );
        assert_eq!(
            detect("/*\n * x\n */\nfn f() {\n    a\n        b\n    c\n"),
            Some(Indent {
                width: 4,
                tabs: false
            })
        );
        assert_eq!(detect("no\nindent\n"), None);
    }

    #[test]
    fn modified_follows_undo_and_saving() {
        let mut document = Document::plain("one\ntwo\n");
        assert!(!document.is_modified());
        insert(&mut document, 3, "!");
        assert!(document.is_modified());
        assert_eq!(document.line_status(0), Some(LineStatus::Unsaved));
        assert_eq!(document.line_status(1), None);
        document.undo();
        assert!(!document.is_modified());
        assert_eq!(document.line_status(0), None);

        insert(&mut document, 3, "!");
        let point = document.save_point();
        insert(&mut document, 8, "?");
        document.saved(point);
        assert!(document.is_modified(), "an edit came after the save began");
        assert_eq!(document.line_status(0), Some(LineStatus::Saved));
        assert_eq!(document.line_status(1), Some(LineStatus::Unsaved));
        document.undo();
        assert!(!document.is_modified());
    }

    #[test]
    fn bookmarks_stay_with_their_line() {
        let mut document = Document::plain("a\nb\nc\n");
        document.toggle_bookmarks([1]);
        insert(&mut document, 0, "x\ny\n");
        assert_eq!(document.bookmarks().collect::<Vec<_>>(), [3]);
        // A new line above pushes the bookmark down with its line.
        let start = document.text().line_start(3);
        insert(&mut document, start, "\n");
        assert_eq!(document.bookmarks().collect::<Vec<_>>(), [4]);
        assert!(document.is_bookmarked(4));
        document.toggle_bookmarks([3, 4]);
        assert_eq!(document.bookmarks().collect::<Vec<_>>(), [3, 4]);
        document.toggle_bookmarks([3, 4]);
        assert!(!document.has_bookmarks());
    }

    #[test]
    fn reloading_touches_only_what_changed() {
        let mut document = Document::plain("one\ntwo\nthree\nfour\n");
        document.toggle_bookmarks([3]);
        let selections = caret(document.text().line_start(3) + 2);
        document.reload(
            Text::from("one\n2\n2b\nthree\nfour\n"),
            &selections,
            Duration::ZERO,
        );
        assert_eq!(*document.text(), "one\n2\n2b\nthree\nfour\n");
        assert_eq!(document.bookmarks().collect::<Vec<_>>(), [4]);
        assert!(!document.is_modified());
        let back = document.undo().unwrap();
        assert_eq!(back, selections);
        assert_eq!(*document.text(), "one\ntwo\nthree\nfour\n");
        assert!(document.is_modified());
    }

    #[test]
    fn differences_cover_line_endings_and_missing_final_newlines() {
        for (old, new) in [
            ("a\nb\n", "a\r\nb\r\n"),
            ("a\nb", "a\nb\n"),
            ("a\nb\n", "a\nb"),
            ("", "x"),
            ("x", ""),
            ("a\nb\nc", "c"),
            ("a\nb\nc", "a\nc"),
            ("a\nb\nc", "a\nb"),
        ] {
            let mut text = Text::from(old);
            difference(&text.clone(), &Text::from(new)).apply(&mut text);
            assert_eq!(text, new, "{old:?} to {new:?}");
        }
    }

    #[test]
    fn views_can_catch_up_or_are_told_to_start_over() {
        let mut document = Document::plain("");
        for _ in 0..3 {
            insert(&mut document, 0, "x");
        }
        assert_eq!(document.changes_since(1).unwrap().count(), 2);
        assert_eq!(document.changes_since(3).unwrap().count(), 0);
        for _ in 0..KEPT_CHANGES {
            insert(&mut document, 0, "x");
        }
        assert!(document.changes_since(1).is_none());
    }
}
