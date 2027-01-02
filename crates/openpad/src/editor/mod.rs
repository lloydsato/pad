//! The view that text is written in. Used for whole documents and, in a small
//! form, for every text field, so that all of them behave the same.

mod assist;
mod element;
mod input;
mod map;
mod mouse;
mod region;
mod same_text;
mod spoken;

use std::{
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AccessibleAction, App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, Font, FontFeatures, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    div, prelude::FluentBuilder, px,
};
use openpad_core::{
    Bias, Selection, Selections, Text, WrapIndent,
    command::Command,
    document::Document,
    editor::{self, Clip, ClipShape, Course, Editor, Outcome, Place, Played, Scroll, Times},
    settings::{Invisibles, LineNumbers, Wrap},
};

pub use assist::{Differences, Tint};
pub use element::Frame;
pub use map::FROM as MAP_FROM;
pub use spoken::Chosen;

use crate::{
    assets::CODE_FONT,
    buffer::Buffer,
    macros,
    metrics::FontMetrics,
    scroll,
    state::{self, AppState},
};

/// What decides how much room a text takes.
#[derive(Clone, Copy, Debug, Default)]
struct Extent {
    lines: usize,
    longest: f64,
}

/// What a view is for.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A document, with everything around it.
    Page,
    /// One side of a comparison: no wrapping, no map.
    Side,
    /// A single line in a form.
    Field {
        /// What it is for.
        name: SharedString,
        placeholder: SharedString,
        /// For code rather than words.
        is_code: bool,
    },
}

#[derive(Clone, Debug)]
pub enum ViewEvent {
    /// A command ran, for macros to take note of.
    Said {
        message: SharedString,
        failed: bool,
    },
    Edited,
    Selected,
    Scrolled,
    Focused,
    /// The right mouse button was pressed.
    Menu(gpui::Point<Pixels>),
}

/// Where the view is, in rows from the top and points from the left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Position {
    pub row: f64,
    pub x: f64,
}

/// What the last layout depended on. When any of it changes, text is measured
/// again.
#[derive(Clone, Debug, PartialEq)]
struct Measure {
    font: Font,
    size: Pixels,
    line_height: Pixels,
}

pub struct EditorView {
    pub buffer: Entity<Buffer>,
    pub editor: Editor,
    pub kind: Kind,
    focus: FocusHandle,
    position: Position,
    /// What the scroll position should be made to show at the next layout.
    follow: Scroll,
    measure: Option<Measure>,
    metrics: Option<Arc<FontMetrics>>,
    frame: Option<Rc<Frame>>,
    told: spoken::Shared,
    /// What is chosen in the list that belongs to a field.
    pub chosen: Option<Chosen>,
    /// Text being composed with an input method, at every caret.
    composing: Option<Vec<Range<usize>>>,
    /// What it came to so far, and how many steps could be undone before it.
    composed: Option<(String, usize)>,
    drag: Option<mouse::Drag>,
    over: mouse::Over,
    autoscroll: Option<Task<()>>,
    /// Whether the caret is at the visible part of its blinking.
    caret_shown: bool,
    blinking: Option<Task<()>>,
    /// Overrides the setting for this view.
    pub wrap: Option<Wrap>,
    /// Lines to show; the rest is hidden.
    filter: Option<Arc<[Range<usize>]>>,
    /// Matches of the current search, sorted.
    matches: Arc<[Range<usize>]>,
    /// What to look for to show where else the selected text is.
    same_text: Option<same_text::SameText>,
    /// Brackets around the caret.
    brackets: Option<[usize; 2]>,
    /// The revision of the text that everything above was made for.
    seen: u64,
    /// Where a search looks.
    scope: Option<Selections>,
    differences: Option<Differences>,
    /// What separates the cells of the table whose columns are lined up.
    table: Option<char>,
    lining_up: Option<Task<()>>,
    offers: Option<assist::Offers>,
    looking_for_words: Option<Task<()>>,
    stops: Option<assist::Stops>,
    /// Where it was scrolled to when it was last drawn.
    drawn_at: Option<Position>,
    /// When it was last scrolled up or down, and when to a side.
    scrolled: [Option<Instant>; 2],
    /// Whether the pointer is near the bar at the right, and the one below.
    near_bars: [bool; 2],
    hiding_bars: Option<Task<()>>,
    map: map::Map,
    /// Where the part in view was taken hold of, in rows from its top.
    map_grab: f64,
    hovered_line: Option<usize>,
    /// While following a file, how long it was the last time.
    pub followed: Option<usize>,
    /// The longest line, its length and its width.
    longest: Option<((usize, usize), f64)>,
    /// How wide a row was that turned out to be wider, and in which revision.
    wider: (u64, f64),
    /// What the other side of a comparison needs.
    beside: Extent,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ViewEvent> for EditorView {}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EditorView {
    pub fn new(
        buffer: Entity<Buffer>,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let editor = Editor::new(
            &buffer.read(cx).document,
            Arc::new(openpad_core::CellMetrics),
        );
        let seen = buffer.read(cx).document.revision();
        let subscriptions = vec![
            cx.observe(&buffer, |this, _, cx| this.catch_up(cx)),
            cx.on_focus(&focus, window, |this, window, cx| {
                this.wake_caret(window, cx);
                cx.emit(ViewEvent::Focused);
            }),
            cx.on_blur(&focus, window, |this, _, cx| {
                this.stop_composing(cx);
                this.close_offers(cx);
                this.blinking = None;
                this.drag = None;
                this.over = mouse::Over::Text;
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.wake_caret(window, cx);
                // Nobody says when a key goes up in another app.
                this.over = mouse::Over::Text;
                cx.notify();
            }),
        ];
        Self {
            buffer,
            editor,
            kind,
            focus,
            position: Position::default(),
            follow: Scroll::None,
            measure: None,
            metrics: None,
            frame: None,
            told: spoken::Shared::default(),
            chosen: None,
            composing: None,
            composed: None,
            drag: None,
            over: mouse::Over::Text,
            autoscroll: None,
            caret_shown: true,
            blinking: None,
            wrap: None,
            filter: None,
            matches: Arc::new([]),
            same_text: None,
            brackets: None,
            seen,
            scope: None,
            differences: None,
            table: None,
            lining_up: None,
            offers: None,
            looking_for_words: None,
            stops: None,
            drawn_at: None,
            scrolled: [None; 2],
            near_bars: [false; 2],
            hiding_bars: None,
            map: map::Map::default(),
            map_grab: 0.0,
            hovered_line: None,
            followed: None,
            longest: None,
            wider: (0, 0.0),
            beside: Extent::default(),
            _subscriptions: subscriptions,
        }
    }

    /// A text field.
    pub fn field(
        name: impl Into<SharedString>,
        placeholder: impl Into<SharedString>,
        is_code: bool,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Entity<Self> {
        let language = openpad_core::syntax::Language::plain();
        let buffer = Buffer::field(language, cx);
        let kind = Kind::Field {
            name: name.into(),
            placeholder: placeholder.into(),
            is_code,
        };
        cx.new(|cx| Self::new(buffer, kind, window, cx))
    }

    pub fn is_field(&self) -> bool {
        matches!(self.kind, Kind::Field { .. })
    }

    /// What a person would call what is written here.
    pub fn name(&self, cx: &App) -> SharedString {
        match &self.kind {
            Kind::Field { name, .. } => name.clone(),
            _ => self.buffer.read(cx).name(),
        }
    }

    pub fn text(&self, cx: &gpui::App) -> Text {
        self.buffer.read(cx).document.text().clone()
    }

    /// Where a menu for the caret opens: below it, or at the top of the text if
    /// it is scrolled out of sight.
    pub fn below_caret(&self) -> Point<Pixels> {
        let Some(frame) = &self.frame else {
            return Point::default();
        };
        let seen = frame.text_bounds;
        let place = frame.place_of(self.editor.selections().primary().head);
        match place.filter(|place| seen.contains(&place.center())) {
            Some(place) => place.bottom_left(),
            None => seen.origin,
        }
    }

    /// Replaces the contents of a field and selects all of it.
    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.text(cx) != text {
            self.run(&Command::SelectAll, window, cx);
            self.run(&Command::Insert(text.to_owned()), window, cx);
        }
        self.run(&Command::SelectAll, window, cx);
    }

    pub fn selections(&self) -> &Selections {
        self.editor.selections()
    }

    /// The selected text, if it is a single stretch within one line.
    pub fn selected_text(&self, cx: &gpui::App) -> Option<String> {
        let selection = self.selections().primary();
        let text = self.buffer.read(cx).document.text();
        let is_short = !selection.is_empty()
            && text.line_of(selection.start()) == text.line_of(selection.end())
            && selection.range().len() <= 1000;
        is_short.then(|| text.slice(selection.range()).into_owned())
    }

    /// Follows what was changed from somewhere else.
    pub fn catch_up(&mut self, cx: &mut Context<Self>) {
        let buffer = self.buffer.read(cx);
        self.editor.sync(&buffer.document);
        self.follow_changes(cx);
        cx.notify();
    }

    // ----- commands -----------------------------------------------------------------

    /// Runs a command and takes care of everything around it: the clipboard,
    /// scrolling, and telling others.
    pub fn run(
        &mut self,
        command: &Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome {
        self.stop_composing(cx);
        self.run_composing(command, window, cx)
    }

    /// The same without ending what an input method is composing.
    fn run_composing(
        &mut self,
        command: &Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome {
        let folds = matches!(
            command,
            Command::Fold
                | Command::Unfold
                | Command::ToggleFold
                | Command::FoldAll
                | Command::UnfoldAll
                | Command::FoldLevel(_)
        );
        if folds && !self.can_hide_lines() {
            cx.emit(ViewEvent::Said {
                message: "Nothing can be folded here".into(),
                failed: true,
            });
            return Outcome::default();
        }
        let depth = self.depth(cx);
        let (outcome, edited, moved) =
            self.with_engine(pastes(command), cx, |editor, document, context| {
                editor.run(document, command, context)
            });
        self.follow = self.follow.max(outcome.scroll);
        if let Some(message) = &outcome.message {
            cx.emit(ViewEvent::Said {
                message: message.clone().into(),
                failed: outcome.failed,
            });
        }
        // What is being composed is noted once it is done.
        if !outcome.failed && !self.is_field() && self.composing.is_none() {
            let document = self.buffer.entity_id();
            macros::note_edit(command, document, (depth, self.depth(cx)), edited, cx);
        }
        self.after_change(edited, moved, window, cx);
        self.offer_after(command, cx);
        outcome
    }

    /// Plays commands back, as one step to undo.
    pub fn play(
        &mut self,
        commands: &[Command],
        times: Times,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Played {
        self.play_with(commands, window, cx, |editor, document, context| {
            editor.play(document, commands, times, context)
        })
    }

    /// Plays commands once, as a part of a macro that does other things too.
    pub fn play_part(
        &mut self,
        commands: &[Command],
        course: &Course,
        times: Times,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Outcome, Outcome> {
        self.play_with(commands, window, cx, |editor, document, context| {
            document.begin_batch();
            let result = editor.pass(document, commands, course, times, context);
            document.end_batch();
            result
        })
    }

    fn play_with<R>(
        &mut self,
        commands: &[Command],
        window: &mut Window,
        cx: &mut Context<Self>,
        play: impl FnOnce(&mut Editor, &mut Document, &mut editor::Context) -> R,
    ) -> R {
        self.stop_composing(cx);
        self.close_offers(cx);
        let (result, edited, moved) = self.with_engine(commands.iter().any(pastes), cx, play);
        self.follow = Scroll::Jump;
        self.after_change(edited, moved, window, cx);
        result
    }

    /// Whether a macro gets any further when it is played once more.
    pub fn goes_on(&self, course: &Course, before: &Place, cx: &App) -> bool {
        course.goes_on(before, &self.editor, &self.buffer.read(cx).document)
    }

    pub fn place(&self, course: &Course, cx: &App) -> Place {
        course.place(&self.editor, &self.buffer.read(cx).document)
    }

    /// How many steps can be undone.
    pub(super) fn depth(&self, cx: &App) -> usize {
        self.buffer.read(cx).document.history().depth()
    }

    /// Lets the engine work on the document. Says whether that changed the text
    /// and whether it changed what is selected.
    fn with_engine<R>(
        &mut self,
        pastes: bool,
        cx: &mut Context<Self>,
        work: impl FnOnce(&mut Editor, &mut Document, &mut editor::Context) -> R,
    ) -> (R, bool, bool) {
        let settings = cx.settings();
        let mut options = settings.options();
        options.line_length = self.line_length(cx);
        if self.is_field() {
            // What is typed there is meant as it is, and only what is selected
            // is copied or cut.
            options.auto_close = false;
            options.copy_whole_line = false;
        }
        let mut context = editor::Context {
            now: cx.state().now(),
            options: &options,
            page_rows: self.page_rows(),
            clip: if pastes {
                read_clipboard(self.is_field(), cx)
            } else {
                Clip::default()
            },
            copied: false,
        };
        let buffer = self.buffer.clone();
        let result = buffer.update(cx, |buffer, cx| {
            let revision = buffer.document.revision();
            let before = self.editor.selections().clone();
            let result = work(&mut self.editor, &mut buffer.document, &mut context);
            let edited = buffer.document.revision() != revision;
            let moved = *self.editor.selections() != before;
            if moved || edited {
                buffer.selections = self.editor.selections().clone();
            }
            if edited {
                buffer.edited(cx);
            } else {
                cx.notify();
            }
            (result, edited, moved)
        });
        if context.copied {
            put_on_clipboard(context.clip, cx);
        }
        result
    }

    /// What follows from text or selections having changed.
    fn after_change(
        &mut self,
        edited: bool,
        moved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if edited {
            self.follow_changes(cx);
            window.notify_text_input_changed(&self.focus);
            cx.emit(ViewEvent::Edited);
        }
        if edited || moved {
            self.check_stops();
            window.notify_text_selection_changed(&self.focus);
            self.wake_caret(window, cx);
            self.find_brackets(cx);
            cx.emit(ViewEvent::Selected);
        }
        cx.notify();
    }

    /// Selects something from outside, such as a search result.
    pub fn select(&mut self, selections: Selections, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_composing(cx);
        self.buffer.clone().update(cx, |buffer, _| {
            self.editor.select(&mut buffer.document, selections);
            buffer.selections = self.editor.selections().clone();
        });
        self.close_offers(cx);
        self.after_change(false, true, window, cx);
    }

    /// Selects a range, opens what hides it and scrolls there.
    pub fn go_to(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_composing(cx);
        self.buffer.clone().update(cx, |buffer, _| {
            self.editor.go_to(&mut buffer.document, range);
            buffer.selections = self.editor.selections().clone();
        });
        self.follow = Scroll::Jump;
        self.close_offers(cx);
        self.after_change(false, true, window, cx);
    }

    /// Changes the text with ready-made edits, as one step.
    pub fn edit(
        &mut self,
        edits: Vec<openpad_core::Edit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if edits.is_empty() {
            return;
        }
        let now = cx.state().now();
        let before = self.editor.selections().clone();
        self.buffer.clone().update(cx, |buffer, cx| {
            buffer.document.history_mut().seal();
            let kept = before.clone();
            buffer.document.edit(
                openpad_core::Transaction::new(edits),
                before,
                openpad_core::history::EditKind::Other,
                now,
                |_, changes| kept.mapped(changes),
            );
            self.editor.sync(&buffer.document);
            buffer.selections = self.editor.selections().clone();
            buffer.edited(cx);
        });
        self.after_change(true, true, window, cx);
    }

    // ----- layout -------------------------------------------------------------------

    fn page_rows(&self) -> usize {
        self.frame.as_ref().map_or(30, |frame| {
            let rows = f32::from(frame.text_bounds.size.height) / f32::from(frame.line_height);
            (rows as usize).saturating_sub(2).max(1)
        })
    }

    /// The font for text, and its size.
    fn font(&self, window: &Window, cx: &gpui::App) -> (Font, Pixels, f32) {
        let settings = cx.settings();
        match &self.kind {
            Kind::Field { is_code: false, .. } => {
                let style = window.text_style();
                (style.font(), px(13.0), 1.6)
            }
            kind => {
                let features = if settings.ligatures {
                    FontFeatures::default()
                } else {
                    FontFeatures::disable_ligatures()
                };
                let font = Font {
                    features,
                    fallbacks: Some(gpui::FontFallbacks::from_fonts(vec![CODE_FONT.to_owned()])),
                    ..gpui::font(settings.font.clone())
                };
                if matches!(kind, Kind::Field { .. }) {
                    (font, px(13.0), 1.6)
                } else {
                    // Some systems have a size for all texts on top of it.
                    let scale = cx.state().zoom * cx.text_scale_factor();
                    let size = (settings.font_size * scale).clamp(6.0, 96.0);
                    (font, px(size), settings.line_height)
                }
            }
        }
    }

    fn wrap(&self, cx: &gpui::App) -> Wrap {
        match self.kind {
            // The columns of a table would not line up over several rows.
            Kind::Page if self.table.is_some() => Wrap::Off,
            Kind::Page => self.wrap.unwrap_or_else(|| {
                let language = self.buffer.read(cx).document.language().clone();
                cx.settings().wrap_for(&language)
            }),
            _ => Wrap::Off,
        }
    }

    pub fn is_wrapped(&self, cx: &App) -> bool {
        self.wrap(cx) != Wrap::Off
    }

    /// Where the view is scrolled to.
    pub fn position(&self) -> Position {
        self.position
    }

    pub fn set_position(&mut self, position: Position, cx: &mut Context<Self>) {
        if self.position != position {
            self.position = position;
            cx.notify();
        }
    }

    pub fn frame(&self) -> Option<&Rc<Frame>> {
        self.frame.as_ref()
    }

    /// Scrolls by points. Positive goes towards the end.
    pub fn scroll_by(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(frame) = &self.frame else {
            return;
        };
        let line_height = f64::from(f32::from(frame.line_height));
        let position = Position {
            row: (self.position.row + f64::from(y) / line_height).clamp(0.0, frame.last_position),
            x: (self.position.x + f64::from(x)).clamp(0.0, frame.widest_scroll),
        };
        if position != self.position {
            self.position = position;
            self.follow = Scroll::None;
            self.close_offers(cx);
            cx.emit(ViewEvent::Scrolled);
            cx.notify();
        }
    }

    // ----- scrollbars -------------------------------------------------------------------

    /// Shows the bar of the way it was scrolled for a moment, where they are
    /// usually hidden.
    fn show_bars(&mut self, cx: &mut Context<Self>) {
        let (before, now) = (self.drawn_at.replace(self.position), self.position);
        let moved = [
            before.is_none_or(|before| before.row != now.row),
            before.is_none_or(|before| before.x != now.x),
        ];
        for (scrolled, _) in self
            .scrolled
            .iter_mut()
            .zip(moved)
            .filter(|(_, moved)| *moved)
        {
            *scrolled = Some(cx.background_executor().now());
        }
        if moved == [false; 2] || self.hiding_bars.is_some() || !scroll::hides(cx) {
            return;
        }
        self.hiding_bars = Some(cx.spawn(async move |this, cx| {
            loop {
                let pause = this.read_with(cx, |this, cx| {
                    let last = this.scrolled.into_iter().max().flatten();
                    scroll::next_step(last, cx)
                });
                let Ok(Some(pause)) = pause else { break };
                cx.background_executor().timer(pause).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.hiding_bars = None;
                cx.notify();
            });
        }));
    }

    /// How visible the scroll bars are, from 0 to 1: the one at the right and
    /// the one below.
    pub fn strength_of_bars(&self, cx: &gpui::App) -> [f32; 2] {
        let is_held = [
            matches!(self.drag, Some(mouse::Drag::Vertical(_))),
            matches!(self.drag, Some(mouse::Drag::Horizontal(_))),
        ];
        [0, 1].map(|way| {
            if self.near_bars[way] || is_held[way] {
                1.0
            } else {
                scroll::strength(self.scrolled[way], cx)
            }
        })
    }

    /// The line at the top, for remembering where someone was.
    pub fn top_line(&self, cx: &gpui::App) -> (usize, f32) {
        let text = self.buffer.read(cx).document.text();
        let row = self.editor.display().row(text, self.position.row as usize);
        let above = self.editor.display().row_of_line(row.line);
        (row.line, (self.position.row - above as f64) as f32)
    }

    pub fn set_top_line(&mut self, (line, rows): (usize, f32), cx: &mut Context<Self>) {
        let last = self.buffer.read(cx).document.text().last_line();
        let row = self.editor.display().row_of_line(line.min(last));
        self.position.row = (row as f64 + f64::from(rows)).max(0.0);
        cx.notify();
    }

    // ----- filter and matches ---------------------------------------------------------

    /// Both sides of a comparison stay line by line next to each other.
    pub fn can_hide_lines(&self) -> bool {
        self.kind == Kind::Page
    }

    /// Shows only some lines, or all again.
    pub fn set_filter(&mut self, shown: Option<Arc<[Range<usize>]>>, cx: &mut Context<Self>) {
        if self.filter == shown {
            return;
        }
        let was_filtered = self.filter.is_some();
        // The line that is being looked at stays where it is when everything
        // else comes back.
        let head = self.selections().primary().head;
        let text = self.text(cx);
        let row_before = self.editor.display().row_of(&text, head) as f64 - self.position.row;
        self.filter = shown;
        self.editor
            .display_mut()
            .set_filter(&text, self.filter.as_deref());
        let row = self.editor.display().row_of(&text, head) as f64;
        if was_filtered && self.filter.is_none() {
            let rows = self.page_rows() as f64;
            let offset = if (0.0..rows).contains(&row_before) {
                row_before
            } else {
                rows / 2.0
            };
            self.position.row = (row - offset).max(0.0);
        } else {
            self.position.row = 0.0;
        }
        cx.emit(ViewEvent::Scrolled);
        cx.notify();
    }

    pub fn is_filtered(&self) -> bool {
        self.filter.is_some()
    }

    pub fn set_matches(&mut self, matches: Arc<[Range<usize>]>, cx: &mut Context<Self>) {
        self.matches = matches;
        cx.notify();
    }

    fn find_brackets(&mut self, cx: &mut Context<Self>) {
        if self.is_field() {
            return;
        }
        let selection = self.selections().primary();
        self.brackets = None;
        if !selection.is_empty() || !self.selections().is_single() {
            return;
        }
        self.buffer.clone().update(cx, |buffer, _| {
            let (highlighter, text) = buffer.document.syntax();
            if let Some((pair, _)) = highlighter.matching_bracket(text, selection.head) {
                self.brackets = Some([pair.open, pair.close]);
            }
        });
    }

    // ----- caret ----------------------------------------------------------------------

    /// Shows the caret and starts its blinking over.
    fn wake_caret(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.caret_shown = true;
        let blinks = cx.settings().blink_caret && !cx.reduce_motion();
        if !blinks || !self.focus.is_focused(window) || !window.is_window_active() {
            self.blinking = None;
            return;
        }
        self.blinking = Some(cx.spawn(async move |this, cx| {
            // Half a minute without a key, and it may rest: a blinking caret
            // keeps the whole computer from sleeping deeply.
            for _ in 0..60 {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let alive = this.update(cx, |this, cx| {
                    this.caret_shown = !this.caret_shown;
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.caret_shown = true;
                cx.notify();
            });
        }));
    }

    fn show_line_numbers(&self, cx: &gpui::App) -> bool {
        !self.is_field() && cx.settings().line_numbers != LineNumbers::Off
    }

    fn shows_invisible(&self, offset: usize, cx: &gpui::App) -> bool {
        match cx.settings().invisibles {
            Invisibles::Always => !self.is_field(),
            Invisibles::Selected => self
                .selections()
                .iter()
                .any(|selection| selection.range().contains(&offset)),
            Invisibles::Never => false,
        }
    }

    /// Measures text again if the font changed.
    fn measure(&mut self, window: &Window, cx: &mut Context<Self>) -> (Measure, bool) {
        let scale = window.scale_factor();
        let (font, size, spacing) = self.font(window, cx);
        // Whole device pixels, so that every row is equally high.
        let line_height = px((f32::from(size) * spacing * scale).round() / scale);
        let measure = Measure {
            font,
            size,
            line_height,
        };
        let is_new = self.measure.as_ref() != Some(&measure);
        if is_new || self.metrics.is_none() {
            let text_system = cx.text_system().clone();
            let metrics = FontMetrics::new(text_system, measure.font.clone(), measure.size);
            self.metrics = Some(Arc::new(metrics));
            self.measure = Some(measure.clone());
            self.longest = None;
            self.line_up(cx);
        }
        (measure, is_new)
    }

    /// The width of a digit.
    fn cell(&self) -> f64 {
        self.metrics.as_ref().map_or(8.0, |metrics| metrics.cell)
    }

    /// How long lines should be at most: what the project says, or what is set.
    fn line_length(&self, cx: &gpui::App) -> usize {
        let wished = self.buffer.read(cx).line_length();
        wished.unwrap_or(cx.settings().wrap_column)
    }

    /// Wraps lines to a width, if they are wrapped.
    fn rewrap(&mut self, text_width: Pixels, is_new: bool, cx: &mut Context<Self>) {
        let cell = self.cell();
        let width = f64::from(f32::from(text_width));
        let wrap_width = match self.wrap(cx) {
            Wrap::Off => None,
            Wrap::Window => Some(width),
            Wrap::Column => Some((cell * self.line_length(cx) as f64).min(width)),
        }
        .map(|width| width.max(cell * 8.0));
        let top = self.top_line(cx);
        let buffer = self.buffer.clone();
        let document = &buffer.read(cx).document;
        let metrics = self.metrics.clone().filter(|_| is_new);
        let changed = self.editor.display_mut().configure(
            document.text(),
            metrics.map(|metrics| metrics as Arc<dyn openpad_core::Metrics>),
            document.indent().width,
            wrap_width,
            WrapIndent::Aligned,
        );
        if changed && !self.is_field() {
            self.set_top_line(top, cx);
        }
    }

    /// Lets both sides of a comparison be laid out the same, so that each of
    /// them can go wherever the other one does.
    pub fn align(sides: &[Entity<Self>; 2], cx: &mut App) {
        let [left, right] = sides.each_ref().map(|side| {
            side.update(cx, |side, cx| {
                let text = side.text(cx);
                Extent {
                    lines: text.line_count(),
                    longest: side.longest_width(&text, cx),
                }
            })
        });
        for (side, other) in sides.iter().zip([right, left]) {
            side.update(cx, |side, _| side.beside = other);
        }
    }

    /// How wide the longest line is, as far as is known.
    fn longest_width(&mut self, text: &Text, cx: &gpui::App) -> f64 {
        let display = self.editor.display();
        if display.is_wrapped() || display.is_empty() {
            return 0.0;
        }
        let width = self.width_of_longest(text, cx);
        let (revision, wider) = self.wider;
        if revision == self.buffer.read(cx).document.revision() {
            width.max(wider)
        } else {
            width
        }
    }

    /// Of the one with the most bytes, which is not always the widest.
    fn width_of_longest(&mut self, text: &Text, cx: &gpui::App) -> f64 {
        let buffer = self.buffer.read(cx);
        let line = buffer.longest_line.min(text.last_line());
        let key = (line, text.line_range(line).len());
        if let Some((known, width)) = self.longest
            && known == key
        {
            return width;
        }
        let width = self.editor.display().x_of(text, text.line_end(line));
        self.longest = Some((key, width));
        width
    }

    /// The document offset at a place in the window.
    pub fn offset_at(&self, point: gpui::Point<Pixels>, cx: &gpui::App) -> usize {
        let Some(frame) = &self.frame else {
            return 0;
        };
        frame.offset_at(point).unwrap_or_else(|| {
            // Above or below what is on screen.
            let text = self.buffer.read(cx).document.text();
            let row = frame.row_at(point.y);
            let display = self.editor.display();
            let row = display.row(text, row.min(display.row_count() - 1));
            display.offset_at(text, &row, frame.distance_at(point.x), Bias::Left)
        })
    }

    fn all_carets(&self) -> impl Iterator<Item = &Selection> {
        self.selections().iter()
    }
}

/// Runs a command in the view that has the focus.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = openpad, no_json)]
pub struct Run(pub Command);

/// Whether a command makes sense in a field of a form. Everything else is for
/// the text the form is about.
fn suits_field(command: &Command) -> bool {
    use Command as C;
    use openpad_core::command::Motion as M;
    match command {
        C::Move(motion) | C::Extend(motion) | C::Delete(motion) => matches!(
            motion,
            M::Left
                | M::Right
                | M::WordLeft
                | M::WordRight
                | M::SubwordLeft
                | M::SubwordRight
                | M::RowStart
                | M::RowEnd
                | M::LineStart
                | M::LineEnd
                | M::DocumentStart
                | M::DocumentEnd
        ),
        _ => matches!(
            command,
            C::Type(_)
                | C::Insert(_)
                | C::Transpose
                | C::Cut
                | C::Copy
                | C::Paste
                | C::PastePlain
                | C::Undo
                | C::Redo
                | C::SelectAll
                | C::SelectLine
                | C::SelectWord
                | C::ChangeCase(_)
                | C::Convert(_)
        ),
    }
}

impl EditorView {
    fn on_command(&mut self, Run(command): &Run, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_field() && !suits_field(command) {
            cx.propagate();
            return;
        }
        if !self.is_field() && self.steer(command, window, cx) {
            return;
        }
        // With nothing to cancel here, it is meant for what is around the text.
        let is_plain = self.selections().is_single() && !self.selections().has_ranges();
        if *command == Command::Cancel && is_plain {
            cx.propagate();
            return;
        }
        self.run(command, window, cx);
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (context, role, placeholder) = match &self.kind {
            Kind::Field { placeholder, .. } => {
                ("Field", Role::TextInput, Some(placeholder.clone()))
            }
            _ => ("Editor", Role::MultilineTextInput, None),
        };
        let view = cx.entity();
        let told = self.told.clone();
        let text = div()
            .id("text")
            .role(role)
            .aria_label(self.name(cx))
            .when_some(placeholder, |this, text| this.aria_placeholder(text))
            .track_focus(&self.focus)
            .size_full()
            .a11y_synthetic_children(move |tree| told.borrow_mut().tell(tree))
            .on_a11y_action(
                AccessibleAction::SetTextSelection,
                spoken::answer(&view, Self::select_told),
            )
            .on_a11y_action(
                AccessibleAction::SetValue,
                spoken::answer(&view, Self::write_told),
            )
            .child(element::EditorElement::new(view));
        div()
            .id("editor")
            .key_context(context)
            .size_full()
            .on_action(cx.listener(Self::on_command))
            .child(text)
            .children(self.offers_list(window, cx))
    }
}

/// Whether a command needs what is on the clipboard.
fn pastes(command: &Command) -> bool {
    matches!(
        command,
        Command::Paste | Command::PastePlain | Command::CopyAppend
    )
}

/// What can be pasted. The shape of what was copied travels with the text, so
/// that columns and several pieces can be pasted into another window too.
fn read_clipboard(is_field: bool, cx: &gpui::App) -> Clip {
    let Some(item) = cx.read_from_clipboard() else {
        return Clip::default();
    };
    let text = item.text().unwrap_or_default();
    let shape = item
        .metadata()
        .and_then(|metadata| serde_json::from_str(metadata).ok())
        .unwrap_or_default();
    if is_field {
        // A field has one line.
        let text = text.trim_end_matches(['\n', '\r']);
        return Clip::plain(text.replace("\r\n", " ").replace(['\n', '\r'], " "));
    }
    Clip { text, shape }
}

/// Copies something, and remembers it for pasting it again later.
pub fn put_on_clipboard(clip: Clip, cx: &mut App) {
    state::remember_clip(clip.clone(), cx);
    let item = match clip.shape {
        ClipShape::Plain => ClipboardItem::new_string(clip.text),
        shape => ClipboardItem::new_string_with_json_metadata(clip.text, shape),
    };
    cx.write_to_clipboard(item);
}
