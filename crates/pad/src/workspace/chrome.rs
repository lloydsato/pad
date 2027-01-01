//! Drawing a window.

use gpui::{
    Anchor, App, AppContext, Bounds, ClickEvent, Context, CursorStyle, Div, Entity, ExternalPaths,
    FontWeight, Hsla, IntoElement, MouseButton, MouseDownEvent, PathBuilder, Pixels, Render, Role,
    ScrollHandle, SharedString, Stateful, Window, WindowControlArea, canvas, div, fill, point,
    prelude::*, px, relative,
};
use pad_core::{editor::count, stats::Sum, text::Point as TextPoint};

use super::{Content, Workspace, readable_path, schedule_session_save};
use crate::{
    assets::Icon,
    buffer::{Buffer, Conflict},
    commands::{self, AppCommand, Do},
    editor::EditorView,
    frame, macros,
    menu::Line,
    problems, question,
    skin::{ActiveSkin, Skin},
    state::AppState,
    ui::{self, Named, Rounding},
};

const TITLE_BAR: f32 = 44.0;
const TAB: f32 = 36.0;
/// Between the page and the edge of the window.
const GAP: f32 = 8.0;
const RADIUS: f32 = 10.0;
/// The least width of the sidebar and of the page.
const SIDEBAR: f32 = 180.0;
const PAGE: f32 = 340.0;
/// How far a tab curves out at its foot.
const FOOT: f32 = 9.0;
/// Where the strip of tabs fades out if there are more.
const FADE: f32 = 16.0;
const IS_MAC: bool = cfg!(target_os = "macos");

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
        let room = f32::from(frame::size(window).width) - PAGE - GAP;
        let is_enough = self.sidebar_open && room >= SIDEBAR;
        is_enough.then(|| self.sidebar_width.min(room))
    }

    /// Makes a window wider if it is too narrow for the sidebar.
    pub(super) fn make_room_for_sidebar(&self, window: &mut Window) {
        if self.sidebar_open && self.room_for_sidebar(window).is_none() {
            let (outer, inner) = (window.viewport_size(), frame::size(window));
            let width = px(SIDEBAR + PAGE + GAP) + outer.width - inner.width;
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

    fn title_bar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let skin = cx.skin();
        let is_fullscreen = window.is_fullscreen();
        let has_lights = IS_MAC && !is_fullscreen;
        let side = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(TAB))
            .pl(px(if has_lights { 78.0 } else { 14.0 }))
            .when_some(self.sidebar_shown, |this, width| {
                this.w(px(width)).justify_between().pr(px(10.0))
            })
            .when(self.sidebar_shown.is_none(), |this| {
                this.gap(px(4.0)).pr(px(4.0))
            })
            .child(if IS_MAC {
                div().into_any_element()
            } else {
                let menu = ui::icon_button("main-menu", Icon::Menu, "Menu", 28.0, false, cx);
                frame::pressable(menu)
                    .on_click(cx.listener(|this, _, window, cx| {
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
                    .into_any_element()
            })
            .child(frame::pressable(ui::command_button(
                "toggle-sidebar",
                Icon::PanelLeft,
                28.0,
                false,
                cx,
            )));

        let is_split = self.panes.len() > 1;
        let split = if is_split {
            "close-split"
        } else {
            "split-right"
        };
        let has_map = cx.settings().document_map;
        let bar = div().flex().flex_none().items_end().h(px(TITLE_BAR));
        self.grip
            .bar(bar)
            .child(side)
            .child(self.tab_strip(&skin, cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.0))
                    .h(px(TAB))
                    .pl(px(6.0))
                    .pr(px(10.0))
                    .child(frame::pressable(ui::command_button(
                        split,
                        Icon::Split,
                        28.0,
                        is_split,
                        cx,
                    )))
                    .child(frame::pressable(ui::command_button(
                        "toggle-map",
                        Icon::Map,
                        28.0,
                        has_map,
                        cx,
                    )))
                    .when(frame::has_own_buttons(window), |this| {
                        this.child(window_buttons(window, cx))
                    }),
            )
    }

    fn tab_strip(&self, skin: &Skin, cx: &mut Context<Self>) -> Div {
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
            wrapper.child(self.tab_button(tab, is_active, is_flush, skin, cx))
        });
        let tabs: Vec<_> = tabs.collect();
        // Painted once everything has its place, so that it is never outdated.
        let (scroll, desk) = (self.tab_scroll.clone(), skin.desk);
        let fades = canvas(
            |_, _, _| {},
            move |bounds, (), window, _| paint_fades(bounds, &scroll, desk, window),
        );
        let strip = |tabs: Stateful<Div>| {
            div()
                .relative()
                .flex()
                .flex_initial()
                .min_w_0()
                .child(tabs)
                .child(fades.absolute().inset_0().size_full())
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
                    .named("Open documents")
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
                        26.0,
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
                    .min_w(px(24.0))
                    .on_drop(cx.listener(|this, dragged: &DraggedTab, _, cx| {
                        this.move_tab(dragged.id, None, cx);
                    })),
            )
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
            .max_w(px(240.0))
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
            let left = width * self.split;
            (left, width - left)
        } else {
            (width, width)
        };
        let first = self.pane(0, left, window, cx);
        if !is_split {
            return first.size_full();
        }
        let second = self.pane(1, right, window, cx);
        let share = relative(self.split);
        let (first, second) = if self.split_down {
            (
                first.w_full().h(share).flex_none(),
                second.w_full().flex_1().min_h_0(),
            )
        } else {
            (
                first.h_full().w(share).flex_none(),
                second.h_full().flex_1().min_w_0(),
            )
        };
        div()
            .flex()
            .size_full()
            .when(self.split_down, |this| this.flex_col())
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
                if let Some(page) = self.page_bounds {
                    let share = if self.split_down {
                        (position.y - page.top()) / page.size.height
                    } else {
                        (position.x - page.left()) / page.size.width
                    };
                    self.split = share.clamp(0.15, 0.85);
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
            Content::Compare(view) => base.child(view.clone()),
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
        let (mut folders, name, symbols) = {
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
        // Folders give way first, from the left. What is left after that gets
        // shorter, the name of the file last of all.
        let space = |text: &str| ui::text_width(text, 12.0, window) + SIGN + 2.0 * SPACE;
        let fixed: f32 = symbols.iter().map(|name| space(name)).sum();
        let widths: Vec<f32> = folders.iter().map(|name| space(name)).collect();
        let room = width - 2.0 * MARGIN - fixed - space(&name);
        let dropped = folders_to_drop(&widths, space("…"), room);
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
    fn notice(&self, buffer: &Entity<Buffer>, skin: &Skin, cx: &mut Context<Self>) -> Option<Div> {
        let state = buffer.read(cx);
        let bar = |icon: Icon, text: &str| ui::notice(icon, text, skin).border_b_1();
        let small = |id: &'static str, title: &'static str| {
            ui::button(id, title, false, cx)
                .h(px(28.0))
                .rounded(px(7.0))
        };
        let buffer = buffer.clone();
        match state.conflict {
            Some(Conflict::Changed) => {
                let keep = buffer.clone();
                return Some(
                    bar(
                        Icon::Alert,
                        "Another app changed this file while you were editing it.",
                    )
                    .child(
                        small("notice-compare", "Compare").on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(Do(AppCommand::CompareWithSaved)), cx);
                        }),
                    )
                    .child(
                        small("notice-reload", "Use Theirs").on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(Do(AppCommand::Reload)), cx);
                        }),
                    )
                    .child(small("notice-keep", "Keep Mine").on_click(move |_, _, cx| {
                        keep.update(cx, |buffer, cx| {
                            buffer.conflict = None;
                            cx.notify();
                        });
                    })),
                );
            }
            Some(Conflict::Deleted) => {
                let keep = buffer.clone();
                return Some(
                    bar(
                        Icon::Alert,
                        "This file was moved or deleted. Its text is still here.",
                    )
                    .child(
                        small("notice-save", "Save Again").on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(Do(AppCommand::Save)), cx);
                        }),
                    )
                    .child(small("notice-fine", "OK").on_click(move |_, _, cx| {
                        keep.update(cx, |buffer, cx| {
                            buffer.conflict = None;
                            cx.notify();
                        });
                    })),
                );
            }
            None => {}
        }
        if state.is_binary || state.had_errors {
            let text = if state.is_binary {
                "This does not look like a text file. Saving changes may damage it."
            } else {
                "Some of this file does not make sense in this text encoding."
            };
            return Some(
                bar(Icon::Info, text)
                    .child(
                        small("notice-encoding", "Choose Encoding").on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(Do(AppCommand::ChooseEncoding)), cx);
                        }),
                    )
                    .child(small("notice-dismiss", "OK").on_click(move |_, _, cx| {
                        buffer.update(cx, |buffer, cx| {
                            buffer.is_binary = false;
                            buffer.had_errors = false;
                            cx.notify();
                        });
                    })),
            );
        }
        None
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
    fn welcome(&self, skin: &Skin, cx: &mut Context<Self>) -> Div {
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
                .child(div().flex_none().child(name))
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
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .text_size(px(13.0))
            .child(
                div()
                    .w(px(420.0))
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

    fn status_bar(&self, skin: &Skin, cx: &mut Context<Self>) -> Div {
        let item = |id: &'static str, text: String, command: Option<AppCommand>| {
            let item = div()
                .id(id)
                .flex_none()
                .h(px(20.0))
                .px(px(6.0))
                .mx(px(-6.0))
                .flex()
                .items_center()
                .rounded(px(5.0))
                .child(text.clone());
            item.when_some(command, |this, command| {
                ui::as_button(this, text, ui::focus_ring(skin))
                    .hover(|style| style.bg(skin.hover).text_color(skin.ink))
                    .on_click(move |_, window, cx| {
                        window.dispatch_action(Box::new(Do(command.clone())), cx);
                    })
            })
        };
        let mut left = div().flex().items_center().gap(px(18.0)).min_w_0();
        let mut right = div().flex().flex_none().items_center().gap(px(18.0));
        if let Some(number) = macros::recording(cx) {
            let label = "Stop recording the macro";
            left = left.child(
                ui::as_button(div().id("recording"), label, ui::focus_ring(skin))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .h(px(20.0))
                    .px(px(6.0))
                    .mx(px(-6.0))
                    .rounded(px(5.0))
                    .hover(|style| style.bg(skin.hover))
                    .text_color(skin.on_removed)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(ui::dot(gpui::rgb(0xE5_48_4D).into(), 8.0))
                    .child(match number {
                        0 => "Recording macro".to_owned(),
                        number => format!("Recording macro, {}", count(number, "step", "steps")),
                    })
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(Do(AppCommand::RecordMacro)), cx);
                    }),
            );
        }
        let scripts = self.scripts.iter().filter(|script| script.is_shown);
        let scripts = scripts.map(|script| {
            let (id, title) = (script.running.id(), &script.running.title);
            let label = format!("Stop {title}");
            ui::as_button(
                div().id(("script", id)),
                label.clone(),
                ui::focus_ring(skin),
            )
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w(px(20.0))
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
            .child(div().truncate().child(format!("Running {title}")))
            .on_click(cx.listener(move |this, _, _, cx| this.stop_script(id, cx)))
        });
        if let Some(view) = self.active_view(cx) {
            let view = view.read(cx);
            let buffer = view.buffer.read(cx);
            let document = &buffer.document;
            let text = document.text();
            for (index, text) in selection_summary(view.selections(), text)
                .into_iter()
                .enumerate()
            {
                let id = if index == 0 {
                    "status-caret"
                } else {
                    "status-more"
                };
                let command = (index == 0).then_some(AppCommand::GoToLine);
                left = left.child(item(id, text, command));
            }
            left = left.children(scripts);
            if let Some(message) = &self.message {
                left = left.child(
                    div()
                        .id("status-message")
                        .role(Role::Status)
                        .truncate()
                        .text_color(if message.failed {
                            skin.on_removed
                        } else {
                            skin.ink
                        })
                        .child(message.text.clone()),
                );
            } else if !view.selections().has_ranges() {
                let shown = view.editor.display().filtered_lines();
                let lines = match shown {
                    Some(shown) => format!(
                        "{} of {}",
                        pad_core::editor::grouped(shown),
                        count(text.line_count(), "line", "lines")
                    ),
                    None => count(text.line_count(), "line", "lines"),
                };
                left = left.child(item("status-lines", lines, Some(AppCommand::Statistics)));
            }
            if self.active_tab().is_some_and(|tab| tab.follows) {
                left = left.child(item(
                    "status-follow",
                    "Following new lines".into(),
                    Some(AppCommand::FollowFile),
                ));
            }
            if buffer.is_note() && self.message.is_none() && !view.selections().has_ranges() {
                left = left.child(
                    div()
                        .truncate()
                        .text_color(skin.ink_faint)
                        .child("Kept between launches, no file needed"),
                );
            }
            if document.read_only {
                right = right.child(item(
                    "status-read-only",
                    "Read-only".into(),
                    Some(AppCommand::ToggleReadOnly),
                ));
            }
            let indent = document.indent();
            let indent = if indent.tabs {
                format!("Tabs: {}", indent.width)
            } else {
                format!("Spaces: {}", indent.width)
            };
            let endings = document.line_endings();
            let ending = if endings.is_mixed() {
                "Mixed line endings".to_owned()
            } else {
                document.line_ending().name().to_owned()
            };
            right = right
                .child(item(
                    "status-indent",
                    indent,
                    Some(AppCommand::ChooseIndent),
                ))
                .child(item(
                    "status-encoding",
                    document.encoding().name().to_owned(),
                    Some(AppCommand::ChooseEncoding),
                ))
                .child(item(
                    "status-ending",
                    ending,
                    Some(AppCommand::ChooseLineEnding),
                ))
                .child(item(
                    "status-language",
                    document.language().name.clone(),
                    Some(AppCommand::ChooseLanguage),
                ));
        } else if let Some(message) = &self.message {
            left = left.child(message.text.clone());
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(24.0))
            .w_full()
            .h(px(28.0))
            .px(px(16.0))
            .text_size(px(12.0))
            .text_color(skin.ink_soft)
            .child(left)
            .child(right)
    }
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
/// Lets the strip of tabs fade out on the sides where there are more.
fn paint_fades(strip: Bounds<Pixels>, scroll: &ScrollHandle, desk: Hsla, window: &mut Window) {
    let scrolled = -scroll.offset().x;
    // The foot of a tab at the edge stays as it is.
    let size = gpui::size(px(FADE), strip.size.height - px(5.0));
    let mut fade = |left: Pixels, from: Hsla, to: Hsla| {
        let stop = gpui::linear_color_stop;
        let gradient = gpui::linear_gradient(90.0, stop(from, 0.0), stop(to, 1.0));
        window.paint_quad(fill(Bounds::new(point(left, strip.top()), size), gradient));
    };
    let clear = desk.opacity(0.0);
    if scrolled > px(1.0) {
        fade(strip.left(), desk, clear);
    }
    if scrolled < scroll.max_offset().x - px(1.0) {
        fade(strip.right() - px(FADE), clear, desk);
    }
}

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
        frame::pressable(ui::icon_button(id, icon, label, 28.0, false, cx))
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
        let room = f32::from(frame::size(window).width) - self.sidebar_shown.unwrap_or(0.0);
        if room != self.tab_room {
            self.tab_room = room;
            self.reveal_tab();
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
            .child(self.status_bar(&skin, cx))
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
