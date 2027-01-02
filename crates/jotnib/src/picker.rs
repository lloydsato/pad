//! A long list to choose from, with a field that narrows it down. Opens below
//! the button it belongs to.

use std::{ops::Range, rc::Rc};

use gpui::{
    Anchor, App, AppContext, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, HighlightStyle, IntoElement, KeyDownEvent, Pixels, Point, Render, Role,
    ScrollStrategy, SharedString, StyledText, Subscription, UniformListScrollHandle, Window, div,
    point, prelude::*, px, uniform_list,
};
use jotnib_core::{command::Command, fuzzy};

use crate::{
    assets::Icon,
    editor::{Chosen, EditorView, Run, ViewEvent},
    menu::Closed,
    scroll,
    skin::ActiveSkin,
    ui::{self, Named, Shortened, Spoken, Watched},
};

const ROW: f32 = 28.0;
/// The space around the list.
const PAD: f32 = 5.0;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub title: SharedString,
    pub detail: SharedString,
    /// The font to show the title in.
    pub font: Option<SharedString>,
}

impl Choice {
    fn spoken(&self) -> SharedString {
        match self.detail.is_empty() {
            true => self.title.clone(),
            false => format!("{}, {}", self.title, self.detail).into(),
        }
    }

    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }
}

type Act = Rc<dyn Fn(usize, &mut Window, &mut App)>;

pub struct Picker {
    label: &'static str,
    field: Entity<EditorView>,
    choices: Rc<[Choice]>,
    /// What is left of them after typing, best first, and which letters match.
    shown: Vec<(usize, Vec<Range<usize>>)>,
    current: Option<usize>,
    chosen: usize,
    scroll: UniformListScrollHandle,
    position: Point<Pixels>,
    width: Pixels,
    act: Act,
    previous: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Closed> for Picker {}

impl Focusable for Picker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

/// Where a list opens, and what for.
pub struct Opening {
    pub label: &'static str,
    /// Its top right corner.
    pub position: Point<Pixels>,
    pub width: Pixels,
    pub choices: Vec<Choice>,
    pub current: Option<usize>,
}

impl Opening {
    /// Below a button, as wide as that or wider.
    pub fn below(
        button: Bounds<Pixels>,
        width: f32,
        label: &'static str,
        choices: Vec<Choice>,
        current: Option<usize>,
    ) -> Self {
        Self {
            label,
            position: button.bottom_right() + point(px(0.0), px(4.0)),
            width: button.size.width.max(px(width)),
            choices,
            current,
        }
    }
}

impl Picker {
    /// Opens it and puts the keyboard into it. `act` gets the index of what was
    /// chosen.
    pub fn open(
        opening: Opening,
        act: impl Fn(usize, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let previous = window.focused(cx);
        let field = EditorView::field(opening.label, "Type to narrow down", false, window, cx);
        let picker = cx.new(|cx: &mut Context<Self>| {
            let subscriptions = vec![
                cx.subscribe_in(&field, window, |this: &mut Self, _, event, _, cx| {
                    if matches!(event, ViewEvent::Edited) {
                        this.narrow(cx);
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    cx.notify();
                }),
                cx.on_blur(&field.focus_handle(cx), window, |_, window, cx| {
                    if window.is_window_active() {
                        cx.emit(Closed);
                    }
                }),
            ];
            let mut picker = Self {
                label: opening.label,
                field: field.clone(),
                choices: opening.choices.into(),
                shown: Vec::new(),
                current: opening.current,
                chosen: 0,
                scroll: UniformListScrollHandle::new(),
                position: opening.position,
                width: opening.width,
                act: Rc::new(act),
                previous,
                _subscriptions: subscriptions,
            };
            picker.narrow(cx);
            if let Some(current) = picker.current {
                picker.chosen = current;
                picker
                    .scroll
                    .scroll_to_item(current, ScrollStrategy::Center);
            }
            picker
        });
        let focus = field.focus_handle(cx);
        window.focus(&focus, cx);
        picker
    }

    fn narrow(&mut self, cx: &mut Context<Self>) {
        let query = self.field.read(cx).text(cx).to_string();
        self.chosen = 0;
        self.shown = if query.trim().is_empty() {
            (0..self.choices.len())
                .map(|index| (index, Vec::new()))
                .collect()
        } else {
            let all = self.choices.iter().enumerate();
            fuzzy::rank(&query, all, |(_, choice)| choice.title.as_ref(), 500)
                .into_iter()
                .map(|((index, _), found)| (index, found.ranges))
                .collect()
        };
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.shown.len();
        if count == 0 {
            return;
        }
        let next = self.chosen as isize + by;
        self.chosen = if by.abs() == 1 {
            next.rem_euclid(count as isize) as usize
        } else {
            next.clamp(0, count as isize - 1) as usize
        };
        self.scroll
            .scroll_to_item(self.chosen, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.previous.take() {
            window.focus(&previous, cx);
        }
        cx.emit(Closed);
    }

    fn choose(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((index, _)) = self.shown.get(row) else {
            return;
        };
        let (index, act) = (*index, self.act.clone());
        self.close(window, cx);
        window.defer(cx, move |window, cx| act(index, window, cx));
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "down" => self.step(1, cx),
            "up" => self.step(-1, cx),
            "pagedown" => self.step(8, cx),
            "pageup" => self.step(-8, cx),
            "enter" => self.choose(self.chosen, window, cx),
            "tab" => self.close(window, cx),
            _ => return cx.propagate(),
        }
        cx.stop_propagation();
    }

    fn row(&self, row: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let skin = cx.skin();
        let (index, ranges) = &self.shown[row];
        let choice = &self.choices[*index];
        let is_chosen = row == self.chosen;
        let is_current = Some(*index) == self.current;
        let strong = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        let title = StyledText::new(choice.title.clone())
            .with_highlights(ranges.iter().map(|range| (range.clone(), strong)));
        div()
            .id(row)
            .role(Role::ListBoxOption)
            .aria_position_in_set(row)
            .named(choice.spoken())
            .aria_selected(is_chosen)
            .flex()
            .items_center()
            .gap(px(8.0))
            .size_full()
            .px(px(8.0))
            .rounded(px(6.0))
            .when(is_chosen, |this| {
                this.bg(skin.accent).text_color(skin.on_accent)
            })
            .child(
                div()
                    .flex_none()
                    .w(px(14.0))
                    .when(is_current, |this| this.child(Icon::Check.sized(14.0))),
            )
            .child(
                // The title comes first when there is not enough room for both.
                div()
                    .flex_none()
                    .max_w(px(f32::from(self.width) - 4.0 * PAD - 42.0))
                    .shortened()
                    .readable(&choice.title)
                    .when_some(choice.font.clone(), |this, font| this.font_family(font))
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .shortened()
                    .text_right()
                    .text_color(if is_chosen {
                        skin.on_accent
                    } else {
                        skin.ink_soft
                    })
                    .child(choice.detail.clone()),
            )
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.chosen != row {
                    this.chosen = row;
                    cx.notify();
                }
            }))
            .on_press(cx.listener(move |this, _, window, cx| this.choose(row, window, cx)))
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        let total = self.shown.len();
        let list = uniform_list(
            "choices",
            total,
            cx.processor(|this: &mut Self, range: Range<usize>, _, cx| {
                let boxed = |row| div().w_full().h(px(ROW)).px(px(PAD)).child(row);
                range.map(|row| boxed(this.row(row, cx))).collect()
            }),
        )
        .track_scroll(&self.scroll)
        .h(px(total.min(10) as f32 * ROW));
        let chosen = self.shown.get(self.chosen).map(|(index, _)| Chosen {
            name: self.choices[*index].spoken(),
            place: self.chosen,
            count: total,
            bounds: ui::row_bounds(&self.scroll, self.chosen, ROW),
        });
        self.field.update(cx, |field, _| field.chosen = chosen);
        let has_many = self.choices.len() > 10;
        let icon = Icon::Search.sized(15.0).text_color(skin.ink_soft);
        let panel = div()
            .id("picker")
            .role(Role::Dialog)
            .aria_label(self.label)
            .fact(|node| node.set_modal())
            .key_context(ui::IN_POPUP)
            .occlude()
            .flex()
            .flex_col()
            .w(self.width)
            .rounded(px(10.0))
            .bg(skin.sheet)
            .text_color(skin.ink)
            .text_size(px(13.0))
            .shadow(ui::floating_low(&skin))
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|this, Run(command): &Run, window, cx| {
                if *command == Command::Cancel {
                    this.close(window, cx);
                } else {
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .p(px(PAD + 3.0))
                    // A short list needs no field, but typing still works.
                    .when(!has_many, |this| {
                        this.h(px(0.0)).p(px(0.0)).overflow_hidden()
                    })
                    .child(ui::field_box(
                        &self.field,
                        Some(icon.into_any_element()),
                        None,
                        window,
                        cx,
                    )),
            )
            .when(!has_many, |this| this.pt(px(PAD)))
            .when(total == 0, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(56.0))
                        .text_color(skin.ink_soft)
                        .id("nothing")
                        .announces("Nothing has a name like that")
                        .child("Nothing has a name like that"),
                )
            })
            .when(total > 0, |this| {
                this.child(
                    div()
                        .id("choices-box")
                        .role(Role::ListBox)
                        .aria_label("Choices")
                        .aria_size_of_set(total)
                        .relative()
                        .pb(px(PAD))
                        .child(list)
                        .child(scroll::bar_of_rows("bar", &self.scroll).in_popup()),
                )
            });
        let close = cx.listener(|this, _, window, cx| this.close(window, cx));
        // There is room for all choices, so that nothing moves while typing
        // leaves fewer and fewer of them.
        let above = if has_many {
            2.0 * (PAD + 3.0) + ui::FIELD
        } else {
            PAD
        };
        let highest = above + self.choices.len().min(10) as f32 * ROW + PAD;
        let lowest = ui::room_to_float(window).bottom() - px(highest);
        let position = point(self.position.x, self.position.y.min(lowest));
        ui::popup(panel, position, Anchor::TopRight, close, window)
    }
}
