//! Opening windows, and bringing back the ones that were open last time.

use std::{collections::HashMap, path::PathBuf, rc::Rc, time::Duration};

use gpui::{
    App, AppContext, AsyncApp, BorrowAppContext, Bounds, Context, Entity, Focusable, Pixels, Task,
    TitlebarOptions, Window, WindowBounds, WindowDecorations, WindowHandle, WindowOptions, point,
    px, size,
};
use openpad_core::{
    Text,
    session::{DocumentState, PaneState, TabState, ViewState, WindowState},
    storage::{self, Loaded},
};

use super::{Content, GoTo, Pane, Workspace, files, schedule_session_save, sidebar::Section};
use crate::{
    buffer::{Buffer, BufferEvent},
    commands::{AppCommand, Do},
    editor::EditorView,
    frame,
    instance::Done,
    state::{AppState, State},
};

/// How long to wait for files, which may be on a disk that does not answer.
const PATIENCE: Duration = Duration::from_secs(4);

const USUAL_SIZE: (f32, f32) = (1180.0, 780.0);

/// A file to open, and where to go in it.
#[derive(Clone)]
pub struct Wish {
    pub path: PathBuf,
    pub then: Option<GoTo>,
    /// Another program waits until it is closed again.
    pub waiting: Option<Rc<Done>>,
}

impl From<PathBuf> for Wish {
    fn from(path: PathBuf) -> Self {
        Self {
            path,
            then: None,
            waiting: None,
        }
    }
}

/// What is known about a document from last time.
struct Kept {
    state: DocumentState,
    loaded: Option<Loaded>,
    backup: Option<Text>,
}

/// Opens everything that was open last time, and then `wishes`. Windows are
/// there at once; what is in them follows as soon as it was read.
pub fn restore(wishes: Vec<Wish>, cx: &mut App) {
    let session = cx.state().session.clone();
    let strays = cx.state().store.stray_backups(&session);
    let comes_back = cx.settings().restore_windows;
    // Unsaved text comes back in any case.
    let documents: Vec<DocumentState> = session
        .documents
        .iter()
        .filter(|document| comes_back || document.has_backup)
        .cloned()
        .collect();
    if documents.is_empty() && strays.is_empty() {
        let state = session.windows.first().map(|window| WindowState {
            tabs: Vec::new(),
            panes: Vec::new(),
            folders: if comes_back {
                window.folders.clone()
            } else {
                Vec::new()
            },
            ..window.clone()
        });
        open_with(state, wishes, cx);
        return;
    }

    cx.update_global(|state: &mut State, _| {
        state.restoring += 1;
        state.wishes.extend(wishes);
    });
    let windows = if comes_back && !session.windows.is_empty() {
        session.windows.clone()
    } else {
        vec![WindowState {
            tabs: documents
                .iter()
                .map(|document| TabState {
                    document: document.id,
                    ..TabState::default()
                })
                .collect(),
            ..session.windows.first().cloned().unwrap_or_default()
        }]
    };
    let opening: Vec<_> = windows
        .iter()
        .map(|state| open_window(Some(state), cx))
        .collect();
    let reading: Vec<Task<Kept>> = documents
        .into_iter()
        .map(|document| read(document, cx))
        .collect();
    let store = cx.state().store.clone();
    let strays = cx.background_spawn(async move {
        strays
            .into_iter()
            .filter_map(|id| Some((id, store.backup(id)?)))
            .collect::<Vec<(u64, Text)>>()
    });
    cx.spawn(async move |cx| {
        let mut handles = Vec::new();
        for window in opening {
            handles.extend(window.await.ok());
        }
        let mut kept = Vec::new();
        for reading in reading {
            kept.push(reading.await);
        }
        let strays = strays.await;
        fill_in(windows, handles, kept, strays, cx);
    })
    .detach();
}

/// Reads a file and the copy of its unsaved text. Gives up on a file after a
/// while.
fn read(state: DocumentState, cx: &App) -> Task<Kept> {
    let store = cx.state().store.clone();
    let id = state.id;
    let backup = cx.background_spawn(async move { store.backup(id) });
    let encoding = state.encoding.as_ref().and_then(|name| name.parse().ok());
    let follows = cx.settings().editor_config;
    let file = state.path.clone().map(|path| {
        cx.background_spawn(async move { storage::open(&path, encoding, follows).ok() })
    });
    let executor = cx.background_executor().clone();
    cx.background_spawn(async move {
        let loaded = match file {
            Some(file) => {
                let too_late = executor.timer(PATIENCE);
                match futures::future::select(file, too_late).await {
                    futures::future::Either::Left((loaded, _)) => loaded,
                    futures::future::Either::Right(_) => None,
                }
            }
            None => None,
        };
        Kept {
            state,
            loaded,
            backup: backup.await,
        }
    })
}

fn fill_in(
    windows: Vec<WindowState>,
    handles: Vec<WindowHandle<Workspace>>,
    kept: Vec<Kept>,
    strays: Vec<(u64, Text)>,
    cx: &mut AsyncApp,
) {
    let mut lost = Vec::new();
    let mut buffers: HashMap<u64, Entity<Buffer>> = HashMap::new();
    let mut found = Vec::new();
    cx.update(|cx| {
        for document in kept {
            let (id, path) = (document.state.id, document.state.path.clone());
            match bring_back(document, cx) {
                Some(buffer) => {
                    buffers.insert(id, buffer);
                }
                None => lost.extend(path),
            }
        }
        for (id, text) in strays {
            if text.is_empty() {
                continue;
            }
            let state = DocumentState {
                id,
                has_backup: true,
                ..DocumentState::default()
            };
            let note = Buffer::note(cx);
            note.update(cx, |note, cx| {
                let title = note.title.clone();
                note.adopt(&DocumentState { title, ..state }, Some(text), cx);
            });
            found.push(note);
        }
    });
    for (handle, state) in handles.iter().zip(&windows) {
        let _ = handle.update(cx, |workspace, window, cx| {
            workspace.fill(state, &buffers, window, cx);
        });
    }
    cx.update(|cx| {
        let wishes = arrived(cx);
        let Some(front) = front_window(cx).or(handles.first().copied()) else {
            return;
        };
        let _ = front.update(cx, |workspace, window, cx| {
            let number = found.len();
            for note in found {
                workspace.show_buffer(note, window, cx);
            }
            if number > 0 {
                let notes = openpad_core::editor::count(number, "note", "notes");
                workspace.say(format!("Brought back {notes} from before"), false, cx);
            }
            if let Some(first) = lost.first() {
                let name = first.file_name().unwrap_or(first.as_os_str());
                let name = name.to_string_lossy();
                let message = match lost.len() {
                    1 => format!("“{name}” is not where it was"),
                    number => format!("“{name}” and {} more are not where they were", number - 1),
                };
                workspace.say(message, true, cx);
                // Reopening a closed tab tries again.
                let lost = lost.into_iter().map(files::ClosedTab::File);
                workspace.closed.extend(lost);
            }
            workspace.grant(wishes, window, cx);
            workspace.make_sure_something_is_open(window, cx);
        });
        schedule_session_save(cx);
    });
}

/// Makes a document of what is left of it, if anything is.
fn bring_back(kept: Kept, cx: &mut App) -> Option<Entity<Buffer>> {
    let Kept {
        state,
        loaded,
        backup,
    } = kept;
    let buffer = match (&state.path, loaded) {
        (Some(path), Some(loaded)) => Buffer::loaded(path.clone(), loaded, cx),
        (Some(path), None) => {
            // The file is gone, but what was written in it is not.
            Buffer::of_lost_file(path.clone(), backup.clone()?, cx)
        }
        (None, _) => {
            // An empty note has no backup, and is as good as new.
            Buffer::note_called(state.title.clone(), cx)
        }
    };
    buffer.update(cx, |buffer, cx| {
        let conflict = buffer.conflict;
        buffer.adopt(&state, backup, cx);
        if conflict.is_some() {
            buffer.conflict = conflict;
        }
        buffer.document.read_only |= state.is_read_only;
    });
    Some(buffer)
}

/// A window is there. Gives back the files that were asked for meanwhile.
fn arrived(cx: &mut App) -> Vec<Wish> {
    cx.update_global(|state: &mut State, _| {
        state.restoring -= 1;
        std::mem::take(&mut state.wishes)
    })
}

/// Opens a window for files, or an empty one.
fn open_with(state: Option<WindowState>, mut wishes: Vec<Wish>, cx: &mut App) {
    // What is asked for until the window is there goes into it, not into one
    // more window.
    cx.update_global(|state: &mut State, _| state.restoring += 1);
    let opening = open_window(state.as_ref(), cx);
    cx.spawn(async move |cx| {
        let opened = opening.await;
        wishes.extend(cx.update(arrived));
        let Ok(handle) = opened else {
            return;
        };
        let _ = handle.update(cx, |workspace, window, cx| {
            if let Some(state) = &state {
                workspace.fill(state, &HashMap::new(), window, cx);
            }
            workspace.grant(wishes, window, cx);
            workspace.make_sure_something_is_open(window, cx);
        });
    })
    .detach();
}

/// Opens another window, with an empty note in it unless there is something
/// else to show.
pub fn open_new_window(wishes: Vec<Wish>, cx: &mut App) {
    open_with(None, wishes, cx);
}

/// Makes a note of text that comes from another program. Without any it is one
/// to write on.
pub fn open_text(text: String, waiting: Option<Rc<Done>>, cx: &mut App) {
    let note = (!text.is_empty() || waiting.is_some()).then(|| Buffer::note(cx));
    if let Some(note) = &note {
        note.update(cx, |note, cx| {
            let end = note.document.text().len();
            note.change_by(vec![openpad_core::Edit::new(0..end, text)], cx);
        });
        until_closed(note, waiting, cx);
    }
    let show =
        move |workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            match note {
                Some(note) => workspace.show_buffer(note, window, cx),
                None => workspace.show_empty_note(window, cx),
            }
            window.activate_window();
        };
    if let Some(front) = front_window(cx) {
        let _ = front.update(cx, show);
        return;
    }
    let opening = open_window(None, cx);
    cx.spawn(async move |cx| {
        if let Ok(window) = opening.await {
            let _ = window.update(cx, show);
        }
    })
    .detach();
}

/// Does something in the window that is in front, or in a new one.
pub fn act_in_front(command: AppCommand, cx: &mut App) {
    if !command.works_without_window() {
        return;
    }
    let act = move |_: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
        window.activate_window();
        window.dispatch_action(Box::new(Do(command)), cx);
    };
    if let Some(front) = front_window(cx) {
        let _ = front.update(cx, act);
        return;
    }
    if cx.state().restoring > 0 {
        return;
    }
    let opening = open_window(None, cx);
    cx.spawn(async move |cx| {
        if let Ok(window) = opening.await {
            let _ = window.update(cx, |workspace, window, cx| {
                workspace.is_loading = false;
                act(workspace, window, cx);
            });
        }
    })
    .detach();
}

/// Lets go of whoever is waiting for a document once it is closed.
pub(super) fn until_closed(buffer: &Entity<Buffer>, waiting: Option<Rc<Done>>, cx: &mut App) {
    let Some(waiting) = waiting else {
        return;
    };
    let id = buffer.entity_id();
    cx.update_global(|state: &mut State, _| state.waiting.push((id, waiting)));
    let let_go = move |cx: &mut App| {
        cx.update_global(|state: &mut State, _| state.waiting.retain(|(waits, _)| *waits != id));
    };
    // Something may hold on to a document for longer than it is open. But what
    // was saved last has to be in the file.
    cx.subscribe(buffer, move |buffer, event, cx| {
        if matches!(event, BufferEvent::Closed) {
            let written = buffer.read(cx).all_written();
            cx.spawn(async move |cx| {
                written.await;
                cx.update(let_go);
            })
            .detach();
        }
    })
    .detach();
    cx.observe_release(buffer, move |_, cx| let_go(cx)).detach();
}

/// Opens files that come from the system or the command line: in the window in
/// front or in one of their own, depending on the settings.
pub fn open_from_outside(wishes: Vec<Wish>, cx: &mut App) {
    let goes_apart = !cx.settings().open_in_tabs && !wishes.is_empty();
    // A window that has nothing but an untouched note in it may as well be used.
    let is_free = front_window(cx).is_some_and(|window| {
        let is_untouched = window.update(cx, |workspace, _, cx| workspace.is_untouched(cx));
        is_untouched.unwrap_or(false)
    });
    if goes_apart && !is_free {
        open_new_window(wishes, cx);
    } else {
        open_files(wishes, cx);
    }
}

/// Opens files in the window that is in front.
pub fn open_files(wishes: Vec<Wish>, cx: &mut App) {
    if cx.state().restoring > 0 {
        cx.update_global(|state: &mut State, _| state.wishes.extend(wishes));
        return;
    }
    let Some(front) = front_window(cx) else {
        // Without a window, what was open last comes back along with it.
        restore(wishes, cx);
        return;
    };
    let _ = front.update(cx, |workspace, window, cx| {
        window.activate_window();
        workspace.grant(wishes, window, cx);
    });
}

/// The window that is or was in front.
pub fn front_window(cx: &App) -> Option<WindowHandle<Workspace>> {
    let active = cx
        .active_window()
        .and_then(|window| window.downcast::<Workspace>());
    let stacked = || {
        cx.window_stack()?
            .into_iter()
            .find_map(|window| window.downcast::<Workspace>())
    };
    active
        .or_else(stacked)
        .or_else(|| files::open_windows(cx).last().copied())
}

/// Where a window goes: where it was, if that is still on a screen.
fn place(state: Option<&WindowState>, cx: &App) -> WindowBounds {
    let usual = || {
        let bounds = Bounds::centered(None, frame::around(USUAL_SIZE.0, USUAL_SIZE.1), cx);
        // A little to the side of the window in front, not exactly on it.
        let has_others = !files::open_windows(cx).is_empty();
        match cx.state().place.filter(|_| has_others) {
            Some(front) => Bounds::new(front.origin + point(px(24.0), px(24.0)), front.size),
            None => bounds,
        }
    };
    let bounds = state
        .and_then(|state| state.bounds)
        .map(|[left, top, width, height]| {
            Bounds::new(
                point(px(left), px(top)),
                size(px(width.max(420.0)), px(height.max(300.0))),
            )
        })
        .and_then(|bounds| {
            let screens = cx.displays();
            let screens = screens.iter().map(|it| (it.bounds(), it.visible_bounds()));
            // Wayland tells no app where its windows are.
            match cx.compositor_name() {
                "Wayland" => Some(no_larger_than_all(bounds, screens)),
                _ => still_on_a_screen(bounds, &screens.collect::<Vec<_>>()),
            }
        })
        .unwrap_or_else(usual);
    match state {
        Some(state) if state.is_fullscreen => WindowBounds::Fullscreen(bounds),
        Some(state) if state.is_maximized => WindowBounds::Maximized(bounds),
        _ => WindowBounds::Windowed(bounds),
    }
}

/// A screen, and what of it is not covered by the system's bars.
type Screen = (Bounds<Pixels>, Bounds<Pixels>);

/// Where a window was, if it can still be reached there. One that came from a
/// larger screen is made to fit.
fn still_on_a_screen(window: Bounds<Pixels>, screens: &[Screen]) -> Option<Bounds<Pixels>> {
    let bar = Bounds::new(window.origin, size(window.size.width, px(40.0)));
    let (_, free) = screens.iter().find(|(screen, _)| {
        let seen = screen.intersect(&bar);
        seen.size.width > px(120.0) && seen.size.height > px(20.0)
    })?;
    // It may reach over to another screen.
    let ends_on = |(screen, _): &Screen| screen.contains(&window.bottom_right());
    let fitting = window.size.min(&free.size);
    if fitting == window.size || screens.iter().any(ends_on) {
        // If it hangs out at the side, someone put it there.
        return Some(window);
    }
    let last = free.bottom_right() - point(fitting.width, fitting.height);
    Some(Bounds::new(
        window.origin.max(&free.origin).min(&last),
        fitting,
    ))
}

/// Makes a window fit on the largest screen, for where it cannot be known on
/// which one it will be.
fn no_larger_than_all(
    window: Bounds<Pixels>,
    screens: impl Iterator<Item = Screen>,
) -> Bounds<Pixels> {
    let largest = screens.map(|(_, free)| free.size).reduce(|a, b| a.max(&b));
    let size = largest.map_or(window.size, |largest| window.size.min(&largest));
    Bounds::new(window.origin, size)
}

pub fn open_window(
    state: Option<&WindowState>,
    cx: &mut App,
) -> Task<gpui::Result<WindowHandle<Workspace>>> {
    let bounds = place(state, cx);
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(frame::around(420.0, 300.0)),
        titlebar: Some(TitlebarOptions {
            title: Some("OpenPad++".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(18.0), px(19.0))),
        }),
        // The title bar is drawn by the window itself.
        app_owns_titlebar_drag: true,
        window_decorations: Some(WindowDecorations::Client),
        window_background: frame::background(),
        app_id: Some(crate::APP_ID.to_owned()),
        ..WindowOptions::default()
    };
    frame::open(options, cx, |window, cx| {
        window.on_window_should_close(cx, |window, cx| {
            match window.root::<Workspace>().flatten() {
                Some(workspace) => {
                    workspace.update(cx, |workspace, cx| workspace.may_close(window, cx))
                }
                None => true,
            }
        });
        let workspace = gpui::AppContext::new(cx, |cx| Workspace::new(window, cx));
        let focus = workspace.focus_handle(cx);
        window.focus(&focus, cx);
        workspace
    })
}

impl Workspace {
    /// What has to be written down to get this window back.
    pub fn to_state(&self, window: &Window, cx: &App) -> WindowState {
        let bounds = window.window_bounds();
        let numbers = |bounds: Bounds<Pixels>| {
            [
                bounds.origin.x,
                bounds.origin.y,
                bounds.size.width,
                bounds.size.height,
            ]
            .map(f32::from)
        };
        let id_of = |tab: usize| {
            let buffer = self.tab(tab)?.buffer()?;
            Some(buffer.read(cx).id)
        };
        let sidebar = self.sidebar.read(cx);
        WindowState {
            bounds: Some(numbers(bounds.get_bounds())),
            display: None,
            is_maximized: matches!(bounds, WindowBounds::Maximized(_)),
            is_fullscreen: matches!(bounds, WindowBounds::Fullscreen(_)),
            folders: self.folders.clone(),
            expanded: sidebar.tree.expanded.iter().cloned().collect(),
            tabs: self
                .tabs
                .iter()
                .filter_map(|tab| {
                    Some(TabState {
                        document: id_of(tab.id)?,
                        is_pinned: tab.is_pinned,
                        follows: tab.follows,
                    })
                })
                .collect(),
            panes: self
                .panes
                .iter()
                .map(|pane| PaneState {
                    document: pane.tab.and_then(id_of),
                    views: pane
                        .views
                        .iter()
                        .filter_map(|(tab, view, _)| {
                            Some(view_state(id_of(*tab)?, view.read(cx), cx))
                        })
                        .collect(),
                })
                .collect(),
            active_pane: self.active_pane,
            is_split_down: self.split_down,
            split: Some(self.split),
            sidebar: self.sidebar_open.then(|| sidebar.section.name().to_owned()),
            sidebar_width: Some(self.sidebar_width),
            results_height: Some(self.results_height),
        }
    }

    /// Puts everything back into a window that was just opened.
    fn fill(
        &mut self,
        state: &WindowState,
        buffers: &HashMap<u64, Entity<Buffer>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.folders = state
            .folders
            .iter()
            .filter(|folder| folder.is_dir())
            .cloned()
            .collect();
        self.sidebar_open = state.sidebar.is_some() || state.sidebar_width.is_none();
        if let Some(width) = state.sidebar_width {
            self.sidebar_width = width.clamp(180.0, 520.0);
        }
        if let Some(height) = state.results_height {
            self.results_height = height.clamp(96.0, 1200.0);
        }
        self.sidebar.update(cx, |sidebar, _| {
            sidebar.tree.expanded = state.expanded.iter().cloned().collect();
            if let Some(section) = &state.sidebar {
                sidebar.section = Section::parse(section);
            }
        });
        // The folders are read by the sidebar, which asks this window for them.
        let sidebar = self.sidebar.clone();
        window.defer(cx, move |_, cx| {
            sidebar.update(cx, |sidebar, cx| sidebar.reload(cx));
        });

        let mut tabs: HashMap<u64, usize> = HashMap::new();
        for tab in &state.tabs {
            let Some(buffer) = buffers.get(&tab.document) else {
                continue;
            };
            let end = self.tabs.len();
            let id = self.insert_tab(end, Content::Page(buffer.clone()), window, cx);
            if let Some(added) = self.tab_mut(id) {
                added.is_pinned = tab.is_pinned;
            }
            tabs.insert(tab.document, id);
            if tab.follows {
                self.follow(id, window, cx);
            }
        }
        let count = state.panes.len().clamp(1, 2);
        while self.panes.len() < count {
            self.panes.push(Pane {
                tab: None,
                views: Vec::new(),
            });
        }
        self.split_down = state.is_split_down;
        self.split = state.split.unwrap_or(0.5).clamp(0.15, 0.85);
        for (index, pane) in state.panes.iter().take(count).enumerate() {
            for view in &pane.views {
                if let Some(&id) = tabs.get(&view.document) {
                    self.show_in_pane(index, id, window, cx);
                    if let Some(shown) = self.view_in(index, cx) {
                        shown.update(cx, |shown, cx| restore_view(shown, view, window, cx));
                    }
                }
            }
            let tab = pane
                .document
                .and_then(|document| tabs.get(&document).copied());
            match tab.or_else(|| self.neighbour(index, 0)) {
                Some(tab) => self.show_in_pane(index, tab, window, cx),
                None => self.panes[index].tab = None,
            }
        }
        if self.panes[0].tab.is_none()
            && let Some(first) = self.neighbour(0, 0)
        {
            self.show_in_pane(0, first, window, cx);
        }
        // Two sides with nothing in them are of no use.
        if self.tabs.is_empty() {
            self.panes.truncate(1);
        }
        self.active_pane = state.active_pane.min(self.panes.len() - 1);
        self.is_loading = false;
        self.focus_text(window, cx);
        self.update_title(window, cx);
        cx.notify();
    }

    fn grant(&mut self, wishes: Vec<Wish>, window: &mut Window, cx: &mut Context<Self>) {
        for wish in wishes {
            if wish.path.is_dir() {
                self.open_folder(wish.path, cx);
            } else {
                self.grant_file(wish, window, cx);
            }
        }
    }

    /// Whether there is nothing here but an empty note.
    fn is_untouched(&self, cx: &App) -> bool {
        let is_empty_note = |tab: &super::Tab| {
            let buffer = tab.buffer().map(|buffer| buffer.read(cx));
            buffer.is_some_and(|buffer| buffer.is_note() && buffer.document.text().is_empty())
        };
        self.folders.is_empty() && self.tabs.iter().all(is_empty_note)
    }

    /// A window that is opened without anything to show gets an empty note.
    pub(super) fn make_sure_something_is_open(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_loading = false;
        if self.tabs.is_empty() && self.asked.is_done() {
            let note = Buffer::note(cx);
            self.show_buffer(note, window, cx);
        }
        cx.notify();
    }
}

fn view_state(document: u64, view: &EditorView, cx: &App) -> ViewState {
    let mut state = ViewState {
        document,
        scroll: view.top_line(cx),
        folds: view
            .editor
            .display()
            .folds()
            .iter()
            .map(|fold| (fold.first, fold.last))
            .collect(),
        wrap: view.wrap,
        ..ViewState::default()
    };
    state.keep_selections(view.selections());
    state
}

fn restore_view(
    view: &mut EditorView,
    state: &ViewState,
    window: &mut Window,
    cx: &mut Context<EditorView>,
) {
    let text = view.text(cx);
    let folds = state.restored_folds(&text);
    view.editor.display_mut().fold(&text, folds);
    view.wrap = state.wrap;
    view.select(state.restored_selections(&text), window, cx);
    view.set_top_line(state.scroll, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    #[test]
    fn windows_come_back_where_they_can_be_reached() {
        let laptop = (
            area(0.0, 0.0, 1440.0, 900.0),
            area(0.0, 25.0, 1440.0, 790.0),
        );
        let second = (
            area(1440.0, 0.0, 2560.0, 1440.0),
            area(1440.0, 0.0, 2560.0, 1400.0),
        );
        let usual = area(130.0, 60.0, 1180.0, 740.0);
        assert_eq!(still_on_a_screen(usual, &[laptop]), Some(usual));
        // Pushed aside on purpose.
        let aside = area(1200.0, 300.0, 600.0, 400.0);
        assert_eq!(still_on_a_screen(aside, &[laptop]), Some(aside));
        // The other screen is gone, and the window with it.
        let away = area(1900.0, 100.0, 2000.0, 1200.0);
        assert_eq!(still_on_a_screen(away, &[laptop, second]), Some(away));
        assert_eq!(still_on_a_screen(away, &[laptop]), None);
        // It was on a larger screen.
        let large = area(300.0, 200.0, 2000.0, 700.0);
        assert_eq!(
            still_on_a_screen(large, &[laptop]),
            Some(area(0.0, 115.0, 1440.0, 700.0))
        );
        let high = area(100.0, 0.0, 800.0, 1400.0);
        assert_eq!(
            still_on_a_screen(high, &[laptop]),
            Some(area(100.0, 25.0, 800.0, 790.0))
        );
        // Over both screens is fine as long as both are there.
        assert_eq!(still_on_a_screen(large, &[laptop, second]), Some(large));
    }

    #[test]
    fn windows_are_no_larger_than_every_screen() {
        let screens = [
            area(0.0, 0.0, 1440.0, 900.0),
            area(0.0, 0.0, 1080.0, 1920.0),
        ];
        let screens = screens.map(|screen| (screen, screen));
        let window = area(0.0, 0.0, 2000.0, 1300.0);
        assert_eq!(
            no_larger_than_all(window, screens.into_iter()),
            area(0.0, 0.0, 1440.0, 1300.0)
        );
        assert_eq!(no_larger_than_all(window, std::iter::empty()), window);
    }
}
