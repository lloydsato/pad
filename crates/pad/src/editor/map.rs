//! The whole document at a glance, beside the text.

use std::rc::Rc;

use gpui::{Bounds, Context, Hsla, Pixels, Point, SharedString, Window, fill, point, px, size};
use pad_core::document::LineStatus;

use super::{EditorView, ViewEvent, element::Frame};
use crate::skin::Skin;

pub const WIDTH: f32 = 92.0;
/// How wide a text has to be to have one.
pub const FROM: f32 = 560.0;
/// Height of a row.
const ROW: f32 = 3.0;
const LEFT: f32 = 8.0;
/// Width of a character.
const CHARACTER: f32 = 1.1;
/// Characters after this many do not fit.
const LONGEST: usize = 64;
/// There is no room to tell more places of one kind apart.
const MOST_MARKS: usize = 2000;

/// The strokes that words are drawn as.
type Strokes = Rc<[(Bounds<Pixels>, Hsla)]>;

#[derive(Default)]
pub struct Map {
    drawn: Option<(Key, Strokes)>,
}

/// What a drawing of the map depends on.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    revision: u64,
    frontier: usize,
    rows: std::ops::Range<usize>,
    row_count: usize,
    skin: SharedString,
    language: String,
}

/// Which rows the map shows and where.
struct Placement {
    /// The row at the top, and how far it is scrolled past.
    top: f64,
    /// Height of a row in the strip that shows the whole document.
    overview: f32,
}

fn place(bounds: Bounds<Pixels>, frame: &Frame) -> Placement {
    let height = f32::from(bounds.size.height) - 8.0;
    let fitting = f64::from(height / ROW);
    let surplus = (frame.row_count as f64 - fitting).max(0.0);
    let share = if frame.last_position > 0.0 {
        frame.top / frame.last_position
    } else {
        0.0
    };
    Placement {
        top: surplus * share,
        overview: ROW.min(height / frame.row_count as f32),
    }
}

impl EditorView {
    pub(super) fn paint_map(
        &mut self,
        bounds: Bounds<Pixels>,
        frame: &Frame,
        skin: &Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edge = Bounds::new(bounds.origin, size(px(1.0), bounds.size.height));
        window.paint_quad(fill(edge, skin.line));
        let shown = place(bounds, frame);
        let origin = bounds.origin + point(px(0.0), px(4.0));
        let y_of = |row: f64| origin.y + px((row - shown.top) as f32 * ROW);

        // What can be seen in the text right now.
        let rows_high = f32::from(frame.bounds.size.height) / f32::from(frame.line_height);
        let view = Bounds::new(
            point(bounds.left() + px(1.0), y_of(frame.top)),
            size(bounds.size.width - px(1.0), px(rows_high * ROW)),
        )
        .intersect(&bounds);
        let is_held = matches!(self.drag, Some(super::mouse::Drag::Map));
        let strength = if is_held {
            0.18
        } else if bounds.contains(&window.mouse_position()) {
            0.13
        } else {
            0.09
        };
        window.paint_quad(fill(view, skin.accent.opacity(strength)));

        let first = shown.top as usize;
        let fitting = (f32::from(bounds.size.height) / ROW).ceil() as usize + 1;
        let rows = first..(first + fitting).min(frame.row_count);
        let drawing = self.draw_map(rows, frame.row_count, skin, cx);
        let offset = point(origin.x, y_of(first as f64));
        let thickness = if window.scale_factor() >= 2.0 {
            1.5
        } else {
            2.0
        };
        for (bar, color) in drawing.iter() {
            let bar = Bounds::new(bar.origin + offset, size(bar.size.width, px(thickness)));
            window.paint_quad(fill(bar, *color));
        }

        // Changes, bookmarks, matches and the selected text, for the whole
        // document.
        let same_text = self.same_text_lines(cx);
        let buffer = self.buffer.read(cx);
        let document = &buffer.document;
        let text = document.text();
        let display = self.editor.display();
        let mut mark = |row: usize, rows: usize, left: f32, width: f32, color: Hsla| {
            let height = (rows as f32 * shown.overview).max(2.0);
            let bar = Bounds::new(
                point(
                    bounds.right() - px(left),
                    origin.y + px(row as f32 * shown.overview),
                ),
                size(px(width), px(height)),
            );
            window.paint_quad(fill(bar, color));
        };
        for hunk in document.session_changes().hunks() {
            let lines = hunk.current.clone();
            let color = match document.line_status(lines.start) {
                Some(LineStatus::Unsaved) => skin.unsaved,
                _ => skin.saved,
            };
            if !lines.is_empty() {
                mark(
                    display.row_of_line(lines.start),
                    lines.len(),
                    3.0,
                    3.0,
                    color,
                );
            }
        }
        let step = (same_text.len() / MOST_MARKS).max(1);
        for lines in same_text.iter().step_by(step) {
            let row = display.row_of_line(lines.start);
            mark(row, lines.len(), 9.0, 5.0, skin.accent.opacity(0.55));
        }
        let step = (self.matches.len() / MOST_MARKS).max(1);
        for found in self.matches.iter().step_by(step) {
            let row = display.row_of_line(text.line_of(found.start.min(text.len())));
            mark(row, 1, 9.0, 5.0, skin.unsaved);
        }
        for line in document.bookmarks() {
            mark(display.row_of_line(line), 1, 9.0, 9.0, skin.accent);
        }
    }

    /// The bars that stand for words, from the top of the first row.
    fn draw_map(
        &mut self,
        rows: std::ops::Range<usize>,
        row_count: usize,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> Rc<[(Bounds<Pixels>, Hsla)]> {
        let buffer = self.buffer.clone();
        let key = {
            let document = &buffer.read(cx).document;
            Key {
                revision: document.revision(),
                frontier: document.highlighter().frontier().min(1 << 20),
                rows: rows.clone(),
                row_count,
                skin: skin.name.clone(),
                language: document.language().id.clone(),
            }
        };
        if let Some((known, drawing)) = &self.map.drawn
            && *known == key
        {
            return drawing.clone();
        }
        let mut bars = Vec::new();
        buffer.update(cx, |buffer, _| {
            let (highlighter, text) = buffer.document.syntax();
            let display = self.editor.display();
            let tab_size = display.tab_size();
            for row in display.rows(text, rows.clone()) {
                if row.filler {
                    continue;
                }
                let top = px((row.index - rows.start) as f32 * ROW);
                let start = text.line_start(row.line);
                let tokens = highlighter.tokens(text, row.line);
                let shown = text.clip(
                    (row.range.start + 4 * LONGEST).min(row.range.end),
                    pad_core::Bias::Left,
                );
                let content = text.slice(row.range.start..shown);
                let mut token = 0;
                let mut column = 0;
                // A bar that is still growing: where it started and its colour.
                let mut bar: Option<(usize, Hsla)> = None;
                let mut finish = |bar: &mut Option<(usize, Hsla)>, column: usize| {
                    if let Some((from, color)) = bar.take() {
                        let bounds = Bounds::new(
                            point(px(LEFT + from as f32 * CHARACTER), top),
                            size(px((column - from) as f32 * CHARACTER), px(0.0)),
                        );
                        bars.push((bounds, color));
                    }
                };
                for (at, c) in content.char_indices() {
                    if column >= LONGEST {
                        break;
                    }
                    if c.is_whitespace() {
                        finish(&mut bar, column);
                        column += if c == '\t' {
                            tab_size - column % tab_size
                        } else {
                            1
                        };
                        continue;
                    }
                    let offset = (row.range.start - start + at) as u32;
                    while tokens.get(token).is_some_and(|token| token.end <= offset) {
                        token += 1;
                    }
                    let style = tokens
                        .get(token)
                        .filter(|token| token.start <= offset)
                        .map_or(pad_core::syntax::Style::Text, |token| token.style);
                    let color = skin.look(style).color.opacity(0.55);
                    if bar.is_some_and(|(_, other)| other != color) {
                        finish(&mut bar, column);
                    }
                    if bar.is_none() {
                        bar = Some((column, color));
                    }
                    column += 1;
                }
                finish(&mut bar, column);
            }
        });
        let drawing: Rc<[(Bounds<Pixels>, Hsla)]> = bars.into();
        self.map.drawn = Some((key, drawing.clone()));
        drawing
    }

    /// A press on the map goes to that place, unless it is on the part that is
    /// in view, which can then be dragged.
    pub(super) fn press_map(
        &mut self,
        position: Point<Pixels>,
        frame: &Frame,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = frame.map_bounds else {
            return;
        };
        let shown = place(bounds, frame);
        let row =
            shown.top + f64::from(f32::from(position.y - bounds.top()) - 4.0) / f64::from(ROW);
        let rows_high = f64::from(f32::from(bounds.size.height) / f32::from(frame.line_height));
        let in_view = (frame.top..frame.top + rows_high).contains(&row);
        self.map_grab = if in_view {
            row - frame.top
        } else {
            rows_high / 2.0
        };
        if !in_view {
            self.position.row = (row - rows_high / 2.0).clamp(0.0, frame.last_position);
            cx.emit(ViewEvent::Scrolled);
        }
        cx.notify();
    }

    pub(super) fn drag_map(
        &mut self,
        position: Point<Pixels>,
        frame: &Frame,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = frame.map_bounds else {
            return;
        };
        // The map itself scrolls with the text, so find the position at which
        // the part in view is under the mouse.
        let height = f64::from(f32::from(bounds.size.height) - 8.0);
        let y = f64::from(f32::from(position.y - bounds.top()) - 4.0);
        let row_height = f64::from(ROW);
        let surplus = (frame.row_count as f64 - height / row_height).max(0.0);
        let last = frame.last_position.max(1.0);
        let rows_per_position = 1.0 - surplus / last;
        let wanted = y / row_height - self.map_grab;
        let row = if rows_per_position > 0.001 {
            wanted / rows_per_position
        } else {
            wanted / (height / row_height) * last
        };
        self.position.row = row.clamp(0.0, frame.last_position);
        cx.emit(ViewEvent::Scrolled);
        cx.notify();
    }
}
