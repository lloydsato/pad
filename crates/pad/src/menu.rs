//! Menus that open on a right click or from a button.

use std::rc::Rc;

use gpui::{
    Anchor, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    MouseButton, Pixels, Point, Render, Role, SharedString, Subscription, Window, anchored,
    deferred, div, point, prelude::*, px,
};

use crate::{
    assets::Icon,
    commands::{self, MenuLine, What},
    skin::ActiveSkin,
    state::AppState,
    ui,
};

pub type Act = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub enum Line {
    Separator,
    Item(Item),
    Submenu {
        title: SharedString,
        lines: Vec<Line>,
    },
}

#[derive(Clone)]
pub struct Item {
    pub title: SharedString,
    pub keys: Option<String>,
    pub is_checked: bool,
    pub is_disabled: bool,
    pub act: Act,
}

impl Line {
    pub fn new(
        title: impl Into<SharedString>,
        act: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::Item(Item {
            title: title.into(),
            keys: None,
            is_checked: false,
            is_disabled: false,
            act: Rc::new(act),
        })
    }

    pub fn checked(mut self, checked: bool) -> Self {
        if let Self::Item(item) = &mut self {
            item.is_checked = checked;
        }
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        if let Self::Item(item) = &mut self {
            item.is_disabled = disabled;
        }
        self
    }

    /// The entry of a command, with its shortcut.
    pub fn command(id: &str, cx: &App) -> Self {
        let Some(entry) = commands::find(id) else {
            debug_assert!(false, "no command {id}");
            return Self::Separator;
        };
        let keys = entry.keys(&cx.settings()).into_iter().next();
        Self::of(entry.title.to_owned(), entry.what.clone(), keys)
    }

    fn of(title: String, what: What, keys: Option<String>) -> Self {
        Self::Item(Item {
            title: title.into(),
            keys,
            is_checked: false,
            is_disabled: false,
            act: Rc::new(move |window, cx| window.dispatch_action(what.action(), cx)),
        })
    }

    pub fn from_menu(line: MenuLine) -> Self {
        match line {
            MenuLine::Separator => Self::Separator,
            MenuLine::Item { title, what, keys } => Self::of(title, what, keys),
            MenuLine::Submenu { title, lines } => Self::Submenu {
                title: title.into(),
                lines: lines.into_iter().map(Self::from_menu).collect(),
            },
        }
    }
}

pub struct Closed;

pub struct Menu {
    lines: Vec<Line>,
    position: Point<Pixels>,
    anchor: Anchor,
    focus: FocusHandle,
    /// What had the focus before, to give it back to.
    previous: Option<FocusHandle>,
    chosen: Option<usize>,
    submenu: Option<(usize, Entity<Menu>, Subscription)>,
    is_submenu: bool,
    _blur: Subscription,
}

impl EventEmitter<Closed> for Menu {}

impl Focusable for Menu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Menu {
    pub fn open(
        lines: Vec<Line>,
        position: Point<Pixels>,
        anchor: Anchor,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let previous = window.focused(cx);
        let menu = cx.new(|cx| Self::build(lines, position, anchor, previous, false, window, cx));
        let focus = menu.read(cx).focus.clone();
        window.focus(&focus, cx);
        menu
    }

    fn build(
        lines: Vec<Line>,
        position: Point<Pixels>,
        anchor: Anchor,
        previous: Option<FocusHandle>,
        is_submenu: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let blur = cx.on_focus_out(&focus, window, |this, _, window, cx| {
            let in_submenu = this
                .submenu
                .as_ref()
                .is_some_and(|(_, menu, _)| menu.read(cx).focus.contains_focused(window, cx));
            if !in_submenu && !this.is_submenu {
                cx.emit(Closed);
            }
        });
        Self {
            lines,
            position,
            anchor,
            focus,
            previous,
            chosen: None,
            submenu: None,
            is_submenu,
            _blur: blur,
        }
    }

    fn is_choosable(&self, index: usize) -> bool {
        match &self.lines[index] {
            Line::Separator => false,
            Line::Item(item) => !item.is_disabled,
            Line::Submenu { lines, .. } => !lines.is_empty(),
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.lines.len();
        let start = self.chosen.unwrap_or(if forward { count - 1 } else { 0 });
        let next = (1..=count)
            .map(|step| {
                if forward {
                    (start + step) % count
                } else {
                    (start + count - step) % count
                }
            })
            .find(|&index| self.is_choosable(index));
        self.chosen = next;
        self.submenu = None;
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.previous.take() {
            window.focus(&previous, cx);
        }
        cx.emit(Closed);
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_choosable(index) {
            return;
        }
        match self.lines[index].clone() {
            Line::Item(item) => {
                self.close(window, cx);
                // Once the focus is back where it was, so that the command
                // reaches what it is meant for.
                window.defer(cx, move |window, cx| (item.act)(window, cx));
            }
            Line::Submenu { .. } => self.open_submenu(index, true, window, cx),
            Line::Separator => {}
        }
    }

    fn open_submenu(
        &mut self,
        index: usize,
        take_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .submenu
            .as_ref()
            .is_some_and(|(open, ..)| *open == index)
        {
            return;
        }
        let Line::Submenu { lines, .. } = &self.lines[index] else {
            return;
        };
        let lines = lines.clone();
        let previous = self.previous.clone();
        let menu = cx.new(|cx| {
            let origin = point(px(0.0), px(0.0));
            let mut menu = Self::build(lines, origin, Anchor::TopLeft, previous, true, window, cx);
            if take_focus {
                menu.step(true, cx);
            }
            menu
        });
        if take_focus {
            let focus = menu.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
        let closed = cx.subscribe_in(&menu, window, |this, _, _: &Closed, window, cx| {
            this.previous = None;
            this.close(window, cx);
        });
        self.submenu = Some((index, menu, closed));
        cx.notify();
    }

    fn on_key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        match key {
            "down" => self.step(true, cx),
            "up" => self.step(false, cx),
            "home" => {
                self.chosen = None;
                self.step(true, cx);
            }
            "end" => {
                self.chosen = None;
                self.step(false, cx);
            }
            "escape" => self.close(window, cx),
            "left" if self.is_submenu => cx.propagate(),
            "right" => {
                if let Some(index) = self.chosen {
                    self.open_submenu(index, true, window, cx);
                }
            }
            "left" => {
                // Reaches the outer menu when a submenu lets it through.
                if self.submenu.take().is_some() {
                    window.focus(&self.focus, cx);
                    cx.notify();
                }
            }
            "enter" | "space" => {
                if let Some(index) = self.chosen {
                    self.choose(index, window, cx);
                }
            }
            letter if letter.chars().count() == 1 => {
                // Goes to the next entry that starts with the letter.
                let from = self.chosen.map_or(0, |index| index + 1);
                let count = self.lines.len();
                let found = (0..count).map(|step| (from + step) % count).find(|&index| {
                    let title = match &self.lines[index] {
                        Line::Item(item) => &item.title,
                        Line::Submenu { title, .. } => title,
                        Line::Separator => return false,
                    };
                    self.is_choosable(index) && title.to_lowercase().starts_with(letter)
                });
                if found.is_some() {
                    self.chosen = found;
                    self.submenu = None;
                    cx.notify();
                }
            }
            _ => return cx.propagate(),
        }
        if key != "left" || !self.is_submenu {
            cx.stop_propagation();
        }
    }

    fn panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        let has_checks = self
            .lines
            .iter()
            .any(|line| matches!(line, Line::Item(item) if item.is_checked));
        let lines = self.lines.clone();
        div()
            .id("menu")
            .role(Role::Menu)
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .min_w(px(200.0))
            .max_w(px(420.0))
            .max_h(px(620.0))
            .overflow_y_scroll()
            .p(px(5.0))
            .rounded(px(10.0))
            .bg(skin.sheet)
            .text_color(skin.ink)
            .text_size(px(13.0))
            .shadow(ui::floating(&skin))
            .children(lines.into_iter().enumerate().map(|(index, line)| {
                let is_chosen = self.chosen == Some(index)
                    || self
                        .submenu
                        .as_ref()
                        .is_some_and(|(open, ..)| *open == index);
                let row = |title: SharedString, is_disabled: bool| {
                    div()
                        .id(index)
                        .role(Role::MenuItem)
                        .aria_label(title.clone())
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(26.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .when(is_disabled, |this| {
                            this.text_color(skin.ink_faint).opacity(0.75)
                        })
                        .when(is_chosen && !is_disabled, |this| {
                            this.bg(skin.accent).text_color(skin.on_accent)
                        })
                };
                match line {
                    Line::Separator => div()
                        .my(px(5.0))
                        .mx(px(9.0))
                        .h(px(1.0))
                        .bg(skin.line)
                        .into_any_element(),
                    Line::Item(item) => {
                        row(item.title.clone(), item.is_disabled)
                            .when(has_checks, |this| {
                                this.child(div().w(px(14.0)).when(item.is_checked, |this| {
                                    this.child(Icon::Check.sized(14.0))
                                }))
                            })
                            .child(div().flex_1().truncate().child(item.title.clone()))
                            .children(item.keys.as_ref().map(|keys| {
                                div()
                                    .pl(px(20.0))
                                    .text_color(if is_chosen {
                                        skin.on_accent
                                    } else {
                                        skin.ink_faint
                                    })
                                    .child(ui::readable_keys(keys).join(" "))
                            }))
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                if *hovered {
                                    this.chosen = Some(index);
                                    this.submenu = None;
                                } else if this.chosen == Some(index) {
                                    this.chosen = None;
                                }
                                cx.notify();
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose(index, window, cx);
                            }))
                            .into_any_element()
                    }
                    Line::Submenu { title, lines } => row(title.clone(), lines.is_empty())
                        .relative()
                        .when(has_checks, |this| this.child(div().w(px(14.0))))
                        .child(div().flex_1().truncate().child(title))
                        .child(Icon::ChevronRight.sized(13.0))
                        .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                            if *hovered {
                                this.chosen = Some(index);
                                this.submenu =
                                    this.submenu.take().filter(|(open, ..)| *open == index);
                                if this.is_choosable(index) {
                                    this.open_submenu(index, false, window, cx);
                                }
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.choose(index, window, cx);
                        }))
                        .children(
                            self.submenu
                                .as_ref()
                                .filter(|(open, ..)| *open == index)
                                .map(|(_, menu, _)| {
                                    div().absolute().top(px(-5.0)).right(px(-3.0)).child(
                                        anchored()
                                            .snap_to_window_with_margin(px(8.0))
                                            .child(menu.clone()),
                                    )
                                }),
                        )
                        .into_any_element(),
                }
            }))
    }
}

impl Render for Menu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_submenu {
            return self.panel(cx).into_any_element();
        }
        let (position, anchor) = (self.position, self.anchor);
        deferred(
            anchored()
                .position(position)
                .anchor(anchor)
                .snap_to_window_with_margin(px(8.0))
                .child(div().child(self.panel(cx)).on_mouse_down_out(cx.listener(
                    |this, event: &gpui::MouseDownEvent, window, cx| {
                        // A press on an open submenu is not outside.
                        let over_submenu = this.submenu.as_ref().is_some_and(|(_, menu, _)| {
                            menu.read(cx).focus.contains_focused(window, cx)
                        });
                        if !over_submenu || event.button != MouseButton::Left {
                            this.close(window, cx);
                        }
                    },
                ))),
        )
        .with_priority(3)
        .into_any_element()
    }
}
