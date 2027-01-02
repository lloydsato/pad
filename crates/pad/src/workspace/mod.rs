//! A window: its tabs, the page with one or two documents on it, and
//! everything around them.

mod chrome;
pub mod file_search;
mod files;
mod find_bar;
mod keyboard;
mod restore;
mod results;
mod sidebar;
#[cfg(test)]
mod tests;
mod tree;

use std::{
    cmp::Ordering,
    hash::{Hash, Hasher},
    ops::Range,
    path::PathBuf,
    rc::Rc,
    time::Duration,
};

use gpui::{
    Anchor, App, AppContext, BorrowAppContext, Context, Entity, FocusHandle, Focusable, Pixels,
    Point, ScrollHandle, SharedString, Subscription, Task, Window,
};
use pad_core::{
    Selection, Selections,
    command::Command,
    editor::Times,
    links::{link_at, whole_address},
    session::remember,
    settings::{Invisibles, LineNumbers, Wrap},
};

pub use files::{GoTo, open_windows, prepare_to_quit, reveal, schedule_session_save};
pub use restore::{
    Wish, act_in_front, open_files, open_from_outside, open_new_window, open_text, restore,
};
pub use sidebar::file_icon;

use crate::{
    buffer::{Buffer, BufferEvent},
    commands::{AppCommand, Do, MenuLine, refresh_menus},
    compare::CompareView,
    editor::{EditorView, Kind, Position, Run, ViewEvent},
    frame::{FullScreen, Grip},
    macros,
    menu::{Closed, Line, Menu},
    palette::{Mode, Palette},
    state::{AppState, State, update_settings},
};
use find_bar::{FindBar, FindEvent};
use keyboard::Places;
use results::Results;
use sidebar::{Section, Sidebar};

/// What a tab shows.
#[derive(Clone)]
pub enum Content {
    Page(Entity<Buffer>),
    Compare(Entity<CompareView>),
}

pub struct Tab {
    pub id: usize,
    pub content: Content,
    pub is_pinned: bool,
    /// Opened just to look at it: the next file that is looked at takes its
    /// place.
    pub is_preview: bool,
    /// Keeps showing the end of a file that others write to.
    pub follows: bool,
    _share: Option<Rc<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Tab {
    pub fn buffer(&self) -> Option<&Entity<Buffer>> {
        match &self.content {
            Content::Page(buffer) => Some(buffer),
            Content::Compare(_) => None,
        }
    }

    pub fn name(&self, cx: &App) -> SharedString {
        match &self.content {
            Content::Page(buffer) => buffer.read(cx).name(),
            Content::Compare(view) => view.read(cx).name(cx),
        }
    }

    /// Whether something would be lost without saving. Notes are kept anyway.
    fn is_dirty(&self, cx: &App) -> bool {
        self.buffer().is_some_and(|buffer| {
            let buffer = buffer.read(cx);
            buffer.needs_saving() && !buffer.is_note()
        })
    }

    /// The name without signs that only the eye understands.
    fn name_in_words(&self, cx: &App) -> String {
        match &self.content {
            Content::Page(buffer) => buffer.read(cx).name().to_string(),
            Content::Compare(view) => view.read(cx).spoken_name(cx),
        }
    }

    /// The same, and what a dot, a pin and slanted letters stand for.
    fn spoken_name(&self, cx: &App) -> String {
        let mut name = self.name_in_words(cx);
        let more = [
            (self.is_dirty(cx), ", unsaved changes"),
            (self.is_pinned, ", pinned"),
            (self.is_preview, ", preview"),
        ];
        let more = more.into_iter().filter(|(is_so, _)| *is_so);
        name.extend(more.map(|(_, what)| what));
        name
    }
}

/// One side of the page. Each has its own view of every document it has shown,
/// so that the caret is where it was when coming back.
pub struct Pane {
    /// The tab it shows, by id.
    tab: Option<usize>,
    views: Vec<(usize, Entity<EditorView>, Subscription)>,
}

/// Somewhere to go back to.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    tab: usize,
    offset: usize,
}

pub struct Workspace {
    pub tabs: Vec<Tab>,
    next_tab: usize,
    panes: Vec<Pane>,
    active_pane: usize,
    split_down: bool,
    /// How much of the page the first side gets.
    split: f32,
    /// Both sides are scrolled together, this many rows apart.
    apart: Option<f64>,
    pub folders: Vec<PathBuf>,
    sidebar: Entity<Sidebar>,
    sidebar_open: bool,
    sidebar_width: f32,
    /// How wide it is at the moment, if there is room for it.
    sidebar_shown: Option<f32>,
    find: Entity<FindBar>,
    find_open: bool,
    results: Entity<Results>,
    results_open: bool,
    /// How high the results are in the window at the moment. Nothing if they are
    /// closed, or if there is no room for them.
    results_shown: Option<f32>,
    /// The edge that the mouse moves. It is there as long as that goes on.
    dragged: Option<gpui::WeakEntity<chrome::Edge>>,
    results_height: f32,
    palette: Option<(Entity<Palette>, Subscription)>,
    menu: Option<(Entity<Menu>, Subscription)>,
    grip: Grip,
    full_screen: FullScreen,
    message: Option<Message>,
    message_task: Option<Task<()>>,
    /// The scripts that work on a text in this window.
    scripts: Vec<files::AtWork>,
    back: Vec<Place>,
    forward: Vec<Place>,
    /// What was closed last, newest at the end.
    closed: Vec<files::ClosedTab>,
    tab_scroll: ScrollHandle,
    welcome_scroll: ScrollHandle,
    /// Stands for what the tabs looked like when the active one was brought into
    /// view last.
    tabs_look: u64,
    focus: FocusHandle,
    places: Places,
    /// What is left for the texts and the results, below the find bar.
    below_find: Option<gpui::Bounds<Pixels>>,
    /// Where the texts are, without what is above and below.
    sides_bounds: Option<gpui::Bounds<Pixels>>,
    /// Nothing is in it yet because what was open last time is being read.
    is_loading: bool,
    asked: files::Asked,
    /// What happens is only to show something for a moment.
    is_looking: bool,
    _watching: Task<()>,
    _subscriptions: Vec<Subscription>,
}

struct Message {
    text: SharedString,
    failed: bool,
    /// What it is about is still going on. What that did to the text comes in
    /// after the message.
    is_new: bool,
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let sidebar = cx.new(|cx| Sidebar::new(this.clone(), window, cx));
        let find = cx.new(|cx| FindBar::new(window, cx));
        let results = cx.new(|cx| Results::new(this.clone(), window, cx));
        let watching = cx.spawn_in(window, async move |this, cx| {
            // Files change while this window is in front as well. Asking for
            // the time of a few open files costs next to nothing, and even less
            // while nobody is looking.
            for round in 0_usize.. {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let result = this.update_in(cx, |this, window, cx| {
                    if window.is_window_active() || round % 4 == 0 {
                        this.check_files(cx);
                    }
                });
                if result.is_err() {
                    return;
                }
            }
        });
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.subscribe_in(&find, window, Self::find_event),
            // The window itself has the keyboard only while nothing is open. A
            // menu from then gives it back there, whatever was opened meanwhile.
            cx.on_focus(&focus, window, |this, window, cx| {
                if this.active_view(cx).is_some() {
                    this.focus_text(window, cx);
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    remember_position(window, cx);
                    this.check_files(cx);
                }
                cx.notify();
            }),
            // What had the keyboard is gone, such as the sidebar when the window
            // gets too narrow for it. This is found out while drawing, and the
            // text takes letters only once it is drawn with the focus.
            cx.on_focus_lost(window, |_, window, cx| {
                cx.defer_in(window, |this, window, cx| this.focus_text(window, cx));
            }),
            cx.observe_window_appearance(window, |_, window, cx| {
                crate::state::apply_theme(window.appearance(), cx);
            }),
            cx.observe_button_layout_changed(window, |_, _, cx| cx.notify()),
            cx.observe_window_bounds(window, |this, window, cx| {
                this.full_screen.changed(window, cx);
                remember_position(window, cx);
                schedule_session_save(cx);
            }),
        ];
        remember_position(window, cx);
        Self {
            tabs: Vec::new(),
            next_tab: 1,
            panes: vec![Pane {
                tab: None,
                views: Vec::new(),
            }],
            active_pane: 0,
            split_down: false,
            split: 0.5,
            apart: None,
            folders: Vec::new(),
            sidebar,
            sidebar_open: true,
            sidebar_width: 248.0,
            sidebar_shown: None,
            find,
            find_open: false,
            results,
            results_open: false,
            results_shown: None,
            dragged: None,
            results_height: 248.0,
            palette: None,
            menu: None,
            grip: Grip::default(),
            full_screen: FullScreen::default(),
            message: None,
            message_task: None,
            scripts: Vec::new(),
            back: Vec::new(),
            forward: Vec::new(),
            closed: Vec::new(),
            tab_scroll: ScrollHandle::new(),
            welcome_scroll: ScrollHandle::new(),
            tabs_look: 0,
            focus,
            places: Places::new(cx),
            below_find: None,
            sides_bounds: None,
            is_loading: true,
            asked: files::Asked::default(),
            is_looking: false,
            _watching: watching,
            _subscriptions: subscriptions,
        }
    }

    // ----- tabs ------------------------------------------------------------------------

    pub fn tab(&self, id: usize) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    fn tab_mut(&mut self, id: usize) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    /// The tab that is being worked in.
    pub fn active_tab(&self) -> Option<&Tab> {
        self.tab(self.panes[self.active_pane].tab?)
    }

    pub fn active_buffer(&self) -> Option<Entity<Buffer>> {
        self.active_tab()?.buffer().cloned()
    }

    /// The text that is being worked in, whether it has the focus or not.
    pub fn active_view(&self, cx: &App) -> Option<Entity<EditorView>> {
        self.view_in(self.active_pane, cx)
    }

    fn view_in(&self, pane: usize, cx: &App) -> Option<Entity<EditorView>> {
        let pane = self.panes.get(pane)?;
        let id = pane.tab?;
        match &self.tab(id)?.content {
            Content::Compare(compare) => Some(compare.read(cx).active_side()),
            Content::Page(_) => pane
                .views
                .iter()
                .find(|(tab, ..)| *tab == id)
                .map(|(_, view, _)| view.clone()),
        }
    }

    fn after_active(&self) -> usize {
        let active = self.active_tab().map(|tab| tab.id);
        let index = self.tabs.iter().position(|tab| Some(tab.id) == active);
        index.map_or(self.tabs.len(), |index| index + 1)
    }

    /// Adds a tab without showing it.
    fn insert_tab(
        &mut self,
        index: usize,
        content: Content,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let id = self.next_tab;
        self.next_tab += 1;
        let subscriptions = match &content {
            Content::Page(buffer) => vec![
                cx.observe(buffer, |_, _, cx| cx.notify()),
                cx.subscribe_in(buffer, window, move |this, buffer, event, window, cx| {
                    match event {
                        // What someone writes in is there to stay.
                        BufferEvent::Edited => {
                            if buffer.read(cx).needs_saving() {
                                this.keep_tab(id, cx);
                            }
                        }
                        BufferEvent::BackupFailed(message) => {
                            this.say(message.clone(), true, cx);
                        }
                        BufferEvent::Changed | BufferEvent::Saved | BufferEvent::Closed => {}
                    }
                    this.update_title(window, cx);
                    schedule_session_save(cx);
                }),
            ],
            Content::Compare(view) => {
                let mut subscriptions = vec![cx.observe(view, |_, _, cx| cx.notify())];
                for side in view.read(cx).sides().clone() {
                    let buffer = side.read(cx).buffer.clone();
                    subscriptions.push(cx.subscribe_in(
                        &buffer,
                        window,
                        move |this, _, event, window, cx| {
                            // There is nothing to compare any more.
                            if matches!(event, BufferEvent::Closed) {
                                this.remove_tab(id, window, cx);
                            }
                        },
                    ));
                }
                subscriptions
            }
        };
        // Pinned tabs stay together at the start.
        let pinned = self.tabs.iter().filter(|tab| tab.is_pinned).count();
        let share = match &content {
            Content::Page(buffer) => Some(buffer.read(cx).share()),
            Content::Compare(_) => None,
        };
        self.tabs.insert(
            index.max(pinned),
            Tab {
                id,
                content,
                is_pinned: false,
                is_preview: false,
                follows: false,
                _share: share,
                _subscriptions: subscriptions,
            },
        );
        id
    }

    /// Keeps a tab that was only opened to look at something.
    pub fn keep_tab(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.tab_mut(id)
            && tab.is_preview
        {
            tab.is_preview = false;
            cx.notify();
        }
    }

    /// The same as showing a document, but the next one that is looked at takes
    /// its place.
    fn show_preview(
        &mut self,
        buffer: Entity<Buffer>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let is_open = self.tab_of(&buffer).is_some();
        let old = self.tabs.iter().find(|tab| tab.is_preview);
        let old = old.map(|tab| tab.id).filter(|_| !is_open);
        let id = self.put_in_front(buffer, index, window, cx);
        if is_open {
            return id;
        }
        if let Some(tab) = self.tab_mut(id) {
            tab.is_preview = true;
        }
        if let Some(old) = old {
            self.move_tab(id, Some(old), cx);
            self.remove_tab(old, window, cx);
        }
        id
    }

    fn tab_of(&self, buffer: &Entity<Buffer>) -> Option<usize> {
        let tab = self.tabs.iter().find(|tab| tab.buffer() == Some(buffer))?;
        Some(tab.id)
    }

    /// Opens a document in a tab of its own and shows it. An empty note that
    /// nobody has written in makes room for it.
    pub fn show_buffer(
        &mut self,
        buffer: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.put_in_front(buffer, self.after_active(), window, cx);
        self.asked.for_tab(id);
    }

    /// The index is for a document that has no tab yet.
    fn put_in_front(
        &mut self,
        buffer: Entity<Buffer>,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        if let Some(id) = self.tab_of(&buffer) {
            self.bring_to_front(id, window, cx);
            self.focus_text(window, cx);
            return id;
        }
        let is_empty_note = |buffer: &Buffer| buffer.is_note() && buffer.document.text().is_empty();
        let blank = self
            .blank_tab(cx)
            .filter(|_| !is_empty_note(buffer.read(cx)));
        let id = self.insert_tab(index, Content::Page(buffer), window, cx);
        self.bring_to_front(id, window, cx);
        self.focus_text(window, cx);
        if let Some(blank) = blank {
            self.remove_tab(blank, window, cx);
        }
        id
    }

    /// The tab in front, if there is nothing but a note in it that was never
    /// used.
    fn blank_tab(&self, cx: &App) -> Option<usize> {
        let tab = self.active_tab()?;
        let buffer = tab.buffer()?.read(cx);
        let document = &buffer.document;
        let is_blank = buffer.is_note() && document.text().is_empty() && !document.can_undo();
        is_blank.then_some(tab.id)
    }

    /// Something to write on, at once.
    pub fn show_empty_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.blank_tab(cx) {
            Some(tab) => self.activate(tab, window, cx),
            None => self.show_buffer(Buffer::note(cx), window, cx),
        }
    }

    pub fn show_compare(
        &mut self,
        view: Entity<CompareView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.insert_tab(self.after_active(), Content::Compare(view), window, cx);
        self.activate(id, window, cx);
    }

    /// Scrolls the strip until the active tab can be seen.
    fn reveal_tab(&self) {
        let active = self.active_tab().map(|tab| tab.id);
        if let Some(index) = self.tabs.iter().position(|tab| Some(tab.id) == active) {
            self.tab_scroll.scroll_to_item(index);
        }
    }

    /// Does that whenever something was different the last time: how much room
    /// there is, which tab is active, or how wide the tabs are. In between the
    /// strip can be scrolled to any other tab.
    fn keep_tab_in_view(&mut self, room: f32, cx: &App) {
        let mut hasher = rustc_hash::FxHasher::default();
        room.to_bits().hash(&mut hasher);
        // The first tab is narrower where it is above the corner of the page.
        self.sidebar_shown.is_some().hash(&mut hasher);
        self.active_tab().map(|tab| tab.id).hash(&mut hasher);
        for tab in &self.tabs {
            (tab.id, tab.name(cx), tab.is_preview).hash(&mut hasher);
        }
        let look = hasher.finish();
        if self.tabs_look != look {
            self.tabs_look = look;
            self.reveal_tab();
        }
    }

    /// Shows a tab on the active side, and goes there.
    pub fn activate(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.show_tab(id, window, cx);
        self.focus_text(window, cx);
    }

    fn show_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.asked.for_tab(id);
        self.bring_to_front(id, window, cx);
    }

    fn bring_to_front(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.place_of_comparison(id) {
            self.active_pane = pane;
        }
        self.show_in_pane(self.active_pane, id, window, cx);
        self.reveal_tab();
        self.aim_find(cx);
        self.update_title(window, cx);
        schedule_session_save(cx);
        cx.notify();
    }

    /// The side a comparison is on. It is in one place only, while every side
    /// has a view of its own of a text.
    fn place_of_comparison(&self, id: usize) -> Option<usize> {
        let tab = self.tab(id)?;
        let shows_it = |pane: &Pane| pane.tab == Some(id);
        match tab.content {
            Content::Compare(_) => self.panes.iter().position(shows_it),
            Content::Page(_) => None,
        }
    }

    /// Whether a side can show a tab without taking it from the other one.
    fn is_free_for(&self, pane: usize, id: usize) -> bool {
        self.place_of_comparison(id)
            .is_none_or(|place| place == pane)
    }

    /// What a side can show that had the tab at this index until now.
    fn neighbour(&self, pane: usize, index: usize) -> Option<usize> {
        let (before, after) = self.tabs.split_at(index.min(self.tabs.len()));
        let near = after.iter().chain(before.iter().rev()).map(|tab| tab.id);
        near.into_iter().find(|&id| self.is_free_for(pane, id))
    }

    /// Tells the find bar which text it is for.
    fn aim_find(&self, cx: &mut Context<Self>) {
        let view = self.active_view(cx);
        self.find.update(cx, |find, cx| find.set_target(view, cx));
    }

    fn show_in_pane(
        &mut self,
        pane: usize,
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab(id).is_none() {
            return;
        }
        self.panes[pane].tab = Some(id);
        self.view_for(pane, id, window, cx);
        // Other texts go together from where they are now.
        self.apart = self.apart.and_then(|_| self.measure_apart(cx));
        cx.notify();
    }

    /// The view that a side has of a text, whether it shows that now or not.
    fn view_for(
        &mut self,
        pane: usize,
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<EditorView>> {
        let buffer = self.tab(id)?.buffer()?.clone();
        let mut views = self.panes[pane].views.iter();
        if let Some((_, view, _)) = views.find(|(tab, ..)| *tab == id) {
            return Some(view.clone());
        }
        let view = cx.new(|cx| EditorView::new(buffer, Kind::Page, window, cx));
        let subscription = self.watch_view(&view, window, cx);
        // A second view starts where the first one is.
        let other = self
            .panes
            .iter()
            .flat_map(|pane| &pane.views)
            .find(|(tab, ..)| *tab == id)
            .map(|(_, view, _)| view.clone());
        if let Some(other) = other {
            let (selections, top, wrap) = {
                let other = other.read(cx);
                (other.selections().clone(), other.top_line(cx), other.wrap)
            };
            view.update(cx, |view, cx| {
                view.select(selections, window, cx);
                view.set_top_line(top, cx);
                view.wrap = wrap;
            });
        }
        let kept = (id, view.clone(), subscription);
        self.panes[pane].views.push(kept);
        Some(view)
    }

    /// The texts on both sides, while the page is split.
    fn both_views(&self, cx: &App) -> Option<[Entity<EditorView>; 2]> {
        Some([self.view_in(0, cx)?, self.view_in(1, cx)?])
    }

    /// How many rows further down the second side is than the first.
    fn measure_apart(&self, cx: &App) -> Option<f64> {
        let [first, second] = self.both_views(cx)?;
        Some(second.read(cx).position().row - first.read(cx).position().row)
    }

    /// Lets the other side follow one that was scrolled. It waits at its ends
    /// until the distance fits again.
    fn scroll_along(&mut self, view: &Entity<EditorView>, cx: &mut Context<Self>) {
        let (Some(apart), Some([first, second])) = (self.apart, self.both_views(cx)) else {
            return;
        };
        let (other, apart) = match *view == first {
            true => (second, apart),
            false => (first, -apart),
        };
        let row = view.read(cx).position().row + apart;
        other.update(cx, |other, cx| {
            let last = other.frame().map_or(row, |frame| frame.last_position);
            let row = row.clamp(0.0, last.max(0.0));
            other.set_position(
                Position {
                    row,
                    ..other.position()
                },
                cx,
            );
        });
    }

    pub fn watch_view(
        &mut self,
        view: &Entity<EditorView>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(view, window, |this, view, event, window, cx| {
            this.view_event(view, event, window, cx);
        })
    }

    fn view_event(
        &mut self,
        view: &Entity<EditorView>,
        event: &ViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ViewEvent::Said { message, failed } => self.say(message.clone(), *failed, cx),
            ViewEvent::Focused => {
                let pane = (0..self.panes.len())
                    .find(|&pane| self.view_in(pane, cx).as_ref() == Some(view));
                if let Some(pane) = pane
                    && pane != self.active_pane
                {
                    self.active_pane = pane;
                    self.update_title(window, cx);
                }
                self.aim_find(cx);
                cx.notify();
            }
            ViewEvent::Selected => {
                self.message.take_if(|message| !message.is_new);
                self.sidebar.update(cx, |_, cx| cx.notify());
                schedule_session_save(cx);
                cx.notify();
            }
            ViewEvent::Edited => {
                self.find.update(cx, |find, cx| find.target_edited(cx));
                cx.notify();
            }
            ViewEvent::Scrolled => {
                self.scroll_along(view, cx);
                schedule_session_save(cx);
                if let Some((palette, _)) = &self.palette {
                    palette.update(cx, |_, cx| cx.notify());
                }
            }
            ViewEvent::Menu(position) => self.open_text_menu(view, *position, window, cx),
        }
    }

    /// Takes a tab away without asking. Each side that showed it shows a
    /// neighbour instead.
    fn remove_tab(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let removed = self.tabs.remove(index).buffer().cloned();
        if let Some(buffer) = removed {
            buffer.update(cx, Buffer::close_unless_shown);
        }
        for pane in 0..self.panes.len() {
            self.panes[pane].views.retain(|(tab, ..)| *tab != id);
            if self.panes[pane].tab == Some(id) {
                self.panes[pane].tab = None;
                if let Some(neighbour) = self.neighbour(pane, index) {
                    self.show_in_pane(pane, neighbour, window, cx);
                }
            }
        }
        // A side with nothing in it is of no use.
        if let Some(empty) = self.panes.iter().position(|pane| pane.tab.is_none())
            && self.panes.len() > 1
        {
            self.active_pane = 1 - empty;
            self.close_split(window, cx);
        }
        self.back.retain(|place| place.tab != id);
        self.forward.retain(|place| place.tab != id);
        self.aim_find(cx);
        self.focus_text(window, cx);
        self.update_title(window, cx);
        schedule_session_save(cx);
        cx.notify();
    }

    pub fn move_tab(&mut self, id: usize, before: Option<usize>, cx: &mut Context<Self>) {
        let Some(from) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let tab = self.tabs.remove(from);
        let pinned = self.tabs.iter().filter(|tab| tab.is_pinned).count();
        let to = before
            .and_then(|before| self.tabs.iter().position(|tab| tab.id == before))
            .unwrap_or(self.tabs.len());
        let to = if tab.is_pinned {
            to.min(pinned)
        } else {
            to.max(pinned)
        };
        self.tabs.insert(to, tab);
        schedule_session_save(cx);
        cx.notify();
    }

    /// Gives a tab the place of another one, which moves over to where the first
    /// one was. So two neighbours can change places in both directions.
    fn drop_tab(&mut self, id: usize, on: usize, cx: &mut Context<Self>) {
        let place = |id| self.tabs.iter().position(|tab| tab.id == id);
        let (Some(from), Some(to)) = (place(id), place(on)) else {
            return;
        };
        let before = match from.cmp(&to) {
            Ordering::Less => self.tabs.get(to + 1).map(|tab| tab.id),
            Ordering::Equal => return,
            Ordering::Greater => Some(on),
        };
        self.move_tab(id, before, cx);
    }

    fn step_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        let active = self.active_tab().map(|tab| tab.id);
        let Some(index) = self.tabs.iter().position(|tab| Some(tab.id) == active) else {
            return;
        };
        let mut others = (1..count).map(|step| match forward {
            true => self.tabs[(index + step) % count].id,
            false => self.tabs[(index + count - step) % count].id,
        });
        // A comparison on the other side can be seen already.
        if let Some(next) = others.find(|&id| self.is_free_for(self.active_pane, id)) {
            self.activate(next, window, cx);
        }
    }

    /// Puts the focus into the text, or on the window if there is none.
    pub fn focus_text(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_looking {
            return;
        }
        let focus = match self.active_view(cx) {
            Some(view) => view.focus_handle(cx),
            None => self.focus.clone(),
        };
        window.focus(&focus, cx);
    }

    fn update_title(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            window.set_window_title("Pad");
            window.set_window_edited(false);
            return;
        };
        window.set_window_title(&tab.name(cx));
        let (path, is_edited) = match tab.buffer() {
            Some(buffer) => {
                let buffer = buffer.read(cx);
                (
                    buffer.path.clone(),
                    buffer.path.is_some() && buffer.needs_saving(),
                )
            }
            None => (None, false),
        };
        window.set_document_path(path.as_deref());
        window.set_window_edited(is_edited);
    }

    // ----- split -------------------------------------------------------------------------

    fn split(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.split_down = down;
        if self.panes.len() == 1 {
            let Some(id) = self.for_second_side(cx) else {
                return;
            };
            self.panes.push(Pane {
                tab: None,
                views: Vec::new(),
            });
            self.split = 0.5;
            self.active_pane = 1;
            self.activate(id, window, cx);
        }
        schedule_session_save(cx);
        cx.notify();
    }

    /// The same text as on the first side, or the one that is compared there.
    fn for_second_side(&self, cx: &App) -> Option<usize> {
        let tab = self.active_tab()?;
        let Content::Compare(view) = &tab.content else {
            return Some(tab.id);
        };
        let [old, new] = view.read(cx).sides();
        let shows = |buffer: &Entity<Buffer>| {
            let tab = self.tabs.iter().find(|tab| tab.buffer() == Some(buffer))?;
            Some(tab.id)
        };
        shows(&new.read(cx).buffer)
            .or_else(|| shows(&old.read(cx).buffer))
            .or_else(|| self.neighbour(1, 0))
    }

    fn close_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panes.len() > 1 {
            let kept = self.panes.swap_remove(self.active_pane);
            self.panes = vec![kept];
            self.active_pane = 0;
            self.apart = None;
            self.focus_text(window, cx);
            schedule_session_save(cx);
            cx.notify();
        }
    }

    // ----- messages -------------------------------------------------------------------------

    /// Says something in the status bar for a few seconds.
    pub fn say(&mut self, text: impl Into<SharedString>, failed: bool, cx: &mut Context<Self>) {
        self.message = Some(Message {
            text: text.into(),
            failed,
            is_new: true,
        });
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |this, _| {
                if let Some(message) = &mut this.message {
                    message.is_new = false;
                }
            });
        });
        self.message_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = this.update(cx, |this, cx| {
                this.message = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ----- places -----------------------------------------------------------------------------

    fn place(&self, cx: &App) -> Option<Place> {
        let tab = self.active_tab()?;
        tab.buffer()?;
        let view = self.active_view(cx)?;
        let offset = view.read(cx).selections().primary().head;
        Some(Place {
            tab: tab.id,
            offset,
        })
    }

    /// Lets something go to a place just to show it, without remembering where
    /// it was before and leaving the focus where it is.
    pub fn only_looking(
        &mut self,
        go: impl FnOnce(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) {
        self.is_looking = true;
        go(self, cx);
        self.is_looking = false;
    }

    /// Remembers the current place before going somewhere else.
    pub fn note_place(&mut self, cx: &App) {
        if self.is_looking {
            return;
        }
        if let Some(place) = self.place(cx) {
            if self.back.last() != Some(&place) {
                self.back.push(place);
                if self.back.len() > 200 {
                    self.back.remove(0);
                }
            }
            self.forward.clear();
        }
    }

    fn travel(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.place(cx);
        let (from, to) = if back {
            (&mut self.back, &mut self.forward)
        } else {
            (&mut self.forward, &mut self.back)
        };
        let Some(place) = from.pop() else {
            return;
        };
        to.extend(here);
        self.activate(place.tab, window, cx);
        if let Some(view) = self.active_view(cx) {
            view.update(cx, |view, cx| {
                let offset = place.offset.min(view.text(cx).len());
                view.go_to(offset..offset, window, cx);
            });
        }
    }

    /// Selects a range in the active document.
    pub fn go_to(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.note_place(cx);
        if let Some(view) = self.active_view(cx) {
            view.update(cx, |view, cx| view.go_to(range, window, cx));
        }
        self.focus_text(window, cx);
    }

    // ----- palette and menus --------------------------------------------------------------------

    pub fn open_palette(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if let Some((palette, _)) = self.palette.take() {
            palette.update(cx, |palette, cx| palette.undo_preview(window, cx));
        }
        let this = cx.weak_entity();
        let palette = cx.new(|cx| Palette::new(this, mode, window, cx));
        let closed = cx.subscribe_in(&palette, window, |this, _, _: &Closed, window, cx| {
            this.palette = None;
            this.focus_text(window, cx);
            cx.notify();
        });
        let focus = palette.focus_handle(cx);
        window.focus(&focus, cx);
        self.palette = Some((palette, closed));
        // The palette reads from this window, which is being changed right now.
        window.defer(cx, {
            let palette = self.palette.as_ref().map(|(palette, _)| palette.clone());
            move |window, cx| {
                if let Some(palette) = palette {
                    palette.update(cx, |palette, cx| palette.start(window, cx));
                }
            }
        });
        cx.notify();
    }

    pub fn open_menu(
        &mut self,
        lines: Vec<Line>,
        position: Point<Pixels>,
        anchor: Anchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = Menu::open(lines, position, anchor, window, cx);
        let closed = cx.subscribe(&menu, |this, _, _: &Closed, cx| {
            this.menu = None;
            cx.notify();
        });
        self.menu = Some((menu, closed));
        cx.notify();
    }

    fn open_text_menu(
        &mut self,
        view: &Entity<EditorView>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let has_selection = view.read(cx).selections().has_ranges();
        let needs = |line: Line| line.disabled(!has_selection);
        let pens = [
            "mark-yellow",
            "mark-green",
            "mark-pink",
            "mark-blue",
            "mark-orange",
        ];
        let mut highlights: Vec<Line> = pens.iter().map(|id| Line::command(id, cx)).collect();
        highlights.push(Line::Separator);
        highlights.push(Line::command("clear-marks", cx));
        let mut lines = vec![
            needs(Line::command("cut", cx)),
            needs(Line::command("copy", cx)),
            Line::command("paste", cx),
            Line::Separator,
            Line::command("select-all", cx),
            Line::command("select-all-occurrences", cx),
            Line::command("use-selection-for-find", cx),
            Line::Separator,
            Line::command("toggle-comment", cx),
            Line::command("toggle-bookmark", cx),
            Line::Submenu {
                title: "Highlight".into(),
                lines: highlights,
            },
        ];
        if link_at_caret(view, cx).is_some() {
            lines.insert(0, Line::Separator);
            lines.insert(0, Line::command("open-link", cx));
        }
        self.open_menu(lines, position, Anchor::TopLeft, window, cx);
    }

    // ----- commands --------------------------------------------------------------------------------

    /// Editing commands that no focused text took, such as from the menu bar
    /// while the palette is open.
    fn run_in_text(&mut self, Run(command): &Run, window: &mut Window, cx: &mut Context<Self>) {
        if *command == Command::Cancel {
            // Nothing was left to cancel in the text itself.
            if self.find_open {
                self.hide_find(window, cx);
            } else if self.results_shown.is_some() {
                self.hide_results(window, cx);
            } else {
                self.focus_text(window, cx);
            }
            return;
        }
        if let Some(view) = self.active_view(cx) {
            view.update(cx, |view, cx| {
                view.run(command, window, cx);
            });
        }
    }

    fn act(&mut self, Do(command): &Do, window: &mut Window, cx: &mut Context<Self>) {
        use AppCommand as A;
        macros::note_command(command, cx);
        match command {
            A::NewNote => {
                let note = Buffer::note(cx);
                self.show_buffer(note, window, cx);
            }
            A::Open => self.ask_open(false, window, cx),
            A::OpenPath(path) => self.open_paths(vec![path.clone()], window, cx),
            A::OpenFolder => self.ask_open(true, window, cx),
            A::CloseFolder => {
                self.folders.clear();
                self.sidebar.update(cx, |sidebar, cx| sidebar.reload(cx));
                schedule_session_save(cx);
            }
            A::Save => self.save_active(window, cx),
            A::SaveAs => self.save_as(window, cx),
            A::SaveAll => self.save_all(window, cx),
            A::Reload => self.reload(window, cx),
            A::Rename => self.rename(window, cx),
            A::CloseTab => match self.active_tab().map(|tab| tab.id) {
                Some(id) => self.close_tab(id, window, cx).detach(),
                None => window.remove_window(),
            },
            A::CloseOtherTabs => {
                let active = self.active_tab().map(|tab| tab.id);
                self.close_tabs(|tab| Some(tab.id) != active && !tab.is_pinned, window, cx)
                    .detach();
            }
            A::CloseTabsToTheRight => {
                let active = self.active_tab().map(|tab| tab.id);
                let mut ids = self.tabs.iter().map(|tab| tab.id);
                ids.find(|id| Some(*id) == active);
                let ids: Vec<usize> = ids.collect();
                self.close_tabs(|tab| ids.contains(&tab.id), window, cx)
                    .detach();
            }
            A::CloseAllTabs => self.close_tabs(|_| true, window, cx).detach(),
            A::CloseWindow => self.close_window(window, cx),
            A::ReopenClosed => self.reopen_closed(window, cx),
            A::Reveal => match self.active_path(cx) {
                Some(path) => reveal(&path, cx),
                None => self.say("This note has no file yet", true, cx),
            },
            A::CopyPath => match self.active_path(cx) {
                Some(path) => {
                    let text = path.to_string_lossy().into_owned();
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    self.say("Copied the path", false, cx);
                }
                None => self.say("This note has no file yet", true, cx),
            },
            A::PinTab => {
                if let Some(id) = self.active_tab().map(|tab| tab.id) {
                    self.toggle_pin(id, cx);
                }
            }
            A::Export => self.export(false, window, cx),
            A::Print => self.export(true, window, cx),

            A::Find => self.open_find(false, window, cx),
            A::Replace => self.open_find(true, window, cx),
            A::FindNext | A::FindPrevious => {
                let back = *command == A::FindPrevious;
                let find = self.find.clone();
                window.defer(cx, move |window, cx| {
                    find.update(cx, |find, cx| find.go(back, window, cx));
                });
            }
            A::UseSelectionForFind => {
                if let Some(text) = self.selected_word(cx) {
                    self.find
                        .update(cx, |find, cx| find.look_for(&text, window, cx));
                    #[cfg(target_os = "macos")]
                    cx.write_to_find_pasteboard(gpui::ClipboardItem::new_string(text));
                }
            }
            A::FindAll => {
                self.open_find(false, window, cx);
                let find = self.find.clone();
                window.defer(cx, move |_, cx| find.update(cx, |find, cx| find.list(cx)));
            }
            A::FindInFiles => self.open_sidebar(Section::Search, window, cx),
            A::FilterLines => {
                self.open_find(false, window, cx);
                self.find.update(cx, |find, cx| find.toggle_filter(cx));
            }

            A::Palette => self.open_palette(Mode::Commands, window, cx),
            A::GoToFile => self.open_palette(Mode::Files, window, cx),
            A::GoToLine => self.open_palette(Mode::Line, window, cx),
            A::GoToSymbol => self.open_palette(Mode::Symbols, window, cx),
            A::GoBack => self.travel(true, window, cx),
            A::GoForward => self.travel(false, window, cx),
            A::NextTab => self.step_tab(true, window, cx),
            A::PreviousTab => self.step_tab(false, window, cx),
            A::Tab(number) => {
                let tab = match number {
                    0 => self.tabs.last(),
                    number => self.tabs.get(number - 1),
                };
                if let Some(id) = tab.map(|tab| tab.id) {
                    self.activate(id, window, cx);
                }
            }
            A::OtherSide => {
                if self.panes.len() > 1 {
                    self.active_pane = 1 - self.active_pane;
                    self.reveal_tab();
                    self.focus_text(window, cx);
                    self.update_title(window, cx);
                } else if let Some(Content::Compare(view)) =
                    self.active_tab().map(|tab| tab.content.clone())
                {
                    view.update(cx, |view, cx| view.turn(window, cx));
                }
            }
            A::NextPart => self.go_to_part(false, window, cx),
            A::PreviousPart => self.go_to_part(true, window, cx),
            A::OpenMenu => self.open_menu_here(window, cx),
            A::MainMenu => self.open_main_menu(window, cx),
            A::MoveTabLeft => self.shift_tab(true, cx),
            A::MoveTabRight => self.shift_tab(false, cx),

            A::ToggleSidebar => {
                // It may be open without having room.
                self.sidebar_open = self.room_for_sidebar(window).is_none();
                if self.sidebar_open {
                    self.make_room_for_sidebar(window);
                } else {
                    self.focus_text(window, cx);
                }
                schedule_session_save(cx);
            }
            A::ShowFiles => self.open_sidebar(Section::Files, window, cx),
            A::ShowSymbols => self.open_sidebar(Section::Symbols, window, cx),
            A::ShowBookmarks => self.open_sidebar(Section::Marks, window, cx),
            A::ToggleMap => update_settings(cx, |settings| {
                settings.document_map = !settings.document_map;
            }),
            A::ToggleWrap => self.toggle_wrap(cx),
            A::ToggleInvisibles => update_settings(cx, |settings| {
                settings.invisibles = match settings.invisibles {
                    Invisibles::Always => Invisibles::Selected,
                    _ => Invisibles::Always,
                };
            }),
            A::ToggleLineNumbers => update_settings(cx, |settings| {
                settings.line_numbers = match settings.line_numbers {
                    LineNumbers::Off => LineNumbers::On,
                    _ => LineNumbers::Off,
                };
            }),
            A::ToggleRuler => update_settings(cx, |settings| {
                settings.rulers = if settings.rulers.is_empty() {
                    vec![settings.wrap_column]
                } else {
                    Vec::new()
                };
            }),
            A::ZoomIn => set_zoom(cx, |zoom| zoom * 1.1),
            A::ZoomOut => set_zoom(cx, |zoom| zoom / 1.1),
            A::ZoomReset => set_zoom(cx, |_| 1.0),
            A::SplitRight => self.split(false, window, cx),
            A::SplitDown => self.split(true, window, cx),
            A::CloseSplit => self.close_split(window, cx),
            A::ScrollTogether => {
                if self.panes.len() > 1 {
                    self.apart = match self.apart {
                        None => self.measure_apart(cx),
                        Some(_) => None,
                    };
                } else {
                    self.say("The page is not split", true, cx);
                }
            }
            A::ToggleReadOnly => {
                if let Some(buffer) = self.active_buffer() {
                    buffer.update(cx, |buffer, cx| {
                        buffer.document.read_only = !buffer.document.read_only;
                        cx.notify();
                    });
                }
            }
            A::FollowFile => self.toggle_follow(window, cx),
            A::FullScreen => window.toggle_fullscreen(),

            A::CompareWithSaved => self.compare_with_saved(window, cx),
            A::CompareWithFile => self.compare_with_file(window, cx),
            A::CompareWithClipboard => self.compare_with_clipboard(window, cx),
            A::CompareSides => self.compare_sides(window, cx),
            A::UseLeftSide => self.take_side(0, window, cx),
            A::UseRightSide => self.take_side(1, window, cx),
            A::Versions => self.open_palette(Mode::Versions, window, cx),

            A::Statistics => self.open_palette(Mode::Statistics, window, cx),
            A::InspectCharacters => self.open_palette(Mode::Characters, window, cx),
            A::CopyDataPath => self.copy_data_path(cx),
            A::OpenLink => {
                let link = self.active_view(cx);
                match link.and_then(|view| link_at_caret(&view, cx)) {
                    Some(link) => cx.open_url(&link),
                    None => self.say("There is no web address at the cursor", true, cx),
                }
            }
            A::PasteFromHistory => self.open_palette(Mode::Clips, window, cx),
            A::AlignTable => self.align_table(cx),
            A::InsertDate => macros::quietly(cx, |cx| self.insert_date(window, cx)),
            A::InsertSnippet => self.open_palette(Mode::Snippets, window, cx),
            A::Complete => self.complete(window, cx),

            A::RecordMacro => macros::toggle_recording(cx),
            A::PlayMacro => self.play_macro(Times::Once, window, cx),
            A::PlayMacroMany => self.open_palette(Mode::PlayMacro, window, cx),
            A::SaveMacro => self.open_palette(Mode::SaveMacro, window, cx),
            A::RunMacro(name) => self.run_saved_macro(name, window, cx),
            A::RunScript(name) => self.run_script(name, window, cx),
            A::StopScripts => self.stop_scripts(cx),

            A::ChooseLanguage => self.open_palette(Mode::Languages, window, cx),
            A::ChooseEncoding => self.open_palette(Mode::Encodings, window, cx),
            A::ChooseLineEnding => self.open_palette(Mode::LineEndings, window, cx),
            A::ChooseIndent => self.open_palette(Mode::Indents, window, cx),
            A::ChooseTheme => self.open_palette(Mode::Themes, window, cx),
            A::OpenSettingsFile => {
                let path = cx.state().settings_path.clone();
                if !path.exists() {
                    let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
                    let _ = std::fs::write(&path, "# Settings of Pad\n");
                }
                self.open_path(path, None, window, cx);
            }
            A::Minimize => crate::frame::on_screen(window, |window| window.minimize_window()),
            A::Zoom => crate::frame::on_screen(window, crate::system::zoom),
            // The rest is for the app, not for a window.
            _ => cx.propagate(),
        }
        cx.notify();
    }

    /// What is switched on here, for the check marks in the menus.
    fn switched_on(&self, window: &Window, cx: &App) -> Vec<&'static str> {
        let settings = cx.settings();
        let view = self.active_view(cx);
        let buffer = self.active_buffer();
        let switches = [
            ("toggle-sidebar", self.sidebar_shown.is_some()),
            ("toggle-map", settings.document_map),
            (
                "toggle-wrap",
                view.is_some_and(|view| view.read(cx).is_wrapped(cx)),
            ),
            (
                "toggle-line-numbers",
                settings.line_numbers != LineNumbers::Off,
            ),
            (
                "toggle-invisibles",
                settings.invisibles == Invisibles::Always,
            ),
            ("toggle-ruler", !settings.rulers.is_empty()),
            ("scroll-together", self.apart.is_some()),
            (
                "follow-file",
                self.active_tab().is_some_and(|tab| tab.follows),
            ),
            (
                "toggle-read-only",
                buffer.is_some_and(|buffer| buffer.read(cx).document.read_only),
            ),
            ("full-screen", window.is_fullscreen()),
            ("record-macro", macros::recording(cx).is_some()),
        ];
        let on = switches.into_iter().filter(|(_, is_on)| *is_on);
        on.map(|(id, _)| id).collect()
    }

    fn active_path(&self, cx: &App) -> Option<PathBuf> {
        self.active_buffer()?.read(cx).path.clone()
    }

    fn toggle_pin(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let mut tab = self.tabs.remove(index);
        tab.is_pinned = !tab.is_pinned;
        tab.is_preview = false;
        let pinned = self.tabs.iter().filter(|tab| tab.is_pinned).count();
        self.tabs.insert(pinned, tab);
        schedule_session_save(cx);
        cx.notify();
    }

    fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.active_view(cx) else {
            return;
        };
        let language = {
            let view = view.read(cx);
            view.buffer.read(cx).document.language().clone()
        };
        let usual = cx.settings().wrap_for(&language);
        view.update(cx, |view, cx| {
            let wrap = match view.wrap.unwrap_or(usual) {
                Wrap::Off => match usual {
                    Wrap::Column => Wrap::Column,
                    _ => Wrap::Window,
                },
                _ => Wrap::Off,
            };
            view.wrap = Some(wrap);
            cx.notify();
        });
        schedule_session_save(cx);
    }

    /// What is selected, or the word at the caret.
    fn selected_word(&self, cx: &App) -> Option<String> {
        let view = self.active_view(cx)?;
        let view = view.read(cx);
        if let Some(text) = view.selected_text(cx) {
            return Some(text);
        }
        let document = &view.buffer.read(cx).document;
        let head = view.selections().primary().head;
        let words = &document.language().word_chars;
        let word = pad_core::chars::word_at(document.text(), head, words);
        let word = document.text().slice(word).into_owned();
        (!word.trim().is_empty()).then_some(word)
    }

    // ----- find --------------------------------------------------------------------------------------

    fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .active_view(cx)
            .and_then(|view| view.read(cx).selected_text(cx));
        self.find_open = true;
        let find = self.find.clone();
        window.defer(cx, move |window, cx| {
            find.update(cx, |find, cx| find.open(text, replace, window, cx));
        });
        cx.notify();
    }

    fn find_event(
        &mut self,
        _: &Entity<FindBar>,
        event: &FindEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FindEvent::Close => self.hide_find(window, cx),
            FindEvent::FocusText => self.focus_text(window, cx),
            FindEvent::Menu(lines, position) => {
                self.open_menu(lines.clone(), *position, Anchor::TopLeft, window, cx);
            }
            FindEvent::List(query) => self.list_matches(query, window, cx),
            FindEvent::Said(message, failed) => self.say(message.clone(), *failed, cx),
        }
    }

    /// Lists every match in the document that is being worked in.
    fn list_matches(
        &mut self,
        query: &pad_core::search::Query,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(buffer), Ok(finder)) =
            (self.active_buffer(), pad_core::search::Finder::new(query))
        else {
            return;
        };
        let text = buffer.read(cx).document.text().clone();
        let view = self.active_view(cx);
        let parts = view.and_then(|view| view.read(cx).scope_ranges());
        let results = self.show_results(window, cx);
        let search = results.update(cx, |results, cx| results.begin(cx));
        let work = cx.background_spawn(async move {
            pad_core::files::search_texts(&[text], parts.as_deref(), &finder, &false.into())
        });
        cx.spawn(async move |_, cx| {
            let (found, summary) = work.await;
            results.update(cx, |results, cx| {
                for lines in found {
                    results.add_buffer(search, &buffer, lines, cx);
                }
                results.finish(search, summary, cx);
            });
        })
        .detach();
    }

    /// Makes room for results below the text.
    pub fn show_results(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Results> {
        self.results_open = true;
        self.make_room_for_results(window);
        cx.notify();
        self.results.clone()
    }

    pub fn hide_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.results_open = false;
        self.focus_text(window, cx);
        cx.notify();
    }

    /// Searches the open folders, as the form in the sidebar does.
    pub fn find_in_files(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_sidebar(Section::Search, window, cx);
        let search = self.sidebar.read(cx).search.clone();
        let text = text.to_owned();
        // After the sidebar has opened, which fills in what is selected.
        window.defer(cx, move |window, cx| {
            window.defer(cx, move |window, cx| {
                search.update(cx, |search, cx| search.look_for(&text, window, cx));
            });
        });
    }

    fn hide_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = false;
        self.find.update(cx, |find, cx| find.closed(cx));
        self.focus_text(window, cx);
        cx.notify();
    }

    /// Goes to a part of the sidebar, or back to the text from there.
    fn open_sidebar(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        let sidebar = self.sidebar.read(cx);
        let is_there = sidebar.section == section && sidebar.has_focus(window, cx);
        if self.sidebar_open && is_there && section != Section::Search {
            return self.focus_text(window, cx);
        }
        self.sidebar_open = true;
        self.make_room_for_sidebar(window);
        let text = self
            .active_view(cx)
            .and_then(|view| view.read(cx).selected_text(cx));
        let sidebar = self.sidebar.clone();
        window.defer(cx, move |window, cx| {
            sidebar.update(cx, |sidebar, cx| {
                sidebar.show(section, text, true, window, cx);
            });
        });
        schedule_session_save(cx);
        cx.notify();
    }

    // ----- text tools ----------------------------------------------------------------------------------

    fn insert_date(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = jiff::ZonedDateTime::now();
        let text = now.strftime("%Y-%m-%d %H:%M").to_string();
        self.run_in_text(&Run(Command::Insert(text)), window, cx);
    }

    fn copy_data_path(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.active_view(cx) else {
            return;
        };
        let path = {
            let view = view.read(cx);
            let document = &view.buffer.read(cx).document;
            pad_core::outline::path_at(
                document.text(),
                view.selections().primary().head,
                &document.language().id,
            )
        };
        match path {
            Some(path) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.clone()));
                self.say(format!("Copied {path}"), false, cx);
            }
            None => self.say("There is no value with a path here", true, cx),
        }
    }

    fn align_table(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.active_view(cx) else {
            return;
        };
        let result = view.update(cx, |view, cx| view.toggle_columns(cx));
        match result {
            Some(0) => self.say("Table columns are no longer lined up", false, cx),
            Some(count) => self.say(
                format!("Lined up {count} columns. The text itself is unchanged."),
                false,
                cx,
            ),
            None => self.say("This does not look like a table", true, cx),
        }
    }

    fn complete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.active_view(cx) {
            view.update(cx, |view, cx| view.open_suggestions(window, cx));
        }
    }

    /// Selects several ranges at once.
    pub fn select_ranges(
        &mut self,
        ranges: &[Range<usize>],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Some(view), false) = (self.active_view(cx), ranges.is_empty()) {
            let list = ranges
                .iter()
                .map(|range| Selection::new(range.start, range.end));
            let selections = Selections::new(list, 0);
            view.update(cx, |view, cx| view.select(selections, window, cx));
            self.focus_text(window, cx);
        }
    }
}

fn set_zoom(cx: &mut App, change: impl Fn(f32) -> f32) {
    cx.update_global(|state: &mut State, _| {
        let zoom = change(state.zoom).clamp(0.5, 4.0);
        // Back to exactly 1 when coming close.
        state.zoom = if (zoom - 1.0).abs() < 0.04 { 1.0 } else { zoom };
    });
    cx.refresh_windows();
}

/// A web address at the caret.
fn link_at_caret(view: &Entity<EditorView>, cx: &App) -> Option<String> {
    let view = view.read(cx);
    let text = view.buffer.read(cx).document.text();
    let head = view.selections().primary().head;
    // Right after its end is close enough.
    let link = link_at(text, head).or_else(|| link_at(text, text.prev_grapheme(head)))?;
    Some(whole_address(&text.slice(link)))
}

/// Remembers where the window in front is, so that the next one can go beside
/// it.
fn remember_position(window: &Window, cx: &mut App) {
    let place = window.bounds();
    cx.update_global(|state: &mut State, _| state.place = Some(place));
}

/// How many of them are in the menu.
const RECENT_FILES: usize = 12;
const RECENT_FOLDERS: usize = 6;

/// Recently opened files and folders, for the menu.
pub fn recent_lines(cx: &App) -> Vec<MenuLine> {
    let session = &cx.state().session;
    let item =
        |path: &PathBuf| MenuLine::new(readable_path(path), AppCommand::OpenPath(path.clone()));
    let files = session.recent_files.iter().take(RECENT_FILES);
    let mut lines: Vec<MenuLine> = files.map(item).collect();
    if !session.recent_folders.is_empty() {
        lines.push(MenuLine::Separator);
        lines.extend(session.recent_folders.iter().take(RECENT_FOLDERS).map(item));
    }
    lines
}

/// A path with the home folder written as `~`.
pub fn readable_path(path: &std::path::Path) -> String {
    match dirs::home_dir().and_then(|home| path.strip_prefix(home).ok().map(PathBuf::from)) {
        Some(rest) if cfg!(unix) => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

pub fn note_recent(path: &std::path::Path, is_folder: bool, cx: &mut App) {
    cx.add_recent_document(path);
    let path = path.to_owned();
    let has_changed = cx.update_global(|state: &mut State, _| {
        let (list, shown) = if is_folder {
            (&mut state.session.recent_folders, RECENT_FOLDERS)
        } else {
            (&mut state.session.recent_files, RECENT_FILES)
        };
        let before: Vec<PathBuf> = list.iter().take(shown).cloned().collect();
        remember(list, path, 50);
        list[..list.len().min(shown)] != before
    });
    if has_changed {
        refresh_menus(cx);
    }
}
