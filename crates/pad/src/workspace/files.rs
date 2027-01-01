//! Opening, saving and closing, comparing, and what is kept for next time.

use std::{cell::Cell, ops::Range, path::PathBuf, time::Duration};

use gpui::{
    AnyWindowHandle, App, AppContext, AsyncWindowContext, BorrowAppContext, Context, Entity,
    PathPromptOptions, PromptLevel, WeakEntity, Window, WindowHandle,
};
use pad_core::{
    Encoding, Text,
    command::{Command, Motion},
    editor::count,
    session::Session,
    storage::{self, SaveError},
};

use super::{Workspace, note_recent};
use crate::{
    buffer::Buffer,
    commands::{AppCommand, Do, What},
    compare::CompareView,
    editor::Run,
    macros,
    state::{AppState, State},
};

/// Where to go in a file once it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GoTo {
    /// Counted from one, as people do.
    Line(usize, usize),
    Range(Range<usize>),
}

/// Enough to bring back a tab that was closed.
pub enum ClosedTab {
    File(PathBuf),
    Note { title: Option<String>, text: Text },
}

impl Workspace {
    // ----- opening -----------------------------------------------------------------------

    pub(super) fn ask_open(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder || cfg!(target_os = "macos"),
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = match paths.await {
                Ok(Ok(chosen)) => chosen,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.say(format!("No file dialog could be opened: {error}"), true, cx);
                    });
                    return;
                }
                Err(_) => return,
            };
            if let Some(paths) = chosen {
                let _ = this.update_in(cx, |this, window, cx| this.open_paths(paths, window, cx));
            }
        })
        .detach();
    }

    /// Opens files in tabs, and folders in the sidebar.
    pub fn open_paths(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        for path in paths {
            if path.is_dir() {
                self.open_folder(path, cx);
            } else {
                self.open_path(path, None, window, cx);
            }
        }
    }

    pub fn open_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        if !self.folders.contains(&path) {
            self.folders.push(path.clone());
        }
        note_recent(&path, true, cx);
        self.sidebar_open = true;
        self.sidebar.update(cx, |sidebar, cx| sidebar.reload(cx));
        schedule_session_save(cx);
        cx.notify();
    }

    /// Opens a file, or shows it if it is open already. Reading happens in the
    /// background.
    pub fn open_path(
        &mut self,
        path: PathBuf,
        then: Option<GoTo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        if let Some(buffer) = open_buffer(&path, cx) {
            self.show_buffer(buffer, window, cx);
            self.go_there(then, window, cx);
            return;
        }
        let reading = path.clone();
        let work = cx.background_spawn(async move { storage::load(&reading, None) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(loaded) => {
                    // Someone may have been quicker.
                    let buffer = open_buffer(&path, cx)
                        .unwrap_or_else(|| Buffer::loaded(path.clone(), loaded, cx));
                    note_recent(&path, false, cx);
                    this.show_buffer(buffer, window, cx);
                    this.go_there(then, window, cx);
                }
                Err(error) => {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    let message = format!(
                        "{} could not be opened. {}",
                        name.to_string_lossy(),
                        storage::explain(&error)
                    );
                    this.say(message, true, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn go_there(
        &mut self,
        then: Option<GoTo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(then), Some(view)) = (then, self.active_view(cx)) else {
            return;
        };
        let range = {
            let text = view.read(cx).text(cx);
            match then {
                GoTo::Range(range) => {
                    let end = text.clip(range.end.min(text.len()), pad_core::Bias::Left);
                    text.clip(range.start.min(end), pad_core::Bias::Left)..end
                }
                GoTo::Line(line, column) => {
                    let line = line.saturating_sub(1).min(text.last_line());
                    let content = text.line(line);
                    let within = content
                        .char_indices()
                        .nth(column.saturating_sub(1))
                        .map_or(content.len(), |(at, _)| at);
                    let offset = text.line_start(line) + within;
                    offset..offset
                }
            }
        };
        self.go_to(range, window, cx);
    }

    // ----- saving ------------------------------------------------------------------------------

    pub(super) fn save_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(buffer) = self.active_buffer() {
            self.save_buffer(&buffer, window, cx).detach();
        }
    }

    /// Saves a document, asking for a place if it has none. Tells whether it
    /// was saved in the end.
    pub(super) fn save_buffer(
        &mut self,
        buffer: &Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Task<bool> {
        match buffer.read(cx).path.clone() {
            Some(path) => self.save_to(buffer.clone(), path, window, cx),
            None => self.ask_where(buffer.clone(), window, cx),
        }
    }

    pub(super) fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(buffer) = self.active_buffer() {
            self.ask_where(buffer, window, cx).detach();
        }
    }

    pub(super) fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let buffers: Vec<Entity<Buffer>> = self
            .tabs
            .iter()
            .filter_map(|tab| tab.buffer())
            .filter(|buffer| {
                let buffer = buffer.read(cx);
                buffer.path.is_some() && buffer.needs_saving()
            })
            .cloned()
            .collect();
        for buffer in buffers {
            self.save_buffer(&buffer, window, cx).detach();
        }
    }

    fn ask_where(
        &mut self,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Task<bool> {
        let (folder, name) = {
            let state = buffer.read(cx);
            match &state.path {
                Some(path) => (
                    path.parent().map(PathBuf::from),
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned()),
                ),
                None => (self.folders.first().cloned(), None),
            }
        };
        let name = name.unwrap_or_else(|| {
            let state = buffer.read(cx);
            let language = state.document.language();
            let registry = &cx.state().registry;
            let extension = registry
                .extensions(&language.id)
                .first()
                .map_or("txt", String::as_str);
            let title = state.name().replace(['/', '\\', ':'], "-");
            format!("{title}.{extension}")
        });
        let folder = folder
            .or_else(dirs::document_dir)
            .or_else(dirs::home_dir)
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            match chosen.await {
                Ok(Ok(Some(path))) => {
                    let saving = this.update_in(cx, |this, window, cx| {
                        this.save_to(buffer, path, window, cx)
                    });
                    match saving {
                        Ok(saving) => saving.await,
                        Err(_) => false,
                    }
                }
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.say(format!("No file dialog could be opened: {error}"), true, cx);
                    });
                    false
                }
                _ => false,
            }
        })
    }

    fn save_to(
        &mut self,
        buffer: Entity<Buffer>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Task<bool> {
        let saving = buffer.update(cx, |buffer, cx| buffer.save(path.clone(), cx));
        cx.spawn_in(window, async move |this, cx| {
            match saving.await {
                Ok(()) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        note_recent(&path, false, cx);
                        this.update_title(window, cx);
                        this.say("Saved", false, cx);
                    });
                    true
                }
                Err(SaveError::CannotEncode {
                    encoding,
                    offsets,
                    count,
                }) => {
                    let problem = (encoding, offsets, count);
                    ask_about_encoding(this, buffer, path, problem, cx).await
                }
                Err(error) => {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    let message = format!("“{}” could not be saved.", name.to_string_lossy());
                    let detail = format!("{error}. Your text is safe here in the meantime.");
                    let answer = this.update_in(cx, |_, window, cx| {
                        window.prompt(
                            PromptLevel::Warning,
                            &message,
                            Some(&detail),
                            &["Save Somewhere Else", "OK"],
                            cx,
                        )
                    });
                    let Ok(answer) = answer else { return false };
                    if answer.await != Ok(0) {
                        return false;
                    }
                    let asked = this.update_in(cx, |this, window, cx| {
                        this.ask_where(buffer, window, cx)
                    });
                    match asked {
                        Ok(asked) => asked.await,
                        Err(_) => false,
                    }
                }
            }
        })
    }

    pub(super) fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.active_buffer() else {
            return;
        };
        let (path, encoding) = {
            let buffer = buffer.read(cx);
            (buffer.path.clone(), buffer.document.encoding())
        };
        let Some(path) = path else {
            self.say("This note has no file yet", true, cx);
            return;
        };
        let work = cx.background_spawn(async move { storage::load(&path, Some(encoding)) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(loaded) => {
                    buffer.update(cx, |buffer, cx| buffer.take_from_disk(loaded, cx));
                    this.say("Reloaded. Undo brings your version back.", false, cx);
                    this.update_title(window, cx);
                }
                Err(error) => this.say(storage::explain(&error), true, cx),
            });
        })
        .detach();
    }

    pub(super) fn rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.active_buffer() else {
            return;
        };
        let Some(old) = buffer.read(cx).path.clone() else {
            self.save_as(window, cx);
            return;
        };
        self.open_palette(crate::palette::Mode::Rename(old), window, cx);
    }

    /// Gives the file of the active document another name.
    pub fn rename_to(&mut self, old: &std::path::Path, name: &str, cx: &mut Context<Self>) {
        let name = name.trim();
        if name.is_empty() || name.contains(['/', '\\']) {
            self.say("That is not a file name", true, cx);
            return;
        }
        let new = old.with_file_name(name);
        if new == old {
            return;
        }
        if new.exists() {
            self.say(format!("There is already a file called “{name}”"), true, cx);
            return;
        }
        if let Err(error) = std::fs::rename(old, &new) {
            self.say(storage::explain(&error), true, cx);
            return;
        }
        let _ = cx.state().versions.rename(old, &new);
        if let Some(buffer) = open_buffer(old, cx) {
            buffer.update(cx, |buffer, cx| buffer.moved_to(new, cx));
        }
        self.sidebar.update(cx, |sidebar, cx| sidebar.reload(cx));
        schedule_session_save(cx);
        cx.notify();
    }

    // ----- closing ---------------------------------------------------------------------------------

    /// Closes a tab, asking first if something would be lost.
    pub(super) fn close_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        let Some(buffer) = tab.buffer().cloned() else {
            self.remove_tab(id, window, cx);
            return;
        };
        let is_elsewhere = is_shown_elsewhere(&buffer, cx.entity_id(), cx);
        let needs_saving = buffer.read(cx).needs_saving();
        if !needs_saving || is_elsewhere || !cx.settings().confirm_close {
            self.forget_tab(id, window, cx);
            return;
        }
        let (name, is_note) = {
            let buffer = buffer.read(cx);
            (buffer.name(), buffer.is_note())
        };
        let (message, detail, answers) = if is_note {
            (
                format!("Do you want to save the note “{name}”?"),
                "It is in no file yet.",
                ["Save…", "Delete Note", "Cancel"],
            )
        } else {
            (
                format!("Do you want to save the changes to “{name}”?"),
                "They will be lost if you don’t.",
                ["Save", "Don’t Save", "Cancel"],
            )
        };
        let answer = window.prompt(PromptLevel::Info, &message, Some(detail), &answers, cx);
        cx.spawn_in(window, async move |this, cx| {
            let should_close = match answer.await {
                Ok(0) => {
                    let saving = this.update_in(cx, |this, window, cx| {
                        this.save_buffer(&buffer, window, cx)
                    });
                    match saving {
                        Ok(saving) => saving.await,
                        Err(_) => false,
                    }
                }
                Ok(1) => true,
                _ => false,
            };
            if should_close {
                let _ = this.update_in(cx, |this, window, cx| this.forget_tab(id, window, cx));
            }
        })
        .detach();
    }

    /// Closes a tab for good, but remembers it in case that was a mistake.
    fn forget_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(buffer) = self.tab(id).and_then(|tab| tab.buffer()) {
            let is_elsewhere = is_shown_elsewhere(buffer, cx.entity_id(), cx);
            let state = buffer.read(cx);
            let closed = match &state.path {
                Some(path) => Some(ClosedTab::File(path.clone())),
                None if state.document.text().is_empty() => None,
                None => Some(ClosedTab::Note {
                    title: state.title.clone(),
                    text: state.document.text().clone(),
                }),
            };
            if !is_elsewhere {
                cx.state().store.forget_backup(state.id);
            }
            self.closed.extend(closed);
            if self.closed.len() > 30 {
                self.closed.remove(0);
            }
        }
        self.remove_tab(id, window, cx);
    }

    pub(super) fn close_tabs(
        &mut self,
        which: impl Fn(&super::Tab) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<usize> = self
            .tabs
            .iter()
            .filter(|tab| which(tab))
            .map(|tab| tab.id)
            .collect();
        let unsaved: Vec<Entity<Buffer>> = self
            .tabs
            .iter()
            .filter(|tab| ids.contains(&tab.id))
            .filter_map(|tab| tab.buffer().cloned())
            .filter(|buffer| {
                buffer.read(cx).needs_saving() && !is_shown_elsewhere(buffer, cx.entity_id(), cx)
            })
            .collect();
        if unsaved.is_empty() || !cx.settings().confirm_close {
            for id in ids {
                self.forget_tab(id, window, cx);
            }
            return;
        }
        if let [id] = ids.as_slice() {
            self.close_tab(*id, window, cx);
            return;
        }
        let message = match unsaved.len() {
            1 => format!("“{}” has unsaved changes.", unsaved[0].read(cx).name()),
            number => format!(
                "{} unsaved changes.",
                count(number, "document has", "documents have")
            ),
        };
        let answer = window.prompt(
            PromptLevel::Info,
            &message,
            Some("They will be lost if you don’t save."),
            &["Save All", "Don’t Save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            match answer.await {
                Ok(0) => {
                    for buffer in unsaved {
                        let saving = this.update_in(cx, |this, window, cx| {
                            this.save_buffer(&buffer, window, cx)
                        });
                        let Ok(saving) = saving else { return };
                        if !saving.await {
                            return;
                        }
                    }
                }
                Ok(1) => {}
                _ => return,
            }
            let _ = this.update_in(cx, |this, window, cx| {
                for id in ids {
                    this.forget_tab(id, window, cx);
                }
            });
        })
        .detach();
    }

    /// Closes the window. The last one takes nothing with it: its tabs and
    /// notes are back when Pad is opened again. Returns whether it may close
    /// right away.
    pub fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if open_windows(cx).len() <= 1 {
            for tab in &self.tabs {
                if let Some(buffer) = tab.buffer() {
                    buffer.update(cx, |buffer, cx| buffer.back_up_now(cx));
                }
            }
            let state = self.to_state(window, cx);
            save_session_with(Some((window.window_handle(), state)), cx);
            return true;
        }
        let needs_asking = self.tabs.iter().any(|tab| {
            tab.buffer().is_some_and(|buffer| {
                buffer.read(cx).needs_saving() && !is_shown_elsewhere(buffer, cx.entity_id(), cx)
            })
        });
        if !needs_asking || !cx.settings().confirm_close {
            return true;
        }
        self.close_tabs(|_| true, window, cx);
        self.closes_when_empty(window, cx);
        false
    }

    fn closes_when_empty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            // Gives up after a minute, by when someone has chosen to stay.
            for _ in 0..600 {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let Ok(is_empty) = this.read_with(cx, |this, _| this.tabs.is_empty()) else {
                    return;
                };
                if is_empty {
                    let _ = this.update_in(cx, |_, window, _| window.remove_window());
                    return;
                }
            }
        })
        .detach();
    }

    pub(super) fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_close(window, cx) {
            window.remove_window();
        }
    }

    pub(super) fn reopen_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.closed.pop() {
            Some(ClosedTab::File(path)) => self.open_path(path, None, window, cx),
            Some(ClosedTab::Note { title, text }) => {
                let note = Buffer::note(cx);
                self.show_buffer(note.clone(), window, cx);
                if let Some(view) = self.active_view(cx) {
                    view.update(cx, |view, cx| {
                        let insert = Command::Insert(text.to_string());
                        view.run(&insert, window, cx);
                    });
                }
                note.update(cx, |note, _| note.title = title);
            }
            None => self.say("No tab was closed since Pad was opened", true, cx),
        }
    }

    // ----- files that change -------------------------------------------------------------------------

    pub(super) fn check_files(&mut self, cx: &mut Context<Self>) {
        if !cx.settings().check_for_changes {
            return;
        }
        for tab in &self.tabs {
            if let Some(buffer) = tab.buffer() {
                buffer.update(cx, |buffer, cx| buffer.check_disk(cx));
            }
        }
        self.sidebar.update(cx, |sidebar, cx| sidebar.check(cx));
    }

    pub(super) fn toggle_follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_tab().map(|tab| tab.id) else {
            return;
        };
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.follows = !tab.follows;
        if !tab.follows {
            return;
        }
        let Some(buffer) = tab.buffer().cloned() else {
            return;
        };
        self.run_in_text(&Run(Command::Move(Motion::DocumentEnd)), window, cx);
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let goes_on = this.update_in(cx, |this, window, cx| {
                    if !this.tab(id).is_some_and(|tab| tab.follows) {
                        return false;
                    }
                    let length = buffer.read(cx).document.text().len();
                    buffer.update(cx, |buffer, cx| buffer.check_disk(cx));
                    this.follow_end(id, length, window, cx);
                    true
                });
                if !matches!(goes_on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Keeps the caret at the end, unless someone moved it away to read.
    fn follow_end(
        &mut self,
        id: usize,
        length: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let views: Vec<_> = self
            .panes
            .iter()
            .flat_map(|pane| &pane.views)
            .filter(|(tab, ..)| *tab == id)
            .map(|(_, view, _)| view.clone())
            .collect();
        for view in views {
            view.update(cx, |view, cx| {
                let was_at_end = view.followed.replace(length);
                let head = view.selections().primary().head;
                if was_at_end.is_some_and(|before| head >= before) && head < length {
                    view.run(&Command::Move(Motion::DocumentEnd), window, cx);
                }
            });
        }
    }

    // ----- comparing ----------------------------------------------------------------------------------

    pub(super) fn compare_with_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.active_buffer() else {
            return;
        };
        let (path, encoding) = {
            let buffer = buffer.read(cx);
            (buffer.path.clone(), buffer.document.encoding())
        };
        let Some(path) = path else {
            self.say("This note has no file to compare with", true, cx);
            return;
        };
        let work = cx.background_spawn(async move { storage::load(&path, Some(encoding)) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(loaded) => this.compare_text(loaded.text, "On disk", buffer, window, cx),
                Err(error) => this.say(storage::explain(&error), true, cx),
            });
        })
        .detach();
    }

    /// Compares an older text with a document that can go on being edited.
    pub fn compare_text(
        &mut self,
        old: Text,
        title: &str,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let language = buffer.read(cx).document.language().clone();
        let old = Buffer::of_text(old, language, title, cx);
        old.update(cx, |old, _| old.document.read_only = true);
        self.compare(old, buffer, window, cx);
    }

    fn compare(
        &mut self,
        left: Entity<Buffer>,
        right: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity();
        let view = cx.new(|cx| CompareView::new(left, right, window, cx));
        view.update(cx, |view, cx| view.report_to(&this, window, cx));
        self.show_compare(view, window, cx);
    }

    pub(super) fn compare_with_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.active_buffer() else {
            return;
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Compare".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let reading = path.clone();
            let loaded = cx
                .background_spawn(async move { storage::load(&reading, None) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match loaded {
                Ok(loaded) => {
                    let other = open_buffer(&path, cx)
                        .unwrap_or_else(|| Buffer::loaded(path.clone(), loaded, cx));
                    this.compare(other, buffer, window, cx);
                }
                Err(error) => this.say(storage::explain(&error), true, cx),
            });
        })
        .detach();
    }

    pub(super) fn compare_with_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        match (self.active_buffer(), text) {
            (Some(buffer), Some(text)) => {
                self.compare_text(Text::from(text), "Clipboard", buffer, window, cx);
            }
            (Some(_), None) => self.say("There is no text on the clipboard", true, cx),
            _ => {}
        }
    }

    pub(super) fn compare_sides(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let buffers: Vec<Entity<Buffer>> = self
            .panes
            .iter()
            .filter_map(|pane| self.tab(pane.tab?)?.buffer().cloned())
            .collect();
        match buffers.as_slice() {
            [left, right] if left != right => {
                self.compare(left.clone(), right.clone(), window, cx);
            }
            _ => self.say(
                "Split the window and show a different document on each side first",
                true,
                cx,
            ),
        }
    }

    // ----- exporting ------------------------------------------------------------------------------------

    /// Writes the document as a web page with its colours. Printing goes the
    /// same way: the browser knows how to.
    pub(super) fn export(&mut self, print: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.active_buffer() else {
            return;
        };
        let (text, language, name) = {
            let buffer = buffer.read(cx);
            (
                buffer.document.text().clone(),
                buffer.document.language().clone(),
                buffer.name(),
            )
        };
        let state = cx.state();
        let registry = state.registry.clone();
        let theme = state.themes.get(&state.settings.light_theme, false).clone();
        let tab_size = buffer.read(cx).document.indent().width;
        let title = name.to_string();
        let work = cx.background_spawn(async move {
            let options = pad_core::export::Options {
                title: &title,
                tab_size,
                line_numbers: true,
                print,
            };
            pad_core::export::html(&registry, &language, &text, &theme, &options)
        });
        if print {
            cx.spawn_in(window, async move |this, cx| {
                let page = work.await;
                let path = std::env::temp_dir().join(format!("pad-print-{}.html", std::process::id()));
                let written = storage::write_atomically(&path, page.as_bytes());
                let _ = this.update(cx, |this, cx| match written {
                    Ok(()) => {
                        cx.open_url(&format!("file://{}", path.display()));
                        this.say("Your browser opens to print it", false, cx);
                    }
                    Err(error) => this.say(storage::explain(&error), true, cx),
                });
            })
            .detach();
            return;
        }
        let folder = buffer
            .read(cx)
            .path
            .as_ref()
            .and_then(|path| path.parent())
            .map(PathBuf::from)
            .or_else(dirs::document_dir)
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&folder, Some(&format!("{name}.html")));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let written = storage::write_atomically(&path, work.await.as_bytes());
            let _ = this.update(cx, |this, cx| match written {
                Ok(()) => this.say("Exported", false, cx),
                Err(error) => this.say(storage::explain(&error), true, cx),
            });
        })
        .detach();
    }

    // ----- macros and scripts ------------------------------------------------------------------------------

    pub(super) fn play_macro(&mut self, times: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(steps) = macros::last(cx) else {
            self.say("No macro was recorded yet", true, cx);
            return;
        };
        self.play(&steps, times, window, cx);
    }

    pub(super) fn run_saved_macro(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match macros::load(name, cx) {
            Ok(steps) => self.play(&steps, 1, window, cx),
            Err(message) => self.say(message, true, cx),
        }
    }

    /// Plays steps back. Zero times means until the end of the document or until
    /// a step cannot be done.
    pub fn play(
        &mut self,
        steps: &[macros::Step],
        times: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.active_view(cx) else {
            return;
        };
        let buffer = view.read(cx).buffer.clone();
        buffer.update(cx, |buffer, _| {
            let history = buffer.document.history_mut();
            history.seal();
            history.begin_group();
        });
        let most = if times == 0 { 100_000 } else { times };
        let mut played = 0;
        'playing: while played < most {
            let (before, lines) = {
                let view = view.read(cx);
                let text = view.text(cx);
                (view.selections().primary().head, text.line_count())
            };
            for step in steps {
                match step {
                    macros::Step::Edit(command) => {
                        let outcome = view.update(cx, |view, cx| view.run(command, window, cx));
                        if outcome.failed && times != 1 {
                            break 'playing;
                        }
                    }
                    macros::Step::App(id) => {
                        if let Some(entry) = crate::commands::find(id)
                            && let What::App(command) = &entry.what
                            && *command != AppCommand::PlayMacro
                        {
                            window.dispatch_action(Box::new(Do(command.clone())), cx);
                        }
                    }
                }
            }
            played += 1;
            let (head, text) = {
                let view = view.read(cx);
                (view.selections().primary().head, view.text(cx))
            };
            // Without getting anywhere it would go on for ever.
            let is_stuck = head <= before && text.line_count() >= lines;
            if times == 0 && (is_stuck || head >= text.len()) {
                break;
            }
        }
        buffer.update(cx, |buffer, _| buffer.document.history_mut().end_group());
        if times != 1 {
            self.say(format!("Played {}", count(played, "time", "times")), false, cx);
        }
    }

    pub(super) fn run_script(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.active_view(cx) else {
            return;
        };
        let input = {
            let view = view.read(cx);
            let text = view.text(cx);
            let path = view.buffer.read(cx).path.clone();
            macros::ScriptInput::new(&text, view.selections(), path)
        };
        let revision = view.read(cx).buffer.read(cx).document.revision();
        let (folder, name) = (macros::scripts_folder(cx), name.to_owned());
        let title = name.clone();
        let work = cx.background_spawn(async move { macros::run_script(&folder, &name, &input) });
        self.say(format!("Running {title}…"), false, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let edits = match result {
                    Ok(edits) => edits,
                    Err(message) => return this.say(message, true, cx),
                };
                let is_same = view.read(cx).buffer.read(cx).document.revision() == revision;
                if !is_same {
                    let message = "The text changed while the script ran, so nothing was replaced";
                    return this.say(message, true, cx);
                }
                let has_edits = !edits.is_empty();
                view.update(cx, |view, cx| view.edit(edits, window, cx));
                let message = if has_edits {
                    format!("{title} is done")
                } else {
                    format!("{title} is done and changed nothing")
                };
                this.say(message, false, cx);
            });
        })
        .detach();
    }
}

/// Some characters do not exist in the encoding of the file.
async fn ask_about_encoding(
    this: WeakEntity<Workspace>,
    buffer: Entity<Buffer>,
    path: PathBuf,
    (encoding, offsets, number): (Encoding, Vec<usize>, usize),
    cx: &mut AsyncWindowContext,
) -> bool {
    let message = format!(
        "{} cannot be saved as {}.",
        count(number, "character", "characters"),
        encoding.name()
    );
    let answer = this.update_in(cx, |_, window, cx| {
        window.prompt(
            PromptLevel::Info,
            &message,
            Some("UTF-8 has every character there is. Nothing was written yet."),
            &["Save as UTF-8", "Show Them", "Cancel"],
            cx,
        )
    });
    let Ok(answer) = answer else { return false };
    match answer.await {
        Ok(0) => {
            let saving = this.update_in(cx, |this, window, cx| {
                buffer.update(cx, |buffer, _| buffer.document.set_encoding(Encoding::Utf8));
                this.save_to(buffer, path, window, cx)
            });
            match saving {
                Ok(saving) => Box::pin(saving).await,
                Err(_) => false,
            }
        }
        Ok(1) => {
            let _ = this.update_in(cx, |this, window, cx| {
                let text = buffer.read(cx).document.text().clone();
                let ranges: Vec<Range<usize>> = offsets
                    .iter()
                    .map(|&offset| offset..text.next_grapheme(offset))
                    .collect();
                this.show_buffer(buffer, window, cx);
                if let Some(first) = ranges.first() {
                    this.go_to(first.clone(), window, cx);
                }
                this.select_ranges(&ranges, window, cx);
            });
            false
        }
        _ => false,
    }
}

/// The document for a file, if it is open anywhere.
pub fn open_buffer(path: &std::path::Path, cx: &App) -> Option<Entity<Buffer>> {
    let open = cx.state().buffers.iter().filter_map(|buffer| buffer.upgrade());
    open.into_iter()
        .find(|buffer| buffer.read(cx).path.as_deref() == Some(path))
}

/// Whether another window or tab shows a document as well.
fn is_shown_elsewhere(buffer: &Entity<Buffer>, here: gpui::EntityId, cx: &App) -> bool {
    open_windows(cx).iter().any(|window| {
        window
            .entity(cx)
            .is_ok_and(|other| {
                other.entity_id() != here
                    && other
                        .read(cx)
                        .tabs
                        .iter()
                        .any(|tab| tab.buffer() == Some(buffer))
            })
    })
}

pub fn open_windows(cx: &App) -> Vec<WindowHandle<Workspace>> {
    cx.windows()
        .into_iter()
        .filter_map(|window| window.downcast::<Workspace>())
        .collect()
}

thread_local! {
    static IS_SCHEDULED: Cell<bool> = const { Cell::new(false) };
}

/// Writes down what is open, a moment from now, however often it is called
/// until then.
pub fn schedule_session_save(cx: &mut App) {
    if IS_SCHEDULED.replace(true) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(900))
            .await;
        IS_SCHEDULED.set(false);
        cx.update(|cx| save_session_with(None, cx));
    })
    .detach();
}

/// Writes down what is open. `known` is the state of a window that is being
/// changed right now and cannot be asked.
fn save_session_with(
    known: Option<(AnyWindowHandle, pad_core::session::WindowState)>,
    cx: &mut App,
) {
    let mut windows = Vec::new();
    let mut ids = Vec::new();
    for window in open_windows(cx) {
        if let Some((handle, state)) = &known
            && handle.window_id() == window.window_id()
        {
            windows.push(state.clone());
            if let Ok(workspace) = window.entity(cx) {
                ids.extend(buffer_ids(&workspace, cx));
            }
            continue;
        }
        let state = window.update(cx, |workspace, window, cx| workspace.to_state(window, cx));
        if let Ok(state) = state {
            windows.push(state);
        }
        if let Ok(workspace) = window.entity(cx) {
            ids.extend(buffer_ids(&workspace, cx));
        }
    }
    // With every window closed the app goes on running on a Mac. What was open
    // last is what should come back.
    if windows.is_empty() {
        return;
    }
    let documents = cx
        .state()
        .buffers
        .iter()
        .filter_map(|buffer| buffer.upgrade())
        .filter(|buffer| ids.contains(&buffer.read(cx).id))
        .map(|buffer| buffer.read(cx).to_state())
        .collect();
    let (store, session) = cx.update_global(|state: &mut State, _| {
        state.session.windows = windows;
        state.session.documents = documents;
        (state.store.clone(), state.session.clone())
    });
    write_session(&store, &session);
}

fn buffer_ids(workspace: &Entity<Workspace>, cx: &App) -> Vec<u64> {
    let tabs = &workspace.read(cx).tabs;
    tabs.iter()
        .filter_map(|tab| tab.buffer())
        .map(|buffer| buffer.read(cx).id)
        .collect()
}

fn write_session(store: &pad_core::session::Store, session: &Session) {
    if let Err(error) = store.save(session) {
        eprintln!("The session could not be saved: {error}");
    }
}

/// Saves everything that is needed to carry on next time, then leaves.
pub fn quit(cx: &mut App) {
    prepare_to_quit(cx);
    cx.quit();
}

pub fn prepare_to_quit(cx: &mut App) {
    let buffers: Vec<_> = cx
        .state()
        .buffers
        .iter()
        .filter_map(|buffer| buffer.upgrade())
        .collect();
    for buffer in buffers {
        buffer.update(cx, |buffer, cx| buffer.back_up_now(cx));
    }
    save_session_with(None, cx);
}
