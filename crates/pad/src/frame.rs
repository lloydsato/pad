//! The edge of a window where the system leaves drawing it to the app, which is
//! the case on most Linux desktops: round corners, a shadow, and borders to get
//! hold of. And what every window is moved by, its title bar.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, BoxShadow, CursorStyle, Decorations, DispatchPhase, Div,
    HitboxBehavior, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point, ResizeEdge, Size,
    Tiling, Window, WindowBackgroundAppearance, WindowControlArea, canvas, div, point, prelude::*,
    px,
};

use crate::skin::ActiveSkin;

/// Room around the window for its shadow, and to get hold of its border.
const MARGIN: f32 = 12.0;
const RADIUS: f32 = 12.0;

/// Moves a window that is dragged by its title bar. A press alone does nothing:
/// the system would take the mouse over, and a click would never end.
#[derive(Clone, Default)]
pub struct Grip(Rc<Cell<bool>>);

impl Grip {
    /// Makes an element part of the title bar.
    pub fn bar<E: InteractiveElement>(&self, element: E) -> E {
        let is_held = self.0.clone();
        element
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, move |event, window, _| {
                is_held.set(event.click_count == 1);
                if event.click_count == 2 {
                    // What this does is a setting on macOS. Windows does it
                    // before the app hears of the press.
                    match cfg!(target_os = "macos") {
                        true => window.titlebar_double_click(),
                        false => window.zoom_window(),
                    }
                }
            })
    }

    /// Belongs somewhere in the window. The pointer may leave the bar before
    /// it is known to be dragged.
    pub fn watch(&self) -> impl IntoElement + use<> {
        let (moved, released) = (self.0.clone(), self.0.clone());
        canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                    if phase == DispatchPhase::Capture && moved.take() && event.dragging() {
                        window.start_window_move();
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, _, _, _| released.set(false));
            },
        )
        .absolute()
        .size(px(0.0))
    }
}

/// For what can be pressed in a title bar, which is no place to move the window
/// by. Some systems decide that before the app hears of the press.
pub fn pressable<E: InteractiveElement>(element: E) -> E {
    element.block_mouse_except_scroll()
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

/// Whether the app has to draw buttons for closing the window and so on.
pub fn has_own_buttons(window: &Window) -> bool {
    cfg!(windows) || tiling(window).is_some()
}

/// How far the contents are from the edge of what the system calls the window.
pub fn inset(window: &Window) -> Point<Pixels> {
    let margin = |is_tiled: bool| if is_tiled { px(0.0) } else { px(MARGIN) };
    match free_edges(window) {
        Some(tiling) => point(margin(tiling.left), margin(tiling.top)),
        None => point(px(0.0), px(0.0)),
    }
}

/// The least size a window can have, for contents of that size. Whether there
/// will be a frame around them is not known before the window is open.
pub fn smallest(width: f32, height: f32) -> Size<Pixels> {
    let margins = match cfg!(any(target_os = "linux", target_os = "freebsd")) {
        true => 2.0 * MARGIN,
        false => 0.0,
    };
    gpui::size(px(width + margins), px(height + margins))
}

/// The size of what is inside of the frame.
pub fn size(window: &Window) -> Size<Pixels> {
    let size = window.viewport_size();
    let margins = match free_edges(window) {
        Some(tiling) => {
            let margin = |is_tiled: bool| if is_tiled { px(0.0) } else { px(MARGIN) };
            gpui::size(
                margin(tiling.left) + margin(tiling.right),
                margin(tiling.top) + margin(tiling.bottom),
            )
        }
        None => gpui::size(px(0.0), px(0.0)),
    };
    gpui::size(size.width - margins.width, size.height - margins.height)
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

/// Puts the contents of a window into its frame. They have to paint their own
/// background.
pub fn framed(
    contents: impl Styled + InteractiveElement + IntoElement,
    window: &mut Window,
    cx: &App,
) -> AnyElement {
    window.set_client_inset(px(if tiling(window).is_some() {
        MARGIN
    } else {
        0.0
    }));
    let Some(tiling) = free_edges(window) else {
        return contents.size_full().into_any_element();
    };
    let skin = cx.skin();
    let border = if skin.is_dark {
        gpui::white().opacity(0.14)
    } else {
        gpui::black().opacity(0.16)
    };
    let contents = rounded(contents.size_full(), tiling)
        .shadow(vec![
            BoxShadow {
                color: gpui::black().opacity(0.28),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(10.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: border,
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(1.0),
                inset: false,
            },
        ])
        // What happens inside is none of the border's business.
        .on_mouse_move(|_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    div()
        .size_full()
        .when(!tiling.top, |this| this.pt(px(MARGIN)))
        .when(!tiling.bottom, |this| this.pb(px(MARGIN)))
        .when(!tiling.left, |this| this.pl(px(MARGIN)))
        .when(!tiling.right, |this| this.pr(px(MARGIN)))
        .on_mouse_move(|_, window, _| window.refresh())
        .on_mouse_down(MouseButton::Left, move |event, window, _| {
            let size = window.viewport_size();
            if let Some(edge) = edge_at(event.position, size, tiling) {
                window.start_window_resize(edge);
            }
        })
        .child(
            canvas(
                |bounds: Bounds<Pixels>, window, _| {
                    window.insert_hitbox(bounds, HitboxBehavior::Normal)
                },
                move |_, hitbox, window, _| {
                    let size = window.viewport_size();
                    if let Some(edge) = edge_at(window.mouse_position(), size, tiling) {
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
fn edge_at(position: Point<Pixels>, size: Size<Pixels>, tiling: Tiling) -> Option<ResizeEdge> {
    // Corners reach further than the borders between them.
    const CORNER: f32 = MARGIN + 10.0;
    let (x, y) = (f32::from(position.x), f32::from(position.y));
    let (width, height) = (f32::from(size.width), f32::from(size.height));
    let on_left = x < MARGIN && !tiling.left;
    let on_right = x > width - MARGIN && !tiling.right;
    let on_top = y < MARGIN && !tiling.top;
    let on_bottom = y > height - MARGIN && !tiling.bottom;
    if !(on_left || on_right || on_top || on_bottom) {
        return None;
    }
    let near_left = x < CORNER && !tiling.left;
    let near_right = x > width - CORNER && !tiling.right;
    let near_top = y < CORNER && !tiling.top;
    let near_bottom = y > height - CORNER && !tiling.bottom;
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
mod tests {
    use gpui::size;

    use super::*;

    #[test]
    fn borders_to_get_hold_of() {
        let window = size(px(400.0), px(300.0));
        let free = Tiling::default();
        let at = |x: f32, y: f32| edge_at(point(px(x), px(y)), window, free);
        assert_eq!(at(200.0, 150.0), None);
        assert_eq!(at(200.0, 3.0), Some(ResizeEdge::Top));
        assert_eq!(at(3.0, 150.0), Some(ResizeEdge::Left));
        assert_eq!(at(3.0, 18.0), Some(ResizeEdge::TopLeft));
        assert_eq!(at(390.0, 285.0), Some(ResizeEdge::BottomRight));
        // Next to another window there is nothing to pull at.
        let tiled = Tiling {
            left: true,
            ..Tiling::default()
        };
        assert_eq!(edge_at(point(px(3.0), px(150.0)), window, tiled), None);
    }
}
