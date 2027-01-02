//! The whole document at a glance, beside the text.

use std::rc::Rc;

use gpui::{Bounds, Context, Hsla, Pixels, Point, Window, fill, point, px, size};
use openpad_core::{document::LineStatus, marks::Mark};

use super::{
    EditorView, ViewEvent,
    element::{Frame, change_bar},
};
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

/// What a stroke is drawn in, and where it starts and how long it is.
type Stroke = (Hsla, Point<Pixels>, Pixels);

/// Words, and behind them what is highlighted.
#[derive(Default)]
struct Drawing {
    words: Vec<Stroke>,
    highlights: Vec<Stroke>,
}

#[derive(Default)]
pub struct Map {
    drawn: Option<(Key, Rc<Drawing>)>,
}

/// What a drawing of the map depends on.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    /// Numbers of the text, its rows, and what colors it. The colors are known
    /// up to a line.
    revision: u64,
    display: u64,
    highlighter: u64,
    frontier: usize,
    skin: u64,
    rows: std::ops::Range<usize>,
    marks: Vec<Mark>,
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
        if self.editor.display().is_empty() {
            return;
        }
        let shown = place(bounds, frame);
        let origin = bounds.origin + point(px(0.0), px(4.0));
        let y_of = |row: f64| origin.y + px((row - shown.top) as f32 * ROW);

        // What can be seen in the text right now.
        let rows_high = frame.rows_high() as f32;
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
        let drawing = self.draw_map(rows, skin, cx);
        let offset = point(origin.x, y_of(first as f64));
        let scale = window.scale_factor();
        let thickness = if scale >= 2.0 { 1.5 } else { 2.0 };
        // Highlights fill a row, with the words in the middle of it as far as
        // that goes in whole pixels.
        let above = ((ROW - thickness) / 2.0 * scale).floor() / scale;
        for (strokes, above, thickness) in [
            (&drawing.highlights, above, ROW),
            (&drawing.words, 0.0, thickness),
        ] {
            for (color, start, length) in strokes {
                let start = *start + offset - point(px(0.0), px(above));
                let stroke = Bounds::new(start, size(*length, px(thickness)));
                window.paint_quad(fill(stroke, *color));
            }
        }

        // Changes, highlights, bookmarks, matches and the selected text, for the
        // whole document.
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
            let status = document.line_status(lines.start);
            let (color, width) = change_bar(status.unwrap_or(LineStatus::Saved), skin);
            if !lines.is_empty() {
                let row = display.row_of_line(lines.start);
                mark(row, lines.len(), width, width, color);
            }
        }
        let step = (same_text.len() / MOST_MARKS).max(1);
        for lines in same_text.iter().step_by(step) {
            let row = display.row_of_line(lines.start);
            mark(row, lines.len(), 9.0, 5.0, skin.accent.opacity(0.55));
        }
        let marks = document.marks();
        for highlight in marks.iter().step_by((marks.len() / MOST_MARKS).max(1)) {
            // As the ground for text they are too faint for something so small.
            let pen = skin.pens[usize::from(highlight.pen)].blend(skin.ink.opacity(0.35));
            let row = display.row_of_line(text.line_of(highlight.range.start));
            mark(row, 1, 9.0, 5.0, pen);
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

    /// The colors and places of all words, as they were last drawn.
    #[cfg(test)]
    pub fn drawn_in_the_map(&self) -> Vec<(Hsla, Point<Pixels>, Pixels)> {
        let drawn = self.map.drawn.as_ref();
        drawn.map_or(Vec::new(), |(_, drawing)| drawing.words.clone())
    }

    /// What stands for words and highlights, from the top of the first row.
    fn draw_map(
        &mut self,
        rows: std::ops::Range<usize>,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> Rc<Drawing> {
        let buffer = self.buffer.clone();
        let key = {
            let document = &buffer.read(cx).document;
            let (text, display) = (document.text(), self.editor.display());
            let marks = if document.marks().is_empty() || rows.is_empty() {
                Vec::new()
            } else {
                let start = display.row(text, rows.start).range.start;
                let end = display.row(text, rows.end - 1).range.end;
                let marks = document.marks().in_range(start..end);
                marks.take(5 * MOST_MARKS).cloned().collect()
            };
            Key {
                revision: document.revision(),
                display: display.version(),
                highlighter: document.highlighter().number(),
                frontier: document.highlighter().frontier().min(1 << 20),
                skin: skin.number,
                rows: rows.clone(),
                marks,
            }
        };
        if let Some((known, drawing)) = &self.map.drawn
            && *known == key
        {
            return drawing.clone();
        }
        let mut drawing = Drawing::default();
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
                    openpad_core::Bias::Left,
                );
                let content = text.slice(row.range.start..shown);
                let mut token = 0;
                let mut column = 0;
                let first = (key.marks).partition_point(|mark| mark.range.end <= row.range.start);
                let mut marks = &key.marks[first..];
                // A stroke that is still growing: where it started and its
                // colour.
                type Growing = Option<(usize, Hsla)>;
                let (mut word, mut highlight): (Growing, Growing) = (None, None);
                let finish = |strokes: &mut Vec<Stroke>, stroke: &mut Growing, column: usize| {
                    if let Some((from, color)) = stroke.take() {
                        let start = point(px(LEFT + from as f32 * CHARACTER), top);
                        strokes.push((color, start, px((column - from) as f32 * CHARACTER)));
                    }
                };
                for (at, c) in content.char_indices() {
                    if column >= LONGEST {
                        break;
                    }
                    let here = row.range.start + at;
                    while marks.first().is_some_and(|mark| mark.range.end <= here) {
                        marks = &marks[1..];
                    }
                    let mark = marks.first().filter(|mark| mark.range.start <= here);
                    let pen = mark.map(|mark| skin.pens[usize::from(mark.pen)]);
                    if highlight.map(|(_, color)| color) != pen {
                        finish(&mut drawing.highlights, &mut highlight, column);
                        highlight = pen.map(|color| (column, color));
                    }
                    if c.is_whitespace() {
                        finish(&mut drawing.words, &mut word, column);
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
                        .map_or(openpad_core::syntax::Style::Text, |token| token.style);
                    let color = skin.look(style).color.opacity(0.55);
                    if word.is_some_and(|(_, other)| other != color) {
                        finish(&mut drawing.words, &mut word, column);
                    }
                    if word.is_none() {
                        word = Some((column, color));
                    }
                    column += 1;
                }
                finish(&mut drawing.words, &mut word, column);
                finish(&mut drawing.highlights, &mut highlight, column);
            }
        });
        let drawing = Rc::new(drawing);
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
        let rows_high = frame.rows_high();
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
