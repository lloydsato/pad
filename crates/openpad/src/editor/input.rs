//! Text from the keyboard, input methods, dictation and the emoji picker.

use std::ops::Range;

use gpui::{
    Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, point, size,
};
use openpad_core::{Bias, Selection, Selections, command::Command};

use super::EditorView;
use crate::macros::{self, Step};

impl EditorView {
    /// Leaves text that an input method was composing as it is.
    pub(super) fn stop_composing(&mut self, cx: &mut Context<Self>) {
        if let Some((text, depth)) = self.composed.take()
            && !text.is_empty()
            && !self.is_field()
        {
            let entry = (self.buffer.entity_id(), depth);
            macros::note_step(Step::Edit(Command::Insert(text)), Some(entry), cx);
        }
        if self.composing.take().is_some() {
            self.buffer.update(cx, |buffer, _| {
                buffer.document.history_mut().end_group();
            });
            cx.notify();
        }
    }

    fn to_utf16(&self, range: Range<usize>, cx: &gpui::App) -> Range<usize> {
        let text = self.buffer.read(cx).document.text();
        text.to_utf16(range.start)..text.to_utf16(range.end)
    }

    fn range_of_utf16(&self, range: &Range<usize>, cx: &gpui::App) -> Range<usize> {
        let text = self.buffer.read(cx).document.text();
        let start = text.from_utf16(range.start);
        start..text.from_utf16(range.end).max(start)
    }

    /// Selects what new text should go in place of: a given range, or what is
    /// being composed.
    fn select_target(
        &mut self,
        range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match (range, &self.composing) {
            (Some(range), _) => {
                let range = self.range_of_utf16(&range, cx);
                let primary = match &self.composing {
                    Some(composing) => composing.get(self.selections().primary_index()).cloned(),
                    None => Some(self.selections().primary().range()),
                };
                // Input methods only know about one caret. When they mean the
                // text at that one, they mean it at all of them.
                if primary.as_ref() == Some(&range) {
                    self.composing.clone()
                } else {
                    Some(vec![range])
                }
            }
            (None, Some(composing)) => Some(composing.clone()),
            (None, None) => None,
        };
        let Some(target) = target else {
            return;
        };
        let primary = self.selections().primary_index().min(target.len() - 1);
        let list = target
            .iter()
            .map(|range| Selection::new(range.start, range.end));
        let selections = Selections::new(list, primary);
        if selections == *self.selections() {
            return;
        }
        self.buffer.clone().update(cx, |buffer, _| {
            self.editor.select(&mut buffer.document, selections);
        });
        let _ = window;
    }
}

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_of_utf16(&range, cx);
        adjusted.replace(self.to_utf16(range.clone(), cx));
        let text = self.buffer.read(cx).document.text();
        Some(text.slice(range).into_owned())
    }

    fn selected_text_range(
        &mut self,
        ignore_disabled_input: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if !ignore_disabled_input && self.buffer.read(cx).document.read_only {
            return None;
        }
        let selection = self.selections().primary();
        Some(UTF16Selection {
            range: self.to_utf16(selection.range(), cx),
            reversed: selection.is_reversed(),
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.range_of_utf16(&range, cx);
        let selection = Selection::new(range.start, range.end);
        self.select(Selections::single(selection), window, cx);
        self.follow = openpad_core::editor::Scroll::Jump;
    }

    fn text_length_utf16(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        Some(self.buffer.read(cx).document.text().len_utf16())
    }

    fn accepts_text_input(&self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        !self.buffer.read(cx).document.read_only
    }

    fn marked_text_range(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<Range<usize>> {
        let composing = self.composing.as_ref()?;
        let range = composing.get(self.selections().primary_index())?;
        Some(self.to_utf16(range.clone(), cx))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.stop_composing(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_composing = self.composing.is_some();
        self.select_target(range.clone(), window, cx);
        // Runs while the composition is still one step to undo; running the
        // command then ends it.
        let text = if self.is_field() {
            text.replace(['\n', '\r'], " ")
        } else {
            text.to_owned()
        };
        let command = if was_composing || range.is_some() {
            Command::Insert(text)
        } else {
            Command::Type(text)
        };
        self.run_composing(&command, window, cx);
        if let (Some(composed), Command::Insert(text)) = (&mut self.composed, command) {
            composed.0 = text;
        }
        self.stop_composing(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.buffer.read(cx).document.read_only {
            return;
        }
        if self.composing.is_none() {
            self.composed = Some((String::new(), self.depth(cx)));
            self.buffer.update(cx, |buffer, _| {
                let history = buffer.document.history_mut();
                history.seal();
                history.begin_group();
            });
        }
        self.select_target(range, window, cx);
        self.composing.get_or_insert_default();
        self.run_composing(&Command::Insert(new_text.to_owned()), window, cx);

        if let Some(composed) = &mut self.composed {
            composed.0 = new_text.to_owned();
        }
        let length = new_text.len();
        let composing: Vec<Range<usize>> = self
            .selections()
            .iter()
            .map(|selection| selection.head.saturating_sub(length)..selection.head)
            .collect();
        if length == 0 {
            self.stop_composing(cx);
            return;
        }
        if let Some(selected) = selected {
            let offset_of = |utf16: usize| {
                let mut units = 0;
                new_text
                    .char_indices()
                    .find(|(_, c)| {
                        let found = units >= utf16;
                        units += c.len_utf16();
                        found
                    })
                    .map_or(length, |(at, _)| at)
            };
            let (from, to) = (offset_of(selected.start), offset_of(selected.end));
            let primary = self.selections().primary_index();
            let list = composing
                .iter()
                .map(|range| Selection::new(range.start + from, range.start + to));
            let selections = Selections::new(list, primary);
            self.buffer.clone().update(cx, |buffer, _| {
                self.editor.select(&mut buffer.document, selections);
            });
        }
        self.composing = Some(composing);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_of_utf16(&range, cx);
        let frame = self.frame.as_ref()?;
        let start = frame.place_of(range.start)?;
        let end = frame
            .place_of(range.end)
            .filter(|end| end.top() == start.top() && end.left() > start.left());
        let width = end.map_or(start.size.width, |end| end.left() - start.left());
        Some(Bounds::new(start.origin, size(width, frame.line_height)))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let offset = self.offset_at(point(position.x, position.y), cx);
        let text = self.buffer.read(cx).document.text();
        Some(text.to_utf16(text.clip(offset, Bias::Left)))
    }
}
