//! Questions that are answered before the window behind them can be used again.
//! macOS and Windows have dialogs of their own for them; where the system has
//! none, they are drawn here.

use futures::channel::oneshot;
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, Global, KeyDownEvent,
    PromptButton, PromptHandle, PromptLevel, PromptResponse, RenderablePromptHandle, Role,
    SharedString, Task, Window, WindowId, div, prelude::*, px,
};
use rustc_hash::FxHashMap;

use crate::{
    commands::Do,
    editor::Run,
    frame,
    skin::ActiveSkin,
    ui::{self, Named, Spoken, Watched},
};

/// The last question of every window. Its other end goes away with the answer.
#[derive(Default)]
struct Asked(FxHashMap<WindowId, oneshot::Receiver<()>>);

impl Global for Asked {}

/// Asks something, as soon as everything asked before is answered. Gives the
/// number of the answer, or nothing if the window went away. The first answer
/// is the one most people want.
pub fn ask(
    level: PromptLevel,
    message: &str,
    detail: &str,
    answers: &[&'static str],
    window: &mut Window,
    cx: &mut App,
) -> Task<Option<usize>> {
    let (answered, waits) = oneshot::channel();
    let id = window.window_handle().window_id();
    let asked = &mut cx.default_global::<Asked>().0;
    asked.retain(|_, last| matches!(last.try_recv(), Ok(None)));
    let before = asked.insert(id, waits);
    let (message, detail, answers) = (message.to_owned(), detail.to_owned(), answers.to_vec());
    window.spawn(cx, async move |cx| {
        let _answered = answered;
        if let Some(before) = before {
            let _ = before.await;
        }
        let answer = cx
            .update(|window, cx| window.prompt(level, &message, Some(&detail), &answers, cx))
            .ok()?;
        answer.await.ok()
    })
}

/// Whether something has to be answered before a window can be used again.
pub fn is_open(window: &Window, cx: &mut App) -> bool {
    let id = window.window_handle().window_id();
    let asked = &mut cx.default_global::<Asked>().0;
    asked
        .get_mut(&id)
        .is_some_and(|last| matches!(last.try_recv(), Ok(None)))
}

/// Holds back every command that could change what the question in front of a
/// window is about.
pub fn guard<E: InteractiveElement>(element: E) -> E {
    element
        .capture_action(|Do(command): &Do, window, cx| {
            if !command.is_for_the_app() && is_open(window, cx) {
                cx.stop_propagation();
            }
        })
        .capture_action(|_: &Run, window, cx| {
            if is_open(window, cx) {
                cx.stop_propagation();
            }
        })
}

/// Draws questions in the window where the system would not.
pub fn prepare(cx: &mut App) {
    if cfg!(any(target_os = "linux", target_os = "freebsd")) {
        draw_here(cx);
    }
}

pub fn draw_here(cx: &mut App) {
    cx.set_prompt_builder(show);
}

fn show(
    _: PromptLevel,
    message: &str,
    detail: Option<&str>,
    answers: &[PromptButton],
    handle: PromptHandle,
    window: &mut Window,
    cx: &mut App,
) -> RenderablePromptHandle {
    let question = cx.new(|cx| Question {
        message: message.to_owned().into(),
        detail: detail.map(|detail| detail.to_owned().into()),
        answers: answers.to_vec(),
        buttons: answers.iter().map(|_| cx.focus_handle()).collect(),
    });
    handle.with_view(question, window, cx)
}

struct Question {
    message: SharedString,
    detail: Option<SharedString>,
    answers: Vec<PromptButton>,
    buttons: Vec<FocusHandle>,
}

impl Question {
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        if held.control || held.alt || held.platform {
            return;
        }
        // The first answer is the last one in the row.
        let last = self.answers.len() - 1;
        let focused = self.buttons.iter().position(|it| it.is_focused(window));
        let focused = focused.unwrap_or(0);
        let next = match event.keystroke.key.as_str() {
            "escape" => {
                let cancel = self.answers.iter().position(PromptButton::is_cancel);
                cx.emit(PromptResponse(cancel.unwrap_or(last)));
                cx.stop_propagation();
                return;
            }
            "tab" if held.shift => (focused + 1) % (last + 1),
            "tab" => focused.checked_sub(1).unwrap_or(last),
            "left" => (focused + 1).min(last),
            "right" => focused.saturating_sub(1),
            _ => return,
        };
        window.focus(&self.buttons[next], cx);
        cx.stop_propagation();
    }
}

impl EventEmitter<PromptResponse> for Question {}

impl Focusable for Question {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.buttons[0].clone()
    }
}

impl Render for Question {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        let answers = self.answers.iter().zip(&self.buttons).enumerate().rev();
        let buttons = answers.map(|(number, (answer, focus))| {
            ui::button(("answer", number), answer.label().clone(), number == 0, cx)
                .track_focus(focus)
                .on_press(cx.listener(move |_, _, _, cx| cx.emit(PromptResponse(number))))
        });
        let card = div()
            .id("question")
            .role(Role::AlertDialog)
            .named(self.message.clone())
            .when_some(self.detail.clone(), |this, detail| {
                this.aria_description(detail)
            })
            .key_context(ui::IN_POPUP)
            .on_key_down(cx.listener(Self::on_key))
            .flex()
            .flex_col()
            .w(px(420.0))
            .max_w_full()
            .p(px(22.0))
            .rounded(px(16.0))
            .bg(skin.sheet)
            .shadow(ui::floating(&skin))
            .child(
                div()
                    .text_size(px(15.0))
                    .line_height(px(21.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .readable(&self.message)
                    .child(self.message.clone()),
            )
            .children(self.detail.clone().map(|detail| {
                div()
                    .mt(px(6.0))
                    .text_size(px(13.0))
                    .line_height(px(19.0))
                    .text_color(skin.ink_soft)
                    .child(detail)
            }))
            .child(
                div()
                    .mt(px(20.0))
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.0))
                    .children(buttons),
            );
        // Everything else in the window waits.
        frame::cover(window)
            .above_the_rest()
            .occlude()
            .cursor_default()
            .on_any_mouse_down(|_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .flex()
            .items_center()
            .justify_center()
            .p(px(20.0))
            .bg(gpui::black().opacity(if skin.is_dark { 0.45 } else { 0.2 }))
            .font_family(ui::FONT)
            .text_color(skin.ink)
            .child(card)
    }
}
