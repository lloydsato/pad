//! What screen readers and other helpers get to know about a text: what it says
//! around the part on the screen, and where the caret is. They can also put it
//! somewhere else. Nothing of this is worked out unless one of them listens.

use std::{cell::RefCell, ops::Range, rc::Rc};

use accesskit::{ActionData, Node, NodeId, Rect, Role, TextDirection, TextPosition, TextSelection};
use gpui::{A11ySubtreeBuilder, App, Bounds, Context, Pixels, SharedString, Window, point};
use openpad_core::{
    Bias, Row, Selection, Selections, Text,
    command::Command,
    editor::Scroll,
    spoken::{self, Piece},
};

use super::{
    EditorView,
    element::{Frame, FrameRow},
};

/// A text with more rows than this is told in blocks: the ones on the screen,
/// one before them and one after them. What is told only changes now and then
/// that way, and not with every step while scrolling.
const WHOLE: usize = 2000;
const BLOCK: usize = 250;
/// Of a row that is longer, in bytes, only the part on the screen is told, and
/// this much around it.
const LONG: usize = 1000;

/// The entry that is chosen in the list below a field, while the keyboard stays
/// in the field.
#[derive(Clone, Debug, PartialEq)]
pub struct Chosen {
    pub name: SharedString,
    /// Counted from zero.
    pub place: usize,
    pub count: usize,
    pub bounds: Option<Bounds<Pixels>>,
}

/// What was told the last time.
#[derive(Default)]
pub struct Told {
    pieces: Vec<Piece>,
    /// The row that each piece belongs to, and the how manyth it is there.
    rows: Vec<(usize, usize)>,
    /// The pieces on their way to whoever listens, and how they are called
    /// there.
    nodes: Vec<Node>,
    names: Vec<NodeId>,
    selection: Option<[(usize, usize); 2]>,
    /// The entry that is chosen in a list, and how many there are.
    chosen: Option<(Node, usize)>,
    /// Whether that was all of the text.
    is_whole: bool,
    is_locked: bool,
}

impl Told {
    /// Hands everything over as part of the text's own node.
    pub fn tell(&mut self, tree: &mut A11ySubtreeBuilder) {
        self.names = (self.rows.iter())
            .map(|place| tree.synthetic_node_id(place))
            .collect();
        for (index, mut node) in std::mem::take(&mut self.nodes).into_iter().enumerate() {
            let (row, part) = self.rows[index];
            if part > 0 {
                node.set_previous_on_line(self.names[index - 1]);
            }
            if self.rows.get(index + 1).is_some_and(|next| next.0 == row) {
                node.set_next_on_line(self.names[index + 1]);
            }
            tree.push_child(self.names[index], node);
        }
        let chosen = self.chosen.take().map(|(node, count)| {
            // Another entry has to be another node, or nobody hears that the
            // keyboard is somewhere else now.
            let name = tree.synthetic_node_id(("chosen", node.position_in_set(), node.label()));
            tree.push_child(name, node);
            (name, count)
        });
        let text = tree.parent_node();
        if let Some((name, count)) = chosen {
            // Whoever listens goes to it, and the keyboard stays where it is.
            text.set_active_descendant(name);
            text.set_size_of_set(count);
        }
        if let Some(places) = self.selection {
            let [anchor, focus] = places.map(|(piece, letter)| TextPosition {
                node: self.names[piece],
                character_index: letter,
            });
            text.set_text_selection(TextSelection { anchor, focus });
        }
        if self.is_locked {
            text.set_read_only();
        }
    }

    fn offset_of(&self, place: &TextPosition) -> Option<usize> {
        let index = self.names.iter().position(|name| *name == place.node)?;
        Some(self.pieces.get(index)?.offset_of(place.character_index))
    }
}

/// The rows to tell about, when some of them are on the screen.
fn rows_around(seen: Range<usize>, count: usize) -> Range<usize> {
    if count <= WHOLE {
        return 0..count;
    }
    let first = (seen.start / BLOCK).saturating_sub(1) * BLOCK;
    first..((seen.end / BLOCK + 2) * BLOCK).min(count)
}

/// The part of a row to tell about, when some of it is on the screen.
fn part_around(text: &Text, row: &Range<usize>, seen: Option<Range<usize>>) -> Range<usize> {
    if row.len() <= 2 * LONG {
        return row.clone();
    }
    let seen = seen.unwrap_or(row.start..row.start);
    let start = seen.start.saturating_sub(LONG).max(row.start);
    let end = (seen.end + LONG).min(row.end);
    text.clip(start, Bias::Left)..text.clip(end, Bias::Right)
}

impl EditorView {
    /// Gets ready to tell about what is about to be drawn.
    pub(super) fn prepare_telling(&mut self, frame: &Frame, window: &Window, cx: &App) {
        let buffer = self.buffer.read(cx);
        let document = &buffer.document;
        let text = document.text();
        let words = &document.language().word_chars;
        let display = self.editor.display();
        let on_screen = || frame.rows.iter().map(|row| row.row.index);
        let seen = on_screen().next().unwrap_or(0)..on_screen().next_back().unwrap_or(0) + 1;
        let rows: Vec<Row> = match display.is_empty() {
            true => Vec::new(),
            false => display.rows(text, rows_around(seen, frame.row_count)),
        };

        let scale = window.scale_factor();
        let to_scale = |x: Pixels| f64::from(f32::from(x) * scale);
        let rect = |bounds: Bounds<Pixels>| Rect {
            x0: to_scale(bounds.left()),
            y0: to_scale(bounds.top()),
            x1: to_scale(bounds.right()),
            y1: to_scale(bounds.bottom()),
        };
        let mut told = Told {
            is_locked: document.read_only,
            chosen: self.chosen.as_ref().map(|chosen| {
                let mut node = Node::new(Role::ListBoxOption);
                node.set_label(chosen.name.to_string());
                node.set_position_in_set(chosen.place);
                node.set_selected(true);
                if let Some(bounds) = chosen.bounds {
                    node.set_bounds(rect(bounds));
                }
                (node, chosen.count)
            }),
            ..Told::default()
        };
        for row in rows.iter().filter(|row| !row.filler) {
            let shown = frame.rows.iter().find(|shown| shown.row.index == row.index);
            let range = part_around(text, &row.range, shown.map(|row| row.seen()));
            let mut pieces = Vec::new();
            let mut add = |range| pieces.extend(spoken::pieces(text, range, words));
            let ending = match row.is_last {
                true => text.line_range_with_ending(row.line).end,
                false => row.range.end,
            };
            if range.end == row.range.end {
                add(range.start..ending);
            } else {
                add(range);
                add(row.range.end..ending);
            }
            for (part, piece) in pieces.into_iter().enumerate() {
                let mut node = Node::new(Role::TextRun);
                node.set_value(piece.value.clone());
                node.set_character_lengths(piece.letters.clone());
                node.set_word_starts(piece.words.clone());
                node.set_text_direction(TextDirection::LeftToRight);
                let left = frame.origin_x;
                let y = frame.y_of(row.index as f64);
                let (from, to) = match shown {
                    Some(shown) => {
                        let places = self.places(&piece, shown);
                        let at = shown.x_of(piece.range.start);
                        let from = places.iter().map(|place| place.0).fold(at, Pixels::min);
                        let to = places.iter().map(|place| place.0 + place.1);
                        let to = to.fold(at, Pixels::max);
                        let to_scale = |x: Pixels| f32::from(x) * scale;
                        let (at, width): (Vec<f32>, Vec<f32>) = places
                            .iter()
                            .map(|(x, width)| (to_scale(*x - from), to_scale(*width)))
                            .unzip();
                        node.set_character_positions(at);
                        node.set_character_widths(width);
                        (left + from, left + to)
                    }
                    None => (left, frame.text_bounds.right()),
                };
                node.set_bounds(rect(Bounds::from_corners(
                    point(from, y),
                    point(to, y + frame.line_height),
                )));
                told.pieces.push(piece);
                told.rows.push((row.index, part));
                told.nodes.push(node);
            }
        }

        let bytes: usize = told.pieces.iter().map(|piece| piece.range.len()).sum();
        told.is_whole = bytes == text.len();
        let Selection { anchor, head, .. } = self.selections().primary();
        let is_there = match (told.pieces.first(), told.pieces.last()) {
            _ if anchor == head => spoken::covers(&told.pieces, head),
            (Some(first), Some(last)) => {
                anchor.min(head) < last.range.end && anchor.max(head) > first.range.start
            }
            _ => false,
        };
        told.selection =
            is_there.then(|| [anchor, head].map(|offset| spoken::place(&told.pieces, offset)));
        *self.told.borrow_mut() = told;
    }

    /// How far each letter of a piece is from [`Frame::origin_x`], and how wide
    /// it is.
    fn places(&self, piece: &Piece, row: &FrameRow) -> Vec<(Pixels, Pixels)> {
        let mut offset = piece.range.start;
        let mut x = row.x_of(offset);
        let mut places: Vec<_> = piece
            .letters
            .iter()
            .map(|length| {
                offset += usize::from(*length);
                let next = row.x_of(offset);
                let place = (x.min(next), (next - x).abs());
                x = next;
                place
            })
            .collect();
        if let Some(ending) = places.last_mut().filter(|_| piece.ends_line()) {
            ending.1 = self.line_ending();
        }
        places
    }

    /// Puts the selection where a helper wants it.
    pub(super) fn select_told(
        &mut self,
        data: Option<&ActionData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ActionData::SetTextSelection(selection)) = data else {
            return;
        };
        let told = self.told.borrow();
        let places = [&selection.anchor, &selection.focus].map(|place| told.offset_of(place));
        drop(told);
        if let [Some(anchor), Some(head)] = places {
            let text = self.text(cx);
            let [anchor, head] = [anchor, head].map(|offset| text.clip(offset, Bias::Left));
            self.select(Selections::single(Selection::new(anchor, head)), window, cx);
            // It reads on past the edge of the screen.
            self.follow = Scroll::Caret;
        }
    }

    /// Replaces everything with what a helper has to say.
    pub(super) fn write_told(
        &mut self,
        data: Option<&ActionData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ActionData::Value(value)) = data else {
            return;
        };
        // Who did not see all of it must not replace all of it.
        if self.told.borrow().is_whole {
            let value = match self.is_field() {
                true => value.replace("\r\n", " ").replace(['\n', '\r'], " "),
                false => value.to_string(),
            };
            self.run(&Command::SelectAll, window, cx);
            self.run(&Command::Insert(value), window, cx);
        }
    }
}

/// What is told, for handing it over after the text was laid out.
pub type Shared = Rc<RefCell<Told>>;

/// Sends what a helper asks for to a view.
pub(super) fn answer(
    view: &gpui::Entity<EditorView>,
    answer: fn(&mut EditorView, Option<&ActionData>, &mut Window, &mut Context<EditorView>),
) -> impl FnMut(Option<&ActionData>, &mut Window, &mut App) + 'static {
    let view = view.downgrade();
    move |data, window, cx| {
        view.update(cx, |view, cx| answer(view, data, window, cx))
            .ok();
    }
}

#[cfg(test)]
impl EditorView {
    /// What a helper knows of the text, and where that starts.
    pub fn told(&self) -> (usize, String) {
        let told = self.told.borrow();
        let text = told.pieces.iter().map(|piece| &*piece.value);
        let start = told.pieces.first().map_or(0, |piece| piece.range.start);
        (start, text.collect())
    }

    /// Selects as a helper does, which has names for everything it was told.
    pub fn select_as_helper(
        &mut self,
        places: [usize; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let [anchor, focus] = {
            let told = self.told.borrow();
            places.map(|offset| {
                let (piece, letter) = spoken::place(&told.pieces, offset);
                TextPosition {
                    node: told.names[piece],
                    character_index: letter,
                }
            })
        };
        let wish = ActionData::SetTextSelection(TextSelection { anchor, focus });
        self.select_told(Some(&wish), window, cx);
    }

    pub fn write_as_helper(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.write_told(Some(&ActionData::Value(text.into())), window, cx);
    }
}
