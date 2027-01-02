//! Laying out and painting an [`EditorView`].

use std::{ops::Range, rc::Rc};

use gpui::{
    App, Bounds, ContentMask, Context, Element, ElementId, ElementInputHandler, Entity, Focusable,
    Font, FontStyle, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId,
    LayoutId, Length, Pixels, Point, ShapedLine, SharedString, StrikethroughStyle, Style,
    TextAlign, TextRun, UnderlineStyle, Window, fill, font, outline, pattern_slash, point, px,
    relative, size,
};
use openpad_core::{
    Row, Selection, Selections, Text,
    document::{Document, LineStatus},
    editor::Scroll,
    inspect::{self, Concern},
    marks::Mark,
    settings::LineNumbers,
    syntax::{Style as TextStyle, Token},
    theme::Margin,
};

use super::{EditorView, Kind, Tint, ViewEvent, map, mouse::Over, region};
use crate::{
    assets::Icon,
    metrics::sign_size,
    scroll::{self, Thumb},
    skin::{ActiveSkin, Look, Skin},
    state::AppState,
    ui,
};

/// Space between the line numbers and the edge of the gutter.
const NUMBER_GAP: f32 = 14.0;
/// Space above the first line.
const TOP: f32 = 8.0;
/// How wide the caret is, which is beside a letter and not on it.
const CARET: f64 = 2.0;
/// Rows longer than this are measured out in characters, and only what can be
/// seen is shaped.
const LONG_ROW: usize = 6_000;

/// A stretch of text that was shaped in one go.
pub struct Part {
    /// Document offsets.
    pub range: Range<usize>,
    /// Distance from [`Frame::origin_x`].
    pub x: Pixels,
    line: ShapedLine,
}

pub struct FrameRow {
    pub row: Row,
    pub y: Pixels,
    /// Where the row starts, from [`Frame::origin_x`] like all the others.
    start: Pixels,
    pub parts: Vec<Part>,
    /// The same parts in the colours that they have on the selection, if any
    /// of the row is selected.
    selected: Vec<Part>,
    /// Where the text ends.
    pub end: Pixels,
}

impl FrameRow {
    /// How far from [`Frame::origin_x`] an offset is.
    pub fn x_of(&self, offset: usize) -> Pixels {
        let index = self
            .parts
            .partition_point(|part| part.range.start <= offset)
            .saturating_sub(1);
        match self.parts.get(index) {
            Some(part) => {
                let within = offset.clamp(part.range.start, part.range.end) - part.range.start;
                part.x + part.line.x_for_index(within)
            }
            None => self.start,
        }
    }

    /// The offsets that were laid out. In a very long row that is not all.
    pub fn seen(&self) -> Range<usize> {
        let mut parts = self.parts.iter().filter(|part| !part.range.is_empty());
        let start = self.row.range.start;
        let first = parts.next().map_or(start..start, |part| part.range.clone());
        let end = parts.next_back().map_or(first.end, |part| part.range.end);
        first.start..end
    }

    /// The offset nearest to a distance from [`Frame::origin_x`].
    fn offset_at(&self, x: Pixels) -> usize {
        let index = self
            .parts
            .partition_point(|part| part.x <= x)
            .saturating_sub(1);
        let Some(part) = self.parts.get(index) else {
            return self.row.range.start;
        };
        let width = part.line.width();
        if x <= part.x + width {
            return part.range.start + part.line.closest_index_for_x(x - part.x);
        }
        // In the space a tab takes up.
        match self.parts.get(index + 1) {
            Some(next) if x - (part.x + width) > next.x - x => next.range.start,
            _ => part.range.end,
        }
    }
}

/// Writes something in place of a text that is not there, as much as fits.
fn paint_hint(
    hint: SharedString,
    font: &Font,
    size: Pixels,
    place: Bounds<Pixels>,
    color: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let shape = |text: SharedString| {
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window.text_system().shape_line(text, size, &[run], None)
    };
    let mut line = shape(hint.clone());
    if line.width() > place.size.width {
        let room = place.size.width - shape("…".into()).width();
        let end = line.index_for_x(room).unwrap_or(0);
        line = shape(format!("{}…", hint[..end].trim_end()).into());
    }
    let (origin, height) = (place.origin, place.size.height);
    let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
}

/// What was last drawn, for finding out what is under the mouse.
pub struct Frame {
    pub bounds: Bounds<Pixels>,
    /// Where text can be seen: right of the gutter, left of the map, and without
    /// the room that scroll bars have for themselves.
    pub text_bounds: Bounds<Pixels>,
    pub map_bounds: Option<Bounds<Pixels>>,
    /// Where what is scrolled to in a line is. Everything is measured from
    /// there: the start of the line can be millions of points away, and then
    /// the distance from it is not exact any more.
    pub origin_x: Pixels,
    /// How far along lines that is.
    pub scrolled: f64,
    pub line_height: Pixels,
    pub gutter: Pixels,
    pub rows: Vec<FrameRow>,
    /// The position the frame was drawn at, in rows.
    pub top: f64,
    pub row_count: usize,
    pub last_position: f64,
    pub widest_scroll: f64,
    /// Where else the selected text is.
    same_text: Vec<Range<usize>>,
    top_padding: Pixels,
    font_size: Pixels,
}

impl Frame {
    /// The row at a height, whether it is on screen or not.
    pub fn row_at(&self, y: Pixels) -> usize {
        let rows =
            f32::from(y - self.bounds.top() - self.top_padding) / f32::from(self.line_height);
        let row = self.top + f64::from(rows);
        (row.max(0.0) as usize).min(self.row_count - 1)
    }

    pub fn y_of(&self, row: f64) -> Pixels {
        let rows = (row - self.top) as f32;
        self.bounds.top() + self.top_padding + self.line_height * rows
    }

    /// Where a distance from the start of a line is.
    pub fn x_at(&self, distance: f64) -> Pixels {
        self.origin_x + px((distance - self.scrolled) as f32)
    }

    /// The other way round.
    pub fn distance_at(&self, x: Pixels) -> f64 {
        self.scrolled + f64::from(f32::from(x - self.origin_x))
    }

    pub fn offset_at(&self, point: Point<Pixels>) -> Option<usize> {
        let index = self.row_at(point.y);
        let row = self.rows.iter().find(|row| row.row.index == index)?;
        Some(row.offset_at(point.x - self.origin_x))
    }

    pub fn row_of(&self, offset: usize) -> Option<&FrameRow> {
        let after = self
            .rows
            .partition_point(|row| row.row.filler || row.row.range.start <= offset);
        self.rows[..after]
            .iter()
            .rev()
            .find(|row| !row.row.filler)
            .filter(|row| offset <= row.row.range.end || row.row.is_last)
    }

    /// Where the caret is for an offset that is on screen.
    pub fn place_of(&self, offset: usize) -> Option<Bounds<Pixels>> {
        let row = self.row_of(offset)?;
        Some(Bounds::new(
            point(self.origin_x + row.x_of(offset), row.y),
            size(px(2.0), self.line_height),
        ))
    }

    /// The text and its gutter.
    fn page(&self) -> Bounds<Pixels> {
        Bounds::from_corners(self.bounds.origin, self.text_bounds.bottom_right())
    }

    /// The room that the bar at the right has for itself, and the one below. A
    /// map does without the first.
    fn rooms_for_bars(&self) -> [Option<Bounds<Pixels>>; 2] {
        let (bounds, page) = (self.bounds, self.page());
        let beside = Bounds::from_corners(page.top_right(), bounds.bottom_right());
        let below = point(page.right(), bounds.bottom());
        let below = Bounds::from_corners(page.bottom_left(), below);
        [
            (self.map_bounds.is_none() && beside.size.width > px(0.0)).then_some(beside),
            (below.size.height > px(0.0)).then_some(below),
        ]
    }

    /// How many rows there is room for, whole ones and not.
    pub fn rows_high(&self) -> f64 {
        f64::from(f32::from(self.text_bounds.size.height) / f32::from(self.line_height))
    }

    /// The offsets that are on screen, roughly.
    fn range(&self) -> Range<usize> {
        let mut rows = self.rows.iter().filter(|row| !row.row.filler);
        let Some(first) = rows.next() else {
            return 0..0;
        };
        let last = rows.next_back().unwrap_or(first);
        first.row.range.start..last.row.range.end + 1
    }
}

pub struct EditorElement {
    view: Entity<EditorView>,
}

impl EditorElement {
    pub fn new(view: Entity<EditorView>) -> Self {
        Self { view }
    }
}

pub struct Prepared {
    frame: Rc<Frame>,
    hitbox: Hitbox,
    text_hitbox: Hitbox,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepared;

    fn id(&self) -> Option<ElementId> {
        None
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
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = if self.view.read(cx).is_field() {
            Length::from(px(22.0))
        } else {
            relative(1.0).into()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepared {
        let frame = self
            .view
            .update(cx, |view, cx| view.layout(bounds, window, cx));
        #[cfg(test)]
        if self.view.read(cx).is_field() {
            let line = size(bounds.size.width, frame.line_height);
            let line = Bounds::new(point(bounds.left(), frame.y_of(0.0)), line);
            let name = "the line of a field".to_owned();
            crate::ui::names::note_place(name, 0.0, line, window);
        }
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let text_hitbox = window.insert_hitbox(frame.text_bounds, HitboxBehavior::Normal);
        if window.is_a11y_active() {
            let view = &self.view;
            view.update(cx, |view, cx| view.prepare_telling(&frame, window, cx));
        }
        Prepared {
            frame,
            hitbox,
            text_hitbox,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        prepared: &mut Prepared,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.view.focus_handle(cx);
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
        let cursor = self.view.read(cx).over.cursor();
        window.set_cursor_style(cursor, &prepared.text_hitbox);
        let frame = prepared.frame.clone();
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            self.view.update(cx, |view, cx| {
                view.paint(&frame, window, cx);
            });
        });
        super::mouse::listen(&self.view, &prepared.hitbox, &prepared.text_hitbox, window);
    }
}

impl EditorView {
    fn layout(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Rc<Frame> {
        let settings = cx.settings();
        let skin = cx.skin();
        let is_field = self.is_field();
        let (measure, is_new) = self.measure(window, cx);
        let cell = self.cell();
        let line_height = measure.line_height;
        let buffer = self.buffer.clone();
        let line_count = buffer.read(cx).document.text().line_count();
        let line_count = line_count.max(self.beside.lines);

        let gutter = if is_field {
            px(0.0)
        } else if self.show_line_numbers(cx) {
            let digits = line_count.to_string().len().max(3) as f32;
            px((24.0 + digits * number_scale() * cell as f32 + NUMBER_GAP)
                .ceil()
                .max(64.0))
        } else {
            px(40.0)
        };
        let text_left = match (&self.kind, skin.margin_style) {
            (Kind::Field { .. }, _) => px(0.0),
            (_, Margin::Double) => px(22.0),
            _ => px(18.0),
        };
        let has_map =
            self.kind == Kind::Page && settings.document_map && bounds.size.width > px(map::FROM);
        let map_width = if has_map { px(map::WIDTH) } else { px(0.0) };
        let right_gap = if is_field { px(2.0) } else { px(14.0) };
        // Bars that are always there have room of their own, so that nothing is
        // below them.
        let keeps_bars = !is_field && !scroll::hides(cx);
        let track = |is_there: bool| px(if is_there { scroll::TRACK } else { 0.0 });
        let may_have_bar = keeps_bars && !has_map;
        let width_beside = |has_bar: bool| {
            let others = gutter + text_left + right_gap + map_width + track(has_bar);
            (bounds.size.width - others).max(px(20.0))
        };
        self.rewrap(width_beside(may_have_bar), is_new, cx);

        let top_padding = if is_field {
            ((bounds.size.height - line_height) / 2.0).max(px(0.0))
        } else {
            px(TOP)
        };
        let document = &buffer.read(cx).document;
        let text = document.text().clone();
        let longest = self.longest_width(&text, cx).max(self.beside.longest);
        let display = self.editor.display();
        let row_count = display.row_count();
        let rows_above = |has_bar: bool| {
            let height = bounds.size.height - top_padding - track(has_bar);
            f64::from(f32::from(height) / f32::from(line_height))
        };
        // Wrapped text needs none below, and does not change its width with what
        // is in it. Otherwise each of them takes room from the other.
        let (mut bar_beside, mut bar_below) = (may_have_bar, false);
        if !display.is_wrapped() {
            bar_beside = false;
            for _ in 0..2 {
                let width = f64::from(f32::from(width_beside(bar_beside)));
                bar_below = keeps_bars && longest + CARET > width;
                bar_beside = may_have_bar && row_count as f64 > rows_above(bar_below);
            }
        }
        let text_bounds = Bounds::from_corners(
            point(bounds.left() + gutter, bounds.top()),
            bounds.bottom_right() - point(map_width + track(bar_beside), track(bar_below)),
        );
        let text_width = width_beside(bar_beside);
        let rows_high = rows_above(bar_below);
        let fits = row_count as f64 <= rows_high;
        let last_position = if is_field || fits {
            0.0
        } else if settings.scroll_past_end && self.kind == Kind::Page {
            (row_count as f64 - 2.0_f64.min(rows_high)).max(0.0)
        } else {
            (row_count as f64 - rows_high + 0.8).max(0.0)
        };
        let before = self.position;
        let above = f64::from(f32::from(top_padding) / f32::from(line_height));
        let heights = (above, rows_high, last_position);
        self.follow_caret(&text, heights, text_width, cell);
        self.position.row = self.position.row.clamp(0.0, last_position);
        // Whole device pixels, so that text does not shimmer while scrolling.
        let scale = f64::from(window.scale_factor());
        let height = f64::from(f32::from(line_height));
        let top = (self.position.row * height * scale).round() / (height * scale);

        let first = (top - f64::from(f32::from(top_padding)) / height).max(0.0) as usize;
        let last = ((top + rows_high).ceil() as usize + 1).min(row_count);
        let is_empty = self.editor.display().is_empty();
        let rows = match is_empty {
            // The line that is left to have one is none that was asked for.
            true => Vec::new(),
            false => self.editor.display().rows(&text, first..last),
        };
        if let Some(last) = rows.last() {
            buffer.update(cx, |buffer, _| {
                let (highlighter, text) = buffer.document.syntax();
                highlighter.advance(text, last.line, 400_000);
            });
        }

        let display = self.editor.display();
        let ends: Vec<f64> = rows
            .iter()
            .map(|row| display.x_in_row(&text, row, row.range.end))
            .collect();
        let is_wrapped = display.is_wrapped();
        let width = f64::from(f32::from(text_width));
        // Some air after text that is wider than the page.
        let room = if is_field { CARET } else { cell * 6.0 };
        let reach = |widest: f64| match widest + CARET <= width {
            fits if fits || is_wrapped => 0.0,
            _ => widest + room - width,
        };
        let mut widest = ends.iter().copied().fold(longest, f64::max);
        self.position.x = self.position.x.clamp(0.0, reach(widest));
        if self.position != before && !is_field {
            cx.emit(ViewEvent::Scrolled);
        }
        self.show_bars(cx);
        let scrolled = (self.position.x * scale).round() / scale;

        let mut laid_out = Vec::with_capacity(rows.len());
        for (row, end) in rows.into_iter().zip(ends) {
            let y = bounds.top() + top_padding + line_height * ((row.index as f64 - top) as f32);
            let (parts, selected) = if row.filler {
                (Vec::new(), Vec::new())
            } else {
                let is_selected = selected_in(self.selections(), &row.range).next().is_some();
                buffer.update(cx, |buffer, _| {
                    let mut shape = |looks: (&[Look], Hsla)| {
                        let seen = (scrolled, width, end);
                        self.shape(&mut buffer.document, &row, seen, looks, window)
                    };
                    let parts = shape(skin.looks(false));
                    let selected = is_selected.then(|| shape(skin.looks(true)));
                    (parts, selected.unwrap_or_default())
                })
            };
            let start = px((row.indent - scrolled) as f32);
            let end = parts
                .last()
                .map_or(start, |part| part.x + part.line.width());
            widest = widest.max(scrolled + f64::from(f32::from(end)));
            laid_out.push(FrameRow {
                row,
                y,
                start,
                parts,
                selected,
                end,
            });
        }
        let is_wider = widest > longest;
        if is_wider {
            // It should not be forgotten once it is out of sight, or the text
            // would move sideways.
            self.wider = (buffer.read(cx).document.revision(), widest);
        }
        let needs_bar = is_wider && keeps_bars && !bar_below && reach(widest) > 0.0;
        let is_other_behind = self.kind == Kind::Side && (is_wider || is_new);
        if needs_bar || is_other_behind {
            let view = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = view.update(cx, |_, cx| cx.notify());
            });
        }
        let same_text = self.same_text_in(&text, &laid_out, cx);

        let map_bounds = has_map.then(|| {
            Bounds::from_corners(
                point(text_bounds.right(), bounds.top()),
                bounds.bottom_right(),
            )
        });
        let frame = Rc::new(Frame {
            bounds,
            text_bounds,
            map_bounds,
            origin_x: text_bounds.left() + text_left,
            scrolled,
            line_height,
            gutter,
            rows: laid_out,
            top,
            row_count,
            last_position,
            // What was drawn can be a little wider than it was measured.
            widest_scroll: reach(widest),
            same_text,
            top_padding,
            font_size: measure.size,
        });
        #[cfg(test)]
        for room in frame.rooms_for_bars().into_iter().flatten() {
            scroll::note_room(room, window);
        }
        self.frame = Some(frame.clone());
        frame
    }

    /// Scrolls as far as the last command asked for. There is room `above` the
    /// first row, for which the others make way, and nothing to scroll to after
    /// `last_position`.
    fn follow_caret(
        &mut self,
        text: &Text,
        (above, rows_high, last_position): (f64, f64, f64),
        text_width: Pixels,
        cell: f64,
    ) {
        let follow = std::mem::take(&mut self.follow);
        if follow == Scroll::None {
            return;
        }
        let head = self.selections().primary().head;
        let display = self.editor.display();
        if !self.is_field() {
            let row = display.row_of(text, head) as f64;
            let margin = (rows_high / 4.0).floor().min(3.0);
            let (first, last) = (self.position.row, self.position.row + rows_high - 1.0);
            // The row at the top is a whole one.
            let starting_with = |row: f64| if row > 0.0 { row + above } else { 0.0 };
            let wish = if follow == Scroll::Jump && (row < first || row > last) {
                starting_with(row - (rows_high * 0.4).floor())
            } else if row < first + margin {
                starting_with(row - margin)
            } else if row > last - margin {
                row - rows_high + 1.0 + margin
            } else {
                self.position.row
            };
            self.position.row = wish;
            if follow == Scroll::Jump && wish != first {
                // Further up if there is not enough below, as long as the row
                // that is asked for is a whole one as well.
                let next = starting_with((wish - above - 0.01).ceil());
                let whole = match next > last_position {
                    true => starting_with((last_position - above).floor()),
                    false => next,
                };
                if row + 1.0 <= whole + rows_high {
                    self.position.row = whole;
                }
            }
        }
        if !display.is_wrapped() {
            let x = display.x_of(text, head);
            let width = f64::from(f32::from(text_width));
            let margin = if self.is_field() { 0.0 } else { cell * 4.0 };
            if x < self.position.x + margin {
                self.position.x = (x - margin).max(0.0);
            } else if x > self.position.x + width - margin {
                self.position.x = x - width + margin;
            }
        }
    }

    /// Shapes the text of a row, in parts between tabs. What can be seen starts
    /// at `scrolled` and is `width` wide, and the row ends at `end`.
    fn shape(
        &self,
        document: &mut Document,
        row: &Row,
        (scrolled, width, end): (f64, f64, f64),
        (looks, on_pen): (&[Look], Hsla),
        window: &Window,
    ) -> Vec<Part> {
        let Some(measure) = &self.measure else {
            return Vec::new();
        };
        let marks: Vec<Mark> = document
            .marks()
            .in_range(row.range.clone())
            .cloned()
            .collect();
        let (highlighter, text) = document.syntax();
        let line_start = text.line_start(row.line);
        let tokens = if self.is_field() {
            [].into()
        } else {
            highlighter.tokens(text, row.line)
        };
        let shape = |range: Range<usize>, content: &str, x: f64| -> Part {
            let colors = (looks, on_pen);
            let runs = runs(&range, line_start, &tokens, &marks, &measure.font, colors);
            let line = window.text_system().shape_line(
                SharedString::from(content.to_owned()),
                measure.size,
                &runs,
                None,
            );
            Part {
                range,
                x: px((x - scrolled) as f32),
                line,
            }
        };

        let display = self.editor.display();
        let mut parts = Vec::new();
        if row.range.len() > LONG_ROW {
            let seen = scrolled - 200.0..scrolled + width + 200.0;
            for stretch in display.stretches(text, row, seen) {
                let content = text.slice(stretch.range.clone());
                parts.push(shape(stretch.range, &content, stretch.x));
            }
            // An empty part at the very end, for whatever comes after the text.
            parts.push(shape(row.range.end..row.range.end, "", end));
            return parts;
        }
        let mut x = row.indent;
        let content = text.slice(row.range.clone());
        for piece in display.pieces(&content) {
            let range = row.range.start + piece.range.start..row.range.start + piece.range.end;
            let part = shape(range, &content[piece.range.clone()], x);
            x += f64::from(f32::from(part.line.width()));
            parts.push(part);
            if let Some(stop) = piece.stop {
                x = display.after_stop(stop, x);
            }
        }
        parts
    }

    // ----- painting -------------------------------------------------------------------

    fn paint(&mut self, frame: &Rc<Frame>, window: &mut Window, cx: &mut Context<Self>) {
        let skin = cx.skin();
        if let Kind::Field { placeholder, .. } = &self.kind {
            let placeholder = placeholder.clone();
            self.paint_field(frame, placeholder, &skin, window, cx);
            return;
        }
        let on_page = Some(ContentMask {
            bounds: frame.page(),
        });
        window.with_content_mask(on_page, |window| {
            self.paint_page(frame, &skin, window, cx);
        });
        if self.editor.display().is_empty() {
            let origin = point(frame.origin_x, frame.y_of(0.0));
            let room = (frame.text_bounds.right() - origin.x).max(px(0.0));
            let place = Bounds::new(origin, size(room, frame.line_height));
            let (hint, font) = ("No lines to show".into(), font(ui::FONT));
            paint_hint(hint, &font, px(13.0), place, skin.ink_soft, window, cx);
        }
        window.with_content_mask(
            Some(ContentMask {
                bounds: frame.text_bounds,
            }),
            |window| {
                self.paint_backgrounds(frame, &skin, window, cx);
                self.paint_text(frame, &skin, window, cx);
                self.paint_carets(frame, &skin, window);
            },
        );
        window.with_content_mask(on_page, |window| {
            self.paint_gutter(frame, &skin, window, cx);
        });
        if let Some(bounds) = frame.map_bounds {
            self.paint_map(bounds, frame, &skin, window, cx);
        }
        self.paint_scrollbars(frame, &skin, window, cx);
    }

    fn paint_field(
        &mut self,
        frame: &Frame,
        placeholder: SharedString,
        skin: &Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.with_content_mask(
            Some(ContentMask {
                bounds: frame.bounds.dilate(px(1.0)),
            }),
            |window| {
                let is_empty = self.buffer.read(cx).document.text().is_empty();
                if is_empty && self.composing.is_none() {
                    let (font, ..) = self.font(window, cx);
                    let origin = point(frame.bounds.left(), frame.y_of(0.0));
                    let place = size(frame.bounds.size.width, frame.line_height);
                    let place = Bounds::new(origin, place);
                    let color = skin.ink_faint;
                    paint_hint(
                        placeholder,
                        &font,
                        frame.font_size,
                        place,
                        color,
                        window,
                        cx,
                    );
                }
                self.paint_backgrounds(frame, skin, window, cx);
                self.paint_text(frame, skin, window, cx);
                self.paint_carets(frame, skin, window);
            },
        );
    }

    /// What is behind everything: the line with the caret, ruled lines.
    fn paint_page(&self, frame: &Frame, skin: &Skin, window: &mut Window, cx: &mut Context<Self>) {
        let page = frame.page();
        let across = |y: Pixels, height: Pixels| {
            Bounds::new(point(page.left(), y), size(page.size.width, height))
        };
        let pixel = px(1.0 / window.scale_factor()).max(px(0.5));
        if let Some(differences) = &self.differences {
            let color = match differences.tint {
                Tint::Removed => skin.removed,
                Tint::Added => skin.added,
            };
            for row in frame.rows.iter().filter(|row| !row.row.filler) {
                if differences.has_line(row.row.line) {
                    window.paint_quad(fill(across(row.y, frame.line_height), color));
                }
            }
        }
        if cx.settings().highlight_current_line && self.kind == Kind::Page {
            let buffer = self.buffer.read(cx);
            let text = buffer.document.text();
            let mut lines: Vec<usize> = self
                .all_carets()
                .filter(|selection| selection.is_empty())
                .map(|selection| text.line_of(selection.head))
                .collect();
            lines.dedup();
            for row in &frame.rows {
                if !row.row.filler && lines.binary_search(&row.row.line).is_ok() {
                    window.paint_quad(fill(across(row.y, frame.line_height), skin.current_line));
                }
            }
        }
        for row in frame.rows.iter().filter(|row| row.row.filler) {
            window.paint_quad(fill(
                across(row.y, frame.line_height),
                pattern_slash(skin.line, 1.0, 6.0),
            ));
        }
        if skin.is_ruled {
            // Like those on real paper they go on below the text. Above its first
            // line there is none, as the page has an edge there already.
            let first = (frame.top.floor() - 1.0).max(0.0);
            let mut y = frame.y_of(first) + frame.line_height;
            while y < page.bottom() {
                window.paint_quad(fill(across(y - pixel, pixel), skin.rule));
                y += frame.line_height;
            }
        }
    }

    fn paint_backgrounds(
        &self,
        frame: &Frame,
        skin: &Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_screen = frame.range();
        let buffer = self.buffer.read(cx);
        let document = &buffer.document;
        let text = document.text();

        if !self.is_field() {
            self.paint_guides(frame, text, skin, window, cx);
        }
        if let Some(scope) = &self.scope {
            let color = skin.accent.opacity(0.1);
            for selection in scope.iter().filter(|selection| !selection.is_empty()) {
                for area in areas(frame, &selection.range(), self.line_ending()) {
                    window.paint_quad(fill(area, color));
                }
            }
        }
        if let Some(differences) = &self.differences {
            let color = match differences.tint {
                Tint::Removed => skin.on_removed,
                Tint::Added => skin.on_added,
            };
            let color = color.opacity(if skin.is_dark { 0.34 } else { 0.22 });
            for range in overlapping(&differences.words, &on_screen) {
                paint_range(frame, range, window, |bounds| fill(bounds, color));
            }
        }
        for range in &frame.same_text {
            paint_range(frame, range, window, |bounds| fill(bounds, skin.same_text));
        }
        for mark in document.marks().in_range(on_screen.clone()) {
            let pen = skin.pens[usize::from(mark.pen)];
            paint_range(frame, &mark.range, window, |bounds| fill(bounds, pen));
        }
        for spots in self.stops.iter().flat_map(|stops| stops.others()) {
            let color = skin.accent.opacity(0.45);
            paint_range(frame, spots, window, |bounds| {
                outline(bounds, color, Default::default())
            });
        }

        for &offset in self.brackets.iter().flatten() {
            if let Some(row) = frame.row_of(offset) {
                let left = frame.origin_x + row.x_of(offset);
                let right = frame.origin_x + row.x_of(text.next_grapheme(offset));
                let bounds = Bounds::from_corners(
                    point(left - px(0.5), row.y + px(1.0)),
                    point(right + px(0.5), row.y + frame.line_height - px(1.0)),
                );
                let border = skin.ink_faint.opacity(0.75);
                window.paint_quad(
                    outline(bounds, border, Default::default())
                        .corner_radii(px(3.0))
                        .background(skin.ink_faint.opacity(0.12)),
                );
            }
        }
    }

    /// Thin lines that show how deep a line is indented, and the rulers.
    fn paint_guides(&self, frame: &Frame, text: &Text, skin: &Skin, window: &mut Window, cx: &App) {
        let settings = cx.settings();
        let cell = self.cell();
        let vertical = |x: f64, from: Pixels, to: Pixels| {
            let x = frame.x_at(x).round();
            Bounds::from_corners(point(x, from), point(x + px(1.0), to))
        };
        // What a project wants takes the place of what is set here.
        let wished = self.buffer.read(cx).line_length();
        let rulers = match &wished {
            Some(column) if !settings.rulers.is_empty() => std::slice::from_ref(column),
            _ => settings.rulers.as_slice(),
        };
        for &column in rulers {
            let bounds = vertical(
                column as f64 * cell,
                frame.bounds.top(),
                frame.bounds.bottom(),
            );
            window.paint_quad(fill(bounds, skin.line.opacity(0.8)));
        }
        let display = self.editor.display();
        if !settings.indent_guides || display.columns().is_some() {
            return;
        }
        let step = display.tab_size();
        // Empty lines continue the guides of what is around them.
        let depth = |line: usize| -> Option<usize> {
            let content = text
                .slice(text.line_start(line)..text.line_end(line).min(text.line_start(line) + 400));
            let blank = content.len() - content.trim_start_matches([' ', '\t']).len();
            if blank == content.len() {
                return None;
            }
            let mut column = 0;
            for byte in content.bytes().take(blank) {
                column = if byte == b'\t' {
                    (column / step + 1) * step
                } else {
                    column + 1
                };
            }
            Some(column)
        };
        let depths: Vec<Option<usize>> = frame
            .rows
            .iter()
            .map(|row| {
                if row.row.filler {
                    Some(0)
                } else {
                    depth(row.row.line)
                }
            })
            .collect();
        for (index, row) in frame.rows.iter().enumerate() {
            let columns = depths[index].unwrap_or_else(|| {
                let above = depths[..index].iter().rev().flatten().next();
                let below = depths[index..].iter().flatten().next();
                above.copied().unwrap_or(0).min(below.copied().unwrap_or(0))
            });
            let mut column = step;
            while column < columns {
                let bounds = vertical(column as f64 * cell, row.y, row.y + frame.line_height);
                window.paint_quad(fill(bounds, skin.line));
                column += step;
            }
        }
    }

    fn paint_text(&self, frame: &Frame, skin: &Skin, window: &mut Window, cx: &mut Context<Self>) {
        for row in &frame.rows {
            paint_parts(frame, row, &row.parts, window, cx);
        }
        self.paint_selections(frame, skin, window, cx);
        // A frame around each match leaves the pens and the colours of the text
        // as they are. The one that was gone to stands out.
        let current = self.selections().primary().range();
        for range in overlapping(&self.matches, &frame.range()) {
            let (color, width) = if *range == current {
                (skin.accent, px(2.0))
            } else {
                (skin.ink.opacity(0.5), px(1.0))
            };
            paint_range(frame, range, window, |bounds| {
                outline(bounds.dilate(px(1.0)), color, Default::default()).border_widths(width)
            });
        }
        for row in &frame.rows {
            if row.row.folded > 0 && row.row.is_last {
                self.paint_fold(frame, row, skin, window, cx);
            }
        }
        if let Over::Link(link) = &self.over {
            paint_range(frame, link, window, |bounds| {
                let line = point(bounds.left(), bounds.bottom() - px(3.0));
                fill(
                    Bounds::new(line, size(bounds.size.width, px(1.0))),
                    skin.accent,
                )
            });
        }
        self.paint_signs(frame, skin, window, cx);
        self.paint_invisibles(frame, skin, window, cx);
        // What an input method is still composing is underlined.
        for range in self.composing.iter().flatten() {
            for area in areas(frame, range, px(0.0)) {
                let line = Bounds::new(
                    point(area.left(), area.bottom() - px(3.0)),
                    size(area.size.width, px(1.5)),
                );
                window.paint_quad(fill(line, skin.accent));
            }
        }
    }

    /// How much wider a selection is where it goes on into the next line. The
    /// sign for the line ending fits in.
    pub(super) fn line_ending(&self) -> Pixels {
        px(self.cell() as f32)
    }

    /// Selections lie on top of the text and repeat what is under them in
    /// colours that can be read there. Shaping selected text apart from the
    /// rest instead would move letters and break ligatures at its ends.
    fn paint_selections(
        &self,
        frame: &Frame,
        skin: &Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let color = if self.focus.is_focused(window) && window.is_window_active() {
            skin.selection
        } else {
            skin.sheet.blend(skin.selection.opacity(0.55))
        };
        for selection in selected_in(self.selections(), &frame.range()) {
            let areas = areas(frame, &selection.range(), self.line_ending());
            if let [area] = areas.as_slice() {
                window.paint_quad(fill(*area, color).corner_radii(px(3.0)));
            } else {
                for shape in region::outline(&areas, px(4.0)) {
                    window.paint_path(shape, color);
                }
            }
            for bounds in areas {
                let row = frame.rows.iter().find(|row| row.y == bounds.top());
                if let Some(row) = row {
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        paint_parts(frame, row, &row.selected, window, cx);
                    });
                }
            }
        }
    }

    /// Where the sign for folded lines is.
    pub(super) fn fold_sign(frame: &Frame, row: &FrameRow) -> Bounds<Pixels> {
        let left = frame.origin_x + row.end + px(8.0);
        let height = (frame.line_height - px(6.0)).round();
        Bounds::new(
            point(left, row.y + ((frame.line_height - height) / 2.0).round()),
            size(px(26.0), height),
        )
    }

    fn paint_fold(
        &self,
        frame: &Frame,
        row: &FrameRow,
        skin: &Skin,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        let bounds = Self::fold_sign(frame, row);
        window.paint_quad(
            fill(bounds, skin.hover)
                .corner_radii(bounds.size.height / 2.0)
                .border_widths(px(1.0))
                .border_color(skin.line),
        );
        for index in -1..=1 {
            let center = bounds.center() + point(px(index as f32 * 5.0), px(0.0));
            let dot = Bounds::centered_at(center, size(px(3.0), px(3.0)));
            window.paint_quad(fill(dot, skin.ink_soft).corner_radii(px(1.5)));
        }
    }

    /// Characters that cannot be seen and are easily overlooked, or that are not
    /// what they look like. Those are always shown.
    fn paint_signs(&self, frame: &Frame, skin: &Skin, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.buffer.read(cx).document.text().clone();
        for row in frame.rows.iter().filter(|row| !row.row.filler) {
            for parts in row.parts.windows(2) {
                let gap = parts[0].range.end..parts[1].range.start;
                let hidden = text
                    .char_at(gap.start)
                    .filter(|c| c.len_utf8() == gap.len());
                if let Some((c, sign)) = hidden.and_then(|c| Some((c, inspect::sign(c)?))) {
                    let left = parts[0].x + parts[0].line.width();
                    let bounds = Bounds::from_corners(
                        point(frame.origin_x + left + px(1.0), row.y),
                        point(
                            frame.origin_x + parts[1].x - px(1.0),
                            row.y + frame.line_height,
                        ),
                    );
                    let mut selections = self.selections().iter();
                    let color = match inspect::concern(c) {
                        _ if selections.any(|it| it.range().contains(&gap.start)) => skin.ink,
                        Some(Concern::Direction) => skin.on_removed,
                        _ => skin.ink_soft,
                    };
                    self.paint_sign(bounds, sign, color, frame.font_size, window, cx);
                }
            }
            for part in &row.parts {
                let content = text.slice(part.range.clone());
                if content.is_ascii() {
                    continue;
                }
                for finding in inspect::findings(&content, 200) {
                    let start = part.range.start + finding.range.start;
                    let (left, right) = (row.x_of(start), row.x_of(start + finding.range.len()));
                    let (left, right) = (frame.origin_x + left, frame.origin_x + right);
                    let bottom = row.y + frame.line_height - px(3.0);
                    match finding.concern {
                        Concern::Broken => {}
                        Concern::Lookalike => paint_dots(left, right, bottom, skin.unsaved, window),
                        // Nothing shows that it is there.
                        _ if right - left < px(1.0) => {
                            paint_wedge(point(left, row.y + px(1.0)), skin.unsaved, window);
                        }
                        _ => paint_tray(left, right, bottom, skin.ink_faint, window),
                    }
                }
            }
        }
    }

    /// A short name in a frame.
    fn paint_sign(
        &self,
        bounds: Bounds<Pixels>,
        sign: &'static str,
        color: Hsla,
        font_size: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) {
        let line = self.shape_sign(sign, sign_size(font_size), color, window);
        let height = (font_size * 1.05).round();
        let frame = Bounds::centered_at(bounds.center(), size(bounds.size.width, height));
        window.paint_quad(
            outline(frame, color.opacity(0.55), Default::default()).corner_radii(px(3.0)),
        );
        let origin = point(frame.center().x - line.width() / 2.0, frame.top());
        let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
    }

    fn paint_invisibles(
        &self,
        frame: &Frame,
        skin: &Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use openpad_core::settings::Invisibles;
        let mode = cx.settings().invisibles;
        if self.is_field()
            || mode == Invisibles::Never
            || (mode == Invisibles::Selected && !self.selections().has_ranges())
        {
            return;
        }
        let color = skin.ink_faint.opacity(0.8);
        let buffer = self.buffer.clone();
        let text = buffer.read(cx).document.text().clone();
        for row in frame.rows.iter().filter(|row| !row.row.filler) {
            let middle = row.y + frame.line_height / 2.0;
            for (index, part) in row.parts.iter().enumerate() {
                let content = text.slice(part.range.clone());
                for at in memchr::memchr_iter(b' ', content.as_bytes()) {
                    let offset = part.range.start + at;
                    if self.shows_invisible(offset, cx) {
                        let left = frame.origin_x + row.x_of(offset);
                        let right = frame.origin_x + row.x_of(offset + 1);
                        let center = point((left + right) / 2.0, middle);
                        let dot = Bounds::centered_at(center, size(px(2.0), px(2.0)));
                        window.paint_quad(fill(dot, color).corner_radii(px(1.0)));
                    }
                }
                let Some(next) = row.parts.get(index + 1) else {
                    continue;
                };
                if next.range.start == part.range.end + 1
                    && text.byte(part.range.end) == Some(b'\t')
                    && self.shows_invisible(part.range.end, cx)
                {
                    let left = frame.origin_x + part.x + part.line.width() + px(2.0);
                    let right = (frame.origin_x + next.x - px(2.0)).max(left + px(3.0));
                    paint_arrow(left, right, middle, color, window);
                }
            }
            if row.row.is_last
                && row.row.folded == 0
                && row.row.line < text.last_line()
                && self.shows_invisible(row.row.range.end, cx)
            {
                let sign = match text.line_ending_str(row.row.line) {
                    "\r\n" => "↵",
                    "\r" => "←",
                    _ => "¬",
                };
                let line = self.shape_sign(sign, frame.font_size * 0.9, color, window);
                let margin = (self.line_ending() - line.width()) / 2.0;
                let origin = point(frame.origin_x + row.end + margin, row.y);
                let _ = line.paint(origin, frame.line_height, TextAlign::Left, None, window, cx);
            }
        }
    }

    fn shape_sign(&self, sign: &str, size: Pixels, color: Hsla, window: &Window) -> ShapedLine {
        let font = self.measure.as_ref().map_or_else(
            || window.text_style().font(),
            |measure| measure.font.clone(),
        );
        let run = TextRun {
            len: sign.len(),
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(SharedString::from(sign.to_owned()), size, &[run], None)
    }

    fn paint_carets(&self, frame: &Frame, skin: &Skin, window: &mut Window) {
        let caret = |place: Bounds<Pixels>| {
            let x = place.left().round();
            Bounds::new(
                point(x - px(1.0), place.top() + px(1.0)),
                size(px(2.0), frame.line_height - px(2.0)),
            )
        };
        if let Some(place) = self.drop_target().and_then(|at| frame.place_of(at)) {
            window.paint_quad(fill(caret(place), skin.accent.opacity(0.6)));
        }
        if !self.caret_shown || !self.focus.is_focused(window) || !window.is_window_active() {
            return;
        }
        let on_screen = frame.range();
        for selection in self.all_carets() {
            if selection.head < on_screen.start || selection.head > on_screen.end {
                continue;
            }
            if let Some(place) = frame.place_of(selection.head) {
                window.paint_quad(fill(caret(place), skin.accent).corner_radii(px(1.0)));
            }
        }
    }

    fn paint_gutter(
        &self,
        frame: &Frame,
        skin: &Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = cx.settings();
        let edge = frame.bounds.left() + frame.gutter;
        let buffer = self.buffer.clone();
        let current = {
            let text = buffer.read(cx).document.text();
            text.line_of(self.selections().primary().head)
        };
        let show_numbers = self.show_line_numbers(cx);
        let shows_folds = self.hovered_line.is_some() && self.kind == Kind::Page;
        let mut previous = None;
        for row in frame.rows.iter().filter(|row| !row.row.filler) {
            let line = row.row.line;
            // A gap in the numbers says that a filter left lines out.
            if self.is_filtered()
                && previous.is_some_and(|previous| previous + 1 < line)
                && row.row.is_first
            {
                let gap = Bounds::new(
                    point(frame.bounds.left() + px(20.0), row.y),
                    size(frame.gutter - px(20.0) - px(NUMBER_GAP), px(1.0)),
                );
                window.paint_quad(fill(gap, skin.ink_faint.opacity(0.35)));
            }
            previous = Some(line);

            if row.row.is_first && show_numbers {
                let number = match settings.line_numbers {
                    LineNumbers::Relative if line != current => line.abs_diff(current),
                    _ => line + 1,
                };
                self.paint_number(frame, row, number, line == current, skin, window, cx);
            }
            if row.row.is_first && buffer.read(cx).document.is_bookmarked(line) {
                paint_bookmark(
                    point(
                        frame.bounds.left() + px(9.0),
                        row.y + ((frame.line_height - px(14.0)) / 2.0).round(),
                    ),
                    skin.accent,
                    window,
                );
            }
            if row.row.is_first && (shows_folds || row.row.folded > 0) {
                let is_foldable = row.row.folded > 0
                    || buffer.update(cx, |buffer, _| {
                        let (highlighter, text) = buffer.document.syntax();
                        highlighter.is_foldable(text, line)
                    });
                if is_foldable {
                    let icon = if row.row.folded > 0 {
                        Icon::ChevronRight
                    } else {
                        Icon::ChevronDown
                    };
                    let center = point(edge + px(9.5), row.y + frame.line_height / 2.0);
                    let color = if self.hovered_line == Some(line) {
                        skin.ink
                    } else {
                        skin.ink_faint
                    };
                    icon.paint(
                        Bounds::centered_at(center, size(px(12.0), px(12.0))),
                        color,
                        window,
                        cx,
                    );
                }
            }
        }

        if settings.page_margin {
            let line = |x: Pixels| {
                Bounds::from_corners(
                    point(x, frame.bounds.top()),
                    point(x + px(1.0), frame.bounds.bottom()),
                )
            };
            if skin.margin_style != Margin::None {
                window.paint_quad(fill(line(edge - px(1.0)), skin.margin));
            }
            if skin.margin_style == Margin::Double {
                window.paint_quad(fill(line(edge + px(3.0)), skin.margin));
            }
        }
        // Over the margin, so that the bars are not cut in half by it.
        let document = &buffer.read(cx).document;
        for row in frame.rows.iter().filter(|row| !row.row.filler) {
            let Some(status) = document.line_status(row.row.line) else {
                continue;
            };
            let (color, width) = change_bar(status, skin);
            let bar = Bounds::new(
                point(edge - px(width), row.y),
                size(px(width), frame.line_height),
            );
            window.paint_quad(fill(bar, color));
        }
    }

    #[expect(clippy::too_many_arguments, reason = "private, called once")]
    fn paint_number(
        &self,
        frame: &Frame,
        row: &FrameRow,
        number: usize,
        is_current: bool,
        skin: &Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(measure) = &self.measure else {
            return;
        };
        let mut font = measure.font.clone();
        if is_current {
            font.weight = FontWeight::BOLD;
        }
        let label = number.to_string();
        let run = TextRun {
            len: label.len(),
            font,
            color: if is_current { skin.ink } else { skin.ink_faint },
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let size = measure.size * number_scale();
        let line = window
            .text_system()
            .shape_line(label.into(), size, &[run], None);
        let x = frame.bounds.left() + frame.gutter - px(NUMBER_GAP) - line.width();
        let _ = line.paint(
            point(x, row.y),
            frame.line_height,
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }

    // ----- scrollbars --------------------------------------------------------------------

    /// The bar at the right, unless the map does its job.
    pub(super) fn vertical_bar(frame: &Frame) -> Option<TextBar> {
        if frame.map_bounds.is_some() {
            return None;
        }
        let bounds = frame.bounds;
        let track = f32::from(frame.text_bounds.size.height) - 2.0 * scroll::INSET;
        let thumb = Thumb::new(track, frame.rows_high(), frame.last_position, frame.top)?;
        let start = bounds.top() + px(scroll::INSET);
        let across = bounds.right() - px(scroll::INSET + scroll::THICK);
        Some(TextBar {
            thumb,
            start,
            place: Bounds::new(
                point(across, start + px(thumb.start)),
                size(px(scroll::THICK), px(thumb.length)),
            ),
        })
    }

    /// The bar at the bottom.
    pub(super) fn horizontal_bar(frame: &Frame) -> Option<TextBar> {
        let (bounds, text) = (frame.bounds, frame.text_bounds);
        // Both of them over the text should not meet in the corner.
        let is_shared = frame.map_bounds.is_none() && text.right() == bounds.right();
        let others = if is_shared {
            scroll::TRACK
        } else {
            scroll::INSET
        };
        let width = f32::from(text.size.width);
        let track = width - scroll::INSET - others;
        let thumb = Thumb::new(track, width.into(), frame.widest_scroll, frame.scrolled)?;
        let start = text.left() + px(scroll::INSET);
        let down = bounds.bottom() - px(scroll::INSET + scroll::THICK);
        Some(TextBar {
            thumb,
            start,
            place: Bounds::new(
                point(start + px(thumb.start), down),
                size(px(thumb.length), px(scroll::THICK)),
            ),
        })
    }

    fn paint_scrollbars(&self, frame: &Frame, skin: &Skin, window: &mut Window, cx: &App) {
        let bars = [Self::vertical_bar(frame), Self::horizontal_bar(frame)];
        // Lines set off the room that they have for themselves.
        let [beside, below] = frame.rooms_for_bars();
        if let Some(room) = beside.filter(|_| bars[0].is_some()) {
            let edge = Bounds::new(room.origin, size(px(1.0), room.size.height));
            window.paint_quad(fill(edge, skin.line));
        }
        if let Some(room) = below {
            let edge = Bounds::new(room.origin, size(room.size.width, px(1.0)));
            window.paint_quad(fill(edge, skin.line));
        }
        for (bar, strength) in bars.into_iter().zip(self.strength_of_bars(cx)) {
            let Some(bar) = bar.filter(|_| strength > 0.0) else {
                continue;
            };
            let color = scroll::color(strength, scroll::is_at(bar.place, window), skin);
            let quad = fill(bar.place, color).corner_radii(px(scroll::THICK / 2.0));
            window.paint_quad(quad);
        }
    }
}

/// A scroll bar of the text.
pub(super) struct TextBar {
    pub thumb: Thumb,
    /// Where its track starts, from the top or from the left.
    pub start: Pixels,
    pub place: Bounds<Pixels>,
}

pub(super) fn number_scale() -> f32 {
    12.5 / 13.5
}

/// The parts of sorted ranges that touch what is on screen.
fn overlapping<'a>(
    ranges: &'a [Range<usize>],
    on_screen: &Range<usize>,
) -> impl Iterator<Item = &'a Range<usize>> + use<'a> {
    let first = ranges.partition_point(|range| range.end <= on_screen.start);
    let end = on_screen.end;
    ranges[first..]
        .iter()
        .take_while(move |range| range.start < end)
}

/// The selections that reach into a range. Carets do not count.
fn selected_in<'a>(
    selections: &'a Selections,
    range: &Range<usize>,
) -> impl Iterator<Item = &'a Selection> + use<'a> {
    let list = selections.as_slice();
    let first = list.partition_point(|selection| selection.end() < range.start);
    let end = range.end;
    list[first..]
        .iter()
        .take_while(move |selection| selection.start() <= end)
        .filter(|selection| !selection.is_empty())
}

fn paint_parts(frame: &Frame, row: &FrameRow, parts: &[Part], window: &mut Window, cx: &mut App) {
    for part in parts {
        let origin = point(frame.origin_x + part.x, row.y);
        let _ = part
            .line
            .paint(origin, frame.line_height, TextAlign::Left, None, window, cx);
    }
}

/// The rectangles that a range covers, row by row. Line endings that are part
/// of it show as some extra width.
fn areas(frame: &Frame, range: &Range<usize>, ending: Pixels) -> Vec<Bounds<Pixels>> {
    let mut areas = Vec::new();
    for row in frame.rows.iter().filter(|row| !row.row.filler) {
        let own = &row.row.range;
        if range.end < own.start || range.start > own.end {
            continue;
        }
        let goes_on = range.end > own.end;
        if range.start == own.end && !(goes_on && row.row.is_last) && range.start != own.start {
            continue;
        }
        if range.end == own.start && range.start < own.start {
            continue;
        }
        let left = if range.start <= own.start && !row.row.is_first {
            row.start
        } else {
            row.x_of(range.start.max(own.start))
        };
        let mut right = row.x_of(range.end.min(own.end));
        if goes_on && row.row.is_last {
            right += ending;
        }
        if right > left {
            areas.push(Bounds::from_corners(
                point(frame.origin_x + left, row.y),
                point(frame.origin_x + right, row.y + frame.line_height),
            ));
        }
    }
    areas
}

/// Paints behind a range, a little lower than the line so that ranges above
/// each other stay apart.
fn paint_range(
    frame: &Frame,
    range: &Range<usize>,
    window: &mut Window,
    quad: impl Fn(Bounds<Pixels>) -> gpui::PaintQuad,
) {
    for area in areas(frame, range, px(0.0)) {
        let bounds = Bounds::from_corners(
            point(area.left(), area.top() + px(1.0)),
            point(area.right(), area.bottom() - px(1.0)),
        );
        window.paint_quad(quad(bounds).corner_radii(px(3.0)));
    }
}

/// A row of dots under something.
fn paint_dots(left: Pixels, right: Pixels, y: Pixels, color: Hsla, window: &mut Window) {
    let count = ((right - left) / px(4.0)).floor().max(1.0);
    let step = (right - left) / count;
    for index in 0..count as usize {
        let center = point(left + step * (index as f32 + 0.5), y);
        let dot = Bounds::centered_at(center, size(px(2.0), px(2.0)));
        window.paint_quad(fill(dot, color).corner_radii(px(1.0)));
    }
}

/// Points at a place between two letters from above.
fn paint_wedge(top: Point<Pixels>, color: Hsla, window: &mut Window) {
    let mut path = gpui::PathBuilder::fill();
    path.move_to(top - point(px(3.0), px(0.0)));
    path.line_to(top + point(px(3.0), px(0.0)));
    path.line_to(top + point(px(0.0), px(5.0)));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// A line under a space, with its ends turned up.
fn paint_tray(left: Pixels, right: Pixels, y: Pixels, color: Hsla, window: &mut Window) {
    let (left, right) = (left.round(), right.round().max(left.round() + px(3.0)));
    let (top, y) = ((y - px(4.0)).round(), y.round());
    let edges = [(left, left + px(1.0)), (right - px(1.0), right)];
    let ends = edges.map(|(from, to)| Bounds::from_corners(point(from, top), point(to, y)));
    let line = Bounds::from_corners(point(left, y), point(right, y + px(1.0)));
    for bounds in ends.into_iter().chain([line]) {
        window.paint_quad(fill(bounds, color));
    }
}

fn paint_arrow(left: Pixels, right: Pixels, y: Pixels, color: Hsla, window: &mut Window) {
    let mut path = gpui::PathBuilder::stroke(px(1.0));
    path.move_to(point(left, y));
    path.line_to(point(right, y));
    path.move_to(point(right - px(3.0), y - px(2.5)));
    path.line_to(point(right, y));
    path.line_to(point(right - px(3.0), y + px(2.5)));
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// A ribbon, 10 points wide and 14 high.
/// The bar beside a line that was changed. Whoever cannot tell the colours apart
/// can go by how wide it is.
pub(super) fn change_bar(status: LineStatus, skin: &Skin) -> (Hsla, f32) {
    match status {
        LineStatus::Unsaved => (skin.unsaved, 4.0),
        LineStatus::Saved => (skin.saved, 2.0),
    }
}

fn paint_bookmark(origin: Point<Pixels>, color: Hsla, window: &mut Window) {
    let at = |x: f32, y: f32| origin + point(px(x), px(y));
    let mut path = gpui::PathBuilder::fill();
    path.move_to(at(0.0, 1.5));
    path.curve_to(at(1.5, 0.0), at(0.0, 0.0));
    path.line_to(at(8.5, 0.0));
    path.curve_to(at(10.0, 1.5), at(10.0, 0.0));
    path.line_to(at(10.0, 14.0));
    path.line_to(at(5.0, 10.0));
    path.line_to(at(0.0, 14.0));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// The looks of a stretch of text, from its tokens and what is marked with a
/// pen.
fn runs(
    range: &Range<usize>,
    line_start: usize,
    tokens: &[Token],
    marks: &[Mark],
    font: &gpui::Font,
    (looks, on_pen): (&[Look], Hsla),
) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = Vec::new();
    let mut push = |length: usize, style: TextStyle, is_marked: bool| {
        if length == 0 {
            return;
        }
        let look = looks[style as usize];
        let color = if is_marked { on_pen } else { look.color };
        let mut font = font.clone();
        if look.bold {
            font.weight = FontWeight::BOLD;
        }
        if look.italic {
            font.style = FontStyle::Italic;
        }
        let run = TextRun {
            len: length,
            font,
            color,
            background_color: None,
            underline: look.underline.then(|| UnderlineStyle {
                thickness: px(1.0),
                color: Some(color.opacity(0.6)),
                wavy: false,
            }),
            strikethrough: (style == TextStyle::Strike).then(|| StrikethroughStyle {
                thickness: px(1.0),
                color: Some(color),
            }),
        };
        match runs.last_mut() {
            Some(last)
                if last.color == run.color
                    && last.font == run.font
                    && last.underline == run.underline
                    && last.strikethrough == run.strikethrough =>
            {
                last.len += length;
            }
            _ => runs.push(run),
        }
    };
    let mut at = range.start;
    let mut token = tokens.partition_point(|token| line_start + token.end as usize <= at);
    while at < range.end {
        let (style, token_end) = match tokens.get(token) {
            Some(token) if line_start + token.start as usize <= at => {
                (token.style, line_start + token.end as usize)
            }
            Some(token) => (TextStyle::Text, line_start + token.start as usize),
            None => (TextStyle::Text, range.end),
        };
        let mark = marks.iter().find(|mark| mark.range.end > at);
        let (is_marked, mark_end) = match mark {
            Some(mark) if mark.range.start <= at => (true, mark.range.end),
            Some(mark) => (false, mark.range.start),
            None => (false, range.end),
        };
        let end = token_end.min(mark_end).min(range.end).max(at + 1);
        push(end - at, style, is_marked);
        at = end;
        while tokens
            .get(token)
            .is_some_and(|token| line_start + token.end as usize <= at)
        {
            token += 1;
        }
    }
    runs
}
