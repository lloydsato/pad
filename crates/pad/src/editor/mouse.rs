//! What the mouse does in an [`EditorView`].

use std::{ops::Range, time::Duration};

use gpui::{
    Context, CursorStyle, DispatchPhase, Entity, Hitbox, Modifiers, ModifiersChangedEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, Window,
    px,
};
use pad_core::{
    Edit, Selection, Selections,
    links::{link_at, whole_address},
};

use super::{EditorView, Kind, ViewEvent, element::Frame};
use crate::frame;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Character,
    Word,
    Line,
}

/// What holding the button down and moving does.
#[derive(Clone, Debug)]
pub enum Drag {
    Select {
        unit: Unit,
        /// What was under the mouse at first.
        origin: Range<usize>,
        /// Selections that stay as they are.
        others: Option<Selections>,
    },
    /// A rectangle, from a row and a distance from the left.
    Column {
        from: (usize, f64),
    },
    /// Selected text, to be dropped somewhere else.
    Text {
        range: Range<usize>,
        from: Point<Pixels>,
        to: Option<usize>,
    },
    /// A web address, to be opened when the button goes up over it.
    Link(Range<usize>),
    /// Distance between the mouse and the start of the thumb.
    Vertical(Pixels),
    Horizontal(Pixels),
    Map,
}

/// What the pointer is over within the text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Over {
    #[default]
    Text,
    /// A web address that a click opens, because ⌘ or Ctrl is held.
    Link(Range<usize>),
    /// A scrollbar or a sign to click on.
    Control,
}

impl Over {
    pub fn cursor(&self) -> CursorStyle {
        match self {
            Self::Text => CursorStyle::IBeam,
            Self::Link(_) => CursorStyle::PointingHand,
            Self::Control => CursorStyle::Arrow,
        }
    }
}

pub fn listen(
    view: &Entity<EditorView>,
    hitbox: &Hitbox,
    text_hitbox: &Hitbox,
    window: &mut Window,
) {
    window.on_mouse_event({
        let (view, hitbox) = (view.clone(), hitbox.clone());
        move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            // The page ends a little before the window does. Throwing the mouse
            // against the edge should still get hold of the scrollbar.
            let bounds = hitbox.bounds;
            let is_beside = !view.read(cx).is_field()
                && event.position.x >= bounds.right()
                && event.position.x < bounds.right() + px(8.0)
                && event.position.x > frame::corner(window).x - px(10.0)
                && (bounds.top()..bounds.bottom()).contains(&event.position.y);
            if hitbox.is_hovered(window) || is_beside {
                view.update(cx, |view, cx| view.mouse_down(event, window, cx));
                cx.stop_propagation();
            }
        }
    });
    window.on_mouse_event({
        let (view, hitbox, text_hitbox) = (view.clone(), hitbox.clone(), text_hitbox.clone());
        move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let is_dragging = view.read(cx).drag.is_some();
            if is_dragging {
                if event.pressed_button.is_some() {
                    view.update(cx, |view, cx| {
                        view.mouse_dragged(event.position, window, cx)
                    });
                } else {
                    // The button went up where nobody saw it.
                    view.update(cx, |view, cx| {
                        view.mouse_up(event.position, false, window, cx)
                    });
                }
            } else if !view.read(cx).is_field() {
                let is_over = hitbox.is_hovered(window);
                let in_text = text_hitbox.is_hovered(window);
                view.update(cx, |view, cx| {
                    view.mouse_moved(event.position, event.modifiers, is_over, in_text, cx);
                });
            }
        }
    });
    window.on_modifiers_changed({
        let (view, hitbox, text_hitbox) = (view.clone(), hitbox.clone(), text_hitbox.clone());
        move |event: &ModifiersChangedEvent, window, cx| {
            let state = view.read(cx);
            if state.is_field() || state.drag.is_some() {
                return;
            }
            let (is_over, in_text) = (hitbox.is_hovered(window), text_hitbox.is_hovered(window));
            let position = window.mouse_position();
            view.update(cx, |view, cx| {
                view.mouse_moved(position, event.modifiers, is_over, in_text, cx);
            });
        }
    });
    window.on_mouse_event({
        let view = view.clone();
        move |event: &MouseUpEvent, phase, window, cx| {
            let is_end = phase == DispatchPhase::Capture
                && event.button == MouseButton::Left
                && view.read(cx).drag.is_some();
            if is_end {
                let copies = event.modifiers.alt;
                view.update(cx, |view, cx| {
                    view.mouse_up(event.position, copies, window, cx);
                });
            }
        }
    });
    window.on_mouse_event({
        let (view, hitbox) = (view.clone(), hitbox.clone());
        move |event: &ScrollEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hitbox.should_handle_scroll(window) {
                return;
            }
            view.update(cx, |view, cx| {
                let line_height = view
                    .frame
                    .as_ref()
                    .map_or(px(20.0), |frame| frame.line_height);
                let delta = event.delta.pixel_delta(line_height);
                let (mut x, mut y) = (f32::from(delta.x), f32::from(delta.y));
                if event.modifiers.shift && x == 0.0 {
                    (x, y) = (y, 0.0);
                }
                // Fingers never move perfectly straight.
                if x.abs() < y.abs() * 1.5 {
                    x = 0.0;
                } else {
                    y = 0.0;
                }
                // What a field is in may scroll, a field of one line never does.
                if matches!(view.kind, Kind::Field { .. }) && y != 0.0 {
                    return;
                }
                view.scroll_by(-x, -y, cx);
                if view.drag.is_some() {
                    view.mouse_dragged(event.position, window, cx);
                }
                cx.stop_propagation();
            });
        }
    });
}

impl EditorView {
    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.stop_composing(cx);
        let Some(frame) = self.frame.clone() else {
            return;
        };
        let position = event.position;
        match event.button {
            MouseButton::Left => {
                if !self.press_around_text(event, &frame, window, cx) {
                    self.press_text(event, &frame, window, cx);
                }
            }
            MouseButton::Right => {
                let offset = self.offset_at(position, cx);
                let in_selection = self.selections().iter().any(|selection| {
                    !selection.is_empty() && (selection.start()..=selection.end()).contains(&offset)
                });
                if !in_selection {
                    let caret = Selections::single(Selection::caret(offset));
                    self.select(caret, window, cx);
                }
                cx.emit(ViewEvent::Menu(position));
            }
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            MouseButton::Middle => {
                if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
                    let offset = self.offset_at(position, cx);
                    self.select(Selections::single(Selection::caret(offset)), window, cx);
                    let insert = pad_core::command::Command::Insert(text);
                    self.run(&insert, window, cx);
                }
            }
            _ => {}
        }
    }

    /// Scrollbars, the map, the gutter and the signs for folded lines. Returns
    /// whether the press was on one of them.
    fn press_around_text(
        &mut self,
        event: &MouseDownEvent,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.is_field() {
            return false;
        }
        let position = event.position;
        if let Some(thumb) = Self::vertical_thumb(frame)
            && position.x >= thumb.left() - px(5.0)
        {
            let grab = if (thumb.top()..thumb.bottom()).contains(&position.y) {
                position.y - thumb.top()
            } else {
                thumb.size.height / 2.0
            };
            self.drag = Some(Drag::Vertical(grab));
            self.mouse_dragged(position, window, cx);
            return true;
        }
        if let Some(thumb) = self.horizontal_thumb(frame)
            && position.y >= thumb.top() - px(3.0)
            && (frame.text_bounds.left()..frame.text_bounds.right()).contains(&position.x)
        {
            let grab = if (thumb.left()..thumb.right()).contains(&position.x) {
                position.x - thumb.left()
            } else {
                thumb.size.width / 2.0
            };
            self.drag = Some(Drag::Horizontal(grab));
            self.mouse_dragged(position, window, cx);
            return true;
        }
        if frame.map_bounds.is_some_and(|map| position.x >= map.left()) {
            self.drag = Some(Drag::Map);
            self.press_map(position, frame, cx);
            return true;
        }

        let Some(row) = frame
            .rows
            .iter()
            .find(|row| (row.y..row.y + frame.line_height).contains(&position.y))
            .filter(|row| !row.row.filler)
        else {
            return false;
        };
        let line = row.row.line;
        let from_edge = position.x - (frame.bounds.left() + frame.gutter);
        let on_sign = row.row.folded > 0
            && row.row.is_last
            && Self::fold_sign(frame, row).contains(&position);
        let on_chevron = from_edge >= px(0.0) && from_edge < px(17.0);
        if (on_sign || on_chevron) && self.kind == Kind::Page {
            let buffer = self.buffer.clone();
            let toggled = buffer.update(cx, |buffer, _| {
                self.editor.toggle_fold_at(&mut buffer.document, line)
            });
            if toggled {
                cx.notify();
                return true;
            }
        }
        if from_edge >= px(0.0) {
            return false;
        }
        if position.x < frame.bounds.left() + px(22.0) {
            self.buffer.update(cx, |buffer, cx| {
                buffer.document.toggle_bookmarks([line]);
                cx.notify();
            });
            return true;
        }
        // The numbers select whole lines.
        let origin = {
            let text = self.buffer.read(cx).document.text();
            text.line_range_with_ending(line)
        };
        let origin = if event.modifiers.shift {
            let anchor = self.selections().primary().anchor;
            anchor..anchor
        } else {
            origin
        };
        self.drag = Some(Drag::Select {
            unit: Unit::Line,
            origin,
            others: event
                .modifiers
                .secondary(cx)
                .then(|| self.selections().clone()),
        });
        self.mouse_dragged(position, window, cx);
        true
    }

    fn press_text(
        &mut self,
        event: &MouseDownEvent,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = event.position;
        let offset = self.offset_at(position, cx);
        let modifiers = event.modifiers;
        if modifiers.alt && !self.is_field() {
            let from = self.grid_place(position, frame);
            self.drag = Some(Drag::Column { from });
            self.mouse_dragged(position, window, cx);
            return;
        }
        if modifiers.shift {
            let primary = self.selections().primary();
            self.drag = Some(Drag::Select {
                unit: Unit::Character,
                origin: primary.anchor..primary.anchor,
                others: None,
            });
            self.mouse_dragged(position, window, cx);
            return;
        }
        if modifiers.secondary(cx) && !self.is_field() && event.click_count == 1 {
            if let Some(link) = self.link_under(position, cx) {
                self.drag = Some(Drag::Link(link));
                return;
            }
            // Another caret, or one less.
            let existing = self
                .selections()
                .iter()
                .position(|selection| selection.is_empty() && selection.head == offset);
            if let Some(index) = existing {
                let fewer = self.selections().without(index);
                self.select(fewer, window, cx);
                return;
            }
            self.drag = Some(Drag::Select {
                unit: Unit::Character,
                origin: offset..offset,
                others: Some(self.selections().clone()),
            });
            self.mouse_dragged(position, window, cx);
            return;
        }
        let unit = match event.click_count {
            1 => Unit::Character,
            2 => Unit::Word,
            _ => Unit::Line,
        };
        if unit == Unit::Character {
            let grabbed = self
                .selections()
                .iter()
                .find(|selection| selection.range().contains(&offset) && !self.is_field());
            if let Some(grabbed) = grabbed {
                self.drag = Some(Drag::Text {
                    range: grabbed.range(),
                    from: position,
                    to: None,
                });
                return;
            }
        }
        self.drag = Some(Drag::Select {
            unit,
            origin: self.unit_at(offset, unit, cx),
            others: None,
        });
        self.mouse_dragged(position, window, cx);
    }

    /// The word or line around an offset.
    fn unit_at(&self, offset: usize, unit: Unit, cx: &gpui::App) -> Range<usize> {
        let document = &self.buffer.read(cx).document;
        let text = document.text();
        match unit {
            Unit::Character => offset..offset,
            Unit::Word => pad_core::chars::word_at(text, offset, &document.language().word_chars),
            Unit::Line => text.line_range_with_ending(text.line_of(offset)),
        }
    }

    fn grid_place(&self, position: Point<Pixels>, frame: &Frame) -> (usize, f64) {
        (
            frame.row_at(position.y),
            frame.distance_at(position.x).max(0.0),
        )
    }

    fn mouse_dragged(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(frame), Some(drag)) = (self.frame.clone(), self.drag.clone()) else {
            return;
        };
        match drag {
            Drag::Vertical(grab) => {
                let Some(thumb) = Self::vertical_thumb(&frame) else {
                    return;
                };
                let track = frame.bounds.size.height - px(8.0) - thumb.size.height;
                let offset = position.y - grab - frame.bounds.top() - px(4.0);
                let share = f64::from((offset / track).clamp(0.0, 1.0));
                self.position.row = share * frame.last_position;
                cx.emit(ViewEvent::Scrolled);
                cx.notify();
                return;
            }
            Drag::Horizontal(grab) => {
                let Some(thumb) = self.horizontal_thumb(&frame) else {
                    return;
                };
                let track = frame.text_bounds.size.width - px(20.0) - thumb.size.width;
                let offset = position.x - grab - frame.text_bounds.left() - px(4.0);
                let share = f64::from((offset / track).clamp(0.0, 1.0));
                self.position.x = share * frame.widest_scroll;
                cx.emit(ViewEvent::Scrolled);
                cx.notify();
                return;
            }
            Drag::Map => {
                self.drag_map(position, &frame, cx);
                return;
            }
            Drag::Link(_) => return,
            Drag::Text { range, from, to } => {
                let distance = (position - from).magnitude();
                if to.is_some() || distance > 4.0 {
                    let to = Some(self.offset_at(position, cx));
                    self.drag = Some(Drag::Text { range, from, to });
                    cx.notify();
                }
            }
            Drag::Column { from } => {
                let to = self.grid_place(position, &frame);
                let buffer = self.buffer.clone();
                buffer.update(cx, |buffer, _| {
                    self.editor.select_column(&mut buffer.document, from, to);
                    buffer.selections = self.editor.selections().clone();
                });
                self.after_change(false, true, window, cx);
            }
            Drag::Select {
                unit,
                origin,
                others,
            } => {
                let offset = self.offset_at(position, cx);
                let here = self.unit_at(offset, unit, cx);
                let selection = if here.start < origin.start {
                    Selection::new(origin.end, here.start)
                } else {
                    Selection::new(origin.start, here.end.max(origin.end))
                };
                let selections = match others {
                    Some(others) => others.with_added(selection),
                    None => Selections::single(selection),
                };
                if selections != *self.selections() {
                    self.select(selections, window, cx);
                }
            }
        }
        self.scroll_while_dragging(position, &frame, window, cx);
    }

    /// Goes on scrolling while the mouse is held outside the text.
    fn scroll_while_dragging(
        &mut self,
        position: Point<Pixels>,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bounds = frame.text_bounds;
        let beyond = |at: Pixels, from: Pixels, to: Pixels| {
            f32::from(if at < from {
                at - from
            } else if at > to {
                at - to
            } else {
                px(0.0)
            })
        };
        let x = if frame.widest_scroll > 0.0 {
            beyond(
                position.x,
                bounds.left() + px(4.0),
                bounds.right() - px(4.0),
            )
        } else {
            0.0
        };
        let y = if self.is_field() {
            0.0
        } else {
            beyond(position.y, bounds.top(), bounds.bottom())
        };
        if x == 0.0 && y == 0.0 {
            self.autoscroll = None;
            return;
        }
        let speed = |distance: f32| distance.signum() * (distance.abs() * 0.35 + 1.0).min(60.0);
        let step = (
            if x == 0.0 { 0.0 } else { speed(x) },
            if y == 0.0 { 0.0 } else { speed(y) },
        );
        self.autoscroll = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.drag.is_some() {
                    this.scroll_by(step.0, step.1, cx);
                    this.mouse_dragged(position, window, cx);
                }
            });
        }));
    }

    fn mouse_up(
        &mut self,
        position: Point<Pixels>,
        copies: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.autoscroll = None;
        let Some(drag) = self.drag.take() else {
            return;
        };
        match drag {
            Drag::Text { to: None, .. } => {
                // It was only a click after all.
                let caret = Selection::caret(self.offset_at(position, cx));
                self.select(Selections::single(caret), window, cx);
            }
            Drag::Text {
                range,
                to: Some(to),
                ..
            } => self.drop_text(range, to, copies, window, cx),
            Drag::Link(link) => {
                if self.link_under(position, cx) == Some(link.clone()) {
                    self.over = Over::Text;
                    cx.open_url(&whole_address(&self.text(cx).slice(link)));
                }
            }
            Drag::Select { .. } | Drag::Column { .. } => {
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                if let Some(text) = self.all_selected_text(cx) {
                    cx.write_to_primary(gpui::ClipboardItem::new_string(text));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn all_selected_text(&self, cx: &gpui::App) -> Option<String> {
        let text = self.buffer.read(cx).document.text();
        let pieces: Vec<_> = self
            .selections()
            .iter()
            .filter(|selection| !selection.is_empty())
            .map(|selection| text.slice(selection.range()))
            .collect();
        (!pieces.is_empty()).then(|| pieces.join("\n"))
    }

    /// Moves or copies text to where it was dropped.
    fn drop_text(
        &mut self,
        range: Range<usize>,
        to: usize,
        copies: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let document = &self.buffer.read(cx).document;
        let is_inside = (range.start..=range.end).contains(&to);
        if document.read_only || (is_inside && !copies) {
            return;
        }
        let moved = document.text().slice(range.clone()).into_owned();
        let length = moved.len();
        let mut edits = vec![Edit::insert(to, moved)];
        let mut start = to;
        if !copies {
            if range.start < to {
                start -= length;
                edits.insert(0, Edit::delete(range));
            } else {
                edits.push(Edit::delete(range));
            }
        }
        self.edit(edits, window, cx);
        let dropped = Selection::new(start, start + length);
        self.select(Selections::single(dropped), window, cx);
    }

    /// Where dragged text would go.
    pub(super) fn drop_target(&self) -> Option<usize> {
        match self.drag {
            Some(Drag::Text { to, .. }) => to,
            _ => None,
        }
    }

    /// The web address at a place in the window.
    fn link_under(&self, position: Point<Pixels>, cx: &gpui::App) -> Option<Range<usize>> {
        let frame = self.frame.as_ref()?;
        let row = frame.rows.iter().find(|row| {
            !row.row.filler && (row.y..row.y + frame.line_height).contains(&position.y)
        })?;
        let text = self.buffer.read(cx).document.text();
        // The place between two letters that is the nearest can be the end.
        let offset = frame.offset_at(position)?;
        let link = link_at(text, offset).or_else(|| link_at(text, text.prev_grapheme(offset)))?;
        let shown = link.start.max(row.row.range.start)..link.end.min(row.row.range.end);
        let x = position.x - frame.origin_x;
        let is_on_it =
            !shown.is_empty() && (row.x_of(shown.start)..=row.x_of(shown.end)).contains(&x);
        is_on_it.then_some(link)
    }

    /// What the pointer is over, if it is in the text or what belongs to it.
    fn what_is_under(
        &self,
        position: Point<Pixels>,
        modifiers: Modifiers,
        frame: &Frame,
        cx: &gpui::App,
    ) -> Over {
        let on_bar = Self::vertical_thumb(frame)
            .is_some_and(|thumb| position.x >= thumb.left() - px(5.0))
            || self
                .horizontal_thumb(frame)
                .is_some_and(|thumb| position.y >= thumb.top() - px(3.0));
        let on_sign = frame.rows.iter().any(|row| {
            row.row.folded > 0 && row.row.is_last && Self::fold_sign(frame, row).contains(&position)
        });
        let beside_text = position.x < frame.bounds.left() + frame.gutter + px(17.0);
        if on_bar || on_sign || beside_text {
            return Over::Control;
        }
        let link = modifiers
            .secondary(cx)
            .then(|| self.link_under(position, cx));
        link.flatten().map_or(Over::Text, Over::Link)
    }

    fn mouse_moved(
        &mut self,
        position: Point<Pixels>,
        modifiers: Modifiers,
        is_over: bool,
        in_text: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(frame) = &self.frame else {
            return;
        };
        let edge = frame.bounds.left() + frame.gutter;
        let near_gutter = is_over && (!in_text || position.x < edge + px(18.0));
        let hovered = (near_gutter && position.x < edge + px(18.0)).then(|| {
            let row = frame.row_at(position.y);
            let row = frame.rows.iter().find(|other| other.row.index == row);
            row.map_or(usize::MAX, |row| row.row.line)
        });
        // Scrollbars show when the mouse comes close to where they are.
        let near_bars = is_over
            && ((Self::vertical_thumb(frame).is_some()
                && position.x > frame.bounds.right() - px(22.0))
                || (self.horizontal_thumb(frame).is_some()
                    && position.y > frame.bounds.bottom() - px(22.0)));
        let over = match in_text {
            true => self.what_is_under(position, modifiers, frame, cx),
            false => Over::Text,
        };
        if self.hovered_line != hovered
            || self.near_bars != near_bars
            || near_bars
            || self.over != over
        {
            self.hovered_line = hovered;
            self.near_bars = near_bars;
            self.over = over;
            cx.notify();
        }
    }
}
