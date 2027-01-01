//! An open document: its text, its file, and the work that goes on in the
//! background for it.

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{App, AppContext, BorrowAppContext, Context, Entity, EventEmitter, SharedString, Task};
use pad_core::{
    Encoding, Selections, Text,
    document::Document,
    session::{DocumentState, SavedStamp},
    storage::{self, Loaded, SaveError, Stamp},
    syntax::{Language, Symbol, symbols},
};

use crate::state::{AppState, State};

/// How a file on disk differs from what was last read or written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conflict {
    /// Someone else changed it while there are unsaved changes here.
    Changed,
    Deleted,
}

#[derive(Clone, Debug)]
pub enum BufferEvent {
    Edited,
    /// Its name, file, state or language changed.
    Changed,
    Saved,
}

pub struct Buffer {
    pub id: u64,
    pub document: Document,
    pub path: Option<PathBuf>,
    /// What to call it while it has no file.
    pub title: Option<String>,
    pub stamp: Option<Stamp>,
    pub conflict: Option<Conflict>,
    pub is_binary: bool,
    /// Part of the file did not make sense in the encoding it was read with.
    pub had_errors: bool,
    pub symbols: Arc<[Symbol]>,
    /// What was last selected in any view of it, for undoing changes that no
    /// view made.
    pub selections: Selections,
    /// The longest line, by its length in bytes, as of a moment ago.
    pub longest_line: usize,
    saving: bool,
    lexing: Option<Task<()>>,
    looking: Option<Task<()>>,
    backing_up: Option<Task<()>>,
    /// The revision that the last backup was made of.
    backed_up: Option<u64>,
}

impl EventEmitter<BufferEvent> for Buffer {}

impl Buffer {
    fn build(document: Document, cx: &mut Context<Self>) -> Self {
        let id = cx.update_global(|state: &mut State, _| state.new_id());
        let this = cx.weak_entity();
        cx.update_global(|state: &mut State, _| {
            state.buffers.retain(|buffer| buffer.upgrade().is_some());
            state.buffers.push(this);
        });
        let mut buffer = Self::bare(id, document);
        buffer.keep_lexing(cx);
        buffer.look_over(Duration::ZERO, cx);
        buffer
    }

    fn bare(id: u64, document: Document) -> Self {
        Self {
            id,
            document,
            path: None,
            title: None,
            stamp: None,
            conflict: None,
            is_binary: false,
            had_errors: false,
            symbols: Arc::new([]),
            selections: Selections::default(),
            longest_line: 0,
            saving: false,
            lexing: None,
            looking: None,
            backing_up: None,
            backed_up: None,
        }
    }

    /// An empty note, which is kept without having to choose a file for it.
    pub fn note(cx: &mut App) -> Entity<Self> {
        let number = cx.update_global(|state: &mut State, _| {
            state.session.next_note += 1;
            state.session.next_note
        });
        let registry = cx.state().registry.clone();
        let settings = cx.settings();
        let plain = Language::plain();
        let mut document = Document::new(Text::new(), registry, plain.clone());
        document.opened_as(settings.default_encoding());
        document.set_line_ending(settings.default_line_ending());
        document.set_indent(settings.indent_for(&plain));
        cx.new(|cx| {
            let mut buffer = Self::build(document, cx);
            buffer.title = Some(format!("Note {number}"));
            buffer
        })
    }

    /// The text of a field in a form. Nothing else knows about it.
    pub fn field(language: Arc<Language>, cx: &mut App) -> Entity<Self> {
        let registry = cx.state().registry.clone();
        let document = Document::new(Text::new(), registry, language);
        cx.new(|_| Self::bare(0, document))
    }

    /// Text that belongs to no file and no note, such as an older version.
    pub fn of_text(text: Text, language: Arc<Language>, title: &str, cx: &mut App) -> Entity<Self> {
        let registry = cx.state().registry.clone();
        let document = Document::new(text, registry, language);
        cx.new(|cx| {
            let mut buffer = Self::build(document, cx);
            buffer.title = Some(title.to_owned());
            buffer
        })
    }

    pub fn loaded(path: PathBuf, loaded: Loaded, cx: &mut App) -> Entity<Self> {
        let first_line = loaded.text.line(0).into_owned();
        let language = language_for(&path, &first_line, cx);
        let registry = cx.state().registry.clone();
        let settings = cx.settings();
        let ending = loaded.text.line_endings().dominant();
        let indent = pad_core::document::Indent::detect(&loaded.text)
            .filter(|_| settings.detect_indent)
            .unwrap_or_else(|| settings.indent_for(&language));
        let mut document = Document::new(loaded.text, registry, language);
        document.opened_as(loaded.encoding);
        document.set_line_ending(ending.unwrap_or_else(|| settings.default_line_ending()));
        document.set_indent(indent);
        document.read_only = loaded.is_read_only;
        cx.new(|cx| {
            let mut buffer = Self::build(document, cx);
            buffer.path = Some(path);
            buffer.stamp = loaded.stamp;
            buffer.is_binary = loaded.is_binary;
            buffer.had_errors = loaded.has_errors;
            buffer
        })
    }

    pub fn name(&self) -> SharedString {
        match &self.path {
            Some(path) => match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned().into(),
                None => path.to_string_lossy().into_owned().into(),
            },
            None => match self.first_words() {
                Some(words) => words.into(),
                None => self.title.clone().unwrap_or_default().into(),
            },
        }
    }

    /// A note is called what it starts with.
    fn first_words(&self) -> Option<String> {
        let line = self.document.text().lines().take(20).find_map(|line| {
            let line = line.trim_start_matches(['#', '*', '-', '/', '>', ' ', '\t']);
            (!line.trim().is_empty()).then(|| line.trim().chars().take(80).collect::<String>())
        })?;
        let mut name = String::new();
        for word in line.split_whitespace() {
            if !name.is_empty() && name.chars().count() + word.chars().count() > 24 {
                break;
            }
            if !name.is_empty() {
                name.push(' ');
            }
            name.extend(word.chars().take(28));
        }
        Some(name)
    }

    pub fn is_note(&self) -> bool {
        self.path.is_none()
    }

    /// Whether closing it would lose something that is in no file.
    pub fn needs_saving(&self) -> bool {
        match self.path {
            Some(_) => self.document.is_modified(),
            None => !self.document.text().is_empty(),
        }
    }

    /// Changes the text from outside any view, leaving selections in place.
    fn change(&mut self, change: pad_core::Transaction, cx: &App) {
        let selections = self.selections.clipped(self.document.text());
        let kept = selections.clone();
        self.document.edit(
            change,
            selections,
            pad_core::history::EditKind::Other,
            cx.state().now(),
            |_, changes| kept.mapped(changes),
        );
    }

    /// To be called after every change of the text.
    pub fn edited(&mut self, cx: &mut Context<Self>) {
        // Fields, which have no number, need none of this.
        if self.id != 0 {
            self.keep_lexing(cx);
            self.look_over(Duration::from_millis(250), cx);
            self.back_up_soon(cx);
        }
        cx.emit(BufferEvent::Edited);
        cx.notify();
    }

    /// Colours the rest of the text, a piece at a time.
    pub fn keep_lexing(&mut self, cx: &mut Context<Self>) {
        if self.lexing.is_some() {
            return;
        }
        let (highlighter, text) = self.document.syntax();
        let Some(job) = highlighter.job(text, 4 << 20) else {
            return;
        };
        let work = cx.background_spawn(async move { job.run() });
        self.lexing = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.lexing = None;
                this.document.syntax().0.accept(result);
                this.keep_lexing(cx);
                cx.notify();
            });
        }));
    }

    /// Finds the symbols and the longest line, once typing pauses.
    fn look_over(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let registry = cx.state().registry.clone();
        self.looking = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let Ok((text, language)) = this.read_with(cx, |this, _| {
                let document = &this.document;
                (document.text().clone(), document.language().clone())
            }) else {
                return;
            };
            let work = cx.background_spawn(async move {
                let longest = (0..text.line_count())
                    .max_by_key(|&line| text.line_range(line).len())
                    .unwrap_or(0);
                let symbols = symbols(&registry, &language, &text, || false);
                (longest, symbols)
            });
            let (longest, symbols) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.longest_line = longest.min(this.document.text().last_line());
                this.symbols = symbols.into();
                cx.notify();
            });
        }));
    }

    pub fn set_language(&mut self, language: Arc<Language>, cx: &mut Context<Self>) {
        self.document.set_language(language);
        self.lexing = None;
        self.keep_lexing(cx);
        self.look_over(Duration::ZERO, cx);
        cx.emit(BufferEvent::Changed);
        cx.notify();
    }

    // ----- backups -------------------------------------------------------------

    fn back_up_soon(&mut self, cx: &mut Context<Self>) {
        if self.backing_up.is_some() {
            return;
        }
        // Waits for a pause, but not for long: what was typed during the last
        // second is all that a power cut can cost.
        self.backing_up = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let Ok(Some((work, revision))) = this.update(cx, |this, cx| {
                this.backing_up = None;
                let work = this.back_up(cx)?;
                Some((work, this.document.revision()))
            }) else {
                return;
            };
            if work.await {
                let _ = this.update(cx, |this, _| this.backed_up = Some(revision));
            }
        }));
    }

    /// Writes unsaved text to where it is found again after a crash.
    fn back_up(&mut self, cx: &mut Context<Self>) -> Option<Task<bool>> {
        if !self.needs_saving() || self.backed_up == Some(self.document.revision()) {
            return None;
        }
        let store = cx.state().store.clone();
        let (id, text) = (self.id, self.document.text().clone());
        Some(cx.background_spawn(async move { store.back_up(id, &text).is_ok() }))
    }

    /// The same at once, for when the app is about to quit.
    pub fn back_up_now(&mut self, cx: &mut Context<Self>) {
        self.backing_up = None;
        let revision = self.document.revision();
        if self.needs_saving() && self.backed_up != Some(revision) {
            let store = cx.state().store.clone();
            if store.back_up(self.id, self.document.text()).is_ok() {
                self.backed_up = Some(revision);
            }
        }
    }

    // ----- files ------------------------------------------------------------------

    /// Writes the document to a file. Typing can go on meanwhile.
    pub fn save(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Task<Result<(), SaveError>> {
        let settings = cx.settings();
        let options = settings.tidy_for(self.document.language());
        let edits = storage::tidy(self.document.text(), self.document.line_ending(), options);
        if !edits.is_empty() && !self.document.read_only {
            self.change(pad_core::Transaction::new(edits), cx);
            self.edited(cx);
        }
        self.document.history_mut().seal();
        let point = self.document.save_point();
        let versions = settings.keep_versions.then(|| cx.state().versions.clone());
        self.saving = true;
        let target = path.clone();
        let work = cx.background_spawn(async move {
            let (stamp, bytes) = storage::save(&target, &point)?;
            if let Some(versions) = versions {
                // Losing a version is not worth failing a save for.
                let _ = versions.record(&target, &bytes, std::time::SystemTime::now());
            }
            Ok((stamp, point))
        });
        cx.spawn(async move |this, cx| {
            let result: Result<_, SaveError> = work.await;
            let _ = this.update(cx, |this, _| this.saving = false);
            let (stamp, point) = result?;
            let _ = this.update(cx, |this, cx| {
                let is_new = this.path.as_ref() != Some(&path);
                this.document.saved(point);
                this.stamp = Some(stamp);
                this.conflict = None;
                this.had_errors = false;
                if is_new {
                    let first_line = this.document.text().line(0).into_owned();
                    let language = language_for(&path, &first_line, cx);
                    this.path = Some(path);
                    this.title = None;
                    if !language.is_plain() && language.id != this.document.language().id {
                        this.set_language(language, cx);
                    }
                }
                if !this.needs_saving() {
                    cx.state().store.forget_backup(this.id);
                    this.backed_up = None;
                }
                cx.emit(BufferEvent::Saved);
                cx.notify();
            });
            Ok(())
        })
    }

    /// Its file has another name now.
    pub fn moved_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let first_line = self.document.text().line(0).into_owned();
        let language = language_for(&path, &first_line, cx);
        self.stamp = Stamp::of(&path);
        self.path = Some(path);
        if language.id != self.document.language().id {
            self.set_language(language, cx);
        }
        cx.emit(BufferEvent::Changed);
        cx.notify();
    }

    pub fn is_saving(&self) -> bool {
        self.saving
    }

    /// Looks whether the file on disk is still the one that was read. Without
    /// unsaved changes the new contents simply replace the old ones, as one step
    /// that can be undone.
    pub fn check_disk(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        if self.saving {
            return;
        }
        let known = self.stamp;
        let encoding = self.document.encoding();
        let work = cx.background_spawn(async move {
            let stamp = Stamp::of(&path);
            if stamp == known {
                return None;
            }
            Some(stamp.and_then(|_| storage::load(&path, Some(encoding)).ok()))
        });
        cx.spawn(async move |this, cx| {
            let Some(loaded) = work.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                // It may have been saved from here in the meantime.
                if this.saving || this.stamp != known {
                    return;
                }
                this.disk_changed(loaded, cx);
            });
        })
        .detach();
    }

    fn disk_changed(&mut self, loaded: Option<Loaded>, cx: &mut Context<Self>) {
        let Some(loaded) = loaded else {
            if self.conflict != Some(Conflict::Deleted) {
                self.conflict = Some(Conflict::Deleted);
                self.stamp = None;
                self.document.mark_unsaved(None);
                self.back_up_soon(cx);
                cx.emit(BufferEvent::Changed);
                cx.notify();
            }
            return;
        };
        self.stamp = loaded.stamp;
        if loaded.text == *self.document.text() {
            self.document.saved(self.document.save_point());
            self.conflict = None;
        } else if self.document.is_modified() {
            self.conflict = Some(Conflict::Changed);
        } else {
            self.take_from_disk(loaded, cx);
        }
        cx.emit(BufferEvent::Changed);
        cx.notify();
    }

    /// Replaces the text with what was read, as one step that can be undone.
    pub fn take_from_disk(&mut self, loaded: Loaded, cx: &mut Context<Self>) {
        let now = cx.state().now();
        self.document.reload(loaded.text, &self.selections, now);
        self.document.opened_as(loaded.encoding);
        self.document.read_only = loaded.is_read_only;
        self.stamp = loaded.stamp;
        self.had_errors = loaded.has_errors;
        self.conflict = None;
        cx.state().store.forget_backup(self.id);
        self.backed_up = None;
        self.edited(cx);
    }

    /// Reads the file again in another encoding.
    pub fn reopen_as(&mut self, encoding: Encoding, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            self.document.set_encoding(encoding);
            cx.notify();
            return;
        };
        let work = cx.background_spawn(async move { storage::load(&path, Some(encoding)) });
        cx.spawn(async move |this, cx| {
            if let Ok(loaded) = work.await {
                let _ = this.update(cx, |this, cx| {
                    this.take_from_disk(loaded, cx);
                    cx.emit(BufferEvent::Changed);
                });
            }
        })
        .detach();
    }

    // ----- session --------------------------------------------------------------------

    pub fn to_state(&self) -> DocumentState {
        let document = &self.document;
        let indent = document.indent();
        DocumentState {
            id: self.id,
            path: self.path.clone(),
            title: self.title.clone(),
            has_backup: self.needs_saving(),
            stamp: self.stamp.map(SavedStamp::from),
            language: Some(document.language().id.clone()),
            encoding: Some(document.encoding().name().to_owned()),
            line_ending: Some(document.line_ending().name().to_owned()),
            indent: Some((indent.width, indent.tabs)),
            bookmarks: document.bookmarks().collect(),
            marks: document.marks().iter().cloned().collect(),
            is_pinned: false,
            is_read_only: document.read_only,
        }
    }

    /// Takes over the identity of a document from the last session, so that it
    /// goes on using the same backup.
    pub fn adopt(&mut self, state: &DocumentState, backup: Option<Text>, cx: &mut Context<Self>) {
        self.id = state.id;
        if self.path.is_none() {
            self.title = state.title.clone();
        }
        if let Some(text) = backup
            && text != *self.document.text()
        {
            let change = pad_core::document::difference(self.document.text(), &text);
            self.change(change, cx);
            let changed_since = state.stamp != self.stamp.map(SavedStamp::from);
            if self.path.is_some() && changed_since {
                self.conflict = Some(Conflict::Changed);
            }
        }
        if let Some(language) = &state.language
            && let Some(language) = cx.state().registry.by_name(language)
        {
            self.document.set_language(language);
        }
        if self.path.is_none()
            && let Some(Ok(encoding)) = state.encoding.as_ref().map(|name| name.parse())
        {
            self.document.opened_as(encoding);
        }
        if let Some((width, tabs)) = state.indent {
            self.document
                .set_indent(pad_core::document::Indent { width, tabs });
        }
        let last = self.document.text().last_line();
        let bookmarks = state.bookmarks.iter().copied().filter(|line| *line <= last);
        self.document.set_bookmarks(bookmarks);
        let length = self.document.text().len();
        for mark in &state.marks {
            if mark.range.end <= length {
                self.document
                    .marks_mut()
                    .add([mark.range.clone()], mark.pen);
            }
        }
        self.backed_up = Some(self.document.revision());
        self.keep_lexing(cx);
        self.look_over(Duration::ZERO, cx);
        cx.notify();
    }
}

/// The language for a file, by what the settings say first.
pub fn language_for(path: &std::path::Path, first_line: &str, cx: &App) -> Arc<Language> {
    let settings = cx.settings();
    let registry = &cx.state().registry;
    if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
        let chosen =
            settings
                .file_types
                .iter()
                .find(|(pattern, _)| match pattern.strip_prefix('*') {
                    Some(ending) => name.to_lowercase().ends_with(&ending.to_lowercase()),
                    None => name.eq_ignore_ascii_case(pattern),
                });
        if let Some(language) = chosen.and_then(|(_, id)| registry.by_name(id)) {
            return language;
        }
    }
    registry.detect(Some(path), first_line)
}
