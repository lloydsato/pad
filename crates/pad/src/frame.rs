//! The edge of a window where the system leaves drawing it to the app, which is
//! the case on most Linux desktops: round corners, a shadow, and borders to get
//! hold of. And what every window is moved by, its title bar.

use std::{cell::Cell, rc::Rc, sync::OnceLock};

use gpui::{
    AnyElement, App, Bounds, BoxShadow, CursorStyle, Decorations, DispatchPhase, Div, Entity,
    HitboxBehavior, Hsla, MouseButton, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    PlatformInput, Point, ResizeEdge, Size, Stateful, Task, Tiling, Window,
    WindowBackgroundAppearance, WindowBounds, WindowButton, WindowControlArea, WindowHandle,
    WindowOptions, canvas, div, point, prelude::*, px,
};

use crate::{
    assets::Icon,
    commands::{AppCommand, Do},
    skin::ActiveSkin,
    system,
    ui::{self, Spoken},
};

/// How far outside of the window its border can be taken hold of.
const REACH: f32 = 12.0;
/// Room for a soft shadow.
const ROOM: f32 = 28.0;
const RADIUS: f32 = 12.0;
/// How large the buttons for the window are.
const BUTTON: f32 = 28.0;

static MARGIN: OnceLock<f32> = OnceLock::new();

/// Has to come before the first window.
pub fn init(cx: &App) {
    // Clicks on a shadow go to what is behind it. X11 has no way for that, so
    // there is no more room around the window there than for its border.
    let has_room = cx.compositor_name() == "Wayland";
    let _ = MARGIN.set(if has_room { ROOM } else { REACH });
}

/// What there is around a window besides itself, where nothing touches it.
fn margin() -> f32 {
    *MARGIN.get().unwrap_or(&REACH)
}

/// Does what only a system with a screen can do to a window. The one for tests
/// stops at that.
pub fn on_screen(window: &mut Window, act: impl FnOnce(&mut Window)) {
    if cfg!(not(test)) {
        act(window);
    }
}

/// Moves a window that is dragged by its title bar. A press alone does nothing:
/// the system would take the mouse over, and a click would never end.
#[derive(Clone, Default)]
pub struct Grip {
    is_held: Rc<Cell<bool>>,
    has_pointer: Rc<Cell<bool>>,
}

impl Grip {
    /// Makes an element part of the title bar.
    pub fn bar<E: InteractiveElement>(&self, element: E) -> E {
        let is_held = self.is_held.clone();
        #[cfg(test)]
        let element = element.on_scroll(|_, _, _| tests::BAR_HEARD.set(true));
        element
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Right, |event, window, _| {
                // Windows has the menu for its windows there by itself, and a
                // Mac has none.
                if cfg!(any(target_os = "linux", target_os = "freebsd"))
                    && window.window_controls().window_menu
                {
                    on_screen(window, |window| window.show_window_menu(event.position));
                }
            })
            .on_mouse_down(MouseButton::Left, move |event, window, _| {
                is_held.set(event.click_count == 1);
                system::hold_window();
                // What this does is a setting on macOS. Windows does it by
                // itself, after the app has heard of the press.
                if event.click_count == 2 && cfg!(not(windows)) {
                    on_screen(window, |window| match cfg!(target_os = "macos") {
                        true => window.titlebar_double_click(),
                        false => system::zoom(window),
                    });
                }
            })
    }

    /// Belongs somewhere in the window. The pointer may leave the bar before
    /// it is known to be dragged, and the window without another movement.
    pub fn watch(&self) -> impl IntoElement + use<> {
        let (moved, released) = (self.is_held.clone(), self.is_held.clone());
        let has_pointer = self.has_pointer.clone();
        canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                    if phase == DispatchPhase::Capture && moved.take() && event.dragging() {
                        on_screen(window, |window| system::move_window(window));
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, _, _, _| released.set(false));
                window.on_mouse_event(|event: &MouseExitEvent, phase, window, cx| {
                    // While something is dragged, the movements go on outside.
                    if phase == DispatchPhase::Capture && event.pressed_button.is_none() {
                        pointer_left(window, cx);
                    }
                });
                // Windows only has the window drawn again.
                let is_here = window.is_window_hovered();
                if cfg!(windows)
                    && has_pointer.replace(is_here)
                    && !is_here
                    && !system::has_pointer(window)
                {
                    pointer_left(window, cx);
                }
            },
        )
        .absolute()
        .size(px(0.0))
    }
}

/// Lets go of what was under the pointer. The toolkit would keep it lit up, with
/// its tooltip, until the pointer comes back.
fn pointer_left(window: &mut Window, cx: &mut App) {
    let inside = Bounds::new(Point::default(), window.viewport_size());
    if !inside.contains(&window.mouse_position()) {
        return;
    }
    window.defer(cx, |window, cx| {
        let event = MouseMoveEvent {
            position: point(px(-1000.0), px(-1000.0)),
            pressed_button: None,
            modifiers: window.modifiers(),
        };
        window.dispatch_event(PlatformInput::MouseMove(event), cx);
    });
}

/// The size that a window filling the screen has, and the one it had before.
#[derive(Default)]
pub struct FullScreen(Option<[Size<Pixels>; 2]>);

impl FullScreen {
    /// To be called when the size of the window or the way it is shown changes.
    /// On Wayland it may be left to the app what size the window gets back.
    pub fn changed(&mut self, window: &mut Window, cx: &App) {
        let size = window.viewport_size();
        if let WindowBounds::Fullscreen(usual) = window.window_bounds() {
            self.0 = Some([size, usual.size]);
        } else if let Some([full, usual]) = self.0.take()
            && size == full
            && cx.compositor_name() == "Wayland"
        {
            window.resize(usual);
        }
    }
}

/// For what can be pressed in a title bar, which is no place to move the window
/// by. Windows decides that before the app hears of the press, by whatever else
/// is under the mouse. So nothing may be, not even for the wheel.
pub fn pressable<E: InteractiveElement>(element: E) -> E {
    element.occlude()
}

/// What the window has to be for the corners outside of the frame to be clear.
pub fn background() -> WindowBackgroundAppearance {
    if cfg!(any(target_os = "linux", target_os = "freebsd")) {
        WindowBackgroundAppearance::Transparent
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

fn tiling(window: &Window) -> Option<Tiling> {
    match window.window_decorations() {
        Decorations::Server => None,
        Decorations::Client { tiling } => Some(tiling),
    }
}

/// The edges of the window that are at the edge of the screen, or of another
/// window beside it.
pub fn ends(window: &Window) -> Tiling {
    match tiling(window) {
        _ if window.is_maximized() || window.is_fullscreen() => Tiling::tiled(),
        Some(tiling) => tiling,
        None => Tiling::default(),
    }
}

/// The buttons for the window itself that the app has to draw, at the left and
/// at the right. Which ones and where is up to the desktop on Linux.
pub fn buttons(window: &Window, cx: &App) -> [Vec<WindowButton>; 2] {
    use WindowButton::{Close, Maximize, Minimize};
    if cfg!(not(windows)) && tiling(window).is_none() {
        return [Vec::new(), Vec::new()];
    }
    let can = window.window_controls();
    let is_of_use = |button: &WindowButton| match button {
        Minimize => can.minimize,
        Maximize => can.maximize,
        Close => true,
    };
    let [left, right] = match layout(cx) {
        Some(layout) => [layout.left, layout.right],
        None => [[None; 3], [Minimize, Maximize, Close].map(Some)],
    };
    let [mut left, mut right]: [Vec<WindowButton>; 2] =
        [left, right].map(|side| side.into_iter().flatten().filter(is_of_use).collect());
    // It is the way out of full screen.
    if window.is_fullscreen() && !left.contains(&Maximize) && !right.contains(&Maximize) {
        match left.iter().position(|button| *button == Close) {
            Some(index) => left.insert(index + 1, Maximize),
            None => right.insert(right.len().saturating_sub(1), Maximize),
        }
    }
    [left, right]
}

/// One of them. Where the window ends at the edge of the screen, it takes the
/// mouse up to there, because that is where the pointer stops when somebody
/// throws it into the corner. One at the end of the row is the last thing at the
/// right or at the left of the window.
pub fn button(
    kind: WindowButton,
    at_the_right_end: Option<bool>,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    use WindowButton::{Close, Maximize, Minimize};
    /// More than there is between a button and the edges of its window.
    const BEYOND: f32 = 48.0;
    let (id, icon, label, area) = match kind {
        Minimize => (
            "minimize",
            Icon::Minus,
            "Minimize",
            Some(WindowControlArea::Min),
        ),
        Maximize if window.is_fullscreen() => ("maximize", Icon::Copy, "Exit Full Screen", None),
        Maximize => {
            let (icon, label) = match window.is_maximized() {
                true => (Icon::Copy, "Restore"),
                false => (Icon::Square, "Maximize"),
            };
            ("maximize", icon, label, Some(WindowControlArea::Max))
        }
        Close => (
            "close",
            Icon::Close,
            "Close",
            Some(WindowControlArea::Close),
        ),
    };
    let press = move |window: &mut Window, cx: &mut App| {
        // It would do the same once more by itself.
        if cfg!(windows) {
            cx.stop_propagation();
        }
        match kind {
            Minimize => on_screen(window, |window| window.minimize_window()),
            Maximize if window.is_fullscreen() => {
                window.dispatch_action(Box::new(Do(AppCommand::FullScreen)), cx);
            }
            Maximize => on_screen(window, system::zoom),
            Close => window.dispatch_action(Box::new(Do(AppCommand::CloseWindow)), cx),
        }
    };
    let skin = cx.skin();
    let (hover, ink) = (skin.hover, skin.ink);
    let button = ui::icon_button(id, icon, label, BUTTON, false, cx)
        .group_hover(id, move |style| style.bg(hover).text_color(ink))
        .when_some(area, |this, area| this.window_control_area(area))
        .on_press(move |_, window, cx| press(window, cx));
    let ends = ends(window);
    // What is around the button takes no room.
    pressable(div().id((id, 1_usize)))
        .group(id)
        .flex_none()
        .when(ends.top, |this| this.pt(px(BEYOND)).mt(px(-BEYOND)))
        .when(ends.left && at_the_right_end == Some(false), |this| {
            this.pl(px(BEYOND)).ml(px(-BEYOND))
        })
        .when(ends.right && at_the_right_end == Some(true), |this| {
            this.pr(px(BEYOND)).mr(px(-BEYOND))
        })
        .when_some(area, |this, area| this.window_control_area(area))
        .on_click(move |_, window, cx| press(window, cx))
        .child(pressable(button))
}

#[cfg(not(test))]
fn layout(cx: &App) -> Option<gpui::WindowButtonLayout> {
    cx.button_layout()
}

#[cfg(test)]
fn layout(_: &App) -> Option<gpui::WindowButtonLayout> {
    tests::LAYOUT.get()
}

/// How far the contents are from the edge of what the system calls the window.
pub fn inset(window: &Window) -> Point<Pixels> {
    match free_edges(window) {
        Some(tiling) => inside(window.viewport_size(), tiling, margin()).origin,
        None => point(px(0.0), px(0.0)),
    }
}

/// Where the window is in what the system calls the window, with so much around
/// it at the edges that touch nothing.
fn inside(size: Size<Pixels>, tiling: Tiling, margin: f32) -> Bounds<Pixels> {
    let margin = |is_tiled: bool| if is_tiled { px(0.0) } else { px(margin) };
    let (left, top) = (margin(tiling.left), margin(tiling.top));
    let size = gpui::size(
        size.width - left - margin(tiling.right),
        size.height - top - margin(tiling.bottom),
    );
    Bounds::new(point(left, top), size)
}

/// Opens a window for what is made in it.
pub fn open<V: Render + 'static>(
    mut options: WindowOptions,
    cx: &mut App,
    make: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Task<gpui::Result<WindowHandle<V>>> {
    // On a Mac, a window that is in front before it is complete never tells
    // VoiceOver that the keyboard is in it. Tests are the same everywhere.
    let is_hidden = cfg!(all(target_os = "macos", not(test)));
    if is_hidden {
        options.focus = false;
        options.show = false;
    }
    cx.open_window(options, move |window, cx| {
        let view = make(window, cx);
        if is_hidden {
            window.activate_window();
        }
        view
    })
}

/// The size that a window needs for contents of that size. Whether there will
/// be a frame around them is not known before the window is open.
pub fn around(width: f32, height: f32) -> Size<Pixels> {
    let margins = match cfg!(any(target_os = "linux", target_os = "freebsd")) {
        true => 2.0 * margin(),
        false => 0.0,
    };
    gpui::size(px(width + margins), px(height + margins))
}

/// The size of what is inside of the frame.
pub fn size(window: &Window) -> Size<Pixels> {
    let size = window.viewport_size();
    match free_edges(window) {
        Some(tiling) => inside(size, tiling, margin()).size,
        None => size,
    }
}

/// Where what is inside of the frame ends, at the right and at the bottom.
pub fn corner(window: &Window) -> Point<Pixels> {
    let (origin, size) = (inset(window), size(window));
    point(origin.x + size.width, origin.y + size.height)
}

/// Lies over everything in the frame, with its corners.
pub fn cover(window: &Window) -> Div {
    let (origin, size) = (inset(window), size(window));
    let cover = div()
        .absolute()
        .left(origin.x)
        .top(origin.y)
        .w(size.width)
        .h(size.height);
    cornered(cover, window)
}

/// Gives something that fills the frame the same corners.
pub fn cornered<E: Styled>(element: E, window: &Window) -> E {
    match free_edges(window) {
        Some(tiling) => rounded(element, tiling),
        None => element,
    }
}

/// Which edges of the window touch something, unless it has none to draw.
fn free_edges(window: &Window) -> Option<Tiling> {
    tiling(window).filter(|_| !window.is_maximized() && !window.is_fullscreen())
}

/// Corners are round where neither edge touches anything.
fn rounded<E: Styled>(element: E, tiling: Tiling) -> E {
    let radius = |is_square: bool| px(if is_square { 0.0 } else { RADIUS });
    element
        .rounded_tl(radius(tiling.top || tiling.left))
        .rounded_tr(radius(tiling.top || tiling.right))
        .rounded_bl(radius(tiling.bottom || tiling.left))
        .rounded_br(radius(tiling.bottom || tiling.right))
}

/// The shadow of a window that has so much room around it. It has to fade out
/// within that, or it would end at an edge that can be seen.
fn shadow(margin: f32) -> Vec<BoxShadow> {
    let layer = |down: f32, blur: f32, opacity: f32| BoxShadow {
        color: gpui::black().opacity(opacity),
        offset: point(px(0.0), px(down)),
        blur_radius: px(blur),
        spread_radius: px(0.0),
        inset: false,
    };
    if margin < ROOM {
        vec![layer(2.0, 3.2, 0.28)]
    } else {
        vec![layer(4.0, 7.8, 0.24), layer(1.0, 2.0, 0.1)]
    }
}

/// A line around the window.
fn border(color: Hsla) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(1.0),
        inset: false,
    }
}

/// Lets clicks on the shadow go to what is behind it. Only Wayland can do that.
fn let_clicks_through(tiling: Option<Tiling>, window: &mut Window, cx: &mut App) {
    let area = tiling.map(|tiling| {
        let size = window.viewport_size();
        let reached = inside(size, tiling, margin() - REACH);
        reached.intersect(&Bounds::new(Point::default(), size))
    });
    // Telling the system again and again would keep it busy.
    let told = window.use_keyed_state("input-area", cx, |_, _| None);
    if *told.read(cx) != Some(area) {
        window.set_input_region(area.as_ref().map(std::slice::from_ref));
        told.update(cx, |told, _| *told = Some(area));
    }
}

/// Puts the contents of a window into its frame. They have to paint their own
/// background.
pub fn framed(
    contents: impl Styled + InteractiveElement + IntoElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    window.set_client_inset(px(if tiling(window).is_some() {
        margin()
    } else {
        0.0
    }));
    let_clicks_through(free_edges(window), window, cx);
    let Some(tiling) = free_edges(window) else {
        return contents.size_full().into_any_element();
    };
    let line = if cx.skin().is_dark {
        gpui::white().opacity(0.14)
    } else {
        gpui::black().opacity(0.16)
    };
    let shadows = shadow(margin()).into_iter().chain([border(line)]);
    let contents = rounded(contents.size_full(), tiling)
        .shadow(shadows.collect())
        // What happens inside is none of the border's business.
        .on_mouse_move(|_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    div()
        .size_full()
        .when(!tiling.top, |this| this.pt(px(margin())))
        .when(!tiling.bottom, |this| this.pb(px(margin())))
        .when(!tiling.left, |this| this.pl(px(margin())))
        .when(!tiling.right, |this| this.pr(px(margin())))
        .on_mouse_move(|_, window, _| window.refresh())
        .on_mouse_down(MouseButton::Left, move |event, window, _| {
            let place = inside(window.viewport_size(), tiling, margin());
            if let Some(edge) = edge_at(event.position, place, tiling) {
                window.start_window_resize(edge);
            }
        })
        .child(
            canvas(
                |bounds: Bounds<Pixels>, window, _| {
                    window.insert_hitbox(bounds, HitboxBehavior::Normal)
                },
                move |_, hitbox, window, _| {
                    let place = inside(window.viewport_size(), tiling, margin());
                    if let Some(edge) = edge_at(window.mouse_position(), place, tiling) {
                        window.set_cursor_style(cursor_for(edge), &hitbox);
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .child(contents)
        .into_any_element()
}

/// Which border is at a place, if any.
fn edge_at(position: Point<Pixels>, window: Bounds<Pixels>, tiling: Tiling) -> Option<ResizeEdge> {
    // Corners reach further than the borders between them.
    const CORNER: Pixels = px(10.0);
    // How far it is from each edge into the window.
    let edges = [
        (position.x - window.left(), tiling.left),
        (window.right() - position.x, tiling.right),
        (position.y - window.top(), tiling.top),
        (window.bottom() - position.y, tiling.bottom),
    ];
    let [on_left, on_right, on_top, on_bottom] =
        edges.map(|(distance, is_tiled)| distance < px(0.0) && !is_tiled);
    if !(on_left || on_right || on_top || on_bottom) {
        return None;
    }
    let [near_left, near_right, near_top, near_bottom] =
        edges.map(|(distance, is_tiled)| distance < CORNER && !is_tiled);
    Some(match () {
        () if near_top && near_left => ResizeEdge::TopLeft,
        () if near_top && near_right => ResizeEdge::TopRight,
        () if near_bottom && near_left => ResizeEdge::BottomLeft,
        () if near_bottom && near_right => ResizeEdge::BottomRight,
        () if on_top => ResizeEdge::Top,
        () if on_bottom => ResizeEdge::Bottom,
        () if on_left => ResizeEdge::Left,
        () => ResizeEdge::Right,
    })
}

fn cursor_for(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

#[cfg(test)]
pub mod tests {
    use gpui::{WindowButtonLayout, size};

    use super::*;

    thread_local! {
        /// Where the desktop has the buttons of windows.
        pub static LAYOUT: Cell<Option<WindowButtonLayout>> = const { Cell::new(None) };
        /// Whether the wheel got through to a title bar, which Windows then
        /// takes for what is under the mouse.
        pub static BAR_HEARD: Cell<bool> = const { Cell::new(false) };
    }

    #[test]
    fn borders_to_get_hold_of() {
        let size = size(px(400.0), px(300.0));
        let at = |x: f32, y: f32, tiling: Tiling| {
            let window = inside(size, tiling, REACH);
            edge_at(point(px(x), px(y)), window, tiling)
        };
        let free = Tiling::default();
        assert_eq!(at(200.0, 150.0, free), None);
        assert_eq!(at(200.0, 3.0, free), Some(ResizeEdge::Top));
        assert_eq!(at(3.0, 150.0, free), Some(ResizeEdge::Left));
        assert_eq!(at(3.0, 18.0, free), Some(ResizeEdge::TopLeft));
        assert_eq!(at(390.0, 285.0, free), Some(ResizeEdge::BottomRight));
        // Next to another window there is nothing to pull at.
        let tiled = Tiling {
            left: true,
            ..Tiling::default()
        };
        assert_eq!(at(3.0, 150.0, tiled), None);
        assert_eq!(at(3.0, 3.0, tiled), Some(ResizeEdge::Top));
    }

    /// Where the room for it ends, nothing of a shadow may be left to see.
    #[test]
    fn shadows_fade_out() {
        for margin in [REACH, ROOM] {
            for layer in shadow(margin) {
                let room = margin - f32::from(layer.offset.y.abs() + layer.spread_radius);
                // The toolkit takes the radius for the standard deviation. What
                // is left that far out is less than any screen can show.
                let deviations = room / f32::from(layer.blur_radius);
                assert!(deviations > 3.0, "{deviations} with {margin} around");
            }
        }
    }
}
