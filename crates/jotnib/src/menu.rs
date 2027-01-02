//! Menus that open on a right click or from a button.

use std::{rc::Rc, time::Duration};

use gpui::{
    Anchor, App, AppContext, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, Pixels, Point, Render, Role, ScrollHandle, SharedString, Subscription, Task,
    Window, div, point, prelude::*, px,
};

use crate::{
    assets::Icon,
    commands::{self, AppCommand, MenuLine, What},
    frame,
    paths::path_text,
    scroll,
    skin::ActiveSkin,
    state::AppState,
    ui::{self, Named, Shortened, Spoken, Watched},
};

/// How long an open submenu stays when the pointer crosses other lines on its
/// way there.
const PATIENCE: Duration = Duration::from_millis(220);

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
    /// Whether the title is where a file is.
    pub is_path: bool,
    pub keys: Option<String>,
    pub is_checked: bool,
    pub is_disabled: bool,
    pub act: Act,
}

impl Item {
    fn spoken(&self) -> String {
        let check = ui::checked_state(self.is_checked);
        let keys = self.keys.as_deref().map(ui::spoken_keys);
        ui::spoken_with(self.title.clone(), &[check, &keys.unwrap_or_default()])
    }
}

impl Line {
    pub fn new(
        title: impl Into<SharedString>,
        act: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self::Item(Item {
            title: title.into(),
            is_path: false,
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
        let is_on = cx.state().switched_on.contains(&entry.id);
        Self::of(entry.title.to_owned(), entry.what.clone(), keys).checked(is_on)
    }

    /// What to choose it by, if it can be chosen.
    fn name(&self) -> Option<&SharedString> {
        match self {
            Self::Separator => None,
            Self::Item(item) => (!item.is_disabled).then_some(&item.title),
            Self::Submenu { title, lines } => (!lines.is_empty()).then_some(title),
        }
    }

    fn of(title: String, what: What, keys: Option<String>) -> Self {
        Self::Item(Item {
            title: title.into(),
            is_path: matches!(what, What::App(AppCommand::OpenPath(_))),
            keys,
            is_checked: false,
            is_disabled: false,
            act: Rc::new(move |window, cx| window.dispatch_action(what.action(), cx)),
        })
    }

    pub fn from_menu(line: MenuLine) -> Self {
        match line {
            MenuLine::Separator => Self::Separator,
            MenuLine::Item {
                title,
                what,
                keys,
                is_on,
            } => Self::of(title, what, keys).checked(is_on),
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
    typed: ui::Typed,
    position: Point<Pixels>,
    anchor: Anchor,
    focus: FocusHandle,
    /// What had the focus before, to give it back to.
    previous: Option<FocusHandle>,
    chosen: Option<usize>,
    submenu: Option<(usize, Entity<Menu>, Subscription)>,
    /// Where the pointer was last.
    pointer: Point<Pixels>,
    /// Goes to another line when the pointer stays on it.
    turning: Option<(usize, Task<()>)>,
    scroll: ScrollHandle,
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
        let menu = cx.new(|cx| {
            let mut menu = Self::build(lines, position, anchor, previous, false, window, cx);
            if window.last_input_was_keyboard() {
                menu.step(true, cx);
            }
            menu
        });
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
            typed: ui::Typed::default(),
            position,
            anchor,
            focus,
            previous,
            chosen: None,
            scroll: ScrollHandle::new(),
            submenu: None,
            pointer: window.mouse_position(),
            turning: None,
            is_submenu,
            _blur: blur,
        }
    }

    fn is_choosable(&self, index: usize) -> bool {
        self.lines[index].name().is_some()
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
        self.show_chosen();
        self.submenu = None;
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        if let Some((open, menu, _)) = &self.submenu
            && *open == index
        {
            if take_focus {
                // The pointer opened it, and now the keyboard goes there.
                let menu = menu.clone();
                menu.update(cx, |menu, cx| menu.step(true, cx));
                window.focus(&menu.focus_handle(cx), cx);
            }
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

    /// The pointer came to a line. It may only cross it on the way to the open
    /// submenu, which is somewhere to the side.
    fn point_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let way = window.mouse_position() - self.pointer;
        let goes_sideways = way.x.abs() * 2.0 > way.y.abs();
        let is_other = |(open, ..): &(usize, _, _)| *open != index;
        if !goes_sideways || !self.submenu.as_ref().is_some_and(is_other) {
            return self.turn_to(index, window, cx);
        }
        self.turn_soon(index, window, cx);
    }

    fn turn_soon(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let turn = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            let _ = this.update_in(cx, |this, window, cx| this.turn_to(index, window, cx));
        });
        self.turning = Some((index, turn));
    }

    fn turn_to(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.turning = None;
        self.chosen = Some(index);
        if self
            .submenu
            .as_ref()
            .is_some_and(|(open, ..)| *open != index)
        {
            self.close_submenu(window, cx);
        }
        if self.is_choosable(index) {
            self.open_submenu(index, false, window, cx);
        }
        cx.notify();
    }

    /// The keyboard comes back if it is in there.
    fn close_submenu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, menu, _)) = self.submenu.take()
            && menu.read(cx).focus.contains_focused(window, cx)
        {
            window.focus(&self.focus, cx);
        }
    }

    /// Another line may have come below the pointer without any movement of it.
    fn scrolled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pointer = window.mouse_position();
        let is_there = |index: &usize| {
            let line = self.scroll.bounds_for_item(*index);
            line.is_some_and(|line| (line + self.scroll.offset()).contains(&pointer))
        };
        let there = (0..self.lines.len()).find(is_there);
        if there == self.chosen {
            return;
        }
        self.close_submenu(window, cx);
        self.turning = None;
        self.chosen = there.filter(|index| !matches!(self.lines[*index], Line::Separator));
        if let Some(index) = self.chosen {
            self.turn_soon(index, window, cx);
        }
        cx.notify();
    }

    /// In a small window a menu has to be scrolled.
    fn show_chosen(&self) {
        if let Some(index) = self.chosen {
            self.scroll.scroll_to_item(index);
        }
    }

    fn point_away(&mut self, index: usize, cx: &mut Context<Self>) {
        self.turning.take_if(|(line, _)| *line == index);
        if self.chosen == Some(index) && self.submenu.is_none() {
            self.chosen = None;
            cx.notify();
        }
    }

    fn on_key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        self.turning = None;
        let names = (self.lines.iter()).map(|line| line.name().map(SharedString::to_string));
        let names: Vec<Option<String>> = names.collect();
        let now = cx.background_executor().now();
        let found = (self.typed).find(&event.keystroke, self.chosen, &names, now);
        match key {
            _ if found.is_some() => {
                self.chosen = found;
                self.show_chosen();
                self.submenu = None;
                cx.notify();
            }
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
            "tab" => {}
            "right" => {
                if let Some(index) = self.chosen {
                    self.open_submenu(index, true, window, cx);
                }
            }
            "left" if self.submenu.is_some() => {
                self.submenu = None;
                window.focus(&self.focus, cx);
                cx.notify();
            }
            // For the menu around this one.
            "left" if self.is_submenu => return cx.propagate(),
            "left" => {}
            "enter" | "space" => {
                if let Some(index) = self.chosen {
                    self.choose(index, window, cx);
                }
            }
            _ if ui::letter_of(&event.keystroke).is_some() => {}
            _ => return cx.propagate(),
        }
        cx.stop_propagation();
    }

    fn panel(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        let has_checks = self
            .lines
            .iter()
            .any(|line| matches!(line, Line::Item(item) if item.is_checked));
        let lines = self.lines.clone();
        // How manyth each line is without those that only divide them.
        let mut count = 0;
        let places: Vec<usize> = (lines.iter())
            .map(|line| {
                count += usize::from(!matches!(line, Line::Separator));
                count.saturating_sub(1)
            })
            .collect();
        let room = frame::size(window);
        let (gap, padding) = (px(8.0), px(5.0));
        let highest = px(620.0).min(room.height - gap * 2.0);
        let content = div()
            .id("lines")
            .w_full()
            .max_h(highest - padding * 2.0)
            .px(padding)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|_, _: &gpui::ScrollEvent, window, cx| {
                // Once it is scrolled.
                cx.defer_in(window, Self::scrolled);
            }));
        div()
            .id("menu")
            .above_the_rest()
            .role(Role::Menu)
            .aria_label("Menu")
            .aria_size_of_set(places.last().map_or(0, |last| last + 1))
            .key_context(ui::IN_POPUP)
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, _| {
                this.pointer = event.position;
            }))
            .min_w(px(200.0))
            .max_w(px(420.0).min(room.width - gap * 2.0))
            .py(padding)
            .rounded(px(10.0))
            .bg(skin.sheet)
            .text_color(skin.ink)
            .text_size(px(13.0))
            .shadow(ui::floating_low(&skin))
            .child(
                div()
                    .relative()
                    .child(
                        content.children(lines.into_iter().enumerate().map(|(index, line)| {
                            let is_chosen = self.chosen == Some(index)
                                || self
                                    .submenu
                                    .as_ref()
                                    .is_some_and(|(open, ..)| *open == index);
                            let has_keyboard = self.chosen == Some(index);
                            let row = |title: SharedString, spoken: String, is_disabled: bool| {
                                div()
                                    .id(index)
                                    .role(Role::MenuItem)
                                    .known_as(title)
                                    .aria_label(spoken)
                                    .aria_position_in_set(places[index])
                                    .when(has_keyboard, |this| this.aria_active_descendant())
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .h(px(26.0))
                                    .px(px(9.0))
                                    .rounded(px(6.0))
                                    .when(is_disabled, |this| {
                                        this.text_color(skin.ink_faint)
                                            .opacity(0.75)
                                            .fact(|node| node.set_disabled())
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
                                    row(item.title.clone(), item.spoken(), item.is_disabled)
                                        .when(item.is_checked, |this| {
                                            this.role(Role::MenuItemCheckBox)
                                                .aria_toggled(true.into())
                                        })
                                        .when_some(item.keys.as_deref(), |this, keys| {
                                            this.aria_keyshortcuts(ui::spoken_keys(keys))
                                        })
                                        .when(has_checks, |this| {
                                            this.child(
                                                div().w(px(14.0)).when(item.is_checked, |this| {
                                                    this.child(Icon::Check.sized(14.0))
                                                }),
                                            )
                                        })
                                        .child(div().flex_1().shortened().child(
                                            match item.is_path {
                                                true => {
                                                    path_text(item.title.clone()).into_any_element()
                                                }
                                                false => item.title.clone().into_any_element(),
                                            },
                                        ))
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
                                        .on_hover(cx.listener(
                                            move |this, hovered: &bool, window, cx| match hovered {
                                                true => this.point_at(index, window, cx),
                                                false => this.point_away(index, cx),
                                            },
                                        ))
                                        .on_press(cx.listener(move |this, _, window, cx| {
                                            this.choose(index, window, cx);
                                        }))
                                        .into_any_element()
                                }
                                Line::Submenu { title, lines } => {
                                    let spoken = ui::spoken_with(
                                        title.clone(),
                                        &[ui::open_state("submenu")],
                                    );
                                    row(title.clone(), spoken, lines.is_empty())
                                        .aria_expanded(
                                            self.submenu
                                                .as_ref()
                                                .is_some_and(|(open, ..)| *open == index),
                                        )
                                        .relative()
                                        .when(has_checks, |this| this.child(div().w(px(14.0))))
                                        .child(div().flex_1().shortened().child(title))
                                        .child(Icon::ChevronRight.sized(13.0))
                                        .on_hover(cx.listener(
                                            move |this, hovered: &bool, window, cx| match hovered {
                                                true => this.point_at(index, window, cx),
                                                false => this.point_away(index, cx),
                                            },
                                        ))
                                        .on_press(cx.listener(
                                            move |this, event: &ClickEvent, window, cx| {
                                                match event.is_keyboard() {
                                                    true => this.choose(index, window, cx),
                                                    // The pointer is not in there yet.
                                                    false => this.turn_to(index, window, cx),
                                                }
                                            },
                                        ))
                                        .children(
                                            self.submenu
                                                .as_ref()
                                                .filter(|(open, ..)| *open == index)
                                                .map(|(_, menu, _)| ui::submenu(menu.clone())),
                                        )
                                        .into_any_element()
                                }
                            }
                        })),
                    )
                    .child(scroll::bar("bar", &self.scroll).in_popup()),
            )
    }
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.panel(window, cx).into_any_element();
        if self.is_submenu {
            return panel;
        }
        let close = cx.listener(|this, _, window, cx| this.close(window, cx));
        ui::popup(panel, self.position, self.anchor, close, window).into_any_element()
    }
}
