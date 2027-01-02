//! Scroll bars: one look and one behaviour, in the text and beside every list.
//! Like those of the system they are there all the time, or only while something
//! is scrolled and where the pointer comes close.

use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Position, ScrollHandle, Style, Task,
    UniformListScrollHandle, Window, fill, point, px, size,
};
use openpad_core::settings::ScrollBars;

use crate::{
    skin::{ActiveSkin, Skin},
    state::AppState,
};

/// How thick a bar is, and how far from the edge.
pub const THICK: f32 = 7.0;
pub const INSET: f32 = 4.0;
/// The room that a bar has for itself if it is always there.
pub const TRACK: f32 = THICK + 2.0 * INSET;
/// How close the pointer has to come.
pub const NEAR: f32 = 22.0;
/// A shorter one would be hard to get hold of.
const SHORTEST: f32 = 32.0;

/// After scrolling, bars start to fade at the first and are gone at the other.
const FADE: Duration = Duration::from_millis(900);
const GONE: Duration = Duration::from_millis(1100);

/// Whether bars are only there while they are of use.
pub fn hides(cx: &App) -> bool {
    match cx.settings().scroll_bars {
        ScrollBars::Always => false,
        ScrollBars::Scrolling => true,
        // Nobody can say what a Linux desktop wants, but it is what most do.
        ScrollBars::System if !cfg!(any(target_os = "macos", target_os = "windows")) => true,
        ScrollBars::System => cx.should_auto_hide_scrollbars(),
    }
}

/// How visible a bar is that nobody needs at the moment, from 0 to 1.
pub fn strength(scrolled: Option<Instant>, cx: &App) -> f32 {
    if !hides(cx) {
        return 1.0;
    }
    let Some(since) = scrolled.map(|at| since(at, cx)) else {
        return 0.0;
    };
    let fading = since.saturating_sub(FADE).as_secs_f32();
    if cx.reduce_motion() && fading > 0.0 {
        return 0.0;
    }
    (1.0 - fading / (GONE - FADE).as_secs_f32()).clamp(0.0, 1.0)
}

/// By the clock that tests can move.
fn since(then: Instant, cx: &App) -> Duration {
    let now = cx.background_executor().now();
    now.saturating_duration_since(then)
}

/// When it has to be drawn again, until it is gone.
pub fn next_step(scrolled: Option<Instant>, cx: &App) -> Option<Duration> {
    let since = scrolled.map_or(GONE, |at| since(at, cx));
    if since >= GONE {
        None
    } else if since < FADE {
        Some(FADE - since)
    } else {
        // A few steps are enough to see it go.
        Some(Duration::from_millis(25))
    }
}

/// Three times as dark or as light as the ground in every theme, and more so
/// where the pointer is.
pub fn color(strength: f32, is_near: bool, skin: &Skin) -> Hsla {
    let strong = if is_near { 1.0 } else { 0.75 };
    skin.ink_faint.opacity(strong * strength)
}

/// What is moved along a track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    pub start: f32,
    pub length: f32,
    track: f32,
}

impl Thumb {
    /// `shown` of something can be seen, `hidden` of it cannot, and `before` of
    /// that is above or to the left. Nothing for what can be seen as a whole.
    pub fn new(track: f32, shown: f64, hidden: f64, before: f64) -> Option<Self> {
        if hidden <= 0.0 || shown <= 0.0 || track <= 0.0 {
            return None;
        }
        let share = shown / (shown + hidden);
        let length = (track * share as f32).max(SHORTEST).min(track);
        let start = (before / hidden).clamp(0.0, 1.0) as f32 * (track - length);
        Some(Self {
            start,
            length,
            track,
        })
    }

    /// Where on it something is held, and its middle where it was missed.
    pub fn grab(&self, at: f32) -> f32 {
        let on = at - self.start;
        if (0.0..self.length).contains(&on) {
            on
        } else {
            self.length / 2.0
        }
    }

    /// Which share of what is hidden comes before the rest if `grab` of it is
    /// moved to a place on the track.
    pub fn share(&self, at: f32, grab: f32) -> f64 {
        let free = (self.track - self.length).max(f32::EPSILON);
        f64::from(((at - grab) / free).clamp(0.0, 1.0))
    }
}

/// What a bar remembers from one time it is drawn to the next.
#[derive(Default)]
struct Memory {
    offset: Option<Pixels>,
    scrolled: Option<Instant>,
    is_near: bool,
    /// Where it is held.
    grab: Option<f32>,
    fading: Option<Task<()>>,
}

/// A bar beside something that scrolls up and down. It comes right after it, in
/// a box that is `relative` and as large as what scrolls.
pub struct Bar {
    id: ElementId,
    scroll: ScrollHandle,
    thick: f32,
    inset: f32,
}

pub fn bar(id: impl Into<ElementId>, scroll: &ScrollHandle) -> Bar {
    Bar {
        id: id.into(),
        scroll: scroll.clone(),
        thick: THICK,
        inset: INSET,
    }
}

pub fn bar_of_rows(id: impl Into<ElementId>, scroll: &UniformListScrollHandle) -> Bar {
    bar(id, &scroll.0.borrow().base_handle)
}

impl Bar {
    /// For the gap of eight points between rows with a ground and the edge.
    pub fn in_gap(self) -> Self {
        let (thick, inset) = (6.0, 1.0);
        Self {
            thick,
            inset,
            ..self
        }
    }

    /// For the gap of five points that there is in menus.
    pub fn in_popup(self) -> Self {
        let (thick, inset) = (3.0, 1.0);
        Self {
            thick,
            inset,
            ..self
        }
    }
}

pub struct Prepared {
    memory: Rc<RefCell<Memory>>,
    hitbox: Hitbox,
    thumb: Thumb,
    place: Bounds<Pixels>,
}

impl Element for Bar {
    type RequestLayoutState = ();
    type PrepaintState = Option<Prepared>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style {
            position: Position::Absolute,
            ..Style::default()
        };
        style.inset.top = px(0.0).into();
        style.inset.right = px(0.0).into();
        style.inset.bottom = px(0.0).into();
        style.size.width = px(self.thick + 2.0 * self.inset).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Prepared> {
        let memory = window.with_element_state(id?, |memory: Option<Rc<RefCell<Memory>>>, _| {
            let memory = memory.unwrap_or_default();
            (memory.clone(), memory)
        });
        let offset = self.scroll.offset().y;
        if memory.borrow_mut().offset.replace(offset) != Some(offset) {
            self.scrolled(&memory, window, cx);
        }
        let shown = f64::from(f32::from(self.scroll.bounds().size.height));
        let hidden = f64::from(f32::from(self.scroll.max_offset().y));
        // Less than a point is a matter of rounding.
        if hidden < 1.0 {
            memory.borrow_mut().grab = None;
            return None;
        }
        // As far from the ends of what scrolls as from the side.
        let track = shown as f32 - 2.0 * self.inset;
        let thumb = Thumb::new(track, shown, hidden, f64::from(f32::from(-offset)))?;
        let strip = Bounds::new(
            point(bounds.left(), self.scroll.bounds().top()),
            size(bounds.size.width, px(shown as f32)),
        );
        let place = Bounds::new(
            strip.origin + point(px(self.inset), px(self.inset + thumb.start)),
            size(px(self.thick), px(thumb.length)),
        );
        let hitbox = window.insert_hitbox(strip, HitboxBehavior::BlockMouseExceptScroll);
        #[cfg(test)]
        note_room(strip, window);
        Some(Prepared {
            memory,
            hitbox,
            thumb,
            place,
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        prepared: &mut Option<Prepared>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(Prepared {
            memory,
            hitbox,
            thumb,
            place,
        }) = prepared.take()
        else {
            return;
        };
        window.set_cursor_style(CursorStyle::Arrow, &hitbox);
        let (is_held, scrolled) = {
            let mut memory = memory.borrow_mut();
            memory.is_near = hitbox.is_hovered(window);
            (memory.grab.is_some(), memory.scrolled)
        };
        let is_near = is_held || memory.borrow().is_near;
        let strength = if is_near { 1.0 } else { strength(scrolled, cx) };
        if strength > 0.0 {
            let is_on_it = is_held || (is_near && is_at(place, window));
            let color = color(strength, is_on_it, &cx.skin());
            window.paint_quad(fill(place, color).corner_radii(px(self.thick / 2.0)));
        }

        let view = window.current_view();
        let start = hitbox.bounds.top() + px(self.inset);
        let along = move |event: gpui::Point<Pixels>| f32::from(event.y - start);
        let scroll = self.scroll.clone();
        let hidden = scroll.max_offset().y;
        let move_to = move |at: f32, grab: f32, cx: &mut App| {
            let share = thumb.share(at, grab) as f32;
            scroll.set_offset(point(scroll.offset().x, -hidden * share));
            cx.notify(view);
        };
        window.on_mouse_event({
            let (memory, hitbox, move_to) = (memory.clone(), hitbox.clone(), move_to.clone());
            move |event: &MouseDownEvent, phase, window, cx| {
                let is_it = event.button == MouseButton::Left && hitbox.is_hovered(window);
                if phase == DispatchPhase::Bubble && is_it {
                    let at = along(event.position);
                    let grab = thumb.grab(at);
                    memory.borrow_mut().grab = Some(grab);
                    move_to(at, grab, cx);
                    // The keyboard stays where it is.
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }
        });
        window.on_mouse_event({
            let memory = memory.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let grab = memory.borrow().grab;
                match grab {
                    Some(grab) if event.pressed_button == Some(MouseButton::Left) => {
                        move_to(along(event.position), grab, cx);
                        cx.stop_propagation();
                    }
                    Some(_) => {
                        memory.borrow_mut().grab = None;
                        cx.notify(view);
                    }
                    None => {
                        let is_near = hitbox.is_hovered(window);
                        // It is darker where the pointer is right on it.
                        if is_near || memory.borrow().is_near {
                            cx.notify(view);
                        }
                    }
                }
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            let is_it = phase == DispatchPhase::Capture && event.button == MouseButton::Left;
            if is_it && memory.borrow_mut().grab.take().is_some() {
                cx.notify(view);
                cx.stop_propagation();
            }
        });
    }
}

impl Bar {
    /// Shows it for a moment, where it is hidden the rest of the time.
    fn scrolled(&self, memory: &Rc<RefCell<Memory>>, window: &mut Window, cx: &mut App) {
        let mut now = memory.borrow_mut();
        now.scrolled = Some(cx.background_executor().now());
        if now.fading.is_some() || !hides(cx) {
            return;
        }
        let view = window.current_view();
        let own = Rc::downgrade(memory);
        now.fading = Some(window.spawn(cx, async move |cx| {
            loop {
                let Some(memory) = own.upgrade() else { break };
                let scrolled = memory.borrow().scrolled;
                let Ok(Some(pause)) = cx.update(|_, cx| next_step(scrolled, cx)) else {
                    memory.borrow_mut().fading = None;
                    break;
                };
                drop(memory);
                cx.background_executor().timer(pause).await;
                if cx.update(|_, cx| cx.notify(view)).is_err() {
                    break;
                }
            }
        }));
    }
}

/// Lets tests see which room is for a bar alone.
#[cfg(test)]
pub fn note_room(room: Bounds<Pixels>, window: &Window) {
    crate::ui::names::note_place("the room for a bar".to_owned(), 0.0, room, window);
}

/// Whether the pointer is right at something.
pub fn is_at(place: Bounds<Pixels>, window: &Window) -> bool {
    place.dilate(px(INSET)).contains(&window.mouse_position())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thumb_is_as_long_as_what_is_shown() {
        let thumb = Thumb::new(200.0, 100.0, 300.0, 0.0).unwrap();
        assert_eq!((thumb.start, thumb.length), (0.0, 50.0));
        let thumb = Thumb::new(200.0, 100.0, 300.0, 300.0).unwrap();
        assert_eq!((thumb.start, thumb.length), (150.0, 50.0));
        // Never too short to be caught, and never longer than its track.
        let thumb = Thumb::new(200.0, 100.0, 1e9, 5e8).unwrap();
        assert_eq!((thumb.start, thumb.length), (84.0, 32.0));
        let thumb = Thumb::new(20.0, 10.0, 1e9, 1e9).unwrap();
        assert_eq!((thumb.start, thumb.length), (0.0, 20.0));
        assert_eq!(Thumb::new(200.0, 100.0, 0.0, 0.0), None);
    }

    #[test]
    fn a_thumb_stays_where_it_is_held() {
        let thumb = Thumb::new(200.0, 100.0, 300.0, 150.0).unwrap();
        assert_eq!(thumb.start, 75.0);
        let grab = thumb.grab(80.0);
        assert_eq!(grab, 5.0);
        assert_eq!(thumb.share(80.0, grab), 0.5);
        assert_eq!(thumb.share(5.0, grab), 0.0);
        assert_eq!(thumb.share(1000.0, grab), 1.0);
        // Beside it, its middle comes to where the press is.
        let grab = thumb.grab(190.0);
        assert_eq!(grab, 25.0);
        assert_eq!(thumb.share(190.0, grab), 1.0);
    }
}
