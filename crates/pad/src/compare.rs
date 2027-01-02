//! Two texts next to each other, with what differs between them.

use std::{ops::Range, time::Duration};

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight,
    IntoElement, Pixels, Render, Role, ScrollEvent, SharedString, Subscription, Task, Window, div,
    prelude::*, px, relative,
};
use pad_core::{
    Text,
    command::Command,
    diff::{self, Hunk, Ignore},
    editor::count,
};

use crate::{
    assets::Icon,
    buffer::Buffer,
    editor::{Differences, EditorView, Kind, Run, Tint, ViewEvent},
    skin::{ActiveSkin, Skin},
    ui::{self, Named, Spoken, Watched},
    workspace::file_search::field_toggle,
};

/// Between the two sides, for what connects them.
pub const LANE: f32 = 58.0;
/// The same with arrows in one direction only.
const SINGLE_LANE: f32 = 36.0;
const HEADER: f32 = 38.0;
/// Hunks with more lines than this are not looked at word by word.
const WORDS_LIMIT: usize = 400;

pub struct CompareView {
    sides: [Entity<EditorView>; 2],
    active: usize,
    hunks: Vec<Hunk>,
    chosen: Option<usize>,
    ignore: Ignore,
    is_ready: bool,
    comparing: Option<Task<()>>,
    /// How much room there is, told by whoever shows this.
    pub width: f32,
    /// Knows whether the keyboard is at the buttons above the texts.
    pub tools: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// What was found in the background.
struct Found {
    hunks: Vec<Hunk>,
    words: [Vec<Range<usize>>; 2],
}

impl CompareView {
    pub fn new(
        left: Entity<Buffer>,
        right: Entity<Buffer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sides = [left, right]
            .map(|buffer| cx.new(|cx| EditorView::new(buffer, Kind::Side, window, cx)));
        let mut subscriptions = Vec::new();
        for (index, side) in sides.iter().enumerate() {
            subscriptions.push(cx.subscribe_in(side, window, move |this, _, event, _, cx| {
                match event {
                    ViewEvent::Scrolled => this.scroll_other(index, cx),
                    ViewEvent::Focused => {
                        this.active = index;
                        cx.notify();
                    }
                    _ => {}
                }
            }));
            let buffer = side.read(cx).buffer.clone();
            subscriptions.push(cx.subscribe(&buffer, |this, _, event, cx| {
                if matches!(event, crate::buffer::BufferEvent::Edited) {
                    this.compare(Duration::from_millis(60), false, cx);
                }
                cx.notify();
            }));
        }
        let mut view = Self {
            sides,
            active: 1,
            hunks: Vec::new(),
            chosen: None,
            ignore: Ignore::default(),
            is_ready: false,
            comparing: None,
            width: 0.0,
            tools: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        view.compare(Duration::ZERO, true, cx);
        view
    }

    pub fn name(&self, cx: &App) -> SharedString {
        let [left, right] = self.sides.each_ref().map(|side| {
            let side = side.read(cx);
            side.buffer.read(cx).name()
        });
        format!("{left} ↔ {right}").into()
    }

    /// The same in words.
    pub fn spoken_name(&self, cx: &App) -> String {
        let [left, right] = self.sides.each_ref().map(|side| side.read(cx).name(cx));
        format!("{left} compared with {right}")
    }

    /// Goes to the other side.
    pub fn turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active = 1 - self.active;
        window.focus(&self.active_side().focus_handle(cx), cx);
        cx.notify();
    }

    /// Makes the other side like this one where the caret is, or else at the
    /// difference that was gone to last.
    pub fn take_side(&mut self, from: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let line = {
            let side = self.sides[self.active].read(cx);
            let text = side.text(cx);
            text.line_of(side.selections().primary().head.min(text.len()))
        };
        let here = self.hunks.iter().position(|hunk| {
            let lines = match self.active {
                0 => &hunk.base,
                _ => &hunk.current,
            };
            // Where lines are missing there are none to be in.
            lines.contains(&line) || (lines.is_empty() && lines.start == line)
        });
        let Some(index) = here.or(self.chosen) else {
            return false;
        };
        if !self.can_edit(1 - from, cx) {
            return false;
        }
        self.carry_over(index, 1 - from, window, cx);
        true
    }

    pub fn sides(&self) -> &[Entity<EditorView>; 2] {
        &self.sides
    }

    pub fn active_side(&self) -> Entity<EditorView> {
        self.sides[self.active].clone()
    }

    /// Keeps whatever listens to the two sides for as long as this is open.
    pub fn keep(&mut self, subscriptions: impl IntoIterator<Item = Subscription>) {
        self._subscriptions.extend(subscriptions);
    }

    fn texts(&self, cx: &App) -> [(Text, u64); 2] {
        self.sides.each_ref().map(|side| {
            let side = side.read(cx);
            let document = &side.buffer.read(cx).document;
            (document.text().clone(), document.revision())
        })
    }

    /// Looks for differences in the background.
    fn compare(&mut self, delay: Duration, show_first: bool, cx: &mut Context<Self>) {
        let ignore = self.ignore;
        self.comparing = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let Ok([(left, left_revision), (right, right_revision)]) =
                this.read_with(cx, |this, cx| this.texts(cx))
            else {
                return;
            };
            let work = cx.background_spawn(async move { find(&left, &right, ignore) });
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                let now = this.texts(cx).map(|(_, revision)| revision);
                if now == [left_revision, right_revision] {
                    this.show(found, show_first, cx);
                }
            });
        }));
    }

    fn show(&mut self, found: Found, show_first: bool, cx: &mut Context<Self>) {
        self.is_ready = true;
        self.hunks = found.hunks;
        self.chosen = self
            .chosen
            .filter(|chosen| *chosen < self.hunks.len())
            .or((show_first && !self.hunks.is_empty()).then_some(0));
        let [left, right] = &self.sides;
        let (mut above_left, mut above_right) = (Vec::new(), Vec::new());
        for hunk in &self.hunks {
            let (old, new) = (hunk.base.len(), hunk.current.len());
            if old < new {
                above_left.push((hunk.base.end, (new - old) as u32));
            } else if new < old {
                above_right.push((hunk.current.end, (old - new) as u32));
            }
        }
        for (side, fillers) in [(left, above_left), (right, above_right)] {
            side.update(cx, |side, cx| {
                let text = side.text(cx);
                side.editor.display_mut().set_fillers(&text, fillers);
            });
        }
        self.words(found.words, cx);
        if show_first {
            self.reveal(cx);
        }
        cx.notify();
    }

    /// Tells both sides what to colour.
    fn words(&self, words: [Vec<Range<usize>>; 2], cx: &mut Context<Self>) {
        let lines = [
            self.hunks.iter().map(|hunk| hunk.base.clone()).collect(),
            self.hunks.iter().map(|hunk| hunk.current.clone()).collect(),
        ];
        let tints = [Tint::Removed, Tint::Added];
        let all = self.sides.iter().zip(lines).zip(words).zip(tints);
        for (((side, lines), words), tint) in all {
            side.update(cx, |side, cx| {
                side.set_differences(Some(Differences { tint, lines, words }), cx);
            });
        }
    }

    /// The rows a difference takes up, which are the same on both sides.
    fn rows_of(&self, index: usize, cx: &App) -> Range<usize> {
        let hunk = &self.hunks[index];
        let (side, lines) = if hunk.base.len() > hunk.current.len() {
            (&self.sides[0], &hunk.base)
        } else {
            (&self.sides[1], &hunk.current)
        };
        let side = side.read(cx);
        let first = side.editor.display().row_of_line(lines.start);
        first..first + lines.len()
    }

    fn scroll_other(&mut self, from: usize, cx: &mut Context<Self>) {
        let position = self.sides[from].read(cx).position();
        self.sides[1 - from].update(cx, |other, cx| other.set_position(position, cx));
        cx.notify();
    }

    fn step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.hunks.is_empty() {
            return;
        }
        let count = self.hunks.len();
        self.chosen = Some(match (self.chosen, back) {
            (None, _) => 0,
            (Some(at), false) => (at + 1) % count,
            (Some(at), true) => (at + count - 1) % count,
        });
        self.reveal(cx);
        // The caret comes along, for what is typed next.
        if let Some(hunk) = self.chosen.map(|chosen| self.hunks[chosen].clone()) {
            let lines = if self.active == 0 {
                hunk.base
            } else {
                hunk.current
            };
            let side = self.active_side();
            side.update(cx, |side, cx| {
                let text = side.text(cx);
                let at = text.line_start(lines.start.min(text.last_line()));
                let caret = pad_core::Selections::single(pad_core::Selection::caret(at));
                side.select(caret, window, cx);
            });
        }
        cx.notify();
    }

    /// Scrolls to the chosen difference, if it is out of sight.
    fn reveal(&mut self, cx: &mut Context<Self>) {
        let Some(chosen) = self.chosen else {
            return;
        };
        let rows = self.rows_of(chosen, cx);
        let side = &self.sides[0];
        let position = {
            let side = side.read(cx);
            let shown = side.frame().map_or(30.0, |frame| {
                f64::from(f32::from(frame.bounds.size.height) / f32::from(frame.line_height))
            });
            let mut position = side.position();
            let is_seen = rows.start as f64 >= position.row + 1.0
                && (rows.end as f64) < position.row + shown - 1.0;
            if !is_seen {
                position.row = (rows.start as f64 - (shown * 0.3).floor()).max(0.0);
            }
            position
        };
        for side in &self.sides {
            side.update(cx, |side, cx| side.set_position(position, cx));
        }
    }

    /// Makes one side the same as the other, as far as one difference goes.
    fn carry_over(&mut self, index: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hunk) = self.hunks.get(index).cloned() else {
            return;
        };
        let [(left, _), (right, _)] = self.texts(cx);
        let (from, lines, onto, place) = if to == 1 {
            (left, hunk.base, right, hunk.current)
        } else {
            (right, hunk.current, left, hunk.base)
        };
        if lines.end > from.line_count() || place.end > onto.line_count() {
            return;
        }
        let edit = diff::carry_over(&from, lines, &onto, place);
        self.sides[to].update(cx, |side, cx| side.edit(vec![edit], window, cx));
        // The next one moves up to where this one was.
        self.chosen = Some(index);
        self.compare(Duration::ZERO, false, cx);
    }

    fn set_ignore(&mut self, change: impl FnOnce(&mut Ignore), cx: &mut Context<Self>) {
        change(&mut self.ignore);
        self.chosen = None;
        self.compare(Duration::ZERO, true, cx);
        cx.notify();
    }

    fn can_edit(&self, side: usize, cx: &App) -> bool {
        let side = self.sides[side].read(cx);
        !side.buffer.read(cx).document.read_only
    }

    fn lane_width(&self, cx: &App) -> f32 {
        match [0, 1].iter().all(|side| self.can_edit(*side, cx)) {
            true => LANE,
            false => SINGLE_LANE,
        }
    }

    // ----- drawing --------------------------------------------------------------------------

    fn header(&self, skin: &Skin, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        const MARGIN: f32 = 18.0;
        const BUTTON: f32 = 26.0;
        let lane = self.lane_width(cx);
        let side = (self.width - lane) / 2.0;
        let is_narrow = side < 110.0;
        // Right above the text that it is the name of.
        let title = |index: usize| {
            let side = self.sides[index].read(cx);
            let buffer = side.buffer.read(cx);
            let is_dirty = buffer.needs_saving() && !buffer.is_note();
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .readable_from(40.0, &buffer.name())
                        .child(buffer.name()),
                )
                .when(is_dirty, |this| this.child(ui::dot(skin.accent, 7.0)))
                .when(buffer.document.read_only && !is_narrow, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .text_color(skin.ink_faint)
                            .child(Icon::Lock.sized(12.0)),
                    )
                })
        };
        let found = match self.hunks.len() {
            _ if !self.is_ready => String::new(),
            0 => "No differences".to_owned(),
            number => match self.chosen {
                Some(chosen) => format!("{} of {number}", chosen + 1),
                None => count(number, "difference", "differences"),
            },
        };
        let tools_width = 4.0 * BUTTON + 4.0 * 2.0 + 6.0 + 8.0 + 12.0;
        let tools_width = tools_width + ui::text_width(&found, 13.0, window);
        let can_step = !self.hunks.is_empty();
        let step = |id: &'static str, icon: Icon, label: &'static str, back: bool| {
            ui::icon_button(id, icon, label, BUTTON, false, cx)
                .in_use(can_step)
                .on_press(cx.listener(move |this, _, window, cx| this.step(back, window, cx)))
        };
        let status = div()
            .id("compare-status")
            .known_as(found.clone().into())
            .announces(found.clone())
            .min_w_0()
            .truncate()
            .text_color(skin.ink_soft)
            .child(found);
        let buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.0))
            .child(step(
                "previous-difference",
                Icon::ArrowUp,
                "Previous Difference",
                true,
            ))
            .child(step(
                "next-difference",
                Icon::ArrowDown,
                "Next Difference",
                false,
            ))
            .child(
                field_toggle(
                    "ignore-blanks",
                    Icon::Space,
                    "Ignore Blanks",
                    self.ignore.blanks,
                    cx,
                )
                .ml(px(6.0))
                .on_press(cx.listener(|this, _, _, cx| {
                    this.set_ignore(|ignore| ignore.blanks = !ignore.blanks, cx);
                })),
            )
            .child(
                field_toggle(
                    "ignore-case",
                    Icon::CaseSensitive,
                    "Ignore Capitals",
                    self.ignore.case,
                    cx,
                )
                .on_press(cx.listener(|this, _, _, cx| {
                    this.set_ignore(|ignore| ignore.case = !ignore.case, cx);
                })),
            );
        let tools = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .pr(px(12.0))
            .child(status)
            .child(buttons);
        // Where there is no room beside the name, the tools go above it.
        let is_stacked = side < MARGIN + 110.0 + tools_width;
        let half = |index: usize| {
            let (height, right) = match (is_stacked, index) {
                (true, _) if is_narrow => (28.0, 2.0),
                (true, _) => (28.0, 8.0),
                (false, 0) => (HEADER, 8.0),
                (false, _) => (HEADER, tools_width),
            };
            // The padding is not on what is stretched: it would make that side
            // wider than the text below it.
            let left = if is_narrow { 9.0 } else { MARGIN };
            div()
                .flex_1()
                .min_w_0()
                .child(title(index).h(px(height)).pl(px(left)).pr(px(right)))
        };
        let (above, beside) = match is_stacked {
            true => (
                Some(tools.w_full().h(px(36.0)).pl(px(MARGIN)).pt(px(4.0))),
                None,
            ),
            false => (None, Some(tools.absolute().right_0().top_0().h(px(HEADER)))),
        };
        ui::watches(div(), &self.tools)
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .border_b_1()
            .border_color(skin.line)
            .text_size(px(13.0))
            .children(above)
            .child(
                div()
                    .relative()
                    .flex()
                    .w_full()
                    .child(half(0))
                    .child(div().flex_none().w(px(lane)))
                    .child(half(1))
                    .children(beside),
            )
    }

    /// What is between the texts. It is made once both of them have their place,
    /// so that it is never behind them.
    fn lane(&self, skin: &Skin, cx: &mut Context<Self>) -> impl IntoElement {
        let contents = ui::once_placed(cx, |this, lane, cx| this.lane_contents(lane, cx));
        let width = self.lane_width(cx);
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(0.5))
            .ml(px(-width / 2.0))
            .w(px(width))
            .overflow_hidden()
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                // Both sides go together.
                this.sides[1].update(cx, |side, cx| {
                    let line = side.frame().map_or(px(20.0), |frame| frame.line_height);
                    let down = event.delta.pixel_delta(line).y;
                    side.scroll_by(0.0, -f32::from(down), cx);
                });
                cx.stop_propagation();
            }))
            .border_l_1()
            .border_r_1()
            .border_color(skin.line)
            .child(contents.size_full())
    }

    /// Where the texts differ, with buttons that carry a difference over.
    fn lane_contents(&self, lane: Bounds<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let skin = cx.skin();
        let all = div().relative().size_full();
        let Some(frame) = self.sides[1].read(cx).frame().cloned() else {
            return all.into_any_element();
        };
        let mut differences: Vec<AnyElement> = Vec::new();
        for index in 0..self.hunks.len() {
            let rows = self.rows_of(index, cx);
            let top = frame.y_of(rows.start as f64) - lane.top();
            let height = frame.line_height * (rows.len().max(1) as f32);
            if top + height < px(0.0) {
                continue;
            }
            if top > lane.size.height {
                break;
            }
            let arrows = [
                (0, 1, Icon::ArrowRight, "Use the Left Side"),
                (1, 0, Icon::ArrowLeft, "Use the Right Side"),
            ];
            let arrows = arrows
                .into_iter()
                .filter(|(_, to, ..)| self.can_edit(*to, cx));
            let line = self.hunks[index].current.start + 1;
            let arrows = arrows.map(|(from, to, icon, label)| {
                let id = ("carry-over", index * 2 + from);
                // Tab does not lead here from the text beside it. There are
                // commands that do the same.
                ui::small_button(id, icon.sized(14.0), skin.line, &skin)
                    .named(label)
                    .aria_label(format!("{label}, line {line}"))
                    .h(frame.line_height)
                    .tooltip(ui::tooltip(label, None))
                    .on_press(cx.listener(move |this, _, window, cx| {
                        this.carry_over(index, to, window, cx);
                    }))
            });
            let arrows: Vec<_> = arrows.collect();
            let is_chosen = self.chosen == Some(index);
            differences.push(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(top)
                    .h(height)
                    .bg(skin.hover)
                    .when(is_chosen, |this| {
                        let bar = div().absolute().left_0().top_0().bottom_0();
                        this.child(bar.w(px(3.0)).bg(skin.accent))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(frame.line_height)
                            .children(arrows),
                    )
                    .into_any_element(),
            );
        }
        all.children(differences).into_any_element()
    }
}

/// Compares two texts line by line, and the lines that changed word by word.
fn find(left: &Text, right: &Text, ignore: Ignore) -> Found {
    let hunks = diff::hunks_ignoring(left, right, ignore);
    let (mut old_words, mut new_words) = (Vec::new(), Vec::new());
    for hunk in &hunks {
        if hunk.base.len().max(hunk.current.len()) > WORDS_LIMIT {
            continue;
        }
        for (old, new) in hunk.base.clone().zip(hunk.current.clone()) {
            let (old_line, new_line) = (left.line(old), right.line(new));
            if old_line.len().max(new_line.len()) > 4_000 {
                continue;
            }
            let (removed, added) = diff::line_differences(&old_line, &new_line);
            // Where hardly anything is the same, marking all of it says
            // nothing.
            let changed = |ranges: &[Range<usize>], line: &str| {
                let changed: usize = ranges.iter().map(ExactSizeIterator::len).sum();
                changed * 10 > line.trim().len() * 7
            };
            if changed(&removed, &old_line) && changed(&added, &new_line) {
                continue;
            }
            let shifted = |ranges: Vec<Range<usize>>, start: usize| {
                ranges
                    .into_iter()
                    .map(move |range| start + range.start..start + range.end)
            };
            old_words.extend(shifted(removed, left.line_start(old)));
            new_words.extend(shifted(added, right.line_start(new)));
        }
    }
    Found {
        hunks,
        words: [old_words, new_words],
    }
}

impl Focusable for CompareView {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.active_side().focus_handle(cx)
    }
}

impl Render for CompareView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        let side = |index: usize| {
            div()
                .id(("side", index))
                .role(Role::Group)
                .aria_label(["Left side", "Right side"][index])
                .flex_1()
                .min_w_0()
                .h_full()
                .child(self.sides[index].clone())
        };
        div()
            .id("compare")
            .role(Role::Group)
            .named("Comparison")
            .flex()
            .flex_col()
            .size_full()
            // Going from change to change goes from difference to difference
            // here.
            .capture_action(cx.listener(|this, Run(command): &Run, window, cx| {
                use pad_core::command::Motion;
                let back = match command {
                    Command::Move(Motion::NextChange) => false,
                    Command::Move(Motion::PreviousChange) => true,
                    _ => return,
                };
                this.step(back, window, cx);
                cx.stop_propagation();
            }))
            .child(self.header(&skin, window, cx))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(side(0))
                    .child(div().flex_none().w(px(self.lane_width(cx))))
                    .child(side(1))
                    .child(self.lane(&skin, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_words_are_marked_where_they_are() {
        let left = Text::from("same\nlet one = 1;\nend\n");
        let right = Text::from("same\nlet two = 1;\nend\nmore\n");
        let found = find(&left, &right, Ignore::default());
        assert_eq!(found.hunks.len(), 2);
        let shown = |text: &Text, ranges: &[Range<usize>]| -> Vec<String> {
            ranges
                .iter()
                .map(|range| text.slice(range.clone()).into_owned())
                .collect()
        };
        assert_eq!(shown(&left, &found.words[0]), ["one"]);
        assert_eq!(shown(&right, &found.words[1]), ["two"]);
        // Lines that have nothing in common are not marked word by word.
        let found = find(
            &Text::from("alpha beta"),
            &Text::from("something else entirely"),
            Ignore::default(),
        );
        assert_eq!(found.hunks.len(), 1);
        assert!(found.words.iter().all(Vec::is_empty));
    }
}
