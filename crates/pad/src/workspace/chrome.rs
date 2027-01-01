//! Drawing a window.

use gpui::{
    Anchor, AnyElement, App, AppContext, Bounds, ClickEvent, Context, CursorStyle, Div, Entity,
    ExternalPaths, FontWeight, Hsla, IntoElement, MouseButton, MouseDownEvent, PathBuilder, Pixels,
    Render, Role, SharedString, Stateful, Window, WindowControlArea, canvas, div, linear_gradient,
    point, prelude::*, px, relative,
};
use pad_core::{editor::count, stats::Sum, text::Point as TextPoint};

use super::{Content, Workspace, readable_path, schedule_session_save};
use crate::{
    assets::Icon,
    buffer::{Buffer, Conflict},
    commands::{self, AppCommand, Do},
    compare,
    editor::{EditorView, MAP_FROM},
    frame, macros,
    menu::Line,
    problems, question,
    skin::{ActiveSkin, Skin},
    state::AppState,
    ui::{self, Named, Rounding, Watched},
};

const TITLE_BAR: f32 = 44.0;
const TAB: f32 = 36.0;
/// Between the page and the edge of the window.
const GAP: f32 = 8.0;
const RADIUS: f32 = 10.0;
/// The least width of the sidebar and of the page.
const SIDEBAR: f32 = 180.0;
const PAGE: f32 = 340.0;
/// The least width and height of each side of a split page.
const SIDE: (f32, f32) = (200.0, 96.0);
/// The icons in the title bar, and the one after the tabs.
const ICON: f32 = 28.0;
const PLUS: f32 = 26.0;
/// What is always left of the title bar to move the window by.
const SPACE: f32 = 24.0;
const WINDOW_BUTTONS: f32 = 8.0 + 3.0 * ICON + 2.0 * 2.0;
/// How far a tab curves out at its foot.
const FOOT: f32 = 9.0;
/// Where the strip of tabs fades out if there are more.
const FADE: f32 = 16.0;
const IS_MAC: bool = cfg!(target_os = "macos");

/// How much of a length the first of two sides gets. Neither gets less than
/// `least`, unless there is not enough for both.
fn first_share(share: f32, length: f32, least: f32) -> f32 {
    let least = least.min(length / 2.0).max(0.0);
    (length * share).clamp(least, (length - least).max(least))
}

/// A tab while it is being dragged.
#[derive(Clone)]
struct DraggedTab {
    id: usize,
    name: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        div()
            .flex()
            .items_center()
            .h(px(30.0))
            .px(px(14.0))
            .rounded(px(8.0))
            .bg(skin.sheet)
            .text_color(skin.ink)
            .text_size(px(13.0))
            .shadow(ui::floating(&skin))
            .child(self.name.clone())
    }
}

/// An edge between two parts that can be moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Edge {
    Sidebar,
    Split,
    Results,
}

impl Render for Edge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Workspace {
    /// How wide the sidebar can be now, if it is open at all. In a narrow window
    /// it gives way to the page, until there is nothing left of it.
    pub(super) fn room_for_sidebar(&self, window: &Window) -> Option<f32> {
        let room = f32::from(frame::size(window).width) - self.least_page() - GAP;
        let is_enough = self.sidebar_open && room >= SIDEBAR;
        is_enough.then(|| self.sidebar_width.min(room))
    }

    fn least_page(&self) -> f32 {
        let is_split = self.panes.len() > 1 && !self.split_down;
        let compares = |tab: &super::Tab| matches!(tab.content, Content::Compare(_));
        match self.active_tab().is_some_and(compares) {
            _ if is_split => PAGE.max(2.0 * SIDE.0),
            true => PAGE.max(2.0 * SIDE.0 + compare::LANE),
            false => PAGE,
        }
    }

    /// Makes a window wider if it is too narrow for the sidebar.
    pub(super) fn make_room_for_sidebar(&self, window: &mut Window) {
        if self.sidebar_open && self.room_for_sidebar(window).is_none() {
            let (outer, inner) = (window.viewport_size(), frame::size(window));
            let width = px(SIDEBAR + self.least_page() + GAP) + outer.width - inner.width;
            window.resize(gpui::size(width, outer.height));
        }
    }

    /// Whether the first tab is the active one and right above the corner of the
    /// page, so that both have to be drawn as one shape.
    fn first_tab_is_flush(&self) -> bool {
        let active = self.active_tab().map(|tab| tab.id);
        self.sidebar_shown.is_some()
            && self.tabs.first().is_some_and(|tab| Some(tab.id) == active)
            && self.tab_scroll.offset().x >= px(-0.5)
    }

    fn title_bar(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let skin = cx.skin();
        let has_lights = IS_MAC && !window.is_fullscreen();
        let start = if has_lights { 78.0 } else { 14.0 };
        let menu = if IS_MAC { 0.0 } else { ICON + 4.0 };
        let left = self.sidebar_shown.unwrap_or(start + menu + ICON + 4.0);
        let side = div()
            .flex()
            .flex_none()
            .items_center()
            .w(px(left))
            .h(px(TAB))
            .pl(px(start))
            .map(|this| match self.sidebar_shown {
                Some(_) => this.justify_between().pr(px(10.0)),
                None => this.gap(px(4.0)),
            })
            .when(self.sidebar_shown.is_some() && IS_MAC, |this| {
                this.justify_end()
            })
            .children((!IS_MAC).then(|| {
                let menu = ui::icon_button("main-menu", Icon::Menu, "Menu", ICON, false, cx);
                frame::pressable(menu).on_click(cx.listener(|this, _, window, cx| {
                    let lines = commands::menus(cx)
                        .into_iter()
                        .map(|(title, lines)| Line::Submenu {
                            title: title.into(),
                            lines: lines.into_iter().map(Line::from_menu).collect(),
                        })
                        .chain([
                            Line::Separator,
                            Line::command("settings", cx),
                            Line::command("shortcuts", cx),
                            Line::command("about", cx),
                            Line::Separator,
                            Line::command("quit", cx),
                        ])
                        .collect();
                    let position = frame::inset(window) + point(px(12.0), px(TITLE_BAR));
                    this.open_menu(lines, position, Anchor::TopLeft, window, cx);
                }))
            }))
            .child(frame::pressable(ui::command_button(
                "toggle-sidebar",
                Icon::PanelLeft,
                ICON,
                false,
                cx,
            )));

        // What is at the right gives way to the tabs if it is of little use.
        let is_split = self.panes.len() > 1;
        let split = if is_split {
            "close-split"
        } else {
            "split-right"
        };
        let has_buttons = frame::has_own_buttons(window);
        let right = |icons: usize| {
            let buttons = if has_buttons { WINDOW_BUTTONS } else { 0.0 };
            6.0 + icons as f32 * (ICON + 2.0) + buttons + 10.0
        };
        let width = f32::from(frame::size(window).width);
        let room = |icons: usize| width - left - right(icons) - PLUS - SPACE;
        let has_map = self.room_for_map(window);
        let has_split = is_split || room(1 + usize::from(has_map)) >= 200.0;
        let icons = usize::from(has_map) + usize::from(has_split);
        let room = room(icons);
        self.keep_tab_in_view(room, cx);
        let split = has_split
            .then(|| frame::pressable(ui::command_button(split, Icon::Split, ICON, is_split, cx)));
        let map = has_map.then(|| {
            let is_on = cx.settings().document_map;
            let map = ui::command_button("toggle-map", Icon::Map, ICON, is_on, cx);
            frame::pressable(map)
        });
        let bar = div().flex().flex_none().items_end().h(px(TITLE_BAR));
        self.grip
            .bar(bar)
            .child(side)
            .child(self.tab_strip(room, &skin, cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_end()
                    .gap(px(2.0))
                    .w(px(right(icons)))
                    .h(px(TAB))
                    .pr(px(10.0))
                    .children(split)
                    .children(map)
                    .when(has_buttons, |this| this.child(window_buttons(window, cx))),
            )
    }

    /// Whether a text is wide enough for a map beside it.
    fn room_for_map(&self, window: &Window) -> bool {
        let left = self.sidebar_shown.unwrap_or(GAP);
        let page = f32::from(frame::size(window).width) - left - GAP;
        let widest = match self.panes.len() > 1 && !self.split_down {
            true => {
                let first = first_share(self.split, page, SIDE.0);
                first.max(page - first)
            }
            false => page,
        };
        widest > MAP_FROM
    }

    /// `room` is for the tabs alone.
    fn tab_strip(&self, room: f32, skin: &Skin, cx: &mut Context<Self>) -> Div {
        let active = self.active_tab().map(|tab| tab.id);
        let tabs = self.tabs.iter().enumerate().map(|(index, tab)| {
            let is_active = Some(tab.id) == active;
            let (is_first, is_last) = (index == 0, index + 1 == self.tabs.len());
            let is_flush = is_first && self.sidebar_shown.is_some();
            // Reaches over its neighbours, so that scrolling to a tab shows its
            // feet as well, clear of where the strip fades out. At both ends
            // there is only room for a foot: what reaches out of the strip
            // would make it scroll although everything fits.
            let wrapper = div().flex_none();
            let wrapper = match (is_first, is_flush) {
                (true, true) => wrapper,
                (true, false) => wrapper.pl(px(FOOT)),
                _ => wrapper.pl(px(FADE)).ml(px(-FADE)),
            };
            let wrapper = match is_last {
                true => wrapper.pr(px(FOOT)),
                false => wrapper.pr(px(FADE)).mr(px(-FADE)),
            };
            // All of the active one is in view, with the button that closes it.
            let most = (room - 2.0 * FADE).clamp(64.0, 240.0);
            let tab = self.tab_button(tab, is_active, is_flush, skin, cx);
            wrapper.child(tab.max_w(px(most)))
        });
        let tabs: Vec<_> = tabs.collect();
        let ends = ui::once_placed(cx, |this, strip, cx| this.strip_ends(strip, cx));
        let strip = |tabs: Stateful<Div>| {
            div()
                .relative()
                .flex()
                .flex_initial()
                .min_w_0()
                .child(tabs)
                .child(ends.absolute().inset_0().size_full())
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_end()
            .h(px(TITLE_BAR))
            .child(strip(
                div()
                    .id("tabs")
                    .role(Role::TabList)
                    .aria_label("Open documents")
                    .flex()
                    .flex_initial()
                    .min_w_0()
                    .gap(px(2.0))
                    .h(px(TITLE_BAR))
                    .items_end()
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(tabs),
            ))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(TAB))
                    .child(frame::pressable(ui::command_button(
                        "new-note",
                        Icon::Plus,
                        PLUS,
                        false,
                        cx,
                    ))),
            )
            .child(
                // The empty rest of the bar, to drop a tab at the end.
                div()
                    .id("tab-space")
                    .flex_1()
                    .h_full()
                    .min_w(px(SPACE))
                    .on_drop(cx.listener(|this, dragged: &DraggedTab, _, cx| {
                        this.move_tab(dragged.id, None, cx);
                    })),
            )
    }

    /// What lies over the strip of tabs at the ends where there are more: it
    /// fades out there, with a button that leads to them.
    fn strip_ends(&self, strip: Bounds<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let skin = cx.skin();
        let scroll = &self.tab_scroll;
        let last = self.tabs.len().saturating_sub(1);
        let places = (0..self.tabs.len()).filter_map(|index| {
            let place = scroll.bounds_for_item(index)?;
            // Without what reaches over its neighbours.
            let reach = |is_outer: bool| px(if is_outer { FOOT } else { FADE });
            let left = place.left() + scroll.offset().x + reach(index == 0);
            let right = place.right() + scroll.offset().x - reach(index == last);
            Some((left, right))
        });
        let places: Vec<(Pixels, Pixels)> = places.collect();
        let active = self.active_tab().map(|tab| tab.id);
        let active = self.tabs.iter().position(|tab| Some(tab.id) == active);
        let end = |is_left: bool| {
            // How far from this end each tab begins and ends.
            let tabs = places.iter().map(|(left, right)| match is_left {
                true => (*left - strip.left(), *right - strip.left()),
                false => (strip.right() - *right, strip.right() - *left),
            });
            let tabs: Vec<(Pixels, Pixels)> = tabs.collect();
            let is_cut = |(near, _): &(Pixels, Pixels)| *near < px(-1.0);
            let next = match is_left {
                true => tabs.iter().rposition(is_cut),
                false => tabs.iter().position(is_cut),
            }?;
            // What is too little of a tab to read any of it is left out. A tab
            // begins with its name, but ends with the button that closes it.
            let least = px(if is_left { 72.0 } else { 44.0 });
            let rest = tabs[next].1;
            let cover = match rest < least {
                // The active one has a foot as well.
                true if Some(next) == active => rest + px(FOOT),
                true => rest,
                false => px(0.0),
            };
            let cover = cover.max(px(FADE));
            let at_end = |part: Div| match is_left {
                true => part.absolute().left_0(),
                false => part.absolute().right_0(),
            };
            // Nothing is left of the active tab where it ends, but if it is only
            // beside that, its foot stays as it is.
            let is_over_active = active
                .and_then(|active| tabs.get(active))
                .is_some_and(|(near, far)| *near < cover && *far > px(0.0));
            let below = if is_over_active { 0.0 } else { 5.0 };
            let part = || at_end(div()).top_0().bottom(px(below));
            let is_cut = |(near, far): &(Pixels, Pixels)| (*near..*far).contains(&cover);
            let fade = tabs.iter().any(is_cut).then(|| {
                let stop = gpui::linear_color_stop;
                let angle = if is_left { 90.0 } else { 270.0 };
                let (from, to) = (stop(skin.desk, 0.0), stop(skin.desk.opacity(0.0), 1.0));
                let fade = part().w(px(FADE)).bg(linear_gradient(angle, from, to));
                match is_left {
                    true => fade.ml(cover),
                    false => fade.mr(cover),
                }
            });
            let (icon, label) = match is_left {
                true => (Icon::ChevronLeft, "Earlier Tabs"),
                false => (Icon::ChevronRight, "Later Tabs"),
            };
            let (hover, ink) = (skin.hover, skin.ink);
            let sign = at_end(div())
                .top(px(TITLE_BAR - TAB + 5.0))
                .w(px(FADE))
                .h(px(TAB - 10.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.0))
                .text_color(skin.ink_soft)
                .group_hover(label, move |style| style.bg(hover).text_color(ink))
                .child(icon.sized(14.0));
            let button = part()
                .w(cover)
                .bg(skin.desk)
                .id(label)
                .group(label)
                .role(Role::Button)
                .named(label)
                .child(sign)
                .tooltip(ui::tooltip(label, None))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab_scroll.scroll_to_item(next);
                    cx.notify();
                }));
            let end = div().absolute().inset_0();
            Some(end.children(fade).child(frame::pressable(button)))
        };
        div()
            .relative()
            .size_full()
            .children(end(true))
            .children(end(false))
            .into_any_element()
    }

    fn tab_button(
        &self,
        tab: &super::Tab,
        is_active: bool,
        is_flush: bool,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = tab.id;
        let name = tab.name(cx);
        let (path, is_dirty) = match &tab.content {
            Content::Page(buffer) => {
                let buffer = buffer.read(cx);
                let path = buffer.path.as_deref().map(readable_path);
                (path, buffer.needs_saving() && !buffer.is_note())
            }
            Content::Compare(_) => (None, false),
        };
        let hint = path.unwrap_or_else(|| match &tab.content {
            Content::Page(_) => "Kept between launches, no file needed".to_owned(),
            Content::Compare(_) => "A comparison".to_owned(),
        });
        let ring = ui::focus_ring(skin);
        let group = SharedString::from(format!("tab-{id}"));
        let sheet = skin.sheet;
        let hover = skin.hover.opacity(0.7);
        let dragged = DraggedTab {
            id,
            name: name.clone(),
        };
        let line = skin.accent;
        // The dot for unsaved changes gives way to the button under the mouse.
        let end = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(16.0))
            .mr(px(-4.0))
            .when(is_dirty, |this| {
                this.child(
                    ui::dot(skin.accent, 8.0)
                        .group_hover(group.clone(), |style| style.opacity(0.0)),
                )
            })
            .when(tab.is_pinned && !is_dirty, |this| {
                this.child(
                    div()
                        .text_color(skin.ink_faint)
                        .group_hover(group.clone(), |style| style.opacity(0.0))
                        .child(Icon::Pin.sized(12.0)),
                )
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .when(!is_active || is_dirty || tab.is_pinned, |this| {
                        this.opacity(0.0)
                            .group_hover(group.clone(), |style| style.opacity(1.0))
                    })
                    .child(
                        div()
                            .id(("close", id))
                            .role(Role::Button)
                            .named(format!("Close {name}"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(16.0))
                            .rounded(px(5.0))
                            .text_color(skin.ink_soft)
                            .hover(|style| style.bg(skin.hover).text_color(skin.ink))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(id, window, cx);
                            }))
                            .child(Icon::Close.sized(13.0)),
                    ),
            );
        frame::pressable(div().id(("tab", id)))
            .group(group)
            .role(Role::Tab)
            .named(if is_dirty {
                format!("{name}, unsaved changes")
            } else {
                name.to_string()
            })
            .aria_selected(is_active)
            .tab_index(0)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(9.0))
            .h(px(TAB))
            .pl(px(14.0))
            .pr(px(14.0))
            .text_size(px(13.0))
            .text_color(if is_active { skin.ink } else { skin.ink_soft })
            .when(is_active, |this| {
                this.font_weight(FontWeight::MEDIUM).child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, (), window, _| {
                            paint_tab(bounds, !is_flush, sheet, window);
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
            })
            .when(!is_active, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(3.0))
                        .bottom(px(5.0))
                        .left(px(2.0))
                        .right(px(2.0))
                        .rounded(px(8.0))
                        .group_hover(SharedString::from(format!("tab-{id}")), |style| {
                            style.bg(hover)
                        }),
                )
            })
            .focus_visible(move |style| style.rounded(px(8.0)).shadow(ring.clone()))
            .child(div().relative().truncate().child(name))
            .child(end)
            .tooltip(ui::tooltip(hint, None))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event, window, cx| {
                    ui::keep_press(event, window, cx);
                    this.activate(id, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_tab(id, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.activate(id, window, cx);
                    this.open_tab_menu(event.position, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.activate(id, window, cx)))
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .drag_over::<DraggedTab>(move |style, _, _, _| style.border_l_2().border_color(line))
            .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| {
                if dragged.id != id {
                    this.move_tab(dragged.id, Some(id), cx);
                }
            }))
    }

    pub(super) fn open_tab_menu(
        &mut self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_pinned = self.active_tab().is_some_and(|tab| tab.is_pinned);
        let has_file = self.active_path(cx).is_some();
        let lines = vec![
            Line::command("close-tab", cx),
            Line::command("close-other-tabs", cx),
            Line::command("close-tabs-right", cx),
            Line::Separator,
            Line::command("pin-tab", cx).checked(is_pinned),
            Line::command("split-right", cx),
            Line::Separator,
            Line::command("rename", cx),
            Line::command("copy-path", cx).disabled(!has_file),
            Line::command("reveal", cx).disabled(!has_file),
            Line::command("compare-with-saved", cx).disabled(!has_file),
            Line::command("versions", cx).disabled(!has_file),
        ];
        self.open_menu(lines, position, Anchor::TopLeft, window, cx);
    }

    // ----- the page ----------------------------------------------------------------------

    fn page(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let skin = cx.skin();
        let left = self.sidebar_shown.unwrap_or(GAP);
        let size = frame::size(window);
        let width = f32::from(size.width) - left - GAP;
        self.find.update(cx, |find, _| find.width = width);
        let flush = self.first_tab_is_flush();
        let rounding = Rounding {
            top_left: if flush { 0.0 } else { RADIUS },
            ..Rounding::all(RADIUS)
        };
        let this = cx.weak_entity();
        let content = if self.tabs.is_empty() {
            self.welcome(&skin, cx).into_any_element()
        } else {
            self.panes(width, window, cx).into_any_element()
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(skin.sheet)
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let _ = this.update(cx, |this, _| this.page_bounds = Some(bounds));
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .when(self.find_open, |this| this.child(self.find.clone()))
            .child(div().flex().flex_1().min_h_0().w_full().child(content))
            .when(self.results_open, |this| {
                // Some of the text stays visible in a low window.
                let most = f32::from(size.height) - TITLE_BAR - 28.0 - 140.0;
                let height = self.results_height.min(most.max(96.0));
                this.child(self.results_panel(height, &skin, cx))
            })
            .children(problems::bar(cx))
            .child(ui::corner_covers(rounding, skin.desk))
    }

    fn panes(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        let skin = cx.skin();
        let is_split = self.panes.len() > 1;
        let (left, right) = if is_split && !self.split_down {
            let left = first_share(self.split, width, SIDE.0);
            (left, width - left)
        } else {
            (width, width)
        };
        let first = self.pane(0, left, window, cx);
        if !is_split {
            return first.size_full();
        }
        let second = self.pane(1, right, window, cx);
        let (first, second) = if self.split_down {
            let height = match self.sides_bounds {
                Some(bounds) => {
                    let height = f32::from(bounds.size.height);
                    px(first_share(self.split, height, SIDE.1)).into()
                }
                None => relative(self.split),
            };
            (
                first.w_full().h(height).flex_none(),
                second.w_full().flex_1().min_h_0(),
            )
        } else {
            (
                first.h_full().w(px(left)).flex_none(),
                second.h_full().flex_1().min_w_0(),
            )
        };
        let this = cx.weak_entity();
        let measure = move |bounds, _: &mut Window, cx: &mut App| {
            let note = |this: &mut Self, _: &mut Context<Self>| {
                this.sides_bounds.replace(bounds) != Some(bounds)
            };
            if this.update(cx, note).unwrap_or(false) {
                // While a window is drawn, a notice alone would be seen only
                // when something else changes.
                let this = this.clone();
                cx.defer(move |cx| {
                    let _ = this.update(cx, |_, cx| cx.notify());
                });
            }
        };
        div()
            .relative()
            .flex()
            .size_full()
            .when(self.split_down, |this| this.flex_col())
            .child(
                canvas(measure, |_, (), _, _| {})
                    .absolute()
                    .inset_0()
                    .size_full(),
            )
            .child(first)
            .child(self.divider(Edge::Split, !self.split_down, &skin, cx))
            .child(second)
    }

    /// A line that can be dragged. It is one point wide, but easy to get hold
    /// of.
    fn divider(
        &self,
        edge: Edge,
        is_vertical: bool,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let name = match edge {
            Edge::Sidebar => "sidebar-edge",
            Edge::Split => "split-edge",
            Edge::Results => "results-edge",
        };
        let accent = skin.accent.opacity(0.5);
        let grip = div()
            .id((name, 1usize))
            .absolute()
            .occlude()
            .map(|this| {
                if is_vertical {
                    this.top_0()
                        .bottom_0()
                        .left(px(-3.0))
                        .w(px(7.0))
                        .cursor(CursorStyle::ResizeLeftRight)
                } else {
                    this.left_0()
                        .right_0()
                        .top(px(-3.0))
                        .h(px(7.0))
                        .cursor(CursorStyle::ResizeUpDown)
                }
            })
            .hover(move |style| style.bg(accent))
            .on_drag(edge, |edge, _, _, cx| cx.new(|_| *edge))
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    match edge {
                        Edge::Sidebar => this.sidebar_width = 248.0,
                        Edge::Split => this.split = 0.5,
                        Edge::Results => this.results_height = 248.0,
                    }
                    cx.notify();
                }
            }));
        div()
            .id(name)
            .relative()
            .flex_none()
            .map(|this| {
                if is_vertical {
                    this.h_full().w(px(1.0))
                } else {
                    this.w_full().h(px(1.0))
                }
            })
            .when(edge != Edge::Sidebar, |this| this.bg(skin.line))
            .child(gpui::deferred(grip))
    }

    fn drag_edge(
        &mut self,
        event: &gpui::DragMoveEvent<Edge>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = event.event.position;
        let edge = *event.drag(cx);
        match edge {
            Edge::Sidebar => {
                let width = f32::from(position.x - frame::inset(window).x);
                // Dragging it almost shut closes it.
                self.sidebar_open = width > 110.0;
                self.sidebar_width = width.clamp(SIDEBAR, 520.0);
            }
            Edge::Split => {
                if let Some(sides) = self.sides_bounds {
                    let (at, length, least) = match self.split_down {
                        true => (position.y - sides.top(), sides.size.height, SIDE.1),
                        false => (position.x - sides.left(), sides.size.width, SIDE.0),
                    };
                    let length = f32::from(length).max(1.0);
                    let first = first_share(f32::from(at) / length, length, least);
                    self.split = first / length;
                }
            }
            Edge::Results => {
                if let Some(page) = self.page_bounds {
                    let height = f32::from(page.bottom() - position.y);
                    let most = f32::from(page.size.height) - 160.0;
                    self.results_height = height.clamp(96.0, most.max(96.0));
                }
            }
        }
        schedule_session_save(cx);
        cx.notify();
    }

    fn pane(&self, index: usize, width: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        let pane = &self.panes[index];
        let base = div().flex().flex_col().min_w_0().overflow_hidden();
        let Some(tab) = pane.tab.and_then(|id| self.tab(id)) else {
            return base;
        };
        match &tab.content {
            Content::Compare(view) => {
                view.update(cx, |view, _| view.width = width);
                base.child(view.clone())
            }
            Content::Page(buffer) => {
                let Some(view) = self.view_in(index, cx) else {
                    return base;
                };
                let skin = cx.skin();
                base.when(!self.find_open, |this| {
                    this.child(self.breadcrumbs(buffer, &view, width, &skin, window, cx))
                })
                .children(self.notice(buffer, &skin, cx))
                .child(div().flex_1().min_h_0().w_full().child(view.clone()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.active_pane = index.min(this.panes.len() - 1);
                        cx.notify();
                    }),
                )
            }
        }
    }

    /// Where the document is and what the caret is in.
    fn breadcrumbs(
        &self,
        buffer: &Entity<Buffer>,
        view: &Entity<EditorView>,
        width: f32,
        skin: &Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        const SPACE: f32 = 5.0;
        const SIGN: f32 = 11.0;
        const MARGIN: f32 = 18.0;
        let (mut folders, name, mut symbols) = {
            let buffer = buffer.read(cx);
            let mut parts: Vec<String> = match &buffer.path {
                Some(path) => self
                    .folders
                    .iter()
                    .find_map(|folder| {
                        let rest = path.strip_prefix(folder).ok()?;
                        let name = folder.file_name()?.to_string_lossy().into_owned();
                        Some(std::iter::once(name).chain(parts_of(rest)).collect())
                    })
                    .unwrap_or_else(|| {
                        let short = readable_path(path);
                        parts_of(std::path::Path::new(&short)).collect()
                    }),
                None => vec!["Notes".to_owned(), buffer.name().to_string()],
            };
            let name = parts.pop().unwrap_or_default();
            let text = buffer.document.text();
            let line = text.line_of(view.read(cx).selections().primary().head.min(text.len()));
            (parts, name, enclosing_symbols(&buffer.symbols, line))
        };
        // Folders give way first, from the left, and then symbols. What is left
        // after that gets shorter, the name of the file last of all.
        let space = |text: &str| ui::text_width(text, 12.0, window) + SIGN + 2.0 * SPACE;
        let widths: Vec<f32> = symbols.iter().map(|name| space(name)).collect();
        let sign = space("…");
        let room = width - 2.0 * MARGIN - space(&name);
        let gone = symbols_to_drop(&widths, room - sign);
        symbols.drain(..gone);
        let room = room - widths[gone..].iter().sum::<f32>();
        let widths: Vec<f32> = folders.iter().map(|name| space(name)).collect();
        let dropped = folders_to_drop(&widths, sign, room);
        if dropped > 0 {
            folders.splice(..dropped, ["…".to_owned()]);
        }
        let separator = || {
            div()
                .flex_none()
                .text_color(skin.ink_faint)
                .child(Icon::ChevronRight.sized(SIGN))
        };
        let mut items = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(SPACE))
            .overflow_hidden();
        for folder in folders {
            items = items
                .child(div().flex_none().child(folder))
                .child(separator());
        }
        items = items.child(
            div()
                .min_w_0()
                .truncate()
                .when(symbols.is_empty(), |this| this.text_color(skin.ink))
                .readable(&name)
                .child(name),
        );
        for (index, name) in symbols.iter().enumerate() {
            let is_last = index + 1 == symbols.len();
            items = items.child(separator()).child(
                div()
                    .id(("symbol", index))
                    .min_w_0()
                    .flex_shrink(1000.0)
                    .truncate()
                    .readable(name)
                    .when(is_last, |this| this.text_color(skin.ink))
                    .hover(|style| style.text_color(skin.accent))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(Do(AppCommand::GoToSymbol)), cx);
                    })
                    .child(name.clone()),
            );
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(px(30.0))
            .px(px(MARGIN))
            .border_b_1()
            .border_color(skin.line)
            .text_size(px(12.0))
            .text_color(skin.ink_soft)
            .child(items)
    }

    /// Something about the document that needs a decision.
    fn notice(&self, buffer: &Entity<Buffer>, skin: &Skin, cx: &App) -> Option<Stateful<Div>> {
        let state = buffer.read(cx);
        let command = |id: &'static str, title: &'static str, command: AppCommand| {
            ui::button(id, title, false, cx).on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(Do(command.clone())), cx);
            })
        };
        let dismiss = |id: &'static str, title: &'static str| {
            let buffer = buffer.clone();
            ui::button(id, title, false, cx).on_click(move |_, _, cx| {
                buffer.update(cx, |buffer, cx| {
                    match buffer.conflict {
                        Some(_) => buffer.conflict = None,
                        None => (buffer.is_binary, buffer.had_errors) = (false, false),
                    }
                    cx.notify();
                });
            })
        };
        let (icon, text, buttons) = match state.conflict {
            Some(Conflict::Changed) => (
                Icon::Alert,
                "Another app changed this file while you were editing it.",
                vec![
                    command("notice-compare", "Compare", AppCommand::CompareWithSaved),
                    command("notice-reload", "Use Theirs", AppCommand::Reload),
                    dismiss("notice-keep", "Keep Mine"),
                ],
            ),
            Some(Conflict::Deleted) => (
                Icon::Alert,
                "This file was moved or deleted. Its text is still here.",
                vec![
                    command("notice-save", "Save Again", AppCommand::Save),
                    dismiss("notice-fine", "OK"),
                ],
            ),
            None if state.is_binary || state.had_errors => (
                Icon::Info,
                match state.is_binary {
                    true => "This does not look like a text file. Saving changes may damage it.",
                    false => "Some of this file does not make sense in this text encoding.",
                },
                vec![
                    command(
                        "notice-encoding",
                        "Choose Encoding",
                        AppCommand::ChooseEncoding,
                    ),
                    dismiss("notice-dismiss", "OK"),
                ],
            ),
            None => return None,
        };
        let notice = ui::notice(icon, text, buttons, skin).border_b_1();
        // In a page that is both narrow and low it leaves room for the text.
        let notice = notice.id("notice").max_h(relative(0.5)).overflow_y_scroll();
        Some(notice.role(Role::Alert).named(text))
    }

    fn results_panel(&self, height: f32, skin: &Skin, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .h(px(height))
            .child(self.divider(Edge::Results, false, skin, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.results.clone()),
            )
    }

    /// What is there when nothing is open.
    fn welcome(&self, skin: &Skin, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = |id: &'static str| {
            let entry = commands::find(id).expect("the command exists");
            let what = entry.what.clone();
            let keys = entry.keys(&cx.settings()).into_iter().next();
            ui::as_button(div().id(id), entry.title, ui::focus_ring(skin))
                .flex()
                .items_center()
                .justify_between()
                .h(px(34.0))
                .px(px(12.0))
                .rounded(px(8.0))
                .hover(|style| style.bg(skin.hover))
                .on_click(move |_, window, cx| window.dispatch_action(what.action(), cx))
                .child(entry.title)
                .children(keys.map(|keys| ui::key_caps(&keys, skin)))
        };
        let recent = cx.state().session.recent_files.clone();
        let recent = recent.into_iter().take(6).enumerate().map(|(index, path)| {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let folder = path.parent().map(readable_path).unwrap_or_default();
            let row = div().id(("recent", index));
            ui::as_button(row, name.clone(), ui::focus_ring(skin))
                .flex()
                .items_center()
                .gap(px(10.0))
                .h(px(30.0))
                .px(px(12.0))
                .rounded(px(8.0))
                .hover(|style| style.bg(skin.hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_paths(vec![path.clone()], window, cx);
                }))
                .child(div().min_w_0().truncate().readable(&name).child(name))
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(skin.ink_faint)
                        .child(folder),
                )
        });
        let recent: Vec<_> = recent.collect();
        div()
            .id("welcome")
            .flex()
            .size_full()
            .overflow_y_scroll()
            .text_size(px(13.0))
            .child(
                div()
                    .m_auto()
                    .w(px(440.0))
                    .max_w_full()
                    .p(px(10.0))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(["new-note", "open", "open-folder", "command-palette"].map(row))
                    .when(!recent.is_empty(), |this| {
                        this.child(
                            div()
                                .px(px(12.0))
                                .pt(px(18.0))
                                .pb(px(4.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(skin.ink_soft)
                                .child("Recent"),
                        )
                        .children(recent)
                    }),
            )
    }

    // ----- status bar ------------------------------------------------------------------------

    /// What matters most of this is there however narrow the window is, and
    /// nothing is ever cut off but a message.
    fn status_bar(&self, skin: &Skin, window: &Window, cx: &mut Context<Self>) -> Div {
        let mut items: Vec<Status> = Vec::new();
        let button = |id: &'static str, text: String, command: AppCommand| {
            ui::as_button(div().id(id), text.clone(), ui::focus_ring(skin))
                .flex_none()
                .flex()
                .items_center()
                .h(px(20.0))
                .px(px(6.0))
                .mx(px(-6.0))
                .rounded(px(5.0))
                .hover(|style| style.bg(skin.hover).text_color(skin.ink))
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(Do(command.clone())), cx);
                })
                .child(text)
        };
        let width = |text: &str| ui::text_width(text, STATUS, window) + 1.0;
        let plain = |matters: u8, id: &'static str, text: String, command: AppCommand| Status {
            matters,
            width: width(&text),
            least: None,
            is_right: false,
            element: button(id, text, command).into_any_element(),
        };
        if let Some(number) = macros::recording(cx) {
            let text = match number {
                0 => "Recording macro".to_owned(),
                number => format!("Recording macro, {}", count(number, "step", "steps")),
            };
            items.push(Status {
                matters: 100,
                width: ui::semibold_width(&text, STATUS, window) + 8.0 + 6.0 + 1.0,
                least: None,
                is_right: false,
                element: button("recording", text, AppCommand::RecordMacro)
                    .aria_label("Stop recording the macro")
                    .gap(px(6.0))
                    .flex_row_reverse()
                    .text_color(skin.on_removed)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(ui::dot(gpui::rgb(0xE5_48_4D).into(), 8.0))
                    .into_any_element(),
            });
        }
        let view = self.active_view(cx);
        if let Some(view) = &view {
            let view = view.read(cx);
            let buffer = view.buffer.read(cx);
            let text = buffer.document.text();
            let mut summary = selection_summary(view.selections(), text).into_iter();
            if let Some(caret) = summary.next() {
                let mut item = plain(80, "status-caret", caret, AppCommand::GoToLine);
                // As much as it can become while typing, so that nothing else
                // comes and goes all the time.
                let lines = pad_core::editor::grouped(text.line_count());
                let most = format!("Line {lines}, column 888");
                item.width = item.width.max(width(&most));
                items.push(item);
            }
            items.extend(summary.map(|more| Status {
                matters: 75,
                width: width(&more),
                least: None,
                is_right: false,
                element: div().flex_none().child(more).into_any_element(),
            }));
        }
        for script in self.scripts.iter().filter(|script| script.is_shown) {
            let (id, title) = (script.running.id(), &script.running.title);
            let label = format!("Stop {title}");
            let text = format!("Running {title}");
            let row = div().id(("script", id));
            items.push(Status {
                matters: 90,
                width: width(&text) + 8.0 + 6.0,
                least: Some(20.0),
                is_right: false,
                element: ui::as_button(row, label.clone(), ui::focus_ring(skin))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(20.0))
                    .px(px(6.0))
                    .mx(px(-6.0))
                    .rounded(px(5.0))
                    .hover(|style| style.bg(skin.hover))
                    .text_color(skin.ink)
                    .tooltip(ui::tooltip(label, None))
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.0))
                            .rounded(px(2.0))
                            .bg(skin.on_removed),
                    )
                    .child(div().truncate().child(text))
                    .on_click(cx.listener(move |this, _, _, cx| this.stop_script(id, cx)))
                    .into_any_element(),
            });
        }
        if let Some(message) = &self.message {
            let color = match message.failed {
                true => skin.on_removed,
                false => skin.ink,
            };
            items.push(Status {
                matters: 95,
                width: width(&message.text),
                least: Some(60.0),
                is_right: false,
                element: div()
                    .id("status-message")
                    .role(Role::Status)
                    .named(message.text.clone())
                    .truncate()
                    .text_color(color)
                    .child(message.text.clone())
                    .into_any_element(),
            });
        }
        if let Some(view) = &view {
            let view = view.read(cx);
            let buffer = view.buffer.read(cx);
            let document = &buffer.document;
            let is_quiet = self.message.is_none() && !view.selections().has_ranges();
            if is_quiet {
                let all = count(document.text().line_count(), "line", "lines");
                let lines = match view.editor.display().filtered_lines() {
                    Some(shown) => format!("{} of {all}", pad_core::editor::grouped(shown)),
                    None => all,
                };
                items.push(plain(35, "status-lines", lines, AppCommand::Statistics));
            }
            if self.active_tab().is_some_and(|tab| tab.follows) {
                let text = "Following new lines".to_owned();
                items.push(plain(65, "status-follow", text, AppCommand::FollowFile));
            }
            if buffer.is_note() && is_quiet {
                let text = "Kept between launches, no file needed";
                items.push(Status {
                    matters: 10,
                    width: width(text),
                    least: None,
                    is_right: false,
                    element: div()
                        .flex_none()
                        .text_color(skin.ink_faint)
                        .child(text)
                        .into_any_element(),
                });
            }
            let indent = document.indent();
            let indent = match indent.tabs {
                true => format!("Tabs: {}", indent.width),
                false => format!("Spaces: {}", indent.width),
            };
            let ending = match document.line_endings().is_mixed() {
                true => "Mixed line endings".to_owned(),
                false => document.line_ending().name().to_owned(),
            };
            let encoding = document.encoding().name().to_owned();
            let language = document.language().name.clone();
            let read_only = document.read_only.then(|| {
                let text = "Read-only".to_owned();
                plain(60, "status-read-only", text, AppCommand::ToggleReadOnly)
            });
            let right = read_only.into_iter().chain([
                plain(40, "status-indent", indent, AppCommand::ChooseIndent),
                plain(50, "status-encoding", encoding, AppCommand::ChooseEncoding),
                plain(45, "status-ending", ending, AppCommand::ChooseLineEnding),
                plain(70, "status-language", language, AppCommand::ChooseLanguage),
            ]);
            items.extend(right.map(|item| Status {
                is_right: true,
                ..item
            }));
        }
        let room = f32::from(frame::size(window).width) - 2.0 * 16.0;
        let widths: Vec<_> = items
            .iter()
            .map(|item| (item.matters, item.width, item.least))
            .collect();
        let widths = fit(&widths, room - 6.0);
        let group = || div().flex().flex_none().items_center().gap(px(STATUS_GAP));
        let (mut left, mut right) = (group(), group());
        for (item, width) in items.into_iter().zip(widths) {
            let Some(width) = width else { continue };
            let element = match item.least {
                Some(_) => div()
                    .max_w(px(width))
                    .child(item.element)
                    .into_any_element(),
                None => item.element,
            };
            if item.is_right {
                right = right.child(element);
            } else {
                left = left.child(element);
            }
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .w_full()
            .h(px(28.0))
            .px(px(16.0))
            .text_size(px(STATUS))
            .text_color(skin.ink_soft)
            .child(left)
            .child(right)
    }
}

/// The size of the letters in the status bar, and what is between two things.
const STATUS: f32 = 12.0;
const STATUS_GAP: f32 = 18.0;

/// Something in the status bar.
struct Status {
    /// What matters more stays when there is less room.
    matters: u8,
    width: f32,
    /// For what can be cut short.
    least: Option<f32>,
    is_right: bool,
    element: AnyElement,
}

/// How wide each of these can be next to each other, if there is room for it at
/// all. The ones that matter most come first, and what follows one that does not
/// fit is left out as well: otherwise things would come and go in no order.
fn fit(items: &[(u8, f32, Option<f32>)], room: f32) -> Vec<Option<f32>> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|index| std::cmp::Reverse(items[*index].0));
    let mut widths = vec![None; items.len()];
    let mut left = room + STATUS_GAP;
    for index in order {
        let (_, width, least) = items[index];
        let most = left - STATUS_GAP;
        if width > most && least.is_none_or(|least| least > most) {
            break;
        }
        let width = width.min(most);
        widths[index] = Some(width);
        left -= width + STATUS_GAP;
    }
    widths
}

/// Where the caret is, or what is selected.
fn selection_summary(selections: &pad_core::Selections, text: &pad_core::Text) -> Vec<String> {
    let primary = selections.primary();
    if !selections.has_ranges() {
        if !selections.is_single() {
            return vec![count(selections.len(), "cursor", "cursors")];
        }
        let TextPoint { line, column } = text.point_of(primary.head);
        let start = text.line_start(line);
        // A column is a character as people see it, not a byte.
        let column = if column > 10_000 {
            column
        } else {
            pad_core::chars::graphemes(&text.slice(start..start + column))
        };
        return vec![format!(
            "Line {}, column {}",
            pad_core::editor::grouped(line + 1),
            pad_core::editor::grouped(column + 1)
        )];
    }
    let mut parts = Vec::new();
    if !selections.is_single() {
        parts.push(count(selections.len(), "cursor", "cursors"));
    }
    let bytes: usize = selections
        .iter()
        .map(|selection| selection.range().len())
        .sum();
    let characters = if bytes > 2_000_000 {
        bytes
    } else {
        selections
            .iter()
            .map(|selection| pad_core::chars::graphemes(&text.slice(selection.range())))
            .sum()
    };
    let lines: usize = selections
        .iter()
        .map(|selection| selection.lines(text).len())
        .sum();
    let mut selected = format!("{} selected", count(characters, "character", "characters"));
    if selections.is_single() && lines > 1 {
        selected = format!("{} on {}", selected, count(lines, "line", "lines"));
    }
    parts.push(selected);
    // Numbers in a selection are usually selected to add them up.
    if bytes < 200_000 {
        let sum = if selections.is_single() {
            let content = text.slice(primary.range());
            Sum::of(content.lines())
        } else {
            let pieces: Vec<_> = selections
                .iter()
                .map(|selection| text.slice(selection.range()))
                .collect();
            Sum::of(pieces.iter().map(|piece| &**piece))
        };
        let is_numbers = || {
            selections.iter().all(|selection| {
                text.slice(selection.range()).lines().all(|line| {
                    let line = line.trim();
                    line.is_empty()
                        || line
                            .chars()
                            .all(|c| c.is_ascii_digit() || " .,'+-−$€£¥%_".contains(c))
                })
            })
        };
        if let Some(sum) = sum.filter(|_| is_numbers()) {
            parts.push(format!(
                "Sum {}, average {}",
                pad_core::stats::readable(sum.total),
                pad_core::stats::readable(sum.average())
            ));
        }
    }
    parts
}

/// How many folders to leave out at the start of a path so that the rest and a
/// sign in their place fit.
fn folders_to_drop(widths: &[f32], sign: f32, room: f32) -> usize {
    // The last few say the most, however much room there is.
    let most = if widths.len() > 4 { 3 } else { widths.len() };
    let fits = |dropped: &usize| {
        let sign = if *dropped > 0 { sign } else { 0.0 };
        sign + widths[*dropped..].iter().sum::<f32>() <= room
    };
    (widths.len() - most..widths.len())
        .find(fits)
        .unwrap_or(widths.len())
}

/// How many symbols to leave out at the start so that something can be read of
/// each of the others.
fn symbols_to_drop(widths: &[f32], room: f32) -> usize {
    const LEAST: f32 = 64.0;
    let fits = |dropped: &usize| {
        let least = widths[*dropped..].iter().map(|width| width.min(LEAST));
        least.sum::<f32>() <= room
    };
    (0..widths.len()).find(fits).unwrap_or(widths.len())
}

fn parts_of(path: &std::path::Path) -> impl Iterator<Item = String> + '_ {
    path.components()
        .filter(|part| !matches!(part, std::path::Component::RootDir))
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
}

/// The names of what a line is in, outermost first.
fn enclosing_symbols(symbols: &[pad_core::syntax::Symbol], line: usize) -> Vec<SharedString> {
    let index = symbols.partition_point(|symbol| symbol.line <= line);
    let mut names: Vec<SharedString> = Vec::new();
    let mut depth = usize::MAX;
    for symbol in symbols[..index].iter().rev() {
        if symbol.depth < depth {
            depth = symbol.depth;
            names.push(symbol.name.clone().into());
            if depth == 0 || names.len() == 3 {
                break;
            }
        }
    }
    names.reverse();
    names
}

/// The shape of the active tab: round at the top, and curving out at the foot
/// so that it grows out of the page.
fn paint_tab(bounds: Bounds<Pixels>, left_foot: bool, color: Hsla, window: &mut Window) {
    let (radius, foot) = (px(RADIUS), px(FOOT));
    // Curves that look like quarter circles.
    let (near, far) = (radius * 0.448, foot * 0.448);
    let (left, right) = (bounds.left(), bounds.right());
    let (top, bottom) = (bounds.top(), bounds.bottom());
    let mut path = PathBuilder::fill();
    if left_foot {
        path.move_to(point(left - foot, bottom));
        path.cubic_bezier_to(
            point(left, bottom - foot),
            point(left - far, bottom),
            point(left, bottom - far),
        );
    } else {
        path.move_to(point(left, bottom));
    }
    path.line_to(point(left, top + radius));
    path.cubic_bezier_to(
        point(left + radius, top),
        point(left, top + near),
        point(left + near, top),
    );
    path.line_to(point(right - radius, top));
    path.cubic_bezier_to(
        point(right, top + radius),
        point(right - near, top),
        point(right, top + near),
    );
    path.line_to(point(right, bottom - foot));
    path.cubic_bezier_to(
        point(right + foot, bottom),
        point(right, bottom - far),
        point(right + far, bottom),
    );
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// Minimise, maximise and close, where the system does not draw them.
fn window_buttons(window: &Window, cx: &App) -> Div {
    let button = |id, icon, label: &'static str, area| {
        frame::pressable(ui::icon_button(id, icon, label, ICON, false, cx))
            .window_control_area(area)
    };
    let (icon, label) = match window.is_maximized() {
        true => (Icon::Copy, "Restore"),
        false => (Icon::Square, "Maximize"),
    };
    let close = |_: &ClickEvent, window: &mut Window, cx: &mut App| {
        window.dispatch_action(Box::new(Do(AppCommand::CloseWindow)), cx);
    };
    div()
        .flex()
        .items_center()
        .gap(px(2.0))
        .pl(px(8.0))
        .child(
            button(
                "window-minimize",
                Icon::Minus,
                "Minimize",
                WindowControlArea::Min,
            )
            .on_click(|_, window, _| window.minimize_window()),
        )
        .child(
            button("window-maximize", icon, label, WindowControlArea::Max)
                .on_click(|_, window, _| window.zoom_window()),
        )
        .child(
            button(
                "window-close",
                Icon::Close,
                "Close",
                WindowControlArea::Close,
            )
            .on_click(close),
        )
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        self.sidebar_shown = self.room_for_sidebar(window);
        if let Some(width) = self.sidebar_shown {
            self.sidebar.update(cx, |sidebar, _| sidebar.width = width);
        }
        if window.is_window_active() {
            let on = self.switched_on(window, cx);
            if cx.state().switched_on != on {
                cx.defer(move |cx| commands::show_switches(on, cx));
            }
        }
        let root = question::guard(div())
            .id("window")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::act))
            .on_action(cx.listener(Self::run_in_text))
            .on_drag_move(cx.listener(Self::drag_edge))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.open_paths(paths.paths().to_vec(), window, cx);
            }))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(skin.desk)
            .text_color(skin.ink)
            .font_family(ui::FONT)
            .text_size(px(13.0))
            .child(self.title_bar(window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when_some(self.sidebar_shown, |this, width| {
                        this.child(
                            div()
                                .flex()
                                .flex_none()
                                .h_full()
                                .w(px(width - 1.0))
                                .child(self.sidebar.clone()),
                        )
                        .child(self.divider(
                            Edge::Sidebar,
                            true,
                            &skin,
                            cx,
                        ))
                    })
                    .when(self.sidebar_shown.is_none(), |this| {
                        this.child(div().flex_none().w(px(GAP)).h_full())
                    })
                    .child(self.page(window, cx))
                    .child(div().flex_none().w(px(GAP)).h_full()),
            )
            .child(self.status_bar(&skin, window, cx))
            .children(self.palette.as_ref().map(|(palette, _)| palette.clone()))
            .child(self.grip.watch())
            .children(self.menu.as_ref().map(|(menu, _)| menu.clone()));
        frame::framed(root, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_bar_has_what_matters_most() {
        let items = [
            (50, 100.0, None),
            (90, 200.0, Some(40.0)),
            (80, 100.0, None),
            (10, 5.0, None),
        ];
        let fit = |room: f32| fit(&items, room);
        let (gap, all) = (
            STATUS_GAP,
            [Some(100.0), Some(200.0), Some(100.0), Some(5.0)],
        );
        assert_eq!(fit(405.0 + 3.0 * gap), all);
        assert_eq!(fit(404.0 + 3.0 * gap), [all[0], all[1], all[2], None]);
        // Something small does not take the place of what matters more.
        assert_eq!(fit(399.0 + 2.0 * gap), [None, all[1], all[2], None]);
        assert_eq!(fit(200.0), [None, all[1], None, None]);
        assert_eq!(fit(150.0), [None, Some(150.0), None, None]);
        assert_eq!(fit(39.0), [None; 4]);
        assert_eq!(fit(-50.0), [None; 4]);
    }

    #[test]
    fn symbols_stay_readable_or_go() {
        let widths = [90.0, 40.0, 120.0];
        assert_eq!(symbols_to_drop(&widths, 168.0), 0);
        assert_eq!(symbols_to_drop(&widths, 167.0), 1);
        assert_eq!(symbols_to_drop(&widths, 103.0), 2);
        assert_eq!(symbols_to_drop(&widths, 63.0), 3);
        assert_eq!(symbols_to_drop(&widths, -10.0), 3);
        assert_eq!(symbols_to_drop(&[], 100.0), 0);
    }

    #[test]
    fn folders_make_room_for_what_matters_more() {
        let widths = [50.0, 60.0, 70.0];
        assert_eq!(folders_to_drop(&widths, 20.0, 180.0), 0);
        assert_eq!(folders_to_drop(&widths, 20.0, 179.0), 1);
        assert_eq!(folders_to_drop(&widths, 20.0, 149.0), 2);
        assert_eq!(folders_to_drop(&widths, 20.0, 89.0), 3);
        assert_eq!(folders_to_drop(&widths, 20.0, -10.0), 3);
        assert_eq!(folders_to_drop(&[], 20.0, 100.0), 0);
        // Long paths are cut in any case.
        assert_eq!(folders_to_drop(&[1.0; 4], 20.0, 1000.0), 0);
        assert_eq!(folders_to_drop(&[1.0; 9], 20.0, 1000.0), 6);
    }
}
