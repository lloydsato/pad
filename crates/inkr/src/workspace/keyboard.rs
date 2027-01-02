//! Getting around in a window without a mouse: from one part of it to the next,
//! and the menus that a right click opens otherwise.

use gpui::{App, Context, FocusHandle, Focusable, Point, Window, point, px};

use super::{Content, Workspace};
use crate::ui;

/// What a window consists of, from the top to the bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    TitleBar,
    Sidebar,
    Find,
    /// What is above the texts of a comparison, and which side that is on.
    Differences(usize),
    Text(usize),
    /// What is there when nothing is open.
    Welcome,
    Results,
    StatusBar,
}

/// Tells where in a window the keyboard is.
pub(super) struct Places {
    pub title_bar: FocusHandle,
    /// The strip of tabs is one stop.
    pub tabs: FocusHandle,
    pub sidebar: FocusHandle,
    pub find: FocusHandle,
    pub welcome: FocusHandle,
    pub results: FocusHandle,
    pub status_bar: FocusHandle,
    /// What can be moved to make room for something else, one for each `Edge`.
    pub edges: [FocusHandle; 3],
}

impl Places {
    pub fn new(cx: &App) -> Self {
        let place = || cx.focus_handle();
        Self {
            title_bar: place(),
            tabs: place().tab_stop(true),
            sidebar: place(),
            find: place(),
            welcome: place(),
            results: place(),
            status_bar: place(),
            edges: std::array::from_fn(|_| place().tab_stop(true)),
        }
    }
}

impl Workspace {
    fn parts(&self) -> Vec<Part> {
        let mut parts = vec![Part::TitleBar];
        if self.sidebar_shown.is_some() {
            parts.push(Part::Sidebar);
        }
        if self.find_open {
            parts.push(Part::Find);
        }
        for (index, pane) in self.panes.iter().enumerate() {
            let tab = pane.tab.and_then(|id| self.tab(id));
            let is_shown = self.shows_both() || index == self.active_pane;
            match tab.map(|tab| &tab.content) {
                Some(Content::Compare(_)) if is_shown => {
                    parts.extend([Part::Differences(index), Part::Text(index)]);
                }
                // Going there brings it into view.
                Some(_) => parts.push(Part::Text(index)),
                None => parts.push(Part::Welcome),
            }
        }
        if self.results_shown.is_some() {
            parts.push(Part::Results);
        }
        parts.push(Part::StatusBar);
        parts
    }

    /// Above the texts of a comparison.
    fn differences(&self, pane: usize, cx: &App) -> Option<FocusHandle> {
        match &self.tab(self.panes.get(pane)?.tab?)?.content {
            Content::Compare(view) => Some(view.read(cx).tools.clone()),
            Content::Page(_) => None,
        }
    }

    fn has_keyboard(&self, part: Part, window: &Window, cx: &App) -> bool {
        let is_in = |place: &FocusHandle| place.contains_focused(window, cx);
        match part {
            Part::TitleBar => is_in(&self.places.title_bar),
            Part::Sidebar => is_in(&self.places.sidebar),
            Part::Find => is_in(&self.places.find),
            Part::Differences(pane) => self.differences(pane, cx).is_some_and(|it| is_in(&it)),
            Part::Text(pane) => {
                let view = self.view_in(pane, cx);
                view.is_some_and(|view| is_in(&view.focus_handle(cx)))
            }
            Part::Welcome => is_in(&self.places.welcome),
            Part::Results => is_in(&self.places.results),
            Part::StatusBar => is_in(&self.places.status_bar),
        }
    }

    /// Goes to the part after the one that has the keyboard, or before it.
    pub(super) fn go_to_part(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() || self.menu.is_some() {
            return;
        }
        let parts = self.parts();
        let here = |part: &Part| self.has_keyboard(*part, window, cx);
        let here = parts.iter().position(here).or_else(|| {
            let active = Part::Text(self.active_pane);
            parts.iter().position(|part| *part == active)
        });
        match parts[ui::next_part(here, back, parts.len())] {
            Part::TitleBar if self.tabs.is_empty() => {
                ui::enter(&self.places.title_bar.clone(), window, cx);
            }
            Part::TitleBar => window.focus(&self.places.tabs, cx),
            Part::Sidebar => {
                // It looks at what is open here.
                let sidebar = self.sidebar.clone();
                window.defer(cx, move |window, cx| {
                    sidebar.update(cx, |sidebar, cx| sidebar.enter(window, cx));
                });
            }
            Part::Find => window.focus(&self.find.focus_handle(cx), cx),
            Part::Differences(pane) => {
                if let Some(tools) = self.differences(pane, cx) {
                    ui::enter(&tools, window, cx);
                }
            }
            Part::Text(pane) => {
                self.active_pane = pane;
                self.focus_text(window, cx);
            }
            Part::Welcome => ui::enter(&self.places.welcome.clone(), window, cx),
            Part::Results => window.focus(&self.results.focus_handle(cx), cx),
            Part::StatusBar => ui::enter(&self.places.status_bar.clone(), window, cx),
        }
        cx.notify();
    }

    /// Opens the menu of what has the keyboard.
    pub(super) fn open_menu_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_keyboard(Part::TitleBar, window, cx) {
            if let Some(below) = self.below_active_tab() {
                self.open_tab_menu(below, window, cx);
            }
        } else if self.has_keyboard(Part::Sidebar, window, cx) {
            let sidebar = self.sidebar.clone();
            window.defer(cx, move |window, cx| {
                sidebar.update(cx, |sidebar, cx| sidebar.open_menu_here(window, cx));
            });
        } else if self.has_keyboard(Part::Text(self.active_pane), window, cx)
            && let Some(view) = self.active_view(cx)
        {
            let below = view.read(cx).below_caret();
            self.open_text_menu(&view, below, window, cx);
        }
    }

    fn below_active_tab(&self) -> Option<Point<gpui::Pixels>> {
        let active = self.active_tab()?.id;
        let index = self.tabs.iter().position(|tab| tab.id == active)?;
        let tab = self.tab_scroll.bounds_for_item(index)?;
        let strip = self.tab_scroll.bounds();
        let x = (tab.left() + self.tab_scroll.offset().x).max(strip.left());
        Some(point(x + px(14.0), strip.bottom()))
    }

    /// Goes to another tab from the strip itself, where the keyboard stays.
    pub(super) fn on_tabs_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.active_tab().map(|tab| tab.id);
        let at = self.tabs.iter().position(|tab| Some(tab.id) == active);
        if let Some(next) = ui::arrow_key(event, at, self.tabs.len()) {
            cx.stop_propagation();
            if Some(next) != at {
                self.show_tab(self.tabs[next].id, window, cx);
            }
        } else if matches!(event.keystroke.key.as_str(), "enter" | "space" | "escape")
            && !event.keystroke.modifiers.modified()
        {
            cx.stop_propagation();
            self.focus_text(window, cx);
        }
    }

    /// Moves the active tab by one place.
    pub(super) fn shift_tab(&mut self, back: bool, cx: &mut Context<Self>) {
        let Some(id) = self.active_tab().map(|tab| tab.id) else {
            return;
        };
        let Some(at) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let before = match back {
            true => match at.checked_sub(1) {
                Some(before) => Some(self.tabs[before].id),
                None => return,
            },
            false => self.tabs.get(at + 2).map(|tab| tab.id),
        };
        self.move_tab(id, before, cx);
    }
}
