//! The parts every window is made of.

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, AppContext, Bounds, BoxShadow, Context, Div, ElementId, Entity, Hsla,
    IntoElement, KeyContext, KeyDownEvent, MouseButton, MouseDownEvent, PathBuilder, Pixels, Point,
    Render, Role, SharedString, Stateful, TextRun, Window, anchored, canvas, deferred, div, font,
    point, prelude::*, px,
};

use crate::{
    assets::Icon,
    commands,
    editor::EditorView,
    frame,
    skin::{ActiveSkin, Skin},
    state::AppState,
};

/// The font of the system, for everything but the text itself.
pub const FONT: &str = ".SystemUIFont";

/// How wide a line of [`FONT`] is.
pub fn text_width(text: &str, size: f32, window: &Window) -> f32 {
    // The name of a file can have a line break in it.
    let text = SharedString::from(text.replace(['\n', '\r'], " "));
    let run = TextRun {
        len: text.len(),
        font: font(FONT),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text, px(size), &[run], None);
    f32::from(line.width()).ceil()
}

// ----- names --------------------------------------------------------------------

/// What screen readers call an element. Tests find it by that name as well.
pub trait Named: StatefulInteractiveElement {
    fn named(self, name: impl Into<SharedString>) -> Self {
        let name = name.into();
        #[cfg(test)]
        names::note(&name);
        let selector = name.clone();
        self.debug_selector(move || selector.to_string())
            .aria_label(name)
    }
}

impl<E: StatefulInteractiveElement> Named for E {}

/// Every name there was, for tests that try whatever they find.
#[cfg(test)]
pub mod names {
    use std::{cell::RefCell, collections::BTreeSet};

    thread_local! {
        static ALL: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
    }

    pub fn note(name: &str) {
        ALL.with(|all| {
            if !all.borrow().contains(name) {
                all.borrow_mut().insert(name.to_owned());
            }
        });
    }

    pub fn all() -> Vec<String> {
        ALL.with(|all| all.borrow().iter().cloned().collect())
    }

    pub fn forget() {
        ALL.with(|all| all.borrow_mut().clear());
    }
}

// ----- shortcuts ---------------------------------------------------------------

/// A shortcut the way the platform writes it: `⌘⇧P` or `Ctrl+Shift+P`, one
/// entry for each key press.
pub fn readable_keys(keys: &str) -> Vec<String> {
    keys.split_whitespace().map(readable_stroke).collect()
}

fn readable_stroke(stroke: &str) -> String {
    let (modifiers, key) = match stroke.strip_suffix('-') {
        // The key itself is a minus.
        Some(rest) => (rest.trim_end_matches('-'), "-"),
        None => stroke.rsplit_once('-').unwrap_or(("", stroke)),
    };
    let has = |name: &str| modifiers.split('-').any(|modifier| modifier == name);
    let is_mac = cfg!(target_os = "macos");
    let key = match key {
        "up" => "↑".to_owned(),
        "down" => "↓".to_owned(),
        "left" => "←".to_owned(),
        "right" => "→".to_owned(),
        "enter" if is_mac => "↩".to_owned(),
        "tab" if is_mac => "⇥".to_owned(),
        "escape" if is_mac => "⎋".to_owned(),
        "backspace" if is_mac => "⌫".to_owned(),
        "delete" if is_mac => "⌦".to_owned(),
        "escape" => "Esc".to_owned(),
        "pageup" => "Page Up".to_owned(),
        "pagedown" => "Page Down".to_owned(),
        "space" => "Space".to_owned(),
        "backspace" => "Backspace".to_owned(),
        key => {
            let mut letters = key.chars();
            letters
                .next()
                .map(|first| first.to_uppercase().chain(letters).collect())
                .unwrap_or_default()
        }
    };
    if is_mac {
        let signs = [
            ("fn", "fn "),
            ("ctrl", "⌃"),
            ("alt", "⌥"),
            ("shift", "⇧"),
            ("cmd", "⌘"),
        ];
        let mut text: String = signs
            .iter()
            .filter(|(name, _)| has(name))
            .map(|(_, sign)| *sign)
            .collect();
        text.push_str(&key);
        text
    } else {
        let system = if cfg!(windows) { "Win" } else { "Super" };
        let names = [
            ("cmd", system),
            ("ctrl", "Ctrl"),
            ("alt", "Alt"),
            ("shift", "Shift"),
        ];
        let mut parts: Vec<&str> = names
            .iter()
            .filter(|(name, _)| has(name))
            .map(|(_, title)| *title)
            .collect();
        parts.push(&key);
        parts.join("+")
    }
}

/// The first shortcut of a command, ready to show.
pub fn keys_for(id: &str, cx: &App) -> Option<String> {
    let keys = commands::find(id)?.keys(&cx.settings());
    Some(readable_keys(keys.first()?).join(" "))
}

/// A shortcut as small key caps.
pub fn key_caps(keys: &str, skin: &Skin) -> Div {
    div()
        .flex()
        .gap(px(3.0))
        .children(readable_keys(keys).into_iter().map(|stroke| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(20.0))
                .h(px(20.0))
                .px(px(5.0))
                .rounded(px(5.0))
                .bg(skin.hover)
                .text_color(skin.ink_soft)
                .text_size(px(12.0))
                .child(stroke)
        }))
}

// ----- getting around with the keyboard --------------------------------------------

/// Tab goes to the next thing that can be used, Shift+Tab to the one before.
pub fn move_focus(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let held = event.keystroke.modifiers;
    if event.keystroke.key != "tab" || held.control || held.alt || held.platform {
        return;
    }
    if held.shift {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
    cx.stop_propagation();
}

// ----- tooltips ------------------------------------------------------------------

pub struct Tooltip {
    text: SharedString,
    keys: Option<String>,
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI does not notice that the button under the pointer is covered.
        let is_covered = |context: &KeyContext| context.contains(IN_POPUP);
        if window.context_stack().iter().any(is_covered) {
            return div();
        }
        let skin = cx.skin();
        // Away from the pointer, on whatever side of it there is room.
        div().px(px(8.0)).py(px(12.0)).child(
            div()
                .flex()
                .gap(px(8.0))
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(skin.ink)
                .text_color(skin.sheet)
                .text_size(px(12.0))
                .child(self.text.clone())
                .children(self.keys.clone().map(|keys| div().opacity(0.7).child(keys))),
        )
    }
}

pub fn tooltip(
    text: impl Into<SharedString>,
    keys: Option<String>,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        let (text, keys) = (text.clone(), keys.clone());
        cx.new(|_| Tooltip { text, keys }).into()
    }
}

// ----- buttons --------------------------------------------------------------------

fn ring(color: Hsla, width: f32, inset: bool) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(width),
        inset,
    }
}

/// What shows where the keyboard is, without moving anything. It is inside of
/// the edge: a shadow outside is also painted under the whole element, and
/// would fill everything that has no ground of its own.
pub fn focus_ring(skin: &Skin) -> Vec<BoxShadow> {
    vec![ring(skin.accent, 2.0, true)]
}

/// The same around something with a ground of its own. What is filled with the
/// colour of the ring needs a gap in between.
pub fn outer_focus_ring(skin: &Skin, has_gap: bool) -> Vec<BoxShadow> {
    if has_gap {
        vec![ring(skin.accent, 4.0, false), ring(skin.sheet, 2.0, false)]
    } else {
        vec![ring(skin.accent, 2.0, false)]
    }
}

/// How a button with an icon looks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Only the icon, which turns darker when something is on.
    Quiet { is_on: bool },
    /// A patch of paper under it, for the chosen one of several.
    Raised,
    /// Filled with the accent colour, for something that is switched on.
    Filled,
}

/// A square button with nothing but an icon. The label is what the tooltip and
/// screen readers say.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: Icon,
    label: impl Into<SharedString>,
    size: f32,
    is_on: bool,
    cx: &App,
) -> Stateful<Div> {
    shaped_button(id, icon, label, size, Look::Quiet { is_on }, cx)
}

pub fn shaped_button(
    id: impl Into<ElementId>,
    icon: Icon,
    label: impl Into<SharedString>,
    size: f32,
    look: Look,
    cx: &App,
) -> Stateful<Div> {
    let label = label.into();
    plain_button(id, icon, label.clone(), size, look, cx).tooltip(tooltip(label, None))
}

/// The same without the tooltip, for where the label stands beside it.
pub fn plain_button(
    id: impl Into<ElementId>,
    icon: Icon,
    label: SharedString,
    size: f32,
    look: Look,
    cx: &App,
) -> Stateful<Div> {
    let skin = cx.skin();
    let (ground, ink) = match look {
        Look::Quiet { is_on: true } => (None, skin.ink),
        Look::Quiet { is_on: false } => (None, skin.ink_soft),
        Look::Raised => (Some(skin.sheet), skin.ink),
        Look::Filled => (Some(skin.accent), skin.on_accent),
    };
    let (hover, hover_ink) = match ground {
        Some(ground) => (ground, ink),
        None => (skin.hover, skin.ink),
    };
    let ring = match look {
        Look::Filled => outer_focus_ring(&skin, true),
        _ => focus_ring(&skin),
    };
    as_button(div().id(id), label, ring)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(7.0))
        .text_color(ink)
        .when_some(ground, |this, ground| this.bg(ground))
        .when(look == Look::Raised, |this| {
            this.shadow(vec![small_shadow(&skin)])
        })
        .hover(move |style| style.bg(hover).text_color(hover_ink))
        .active(|style| style.opacity(0.7))
        .child(icon.show())
}

/// Makes something a button: for screen readers, for the keyboard, and for the
/// mouse.
pub fn as_button(
    element: Stateful<Div>,
    label: impl Into<SharedString>,
    ring: Vec<BoxShadow>,
) -> Stateful<Div> {
    element
        .role(Role::Button)
        .named(label)
        .tab_index(0)
        .focus_visible(move |style| style.shadow(ring.clone()))
        .on_mouse_down(MouseButton::Left, keep_press)
}

/// A press on a button is for nothing behind it, and the focus stays where it
/// is, mostly in the text.
pub fn keep_press(_: &MouseDownEvent, window: &mut Window, cx: &mut App) {
    window.prevent_default();
    cx.stop_propagation();
}

/// The same for a command: its name, shortcut and effect come from the table.
pub fn command_button(
    id: &'static str,
    icon: Icon,
    size: f32,
    is_on: bool,
    cx: &App,
) -> Stateful<Div> {
    let entry = commands::find(id).expect("the command exists");
    let title = entry.title.trim_end_matches('…');
    let what = entry.what.clone();
    plain_button(id, icon, title.into(), size, Look::Quiet { is_on }, cx)
        .tooltip(tooltip(title, keys_for(id, cx)))
        .on_click(move |_, window, cx| window.dispatch_action(what.action(), cx))
}

/// A button with words on it.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    is_primary: bool,
    cx: &App,
) -> Stateful<Div> {
    let skin = cx.skin();
    let label = label.into();
    let ring = outer_focus_ring(&skin, is_primary);
    let hover = if is_primary {
        skin.accent.opacity(0.88)
    } else {
        skin.hover
    };
    as_button(div().id(id), label.clone(), ring)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(34.0))
        .px(px(13.0))
        .rounded(px(9.0))
        .border_1()
        .text_size(px(13.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .whitespace_nowrap()
        .map(|this| {
            if is_primary {
                this.bg(skin.accent)
                    .border_color(skin.accent)
                    .text_color(skin.on_accent)
            } else {
                this.bg(skin.field)
                    .border_color(skin.line)
                    .text_color(skin.ink)
            }
        })
        .hover(move |style| style.bg(hover))
        .active(|style| style.opacity(0.75))
        .child(label)
}

/// What lifts a small piece of paper off the desk.
pub fn small_shadow(skin: &Skin) -> BoxShadow {
    BoxShadow {
        color: gpui::black().opacity(if skin.is_dark { 0.4 } else { 0.13 }),
        offset: point(px(0.0), px(1.0)),
        blur_radius: px(2.0),
        spread_radius: px(0.0),
        inset: false,
    }
}

/// A switch. What it is for stands next to it; `label` is for screen readers.
pub fn switch(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    is_on: bool,
    cx: &App,
) -> Stateful<Div> {
    let skin = cx.skin();
    let ring = outer_focus_ring(&skin, true);
    div()
        .id(id)
        .role(Role::Switch)
        .named(label)
        .aria_toggled(is_on.into())
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .w(px(38.0))
        .h(px(22.0))
        .p(px(2.0))
        .rounded(px(11.0))
        .bg(if is_on {
            skin.accent
        } else {
            skin.ink_faint.opacity(0.45)
        })
        .when(is_on, |this| this.justify_end())
        .focus_visible(move |style| style.shadow(ring.clone()))
        .child(div().size(px(18.0)).rounded(px(9.0)).bg(if is_on {
            skin.on_accent
        } else {
            gpui::white()
        }))
}

/// A choice between a few things, all of them visible.
pub fn choices<T: Clone + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    options: &[(T, &'static str)],
    chosen: &T,
    cx: &App,
    choose: impl Fn(&T, &mut Window, &mut App) + 'static,
) -> Div {
    let skin = cx.skin();
    let choose = Rc::new(choose);
    div()
        .flex()
        .flex_none()
        .p(px(3.0))
        .gap(px(2.0))
        .rounded(px(9.0))
        .bg(skin.hover)
        .children(options.iter().enumerate().map(|(index, (value, title))| {
            let is_on = value == chosen;
            let (value, choose) = (value.clone(), choose.clone());
            let ring = focus_ring(&skin);
            div()
                .id((id, index))
                .role(Role::RadioButton)
                .named(format!("{label}: {title}"))
                .aria_toggled(is_on.into())
                .tab_index(0)
                .flex()
                .items_center()
                .h(px(26.0))
                .px(px(12.0))
                .rounded(px(6.0))
                .text_size(px(13.0))
                .text_color(if is_on { skin.ink } else { skin.ink_soft })
                .when(is_on, |this| {
                    this.bg(skin.sheet).shadow(vec![small_shadow(&skin)])
                })
                .focus_visible(move |style| style.shadow(ring.clone()))
                .on_click(move |_, window, cx| choose(&value, window, cx))
                .child(*title)
        }))
}

/// The box around a text field, with something in front of it and after it.
pub fn field_box(
    view: &Entity<EditorView>,
    label: impl Into<SharedString>,
    before: Option<AnyElement>,
    after: Option<AnyElement>,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    let skin = cx.skin();
    let focus = gpui::Focusable::focus_handle(view, cx);
    let has_focus = focus.is_focused(window) && window.is_window_active();
    let text = view.read(cx).text(cx).to_string();
    div()
        .id(("field", view.entity_id()))
        .role(Role::TextInput)
        .named(label)
        .aria_value(text)
        .flex()
        .items_center()
        .gap(px(9.0))
        .h(px(34.0))
        .px(px(10.0))
        .rounded(px(9.0))
        .border_1()
        .border_color(if has_focus { skin.accent } else { skin.line })
        .bg(skin.field)
        .when(has_focus, |this| {
            this.shadow(vec![ring(skin.accent, 1.0, false)])
        })
        .cursor_text()
        .on_mouse_down(gpui::MouseButton::Left, {
            let focus = focus.clone();
            move |_, window, cx| window.focus(&focus, cx)
        })
        .children(before)
        .child(div().flex_1().min_w_0().h(px(22.0)).child(view.clone()))
        .children(after)
}

// ----- surfaces ---------------------------------------------------------------------

/// Which corners are round, and how much.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rounding {
    pub top_left: f32,
    pub top_right: f32,
    pub bottom_left: f32,
    pub bottom_right: f32,
}

impl Rounding {
    pub fn all(radius: f32) -> Self {
        Self {
            top_left: radius,
            top_right: radius,
            bottom_left: radius,
            bottom_right: radius,
        }
    }
}

/// A strip that says something and has buttons for what can be done about it.
pub fn notice(icon: Icon, text: &str, skin: &Skin) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.0))
        .w_full()
        .min_h(px(44.0))
        .py(px(7.0))
        .px(px(18.0))
        .border_color(skin.line)
        .bg(skin.pens[0].opacity(if skin.is_dark { 0.3 } else { 0.28 }))
        .text_size(px(13.0))
        .child(icon.show())
        .child(div().flex_1().min_w_0().child(text.to_owned()))
}

/// Makes corners round by painting what is outside of them over whatever the
/// box contains. The toolkit clips to rectangles only, so without this a
/// highlighted line or a scrollbar would stick out of a round corner. Has to be
/// the last child of a box that is itself not rounded.
pub fn corner_covers(rounding: Rounding, outside: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, (), window, _| {
            let corners = [
                (bounds.origin, rounding.top_left, 1.0, 1.0),
                (bounds.top_right(), rounding.top_right, -1.0, 1.0),
                (bounds.bottom_right(), rounding.bottom_right, -1.0, -1.0),
                (bounds.bottom_left(), rounding.bottom_left, 1.0, -1.0),
            ];
            for (corner, radius, right, down) in corners {
                if radius > 0.0 {
                    paint_corner(corner, radius, right, down, outside, window);
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// Fills the space between a corner and the quarter circle that rounds it.
/// `right` and `down` say which way the inside is.
pub fn paint_corner(
    corner: gpui::Point<Pixels>,
    radius: f32,
    right: f32,
    down: f32,
    color: Hsla,
    window: &mut Window,
) {
    // How far the handles of a curve are from its ends to look like a circle.
    let handle = radius * (1.0 - 0.552_284_8);
    let at = |x: f32, y: f32| corner + point(px(x * right), px(y * down));
    let mut path = PathBuilder::fill();
    path.move_to(at(0.0, 0.0));
    path.line_to(at(radius, 0.0));
    path.cubic_bezier_to(at(0.0, radius), at(handle, 0.0), at(0.0, handle));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// How far up menus and lists are.
pub const POPUP: usize = 3;

/// The key context of what has the focus while it is open, and covers the rest.
pub const IN_POPUP: &str = "Popup";

/// A menu or a list that stays until something is chosen or something else is
/// pressed. Meanwhile nothing behind it reacts to the mouse.
pub fn popup(
    panel: impl IntoElement,
    position: Point<Pixels>,
    anchor: Anchor,
    close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    window: &Window,
) -> impl IntoElement {
    let panel = anchored()
        .position(position)
        .anchor(anchor)
        .snap_to_window_with_margin(px(8.0) + frame::inset(window).x)
        .child(panel);
    let whole = window.viewport_size();
    let everything = div()
        .w(whole.width)
        .h(whole.height)
        .occlude()
        .on_any_mouse_down(close)
        .child(panel);
    let origin = point(px(0.0), px(0.0));
    deferred(anchored().position(origin).child(everything)).with_priority(POPUP)
}

/// The shadow under things that float: menus, the palette, dialogs.
pub fn floating(skin: &Skin) -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: skin.shadow,
            offset: point(px(0.0), px(14.0)),
            blur_radius: px(40.0),
            spread_radius: px(-4.0),
            inset: false,
        },
        BoxShadow {
            color: if skin.is_dark {
                gpui::white().opacity(0.14)
            } else {
                gpui::black().opacity(0.14)
            },
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(1.0),
            inset: false,
        },
    ]
}

// ----- lists --------------------------------------------------------------------------

/// A list that makes only the rows that can be seen, however many there are.
/// Rows may differ in height, as long as it is known beforehand.
pub fn long_list(
    id: &'static str,
    scroll: &gpui::ScrollHandle,
    heights: &[f32],
    window: &Window,
    mut row: impl FnMut(usize) -> AnyElement,
) -> Stateful<Div> {
    let total: f32 = heights.iter().sum();
    let bounds = f32::from(scroll.bounds().size.height);
    let shown = if bounds > 0.0 {
        bounds
    } else {
        f32::from(window.viewport_size().height)
    };
    // The handle may still be where a longer list was scrolled to.
    let top = f32::from(-scroll.offset().y).clamp(0.0, (total - shown).max(0.0));
    // A little more than what is visible, so that fast scrolling shows no gaps.
    let (from, to) = (top - 200.0, top + shown + 200.0);
    let mut y = 0.0;
    let mut rows = Vec::new();
    for (index, height) in heights.iter().enumerate() {
        if y > to {
            break;
        }
        if y + height >= from {
            rows.push(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(y))
                    .h(px(*height))
                    .child(row(index)),
            );
        }
        y += height;
    }
    div()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .child(div().relative().w_full().h(px(total)).children(rows))
}

/// Scrolls such a list as little as possible to show one of its rows.
pub fn reveal_row(scroll: &gpui::ScrollHandle, heights: &[f32], index: usize) {
    let shown = f32::from(scroll.bounds().size.height);
    let top: f32 = heights.iter().take(index).sum();
    let bottom = top + heights.get(index).copied().unwrap_or_default();
    let offset = scroll.offset();
    let at = f32::from(-offset.y);
    let wanted = if top < at {
        top
    } else if bottom > at + shown {
        bottom - shown
    } else {
        return;
    };
    scroll.set_offset(point(offset.x, px(-wanted.max(0.0))));
}

/// A small dot, for unsaved changes.
pub fn dot(color: Hsla, size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size / 2.0))
        .bg(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_well() {
        if cfg!(target_os = "macos") {
            assert_eq!(readable_keys("cmd-shift-p"), ["⇧⌘P"]);
            assert_eq!(readable_keys("cmd-k cmd-u"), ["⌘K", "⌘U"]);
            assert_eq!(readable_keys("cmd--"), ["⌘-"]);
        } else {
            assert_eq!(readable_keys("ctrl-shift-p"), ["Ctrl+Shift+P"]);
            assert_eq!(readable_keys("ctrl--"), ["Ctrl+-"]);
            assert_eq!(readable_keys("f2"), ["F2"]);
            assert_eq!(readable_keys("alt-left"), ["Alt+←"]);
        }
    }
}
