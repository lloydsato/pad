//! Opening, saving and closing, comparing, and what is kept for next time.

use std::{
    ops::Range,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{
    App, AppContext, AsyncWindowContext, BorrowAppContext, Context, Entity, PathPromptOptions,
    PromptLevel, Subscription, Task, WeakEntity, Window, WindowHandle, WindowId,
};
use openpad_core::{
    Encoding, Text,
    command::{Command, Motion},
    editor::{Course, Outcome, Played, Times, count},
    session::WindowState,
    storage::{self, SaveError},
};

use super::{Content, Wish, Workspace, note_recent, restore::until_closed};
use crate::{
    buffer::Buffer,
    commands::{AppCommand as A, Do},
    compare::CompareView,
    editor::Run,
    macros::{self, Part},
    question, scripts,
    state::{self, AppState, State},
};

/// Where to go in a file once it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GoTo {
    /// Counted from one, as people do.
    Line(usize, usize),
    Range(Range<usize>),
    /// What a search found a while ago. The text may have changed since, so it
    /// comes with the line it was in.
    Found {
        line: usize,
        offset: usize,
        length: usize,
        snippet: String,
        /// Where the match starts in `snippet`.
        within: usize,
    },
}

impl GoTo {
    /// Where that is in a text as it is now.
    fn range(&self, text: &Text) -> Range<usize> {
        let clipped = |range: Range<usize>| {
            let end = text.clip(range.end.min(text.len()), openpad_core::Bias::Left);
            text.clip(range.start.min(end), openpad_core::Bias::Left)..end
        };
        match self {
            Self::Range(range) => clipped(range.clone()),
            Self::Line(line, column) => {
                let line = line.saturating_sub(1).min(text.last_line());
                let content = text.line(line);
                let within = content
                    .char_indices()
                    .nth(column.saturating_sub(1))
                    .map_or(content.len(), |(at, _)| at);
                let offset = text.line_start(line) + within;
                offset..offset
            }
            Self::Found {
                line,
                offset,
                length,
                snippet,
                within,
            } => {
                let is_there = |start: usize| {
                    let end = start + snippet.len();
                    end <= text.len()
                        && text.is_char_boundary(start)
                        && text.is_char_boundary(end)
                        && text.slice(start..end) == *snippet
                };
                let before = offset.checked_sub(*within);
                if before.is_some_and(is_there) {
                    return clipped(*offset..offset + length);
                }
                // The closest line that still reads the same.
                let last = text.last_line();
                let near = (0..2_000_usize).flat_map(|distance| {
                    let above = line.checked_sub(distance);
                    let below = (distance > 0).then_some(line + distance);
                    above.into_iter().chain(below)
                });
                for line in near.filter(|line| *line <= last) {
                    if let Some(at) = text.line(line).find(snippet.as_str()) {
                        let start = text.line_start(line) + at + within;
                        return clipped(start..start + length);
                    }
                }
                let start = text.line_start((*line).min(last));
                start..start
            }
        }
    }
}

/// How a file is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Keep,
    /// Just to look at, see [`super::Tab::is_preview`].
    Look,
    /// One that does not exist is made, once it is saved.
    Create,
}

/// What someone wanted to see, in this order. Files take a moment to be read,
/// and one that was asked for later may well be quicker. New tabs are in the
/// order of asking all the same, and what was asked for last is in front.
#[derive(Default)]
pub(super) struct Asked {
    /// The first is where it all began.
    steps: Vec<Step>,
    /// How many files are being read.
    reading: usize,
}

#[derive(Clone, Copy)]
struct Step {
    is_done: bool,
    /// New tabs of later steps go behind this one. There is none for a file
    /// that has a tab already, somewhere else: those that are opened together
    /// stay together.
    tab: Option<usize>,
}

impl Asked {
    /// Gives a number to a file that is about to be read, while there is this
    /// tab in front.
    fn for_file(&mut self, front: Option<usize>) -> usize {
        if self.reading == 0 {
            self.steps = vec![Step {
                is_done: true,
                tab: front,
            }];
        }
        self.reading += 1;
        self.steps.push(Step {
            is_done: false,
            tab: None,
        });
        self.steps.len() - 1
    }

    /// Someone went to a tab, which needs no reading.
    pub(super) fn for_tab(&mut self, id: usize) {
        if self.reading > 0 {
            self.steps.push(Step {
                is_done: true,
                tab: Some(id),
            });
        }
    }

    pub(super) fn is_done(&self) -> bool {
        self.reading == 0
    }

    /// Whether something that was asked for after a file is there already.
    fn is_late(&self, number: usize) -> bool {
        self.steps[number + 1..].iter().any(|step| step.is_done)
    }

    /// Where a new tab for a file goes among those that are there.
    fn place(&self, number: usize, tabs: &[super::Tab]) -> Option<usize> {
        let place = |step: &Step| tabs.iter().position(|tab| Some(tab.id) == step.tab);
        let (before, after) = self.steps.split_at(number);
        let before = before.iter().rev().find_map(place);
        before
            .map(|index| index + 1)
            .or_else(|| after.iter().find_map(place))
    }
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
        let path = real_path(path);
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
        self.read_and_show(path, then, How::Keep, window, cx);
    }

    /// The same for a file that may only be looked at.
    pub fn open_path_as(
        &mut self,
        path: PathBuf,
        then: Option<GoTo>,
        is_preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let how = if is_preview { How::Look } else { How::Keep };
        self.read_and_show(path, then, how, window, cx);
    }

    /// Opens a file from the command line, where naming one that does not exist
    /// yet is how to start it.
    pub(super) fn grant_file(&mut self, wish: Wish, window: &mut Window, cx: &mut Context<Self>) {
        self.read_wish(wish, How::Create, window, cx);
    }

    fn read_and_show(
        &mut self,
        path: PathBuf,
        then: Option<GoTo>,
        how: How,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wish = Wish {
            then,
            ..Wish::from(path)
        };
        self.read_wish(wish, how, window, cx);
    }

    fn read_wish(&mut self, wish: Wish, how: How, window: &mut Window, cx: &mut Context<Self>) {
        let Wish {
            path,
            then,
            waiting,
        } = wish;
        let number = self.asked.for_file(self.active_tab().map(|tab| tab.id));
        if let Some(buffer) = open_buffer(&path, cx) {
            self.asked.reading -= 1;
            note_recent(&path, false, cx);
            until_closed(&buffer, waiting, cx);
            self.show_opened(number, buffer, then, how, window, cx);
            return;
        }
        let follows = cx.settings().editor_config;
        let asked = path.clone();
        let work = cx.background_spawn(async move {
            // The same file must not be open under two names.
            let path = real_path(asked);
            let loaded = storage::open(&path, None, follows);
            (path, loaded)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (path, result) = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.asked.reading -= 1;
                if how == How::Look && this.asked.is_late(number) {
                    return;
                }
                let buffer = match (open_buffer(&path, cx), result) {
                    // Someone was quicker.
                    (Some(buffer), _) => buffer,
                    (None, Ok(loaded)) => Buffer::loaded(path.clone(), loaded, cx),
                    (None, Err(error))
                        if how == How::Create && error.kind() == std::io::ErrorKind::NotFound =>
                    {
                        Buffer::to_be_created(path.clone(), cx)
                    }
                    (None, Err(error)) => {
                        this.could_not_open(&path, &error, window, cx);
                        return;
                    }
                };
                note_recent(&path, false, cx);
                until_closed(&buffer, waiting, cx);
                this.show_opened(number, buffer, then, how, window, cx);
            });
        })
        .detach();
    }

    fn could_not_open(
        &mut self,
        path: &Path,
        error: &std::io::Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if error.kind() == std::io::ErrorKind::NotFound {
            cx.update_global(|state: &mut State, _| {
                state.session.recent_files.retain(|recent| recent != path);
            });
        }
        let name = path.file_name().unwrap_or(path.as_os_str());
        let message = format!(
            "“{}” could not be opened. {}",
            name.to_string_lossy(),
            storage::explain(error)
        );
        self.make_sure_something_is_open(window, cx);
        self.say(message, true, cx);
    }

    fn show_opened(
        &mut self,
        number: usize,
        buffer: Entity<Buffer>,
        then: Option<GoTo>,
        how: How,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_late = self.asked.is_late(number);
        let is_new = self.tab_of(&buffer).is_none();
        let index = self.asked.place(number, &self.tabs);
        let index = index.unwrap_or_else(|| self.after_active());
        let id = match how {
            How::Look => self.show_preview(buffer, index, window, cx),
            _ if !is_late => self.put_in_front(buffer, index, window, cx),
            // Something else is in front by now.
            _ => self
                .tab_of(&buffer)
                .unwrap_or_else(|| self.insert_tab(index, Content::Page(buffer), window, cx)),
        };
        self.asked.steps[number] = Step {
            is_done: true,
            tab: is_new.then_some(id),
        };
        if how != How::Look {
            self.keep_tab(id, cx);
        }
        if !is_late {
            self.go_there(then, window, cx);
        } else if let Some(then) = then
            && let Some(view) = self.view_for(self.active_pane, id, window, cx)
        {
            view.update(cx, |view, cx| {
                let range = then.range(&view.text(cx));
                view.go_to(range, window, cx);
            });
        }
        schedule_session_save(cx);
        cx.notify();
    }

    pub fn go_there(&mut self, then: Option<GoTo>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(then), Some(view)) = (then, self.active_view(cx)) else {
            return;
        };
        let range = then.range(&view.read(cx).text(cx));
        self.go_to(range, window, cx);
    }

    // ----- files and folders in the sidebar ------------------------------------------------------

    pub fn close_folder(&mut self, folder: &Path, cx: &mut Context<Self>) {
        self.folders.retain(|open| open != folder);
        self.sidebar.update(cx, |sidebar, cx| sidebar.reload(cx));
        schedule_session_save(cx);
        cx.notify();
    }

    /// Makes an empty file and opens it. The name may contain folders, which are
    /// made along with it.
    pub fn create_file(
        &mut self,
        folder: &Path,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = folder.join(name);
        let made = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::File::create_new(&path).map(drop));
        match made {
            Ok(()) => {
                self.sidebar.update(cx, |sidebar, cx| sidebar.reload(cx));
                self.open_path(path, None, window, cx);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                self.say(
                    format!("There is already something called “{name}”"),
                    true,
                    cx,
                );
            }
            Err(error) => self.say(storage::explain(&error), true, cx),
        }
    }

    pub fn create_folder(&mut self, folder: &Path, name: &str, cx: &mut Context<Self>) {
        let path = folder.join(name);
        if path.exists() {
            self.say(
                format!("There is already something called “{name}”"),
                true,
                cx,
            );
            return;
        }
        match std::fs::create_dir_all(&path) {
            Ok(()) => self.sidebar.update(cx, |sidebar, cx| sidebar.reload(cx)),
            Err(error) => self.say(storage::explain(&error), true, cx),
        }
    }

    /// Moves a file or folder to the trash, where it can be taken out again.
    pub fn trash(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        settle_saves(cx);
        let target = path.clone();
        let work = state::see_through(async move { move_to_trash(&target) }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let name = path.file_name().unwrap_or(path.as_os_str());
                let name = name.to_string_lossy();
                if let Err(message) = result {
                    let message = format!("“{name}” could not be moved to the trash: {message}");
                    this.say(message, true, cx);
                    return;
                }
                // Documents with changes of their own stay, and say what
                // happened to their files.
                let gone: Vec<usize> = this
                    .tabs
                    .iter()
                    .filter(|tab| {
                        tab.buffer().is_some_and(|buffer| {
                            let buffer = buffer.read(cx);
                            let is_in = |own: &PathBuf| own.starts_with(&path);
                            buffer.path.as_ref().is_some_and(is_in) && !buffer.needs_saving()
                        })
                    })
                    .map(|tab| tab.id)
                    .collect();
                for id in gone {
                    this.remove_tab(id, window, cx);
                }
                this.sidebar.update(cx, |sidebar, cx| sidebar.reload(cx));
                this.say(format!("Moved “{name}” to the trash"), false, cx);
            });
        })
        .detach();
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
        cx.spawn_in(window, async move |this, cx| match chosen.await {
            Ok(Ok(Some(path))) => {
                let real = cx.background_spawn(async move { real_path(path) });
                let path = real.await;
                let other = cx.update(|_, cx| open_buffer(&path, cx));
                let is_taken = other.is_ok_and(|other| other.is_some_and(|other| other != buffer));
                let saving = this.update_in(cx, |this, window, cx| match is_taken {
                    true => this.ask_for_another_place(buffer, &path, window, cx),
                    false => this.save_to(buffer, path, window, cx),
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
        })
    }

    /// Two documents for one file would take turns writing over each other.
    fn ask_for_another_place(
        &mut self,
        buffer: Entity<Buffer>,
        taken: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Task<bool> {
        let name = taken.file_name().unwrap_or(taken.as_os_str());
        let message = format!("“{}” is open already.", name.to_string_lossy());
        let detail = "Close it first, or save this document under another name.";
        let answers = ["Choose Another Name", "Cancel"];
        let answer = question::ask(PromptLevel::Info, &message, detail, &answers, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Some(0) {
                return false;
            }
            let asked = this.update_in(cx, |this, window, cx| this.ask_where(buffer, window, cx));
            match asked {
                Ok(asked) => asked.await,
                Err(_) => false,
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
        cx.spawn_in(window, async move |this, cx| match saving.await {
            Ok(()) => {
                let _ = this.update_in(cx, |this, window, cx| {
                    note_recent(&path, false, cx);
                    this.update_title(window, cx);
                    this.say("Saved", false, cx);
                });
                true
            }
            Err(error) if matches!(*error, SaveError::CannotEncode { .. }) => {
                let SaveError::CannotEncode {
                    encoding,
                    offsets,
                    count,
                } = &*error
                else {
                    return false;
                };
                let problem = (*encoding, offsets.clone(), *count);
                ask_about_encoding(this, buffer, path, problem, cx).await
            }
            Err(error) if matches!(*error, SaveError::Changed) => {
                // Shows what can be done about it. Saving again writes over it.
                let _ = this.update(cx, |this, cx| {
                    let name = path.file_name().unwrap_or(path.as_os_str());
                    let name = name.to_string_lossy();
                    let message = match buffer.read(cx).document.is_modified() {
                        true => format!("Another app changed “{name}”. It was not saved yet"),
                        false => format!("Another app changed “{name}”. It was read again"),
                    };
                    this.say(message, true, cx);
                    buffer.update(cx, |buffer, cx| buffer.check_disk(cx));
                });
                false
            }
            Err(error) => {
                let name = path.file_name().unwrap_or(path.as_os_str());
                let message = format!("“{}” could not be saved.", name.to_string_lossy());
                let detail = format!("{error}. Your text is safe here in the meantime.");
                let answer = this.update_in(cx, |_, window, cx| {
                    let answers = ["Save Somewhere Else", "OK"];
                    question::ask(
                        PromptLevel::Warning,
                        &message,
                        &detail,
                        &answers,
                        window,
                        cx,
                    )
                });
                let Ok(answer) = answer else { return false };
                if answer.await != Some(0) {
                    return false;
                }
                let asked =
                    this.update_in(cx, |this, window, cx| this.ask_where(buffer, window, cx));
                match asked {
                    Ok(asked) => asked.await,
                    Err(_) => false,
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

    /// Gives a file or folder another name. Documents that are open go on with
    /// it.
    pub fn rename_to(&mut self, old: &Path, name: &str, cx: &mut Context<Self>) {
        let name = name.trim();
        if name.is_empty() || name.contains(['/', '\\']) {
            self.say("That is not a file name", true, cx);
            return;
        }
        let new = old.with_file_name(name);
        if new == old {
            return;
        }
        // Where capitals make no difference, changing only those finds the file
        // itself.
        let is_same = || {
            let real = |path: &Path| storage::real_path(path).ok();
            real(&new).is_some() && real(&new) == real(old)
        };
        if new.exists() && !is_same() {
            self.say(
                format!("There is already something called “{name}”"),
                true,
                cx,
            );
            return;
        }
        let moved = |path: &Path| -> Option<PathBuf> {
            let rest = path.strip_prefix(old).ok()?;
            // Joining nothing would leave a slash at the end.
            Some(if rest.as_os_str().is_empty() {
                new.clone()
            } else {
                new.join(rest)
            })
        };
        // The file of a document can be gone, and its name still be taken.
        let taken = all_buffers(cx).into_iter().find_map(|buffer| {
            let path = buffer.read(cx).path.as_deref().and_then(moved)?;
            open_buffer(&path, cx)
                .is_some_and(|other| other != buffer)
                .then_some(path)
        });
        if let Some(taken) = taken {
            let name = taken.file_name().unwrap_or(taken.as_os_str());
            let name = name.to_string_lossy();
            self.say(format!("“{name}” is still open. Close it first"), true, cx);
            return;
        }
        settle_saves(cx);
        if let Err(error) = std::fs::rename(old, &new) {
            self.say(storage::explain(&error), true, cx);
            return;
        }
        for buffer in all_buffers(cx) {
            let path = buffer.read(cx).path.as_deref().and_then(moved);
            if let Some(path) = path {
                buffer.update(cx, |buffer, cx| buffer.moved_to(path, cx));
            }
        }
        for folder in &mut self.folders {
            if let Some(path) = moved(folder) {
                *folder = path;
            }
        }
        let _ = cx.state().versions.rename(old, &new);
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.tree.moved(&moved);
            sidebar.reload(cx);
        });
        schedule_session_save(cx);
        cx.notify();
    }

    // ----- closing ---------------------------------------------------------------------------------

    /// Closes a tab, asking first if something would be lost. Tells in the end
    /// whether it is closed.
    pub(super) fn close_tab(
        &mut self,
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        self.close_all_of(vec![id], window, cx)
    }

    /// The same for several at once, with one question for all of them.
    pub(super) fn close_tabs(
        &mut self,
        which: impl Fn(&super::Tab) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let tabs = self.tabs.iter().filter(|tab| which(tab));
        self.close_all_of(tabs.map(|tab| tab.id).collect(), window, cx)
    }

    fn close_all_of(
        &mut self,
        ids: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let Some(saved) = self.being_saved(&ids, cx) else {
            return self.close_or_ask(ids, window, cx);
        };
        cx.spawn_in(window, async move |this, cx| {
            saved.await;
            let close = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.close_or_ask(ids, window, cx)
            };
            match this.update_in(cx, close) {
                Ok(closing) => closing.await,
                Err(_) => false,
            }
        })
    }

    /// Waits for what is on its way from these tabs to the disk, so that nobody
    /// is asked about what was saved a moment ago. A slow disk gets some time,
    /// but not for ever.
    fn being_saved(&self, ids: &[usize], cx: &App) -> Option<impl Future<Output = ()> + use<>> {
        let buffers = ids.iter().filter_map(|id| self.tab(*id)?.buffer());
        let saves: Vec<_> = buffers
            .map(|buffer| buffer.read(cx))
            .filter(|buffer| buffer.is_saving() && buffer.needs_saving())
            .map(|buffer| Box::pin(buffer.all_written()))
            .collect();
        if saves.is_empty() || !cx.settings().confirm_close {
            return None;
        }
        let too_late = cx.background_executor().timer(Duration::from_secs(1));
        let all = futures::future::join_all(saves);
        Some(async move {
            futures::future::select(all, too_late).await;
        })
    }

    fn close_or_ask(
        &mut self,
        ids: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        for id in &ids {
            if let Some(buffer) = self.tab(*id).and_then(|tab| tab.buffer()) {
                buffer.update(cx, Buffer::catch_up);
            }
        }
        match ids.as_slice() {
            [id] => self.close_one(*id, window, cx),
            _ => self.close_several(ids, window, cx),
        }
    }

    fn close_one(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) -> Task<bool> {
        let Some(tab) = self.tab(id) else {
            return Task::ready(true);
        };
        let Some(buffer) = tab.buffer().cloned() else {
            self.remove_tab(id, window, cx);
            return Task::ready(true);
        };
        let is_elsewhere = buffer.read(cx).is_shown_twice();
        let needs_saving = buffer.read(cx).needs_saving();
        if !needs_saving || is_elsewhere || !cx.settings().confirm_close {
            self.forget_tab(id, window, cx);
            return Task::ready(true);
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
        let answer = question::ask(PromptLevel::Info, &message, detail, &answers, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let saves = match answer.await {
                Some(0) => true,
                Some(1) => false,
                _ => return false,
            };
            Self::close_answered(&this, vec![id], saves.then(|| vec![buffer]), cx).await
        })
    }

    /// Closes tabs after the question what is to happen with these documents.
    /// They are saved first, or what is in no file is lost.
    async fn close_answered(
        this: &WeakEntity<Self>,
        ids: Vec<usize>,
        to_save: Option<Vec<Entity<Buffer>>>,
        cx: &mut AsyncWindowContext,
    ) -> bool {
        for buffer in to_save.iter().flatten() {
            let saving =
                this.update_in(cx, |this, window, cx| this.save_buffer(buffer, window, cx));
            let Ok(saving) = saving else { return false };
            if !saving.await {
                return false;
            }
        }
        let close = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let mut all = true;
            for id in ids {
                // More can have been written while it was being saved.
                let goes_on = this.tab(id).and_then(|tab| tab.buffer()).is_some_and(|it| {
                    let buffer = it.read(cx);
                    to_save.is_some() && buffer.needs_saving() && !buffer.is_shown_twice()
                });
                if goes_on {
                    all = false;
                } else {
                    this.forget_tab(id, window, cx);
                }
            }
            all
        };
        this.update_in(cx, close).unwrap_or(false)
    }

    /// Closes a tab for good, but remembers it in case that was a mistake.
    pub(super) fn forget_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(buffer) = self.tab(id).and_then(|tab| tab.buffer()) {
            let state = buffer.read(cx);
            let closed = match &state.path {
                Some(path) => Some(ClosedTab::File(path.clone())),
                None if state.document.text().is_empty() => None,
                None => Some(ClosedTab::Note {
                    title: state.title.clone(),
                    text: state.document.text().clone(),
                }),
            };
            self.closed.extend(closed);
            if self.closed.len() > 30 {
                self.closed.remove(0);
            }
        }
        self.remove_tab(id, window, cx);
    }

    fn close_several(
        &mut self,
        ids: Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let unsaved: Vec<Entity<Buffer>> = self
            .tabs
            .iter()
            .filter(|tab| ids.contains(&tab.id))
            .filter_map(|tab| tab.buffer().cloned())
            .filter(|buffer| buffer.read(cx).needs_saving() && !buffer.read(cx).is_shown_twice())
            .collect();
        if unsaved.is_empty() || !cx.settings().confirm_close {
            for id in ids {
                self.forget_tab(id, window, cx);
            }
            return Task::ready(true);
        }
        let message = match unsaved.len() {
            1 => format!("“{}” has unsaved changes.", unsaved[0].read(cx).name()),
            number => format!(
                "{} unsaved changes.",
                count(number, "document has", "documents have")
            ),
        };
        let answer = question::ask(
            PromptLevel::Info,
            &message,
            "They will be lost if you don’t save.",
            &["Save All", "Don’t Save", "Cancel"],
            window,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let saves = match answer.await {
                Some(0) => true,
                Some(1) => false,
                _ => return false,
            };
            Self::close_answered(&this, ids, saves.then_some(unsaved), cx).await
        })
    }

    /// Closes the window. The last one takes nothing with it: its tabs and
    /// notes are back when OpenPad++ is opened again. Returns whether it may close
    /// right away.
    pub fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if open_windows(cx).len() <= 1 {
            let buffers = || self.tabs.iter().filter_map(|tab| tab.buffer());
            for buffer in buffers() {
                buffer.update(cx, |buffer, cx| buffer.back_up_now(cx));
            }
            let state = self.to_state(window, cx);
            save_session(Some((window.window_handle().window_id(), state)), true, cx);
            for buffer in buffers() {
                buffer.update(cx, Buffer::put_away);
            }
            return true;
        }
        let needs_asking = self.tabs.iter().any(|tab| {
            tab.buffer().is_some_and(|buffer| {
                buffer.read(cx).needs_saving() && !buffer.read(cx).is_shown_twice()
            })
        });
        if needs_asking && cx.settings().confirm_close {
            let closing = self.close_tabs(|_| true, window, cx);
            cx.spawn_in(window, async move |this, cx| {
                if closing.await {
                    let _ = this.update_in(cx, |this, window, _| {
                        // Another file may have come in the meantime.
                        if this.tabs.is_empty() {
                            window.remove_window();
                        }
                    });
                }
            })
            .detach();
            return false;
        }
        while let Some(tab) = self.tabs.last() {
            self.forget_tab(tab.id, window, cx);
        }
        true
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
                    let insert = Command::Insert(text.to_string());
                    macros::quietly(cx, |cx| {
                        view.update(cx, |view, cx| view.run(&insert, window, cx))
                    });
                }
                note.update(cx, |note, _| note.title = title);
            }
            None => self.say("No tab was closed since OpenPad++ was opened", true, cx),
        }
    }

    // ----- files that change -------------------------------------------------------------------------

    pub(super) fn check_files(&mut self, cx: &mut Context<Self>) {
        let checks_all = cx.settings().check_for_changes;
        let own = storage::real_path(&cx.state().settings_path).ok();
        for tab in &self.tabs {
            let Some(buffer) = tab.buffer() else {
                continue;
            };
            // The settings are written by OpenPad++ itself.
            let path = &buffer.read(cx).path;
            if checks_all || (path.is_some() && *path == own) {
                buffer.update(cx, |buffer, cx| buffer.check_disk(cx));
            }
        }
        if checks_all {
            self.sidebar.update(cx, |sidebar, cx| sidebar.check(cx));
        }
    }

    pub(super) fn toggle_follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_tab().map(|tab| tab.id) else {
            return;
        };
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        if tab.follows {
            tab.follows = false;
            schedule_session_save(cx);
            return;
        }
        self.run_in_text(&Run(Command::Move(Motion::DocumentEnd)), window, cx);
        self.follow(id, window, cx);
        schedule_session_save(cx);
    }

    /// Shows what others write at the end of a file as it comes in.
    pub(super) fn follow(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        let Some(buffer) = tab.buffer().cloned() else {
            return;
        };
        if std::mem::replace(&mut tab.follows, true) {
            return;
        }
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
                    let end = Command::Move(Motion::DocumentEnd);
                    macros::quietly(cx, |cx| view.run(&end, window, cx));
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
                Ok(loaded) => this.compare_text(loaded.text, "Saved file", buffer, window, cx),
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
        let old = Buffer::copy(old, language, title, cx);
        self.compare(old, buffer, window, cx);
    }

    fn compare(
        &mut self,
        left: Entity<Buffer>,
        right: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| CompareView::new(left, right, window, cx));
        let sides = view.read(cx).sides().clone();
        let listening = sides.map(|side| self.watch_view(&side, window, cx));
        view.update(cx, |view, _| view.keep(listening));
        self.show_compare(view, window, cx);
    }

    /// Compares an older version of the active document with how it is now.
    pub fn compare_with_version(
        &mut self,
        version: PathBuf,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(buffer) = self.active_buffer() else {
            return;
        };
        let title = title.to_owned();
        let encoding = buffer.read(cx).document.encoding();
        let work = cx.background_spawn(async move { storage::load(&version, Some(encoding)) });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(loaded) => this.compare_text(loaded.text, &title, buffer, window, cx),
                Err(error) => this.say(storage::explain(&error), true, cx),
            });
        })
        .detach();
    }

    // ----- encodings and odd characters ------------------------------------------------------------------

    /// Another encoding was chosen: either the file was read with the wrong one,
    /// or it is to be written differently.
    pub fn choose_encoding(
        &mut self,
        buffer: Entity<Buffer>,
        encoding: Encoding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (has_file, old, name, is_plain) = {
            let buffer = buffer.read(cx);
            let text = buffer.document.text();
            // Plain letters are the same bytes in nearly every encoding.
            let is_plain = text.len_chars() == text.len()
                && text.chunks(0..text.len()).all(str::is_ascii)
                && !buffer.had_errors;
            let old = buffer.document.encoding();
            (buffer.path.is_some(), old, buffer.name(), is_plain)
        };
        if encoding == old {
            return;
        }
        let convert = move |buffer: &Entity<Buffer>, cx: &mut App| {
            buffer.update(cx, |buffer, cx| {
                buffer.document.set_encoding(encoding);
                buffer.had_errors = false;
                cx.notify();
            });
        };
        if !has_file || is_plain {
            convert(&buffer, cx);
            return;
        }
        let answer = question::ask(
            PromptLevel::Info,
            &format!("Use {} for “{name}”?", encoding.name()),
            "Read the file again if it shows the wrong characters. Convert it to keep the text \
             as it is here and write it differently.",
            &["Read Again", "Convert", "Cancel"],
            window,
            cx,
        );
        cx.spawn(async move |_, cx| match answer.await {
            Some(0) => buffer.update(cx, |buffer, cx| buffer.reopen_as(encoding, cx)),
            Some(1) => cx.update(|cx| convert(&buffer, cx)),
            _ => {}
        })
        .detach();
    }

    /// Removes invisible characters and replaces lookalikes.
    pub fn clean_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.active_view(cx) else {
            return;
        };
        let text = view.read(cx).text(cx);
        let findings = openpad_core::inspect::findings(&text.to_string(), usize::MAX);
        let edits = openpad_core::inspect::clean_up(&text, &findings);
        let number = count(edits.len(), "character", "characters");
        view.update(cx, |view, cx| view.edit(edits, window, cx));
        self.say(format!("Cleaned up {number}"), false, cx);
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
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(other) = open_buffer(&path, cx) {
                    this.compare(other, buffer, window, cx);
                    return;
                }
                match loaded {
                    Ok(loaded) => {
                        let name = path.file_name().unwrap_or(path.as_os_str());
                        let name = name.to_string_lossy();
                        this.compare_text(loaded.text, &name, buffer, window, cx);
                    }
                    Err(error) => this.say(storage::explain(&error), true, cx),
                }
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
                let (left, right) = (left.clone(), right.clone());
                // Both are in the comparison, which can use all of the page.
                self.close_split(window, cx);
                self.compare(left, right, window, cx);
            }
            _ => self.say(
                "Split the window and show a different document on each side first",
                true,
                cx,
            ),
        }
    }

    /// Makes one side of a comparison like the other, in one place.
    pub(super) fn take_side(&mut self, from: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Content::Compare(view)) = self.active_tab().map(|tab| tab.content.clone()) else {
            return self.say("This is for comparisons", true, cx);
        };
        if !view.update(cx, |view, cx| view.take_side(from, window, cx)) {
            self.say(
                "There is no difference here that can be taken over",
                true,
                cx,
            );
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
            let options = openpad_core::export::Options {
                title: &title,
                tab_size,
                line_numbers: true,
                print,
            };
            openpad_core::export::html(&registry, &language, &text, &theme, &options)
        });
        if print {
            let path =
                std::env::temp_dir().join(format!("openpad-print-{}.html", std::process::id()));
            let url = file_url(&path);
            let write = async move { storage::write_atomically(&path, work.await.as_bytes()) };
            let write = state::see_through(write, cx);
            cx.spawn_in(window, async move |this, cx| {
                let written = write.await;
                let _ = this.update(cx, |this, cx| match written {
                    Ok(()) => {
                        cx.open_url(&url);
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
            let write = async move { storage::write_atomically(&path, work.await.as_bytes()) };
            let written = cx.update(|_, cx| state::see_through(write, cx));
            let Ok(written) = written else { return };
            let written = written.await;
            let _ = this.update(cx, |this, cx| match written {
                Ok(()) => this.say("Exported", false, cx),
                Err(error) => this.say(storage::explain(&error), true, cx),
            });
        })
        .detach();
    }

    // ----- macros and scripts ------------------------------------------------------------------------------

    pub fn play_macro(&mut self, times: Times, window: &mut Window, cx: &mut Context<Self>) {
        let Some(steps) = macros::last(cx) else {
            self.say("No macro was recorded yet", true, cx);
            return;
        };
        self.play(&steps, times, window, cx);
    }

    pub fn run_saved_macro(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        match macros::load(name, cx) {
            Ok(steps) => self.play(&steps, Times::Once, window, cx),
            Err(message) => self.say(message, true, cx),
        }
    }

    /// Plays steps back.
    fn play(
        &mut self,
        steps: &[macros::Step],
        times: Times,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if macros::recording(cx).is_some() {
            self.say("Finish recording the macro first", true, cx);
            return;
        }
        let Some(view) = self.active_view(cx) else {
            return;
        };
        let parts = macros::parts(steps);
        let played = match parts.as_slice() {
            [Part::Edits(commands)] => {
                view.update(cx, |view, cx| view.play(commands, times, window, cx))
            }
            parts => self.play_parts(parts, times, window, cx),
        };
        let outcome = played.outcome;
        match outcome.message {
            Some(message) if played.times == 0 || times == Times::Once => {
                self.say(message, outcome.failed, cx);
            }
            _ if times == Times::Once => {}
            _ => {
                let times = count(played.times, "time", "times");
                self.say(format!("Played {times}"), false, cx);
            }
        }
    }

    /// The same for a macro that does more than to change one text.
    fn play_parts(
        &mut self,
        parts: &[Part],
        times: Times,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Played {
        let commands = parts.iter().flat_map(|part| match part {
            Part::Edits(commands) => commands.as_slice(),
            _ => &[],
        });
        let course = Course::of(commands);
        let turns_tabs = parts
            .iter()
            .any(|part| matches!(part, Part::App(A::NextTab | A::PreviousTab)));
        let most = match times {
            Times::Once => 1,
            Times::Many(most) => most,
            // The end is where every tab had its turn.
            Times::ToTheEnd if turns_tabs => self.tabs.len(),
            Times::ToTheEnd => usize::MAX,
        };
        let mut buffers: Vec<Entity<Buffer>> = Vec::new();
        let mut played = Played::default();
        while played.times < most {
            let Some(first) = self.active_view(cx) else {
                break;
            };
            let place = first.read(cx).place(&course, cx);
            let mut is_done = false;
            for part in parts {
                if let Part::App(command) = part {
                    self.act(&Do(command.clone()), window, cx);
                    continue;
                }
                let Some(view) = self.active_view(cx) else {
                    continue;
                };
                // Undone in one step in every document.
                let buffer = view.read(cx).buffer.clone();
                if !buffers.contains(&buffer) {
                    let selections = view.read(cx).selections().clone();
                    buffer.update(cx, |buffer, _| {
                        let history = buffer.document.history_mut();
                        history.seal();
                        history.begin_group_from(selections);
                    });
                    buffers.push(buffer);
                }
                let result = view.update(cx, |view, cx| match part {
                    Part::Edits(commands) => view.play_part(commands, &course, times, window, cx),
                    Part::Snippet { text, before } => {
                        view.insert_snippet(text, *before, window, cx);
                        Ok(Outcome::default())
                    }
                    Part::Stop { back } => {
                        view.go_to_stop(*back, window, cx);
                        Ok(Outcome::default())
                    }
                    Part::App(_) => Ok(Outcome::default()),
                });
                match result {
                    Ok(outcome) => played.outcome = outcome,
                    Err(outcome) => {
                        played.outcome = outcome;
                        is_done = true;
                        // In the next tab it may find something again.
                        if !turns_tabs {
                            break;
                        }
                    }
                }
            }
            played.times += 1;
            let goes_on = || first.read(cx).goes_on(&course, &place, cx);
            if !turns_tabs && (is_done || times == Times::ToTheEnd && !goes_on()) {
                break;
            }
        }
        for buffer in buffers {
            buffer.update(cx, |buffer, _| buffer.document.history_mut().end_group());
        }
        played
    }

    pub fn run_script(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.active_view(cx) else {
            return;
        };
        let (input, revision) = {
            let view = view.read(cx);
            let buffer = view.buffer.read(cx);
            let document = &buffer.document;
            let (text, line_ending) = (document.text(), document.line_ending());
            let path = buffer.path.clone();
            let input = scripts::Input::new(text, line_ending, view.selections(), path);
            (input, document.revision())
        };
        let (running, work) = scripts::Running::start(name.to_owned(), input, cx);
        let (id, title) = (running.id(), running.title.clone());
        self.scripts.push(AtWork {
            running,
            is_shown: false,
            // Nobody is left who could use what it writes.
            _closed: cx.observe_release(&view, move |this, _, cx| {
                this.scripts.retain(|script| script.running.id() != id);
                cx.notify();
            }),
            _patience: cx.spawn(async move |this, cx| {
                // Most are done before anybody could read that they run.
                let patience = Duration::from_millis(400);
                cx.background_executor().timer(patience).await;
                let _ = this.update(cx, |this, cx| {
                    for script in &mut this.scripts {
                        script.is_shown |= script.running.id() == id;
                    }
                    cx.notify();
                });
            }),
        });
        let view = view.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let before = this.scripts.len();
                this.scripts.retain(|script| script.running.id() != id);
                let was_stopped = this.scripts.len() == before;
                let Some(view) = view.upgrade().filter(|_| !was_stopped) else {
                    return;
                };
                cx.notify();
                let edits = match result {
                    Ok(edits) => edits,
                    Err(message) => return this.say(message, true, cx),
                };
                if view.read(cx).buffer.read(cx).document.revision() != revision {
                    let message = "The text changed while the script ran, so nothing was replaced";
                    return this.say(message, true, cx);
                }
                let message = if edits.is_empty() {
                    format!("{title} changed nothing")
                } else {
                    format!("{title} is done")
                };
                view.update(cx, |view, cx| view.edit(edits, window, cx));
                this.say(message, false, cx);
            });
        })
        .detach();
    }

    /// Stops one script, with everything it started.
    pub fn stop_script(&mut self, id: usize, cx: &mut Context<Self>) {
        let at = self.scripts.iter().position(|it| it.running.id() == id);
        if let Some(at) = at {
            let script = self.scripts.remove(at);
            self.say(format!("{} was stopped", script.running.title), false, cx);
        }
    }

    pub fn stop_scripts(&mut self, cx: &mut Context<Self>) {
        let message = match self.scripts.as_slice() {
            [] => "No script is running".to_owned(),
            [script] => format!("{} was stopped", script.running.title),
            scripts => format!("{} scripts were stopped", scripts.len()),
        };
        self.scripts.clear();
        self.say(message, false, cx);
    }
}

/// A script that is running, until it is done or nobody wants it any more.
pub struct AtWork {
    pub running: scripts::Running,
    /// It takes long enough to say so.
    pub is_shown: bool,
    _closed: Subscription,
    _patience: Task<()>,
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
        question::ask(
            PromptLevel::Info,
            &message,
            "UTF-8 has every character there is. Nothing was written yet.",
            &["Save as UTF-8", "Show Them", "Cancel"],
            window,
            cx,
        )
    });
    let Ok(answer) = answer else { return false };
    match answer.await {
        Some(0) => {
            let saving = this.update_in(cx, |this, window, cx| {
                buffer.update(cx, |buffer, _| buffer.document.set_encoding(Encoding::Utf8));
                this.save_to(buffer, path, window, cx)
            });
            match saving {
                Ok(saving) => Box::pin(saving).await,
                Err(_) => false,
            }
        }
        Some(1) => {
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

/// Every document that is open, in all windows.
fn all_buffers(cx: &App) -> Vec<Entity<Buffer>> {
    let buffers = cx.state().buffers.iter();
    buffers
        .filter_map(|buffer| buffer.upgrade())
        .filter(|buffer| !buffer.read(cx).is_closed())
        .collect()
}

/// The document for a file, if it is open anywhere.
pub fn open_buffer(path: &Path, cx: &App) -> Option<Entity<Buffer>> {
    all_buffers(cx)
        .into_iter()
        .find(|buffer| buffer.read(cx).is_for(path))
}

/// Where a file really is, whatever links lead there. It need not exist yet.
fn real_path(path: PathBuf) -> PathBuf {
    if let Ok(path) = storage::real_path(&path) {
        return path;
    }
    let folder = path.parent().map(storage::real_path);
    match (folder, path.file_name()) {
        (Some(Ok(folder)), Some(name)) => folder.join(name),
        _ => path,
    }
}

pub fn open_windows(cx: &App) -> Vec<WindowHandle<Workspace>> {
    cx.windows()
        .into_iter()
        .filter_map(|window| window.downcast::<Workspace>())
        .collect()
}

/// Shows a file where the system shows files.
pub fn reveal(path: &Path, cx: &App) {
    // The platform for tests has no such thing.
    if !cfg!(test) {
        cx.reveal_path(path);
    }
}

// Tests leave nothing behind, so they have no use for it.
#[cfg(test)]
use trash as _;

#[cfg(test)]
fn move_to_trash(path: &Path) -> Result<(), String> {
    let done = match path.is_dir() {
        true => std::fs::remove_dir_all(path),
        false => std::fs::remove_file(path),
    };
    done.map_err(|error| error.to_string())
}

#[cfg(all(target_os = "macos", not(test)))]
fn move_to_trash(path: &Path) -> Result<(), String> {
    use trash::macos::{DeleteMethod, TrashContextExtMacos};
    // Asking the Finder to do it would need a permission of its own.
    let mut context = trash::TrashContext::new();
    context.set_delete_method(DeleteMethod::NsFileManager);
    context.delete(path).map_err(|error| error.to_string())
}

#[cfg(not(any(target_os = "macos", test)))]
fn move_to_trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|error| error.to_string())
}

// ----- the session --------------------------------------------------------------------------------

/// Writes down what is open, a moment from now, however often it is called
/// until then.
pub fn schedule_session_save(cx: &mut App) {
    let soon =
        |state: &mut State, is_due: bool| std::mem::replace(&mut state.saves_session, is_due);
    if cx.update_global(|state: &mut State, _| soon(state, true)) {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(900))
            .await;
        cx.update(|cx| {
            cx.update_global(|state: &mut State, _| soon(state, false));
            save_session(None, false, cx);
        });
    })
    .detach();
}

/// Writes down what is open. `known` is the state of a window that is being
/// changed right now and cannot be asked. Before quitting there is no time to
/// leave writing to the background.
fn save_session(known: Option<(WindowId, WindowState)>, at_once: bool, cx: &mut App) {
    // Half of what was open last time may still be on its way. Writing now
    // would forget the other half.
    if cx.state().restoring > 0 {
        return;
    }
    let mut windows = Vec::new();
    let mut ids = Vec::new();
    for window in open_windows(cx) {
        let state = match &known {
            Some((id, state)) if *id == window.window_id() => Ok(state.clone()),
            _ => window.update(cx, |workspace, window, cx| workspace.to_state(window, cx)),
        };
        let Ok(state) = state else { continue };
        ids.extend(state.tabs.iter().map(|tab| tab.document));
        windows.push(state);
    }
    // With every window closed the app goes on running on a Mac. What was open
    // last is what should come back.
    if windows.is_empty() {
        return;
    }
    let documents = all_buffers(cx)
        .iter()
        .map(|buffer| buffer.read(cx))
        .filter(|buffer| ids.contains(&buffer.id))
        .map(Buffer::to_state)
        .collect();
    let (store, session) = cx.update_global(|state: &mut State, _| {
        state.session.windows = windows;
        state.session.documents = documents;
        (state.store.clone(), state.session.clone())
    });
    let number = store.number();
    let write = move || {
        if let Err(error) = store.save(&session, number) {
            eprintln!("What is open could not be written down: {error}");
        }
    };
    if at_once {
        write();
    } else {
        cx.background_spawn(async move { write() }).detach();
    }
}

/// A path the way browsers want it.
fn file_url(path: &Path) -> String {
    let mut path = path.to_string_lossy().into_owned();
    let mut url = String::from("file://");
    if cfg!(windows) {
        path = path.replace('\\', "/");
        url.push('/');
    }
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte.into());
            }
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

/// Waits for the files that are being written, for what must not come in
/// between.
fn settle_saves(cx: &mut App) {
    state::wait_for_writing(cx);
    for buffer in all_buffers(cx) {
        buffer.update(cx, Buffer::catch_up);
    }
}

/// Saves everything that is needed to carry on next time. To be called when
/// the app ends and not before: a window that is busy with a click or a
/// shortcut cannot say what is open in it.
pub fn prepare_to_quit(cx: &mut App) {
    for window in open_windows(cx) {
        let _ = window.update(cx, |workspace, _, _| workspace.scripts.clear());
    }
    state::wait_for_writing(cx);
    for buffer in all_buffers(cx) {
        buffer.update(cx, |buffer, cx| buffer.back_up_now(cx));
    }
    save_session(None, true, cx);
    // Whoever waits for a file goes on with what was saved.
    cx.update_global(|state: &mut State, _| state.waiting.clear());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finding_a_search_result_again() {
        let found = GoTo::Found {
            line: 1,
            offset: 10,
            length: 3,
            snippet: "let one".into(),
            within: 4,
        };
        let text = Text::from("first\nlet one = 1;\n");
        assert_eq!(found.range(&text), 10..13);
        // Lines were added above it since.
        let text = Text::from("new\nnew\nfirst\n  let one = 1;\n");
        let range = found.range(&text);
        assert_eq!(text.slice(range.clone()), "one");
        assert_eq!(text.line_of(range.start), 3);
        // It is gone.
        let text = Text::from("first\nsecond");
        assert_eq!(found.range(&text), 6..6);
        assert_eq!(found.range(&Text::new()), 0..0);
    }

    #[test]
    fn paths_for_browsers() {
        let (path, url) = match cfg!(windows) {
            true => ("C:\\a b\\ü#1.html", "file:///C:/a%20b/%C3%BC%231.html"),
            false => ("/tmp/a b/ü#1.html", "file:///tmp/a%20b/%C3%BC%231.html"),
        };
        assert_eq!(file_url(Path::new(path)), url);
    }

    #[test]
    fn lines_and_columns_are_counted_from_one() {
        let text = Text::from("añb\ncd");
        assert_eq!(GoTo::Line(1, 1).range(&text), 0..0);
        assert_eq!(GoTo::Line(1, 3).range(&text), 3..3);
        assert_eq!(GoTo::Line(2, 99).range(&text), 7..7);
        assert_eq!(GoTo::Line(0, 0).range(&text), 0..0);
        assert_eq!(GoTo::Line(99, 1).range(&text), 5..5);
        assert_eq!(GoTo::Range(3..900).range(&text), 3..7);
    }
}
