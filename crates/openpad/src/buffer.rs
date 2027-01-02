//! An open document: its text, its file, and the work that goes on in the
//! background for it.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, SystemTime},
};

use futures::{FutureExt, future::Shared};
use gpui::{App, AppContext, BorrowAppContext, Context, Entity, EventEmitter, SharedString, Task};
use openpad_core::{
    Encoding, Selections, Text,
    document::{Document, SavePoint},
    editor_config::Wishes,
    session::{DocumentState, SavedStamp},
    storage::{self, Known, Loaded, SaveError, Stamp, Versions},
    syntax::{Language, Symbol, symbols},
};

use crate::state::{self, AppState, State};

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
    /// No tab shows it any more.
    Closed,
    /// Unsaved text could not be kept safe.
    BackupFailed(SharedString),
}

/// What is known about the copy of unsaved text on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backup {
    Unknown,
    None,
    /// Made of the text at this revision.
    Of(u64),
}

/// A save that is on its way.
struct Save {
    path: PathBuf,
    point: SavePoint,
    written: Shared<Task<Arc<Written>>>,
}

/// What came of a save.
struct Written {
    path: PathBuf,
    result: Saved,
    /// What is in the file now, as far as OpenPad++ knows.
    known: Option<Known>,
    /// Whether the text has a backup as well.
    is_safe: bool,
}

pub type Saved = Result<(), Arc<SaveError>>;

/// Writes a file, unless another app has changed it since it was `known`.
fn write(
    path: PathBuf,
    point: &SavePoint,
    known: Option<Known>,
    versions: Option<Versions>,
    is_safe: bool,
) -> Arc<Written> {
    let result = || {
        if let Some(known) = &known {
            known.check(&path, point.encoding)?;
        }
        // Losing a version is not worth failing a save for.
        if let Some(versions) = &versions {
            let _ = versions.record_file(&path);
        }
        let (stamp, bytes) = storage::save(&path, point)?;
        if let Some(versions) = &versions {
            let _ = versions.record(&path, &bytes, SystemTime::now());
        }
        Ok(stamp)
    };
    let result = result();
    let known = match &result {
        Ok(stamp) => Some(Known {
            stamp: Some(*stamp),
            text: point.text.clone(),
        }),
        // Half a file may have been written, which is no one else's doing.
        Err(SaveError::Io(_)) => known.map(|known| Known {
            stamp: Stamp::of(&path),
            ..known
        }),
        Err(_) => known,
    };
    Arc::new(Written {
        path,
        result: result.map(|_| ()).map_err(Arc::new),
        known,
        is_safe,
    })
}

pub struct Buffer {
    /// Zero for what is no document of its own.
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
    /// Someone picked its language, whatever its name says.
    has_chosen_language: bool,
    pub symbols: Arc<[Symbol]>,
    /// What was last selected in any view of it, for undoing changes that no
    /// view made.
    pub selections: Selections,
    /// The longest line, by its length in bytes, as of a moment ago.
    pub longest_line: usize,
    /// Every tab that shows it, in any window, has a share of this.
    shares: Rc<()>,
    /// Something may still hold on to it after its last tab is gone. Nothing
    /// that happens to it then matters to anyone.
    is_closed: bool,
    /// What the project it belongs to asks for.
    wishes: Wishes,
    /// The saves that are not done yet, in order.
    saves: VecDeque<Save>,
    lexing: Option<Task<()>>,
    looking: Option<Task<()>>,
    backing_up: Option<Task<()>>,
    backup: Backup,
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
            has_chosen_language: false,
            symbols: Arc::new([]),
            selections: Selections::default(),
            longest_line: 0,
            shares: Rc::new(()),
            is_closed: false,
            wishes: Wishes::default(),
            saves: VecDeque::new(),
            lexing: None,
            looking: None,
            backing_up: None,
            backup: Backup::None,
        }
    }

    /// An empty note, which is kept without having to choose a file for it.
    pub fn note(cx: &mut App) -> Entity<Self> {
        let number = cx.update_global(|state: &mut State, _| {
            state.session.next_note += 1;
            state.session.next_note
        });
        Self::note_called(Some(format!("Note {number}")), cx)
    }

    /// The same with a name that is known already.
    pub fn note_called(title: Option<String>, cx: &mut App) -> Entity<Self> {
        let registry = cx.state().registry.clone();
        let settings = cx.settings();
        let plain = Language::plain();
        let mut document = Document::new(Text::new(), registry, plain.clone());
        document.opened_as(settings.default_encoding());
        document.set_line_ending(settings.default_line_ending());
        document.set_indent(settings.indent_for(&plain));
        cx.new(|cx| {
            let mut buffer = Self::build(document, cx);
            buffer.title = title;
            buffer
        })
    }

    /// The text of a field in a form. Nothing else knows about it.
    pub fn field(language: Arc<Language>, cx: &mut App) -> Entity<Self> {
        let registry = cx.state().registry.clone();
        let document = Document::new(Text::new(), registry, language);
        cx.new(|_| Self::bare(0, document))
    }

    /// Text that is only there to be looked at, such as an older version.
    /// Nothing else knows about it either, and it cannot be changed.
    pub fn copy(text: Text, language: Arc<Language>, title: &str, cx: &mut App) -> Entity<Self> {
        let registry = cx.state().registry.clone();
        let mut document = Document::new(text, registry, language);
        document.read_only = true;
        cx.new(|cx| {
            let mut buffer = Self::bare(0, document);
            buffer.title = Some(title.to_owned());
            buffer.keep_lexing(cx);
            buffer.look_over(Duration::ZERO, cx);
            buffer
        })
    }

    /// What was written in a file that is gone.
    pub fn of_lost_file(path: PathBuf, text: Text, cx: &mut App) -> Entity<Self> {
        let first_line = text.line(0).into_owned();
        let language = language_for(&path, &first_line, cx);
        let registry = cx.state().registry.clone();
        let mut document = Document::new(text, registry, language);
        document.mark_unsaved(None);
        cx.new(|cx| {
            let mut buffer = Self::build(document, cx);
            buffer.path = Some(path);
            buffer.conflict = Some(Conflict::Deleted);
            buffer
        })
    }

    pub fn loaded(path: PathBuf, loaded: Loaded, cx: &mut App) -> Entity<Self> {
        let first_line = loaded.text.line(0).into_owned();
        let language = language_for(&path, &first_line, cx);
        let registry = cx.state().registry.clone();
        let settings = cx.settings();
        let wishes = loaded.wishes;
        let mut indent = openpad_core::document::Indent::detect(&loaded.text)
            .filter(|_| settings.detect_indent)
            .unwrap_or_else(|| settings.indent_for(&language));
        indent.width = wishes.indent_width.unwrap_or(indent.width);
        indent.tabs = wishes.indent_with_tabs.unwrap_or(indent.tabs);
        let mut document = Document::new(loaded.text, registry, language);
        document.opened_as(loaded.encoding);
        // A file goes on with the line endings it has, whatever anyone asks
        // for: a mix of both is the worst there is.
        let ending = document.line_endings().dominant();
        document.set_line_ending(
            ending
                .or(wishes.line_ending)
                .unwrap_or_else(|| settings.default_line_ending()),
        );
        document.set_indent(indent);
        document.read_only = loaded.is_read_only || crate::came_with_openpad(&path);
        cx.new(|cx| {
            let mut buffer = Self::build(document, cx);
            buffer.path = Some(path);
            buffer.stamp = loaded.stamp;
            buffer.is_binary = loaded.is_binary;
            buffer.had_errors = loaded.has_errors;
            buffer.wishes = wishes;
            buffer
        })
    }

    /// A file that does not exist until it is saved.
    pub fn to_be_created(path: PathBuf, cx: &mut App) -> Entity<Self> {
        let wishes = if cx.settings().editor_config {
            Wishes::of(&path)
        } else {
            Wishes::default()
        };
        let loaded = Loaded {
            text: Text::new(),
            encoding: wishes.encoding.unwrap_or(cx.settings().default_encoding()),
            has_errors: false,
            stamp: None,
            is_binary: false,
            is_read_only: false,
            wishes,
        };
        Self::loaded(path, loaded, cx)
    }

    /// To be kept by a tab for as long as it shows this document.
    pub fn share(&self) -> Rc<()> {
        self.shares.clone()
    }

    pub fn is_closed(&self) -> bool {
        self.is_closed
    }

    /// Whether there is more than one tab that shows it. They are in different
    /// windows then.
    pub fn is_shown_twice(&self) -> bool {
        // One share belongs to the document itself.
        Rc::strong_count(&self.shares) > 2
    }

    /// Where the project wants lines to end, if it says so.
    pub fn line_length(&self) -> Option<usize> {
        self.wishes.line_length
    }

    pub fn name(&self) -> SharedString {
        match &self.path {
            Some(path) => match path.file_name() {
                Some(name) => name.to_string_lossy().into_owned().into(),
                None => path.to_string_lossy().into_owned().into(),
            },
            None if self.id == 0 => self.title.clone().unwrap_or_default().into(),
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

    /// Makes edits that do not come from a view, as one step to undo.
    pub fn change_by(&mut self, edits: Vec<openpad_core::Edit>, cx: &mut Context<Self>) {
        if edits.is_empty() {
            return;
        }
        self.document.history_mut().seal();
        self.change(openpad_core::Transaction::new(edits), cx);
        self.document.history_mut().seal();
        self.edited(cx);
    }

    /// Changes the text from outside any view, leaving selections in place.
    fn change(&mut self, change: openpad_core::Transaction, cx: &App) {
        let selections = self.selections.clipped(self.document.text());
        let kept = selections.clone();
        self.document.edit(
            change,
            selections,
            openpad_core::history::EditKind::Other,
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
                let longest = text.longest_line();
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

    /// Takes the language that someone picked.
    pub fn choose_language(&mut self, language: Arc<Language>, cx: &mut Context<Self>) {
        self.set_language(language, cx);
        self.has_chosen_language = true;
    }

    /// Takes the language that goes with the name of the file.
    fn set_language(&mut self, language: Arc<Language>, cx: &mut Context<Self>) {
        self.has_chosen_language = false;
        let registry = cx.state().registry.clone();
        self.document.renew_language(registry, language);
        self.lexing = None;
        self.keep_lexing(cx);
        self.look_over(Duration::ZERO, cx);
        cx.emit(BufferEvent::Changed);
        cx.notify();
    }

    /// The same when languages are not what they were. One that was picked stays
    /// as long as it is there.
    pub fn renew_language(&mut self, cx: &mut Context<Self>) {
        let registry = cx.state().registry.clone();
        let known = &self.document.language().id;
        let chosen = self.has_chosen_language.then(|| registry.by_name(known));
        if let Some(language) = chosen.flatten() {
            self.choose_language(language, cx);
            return;
        }
        let first_line = self.document.text().line(0).into_owned();
        let language = match &self.path {
            Some(path) => language_for(path, &first_line, cx),
            None => Language::plain(),
        };
        self.set_language(language, cx);
    }

    // ----- backups -------------------------------------------------------------

    /// Sees to the backup in a moment: what was typed during the last second is
    /// all that a power cut can cost. It takes longer for texts so large that
    /// writing them all the time would keep the disk busy.
    fn back_up_soon(&mut self, cx: &mut Context<Self>) {
        if self.backing_up.is_some() {
            return;
        }
        let size = self.document.text().len() as u64;
        let delay = Duration::from_millis(1000 + size / 10_000);
        self.backing_up = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                this.backing_up = None;
                this.back_up(cx);
            });
        }));
    }

    /// What has to be done so that there is a backup of the text as it is if
    /// something could be lost, and none otherwise.
    fn backup_job(&mut self, cx: &App) -> Option<impl FnOnce() -> std::io::Result<()> + use<>> {
        let wanted = if self.needs_saving() {
            Backup::Of(self.document.revision())
        } else {
            Backup::None
        };
        if self.id == 0 || self.is_closed || self.backup == wanted {
            return None;
        }
        self.backup = wanted;
        let store = cx.state().store.clone();
        let (id, number) = (self.id, store.number());
        let text = (wanted != Backup::None).then(|| self.document.text().clone());
        Some(move || match text {
            Some(text) => store.back_up(id, &text, number),
            None => store.forget_backup(id, number),
        })
    }

    fn back_up(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.backup_job(cx) else {
            return;
        };
        let work = state::see_through(async move { job() }, cx);
        cx.spawn(async move |this, cx| {
            if let Err(error) = work.await {
                let _ = this.update(cx, |this, cx| {
                    // Tried again after the next change.
                    this.backup = Backup::Unknown;
                    let reason = storage::explain(&error);
                    let message = format!("Unsaved text could not be kept safe: {reason}");
                    cx.emit(BufferEvent::BackupFailed(message.into()));
                });
            }
        })
        .detach();
    }

    /// The same at once, for when the app is about to quit.
    pub fn back_up_now(&mut self, cx: &mut Context<Self>) {
        self.note_saves(cx);
        self.backing_up = None;
        if let Some(job) = self.backup_job(cx)
            && job().is_err()
        {
            self.backup = Backup::Unknown;
        }
    }

    /// Puts it away with the last window. Another document takes its place when
    /// that comes back, so its backup stays, and is not written to any more.
    pub fn put_away(&mut self, cx: &mut Context<Self>) {
        self.is_closed = true;
        cx.emit(BufferEvent::Closed);
    }

    /// To be called when a tab has let go of it. Without any tab it is closed
    /// for good, and the backup of what was not saved goes too.
    pub fn close_unless_shown(&mut self, cx: &mut Context<Self>) {
        if self.is_closed || Rc::strong_count(&self.shares) > 1 {
            return;
        }
        self.is_closed = true;
        cx.emit(BufferEvent::Closed);
        self.backing_up = None;
        self.backup = Backup::None;
        let store = cx.state().store.clone();
        let (id, number) = (self.id, store.number());
        let forget = async move { store.forget_backup(id, number) };
        state::see_through(forget, cx).detach();
    }

    // ----- files ------------------------------------------------------------------

    /// Writes the document to a file. Typing can go on meanwhile.
    pub fn save(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Task<Saved> {
        let settings = cx.settings();
        if settings.editor_config && self.path.as_ref() != Some(&path) {
            self.wishes = Wishes::of(&path);
            if let Some(encoding) = self.wishes.encoding.filter(Encoding::is_unicode)
                && self.path.is_none()
            {
                self.document.set_encoding(encoding);
            }
        }
        let mut options = settings.tidy_for(self.document.language());
        options.trim_trailing = self.wishes.trim_trailing.unwrap_or(options.trim_trailing);
        options.final_newline = self.wishes.final_newline.unwrap_or(options.final_newline);
        let edits = storage::tidy(self.document.text(), self.document.line_ending(), options);
        if !edits.is_empty() && !self.document.read_only {
            self.change(openpad_core::Transaction::new(edits), cx);
            self.edited(cx);
        }
        self.document.history_mut().seal();
        let point = self.document.save_point();
        let versions = settings.keep_versions.then(|| cx.state().versions.clone());
        // Only what is known about this very file. For any other the file dialog
        // has asked already.
        let known = (self.path.as_ref() == Some(&path)).then(|| Known {
            stamp: self.stamp,
            text: self.document.unsaved_changes().base().clone(),
        });
        // One after the other, so that the last one is what stays.
        let before = self.saves.back().map(|save| save.written.clone());
        // The file is incomplete for a moment while it is written.
        let keep_safe = self.backup_job(cx);
        let target = path.clone();
        let text = point.clone();
        let work = async move {
            let is_safe = keep_safe.is_none_or(|job| job().is_ok());
            let mut known = known;
            if let Some(before) = before {
                let before = before.await;
                if before.path == target {
                    known = before.known.clone();
                }
            }
            write(target, &text, known, versions, is_safe)
        };
        let written = state::see_through(work, cx).shared();
        self.saves.push_back(Save {
            path,
            point,
            written: written.clone(),
        });
        // Closing the last tab in the meantime does not stop it.
        let this = cx.entity();
        cx.spawn(async move |_, cx| {
            let written = written.await;
            this.update(cx, Self::catch_up);
            written.result.clone()
        })
    }

    pub fn is_saving(&self) -> bool {
        !self.saves.is_empty()
    }

    /// Takes note of the saves that are done. What is in the file by now needs
    /// no backup.
    pub fn catch_up(&mut self, cx: &mut Context<Self>) {
        if self.note_saves(cx) {
            self.back_up(cx);
        }
    }

    /// Waits for all the saves that are on their way.
    pub fn all_written(&self) -> impl Future<Output = ()> + use<> {
        let saves: Vec<_> = self.saves.iter().map(|save| save.written.clone()).collect();
        async move {
            for written in saves {
                written.await;
            }
        }
    }

    /// Takes note of the saves that are done. Tells whether there are any.
    fn note_saves(&mut self, cx: &mut Context<Self>) -> bool {
        let mut any = false;
        while let Some(save) = self.saves.front()
            && let Some(written) = save.written.clone().now_or_never()
            && let Some(save) = self.saves.pop_front()
        {
            any = true;
            if !written.is_safe {
                self.backup = Backup::Unknown;
            }
            let stamp = written.known.as_ref().and_then(|known| known.stamp);
            let is_new = self.path.as_ref() != Some(&written.path);
            if written.result.is_err() {
                if !is_new {
                    self.stamp = stamp;
                }
                continue;
            }
            self.document.saved(save.point);
            self.stamp = stamp;
            self.conflict = None;
            self.had_errors = false;
            if is_new {
                let first_line = self.document.text().line(0).into_owned();
                let language = language_for(&written.path, &first_line, cx);
                self.path = Some(written.path.clone());
                self.title = None;
                if !language.is_plain() && language.id != self.document.language().id {
                    self.set_language(language, cx);
                }
            }
            cx.emit(BufferEvent::Saved);
            cx.notify();
        }
        any
    }

    /// Whether this is the document for a file, or is about to be because it is
    /// being saved there.
    pub fn is_for(&self, path: &Path) -> bool {
        let is_here = self.path.as_deref() == Some(path);
        is_here || self.saves.iter().any(|save| save.path == path)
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

    /// Looks whether the file on disk is still the one that was read. Without
    /// unsaved changes the new contents simply replace the old ones, as one step
    /// that can be undone.
    pub fn check_disk(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        if !self.saves.is_empty() {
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
                if !this.saves.is_empty() || this.stamp != known {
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
            // Undoing everything would not lead to what is in the file now.
            self.document.mark_unsaved(Some(loaded.text));
            self.back_up_soon(cx);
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
        self.back_up(cx);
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
            language: (self.has_chosen_language).then(|| document.language().id.clone()),
            encoding: Some(document.encoding().name().to_owned()),
            line_ending: Some(document.line_ending().name().to_owned()),
            indent: Some((indent.width, indent.tabs)),
            bookmarks: document.bookmarks().collect(),
            marks: document.marks().iter().cloned().collect(),
            is_read_only: document.read_only,
        }
    }

    /// Takes over the identity of a document from the last session, so that it
    /// goes on using the same backup.
    pub fn adopt(&mut self, state: &DocumentState, backup: Option<Text>, cx: &mut Context<Self>) {
        self.id = state.id;
        let has_backup = backup.is_some();
        if self.path.is_none() {
            self.title = state.title.clone();
        }
        if let Some(text) = backup
            && text != *self.document.text()
        {
            let change = openpad_core::document::difference(self.document.text(), &text);
            self.change(change, cx);
            let changed_since = state.stamp != self.stamp.map(SavedStamp::from);
            if self.path.is_some() && changed_since {
                self.conflict = Some(Conflict::Changed);
            }
        }
        if let Some(language) = &state.language
            && let Some(language) = cx.state().registry.by_name(language)
        {
            self.choose_language(language, cx);
        }
        if self.path.is_none()
            && let Some(Ok(encoding)) = state.encoding.as_ref().map(|name| name.parse())
        {
            self.document.opened_as(encoding);
        }
        if let Some((width, tabs)) = state.indent {
            self.document
                .set_indent(openpad_core::document::Indent { width, tabs });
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
        // The text is what the backup says, or there is none.
        self.backup = match has_backup {
            true => Backup::Of(self.document.revision()),
            false => Backup::None,
        };
        // A backup of what is in the file by now is of no use.
        self.back_up(cx);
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
