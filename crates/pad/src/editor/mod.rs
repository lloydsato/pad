//! The view that text is written in. Used for whole documents and, in a small
//! form, for every text field, so that all of them behave the same.

mod assist;
mod element;
mod input;
mod map;
mod mouse;
mod region;

use std::{
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, Font,
    FontFeatures, InteractiveElement, IntoElement, ParentElement, Pixels, Render, SharedString,
    Styled, Subscription, Task, Window, div, px,
};
use pad_core::{
    Bias, Selection, Selections, Text, WrapIndent,
    command::Command,
    editor::{self, Clip, ClipShape, Editor, Outcome, Scroll},
    settings::{Invisibles, LineNumbers, Wrap},
};

pub use assist::{Differences, Tint};
pub use element::Frame;

use crate::{assets::CODE_FONT, buffer::Buffer, metrics::FontMetrics, state::AppState};

/// After scrolling, scrollbars start to fade at the first and are gone at the
/// second.
const BARS_FADE: Duration = Duration::from_millis(900);
const BARS_GONE: Duration = Duration::from_millis(1100);

/// What a view is for.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A document, with everything around it.
    Page,
    /// One side of a comparison: no wrapping, no map.
    Side,
    /// A single line in a form.
    Field {
        placeholder: SharedString,
        /// For code rather than words.
        is_code: bool,
    },
}

#[derive(Clone, Debug)]
pub enum ViewEvent {
    /// A command ran, for macros to take note of.
    Ran(Command),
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
    pub x: f32,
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
    /// Text being composed with an input method, at every caret.
    composing: Option<Vec<Range<usize>>>,
    drag: Option<mouse::Drag>,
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
    /// Other places with the word that is selected.
    same_words: Arc<[Range<usize>]>,
    same_words_task: Option<Task<()>>,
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
    /// When it was last scrolled, for showing scrollbars.
    scrolled: Option<Instant>,
    near_bars: bool,
    hiding_bars: Option<Task<()>>,
    map: map::Map,
    /// Where the part in view was taken hold of, in rows from its top.
    map_grab: f64,
    hovered_line: Option<usize>,
    /// While following a file, how long it was the last time.
    pub followed: Option<usize>,
    /// The longest line, its length and its width.
    longest: Option<((usize, usize), f32)>,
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
        let editor = Editor::new(&buffer.read(cx).document, Arc::new(pad_core::CellMetrics));
        let seen = buffer.read(cx).document.revision();
        let subscriptions = vec![
            cx.observe(&buffer, |this, _, cx| this.buffer_changed(cx)),
            cx.on_focus(&focus, window, |this, window, cx| {
                this.wake_caret(window, cx);
                cx.emit(ViewEvent::Focused);
            }),
            cx.on_blur(&focus, window, |this, _, cx| {
                this.stop_composing(cx);
                this.close_offers(cx);
                this.blinking = None;
                this.drag = None;
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.wake_caret(window, cx);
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
            composing: None,
            drag: None,
            autoscroll: None,
            caret_shown: true,
            blinking: None,
            wrap: None,
            filter: None,
            matches: Arc::new([]),
            same_words: Arc::new([]),
            same_words_task: None,
            brackets: None,
            seen,
            scope: None,
            differences: None,
            table: None,
            lining_up: None,
            offers: None,
            looking_for_words: None,
            stops: None,
            scrolled: None,
            near_bars: false,
            hiding_bars: None,
            map: map::Map::default(),
            map_grab: 0.0,
            hovered_line: None,
            followed: None,
            longest: None,
            _subscriptions: subscriptions,
        }
    }

    /// A text field.
    pub fn field(
        placeholder: impl Into<SharedString>,
        is_code: bool,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Entity<Self> {
        let language = pad_core::syntax::Language::plain();
        let buffer = Buffer::field(language, cx);
        let kind = Kind::Field {
            placeholder: placeholder.into(),
            is_code,
        };
        cx.new(|cx| Self::new(buffer, kind, window, cx))
    }

    pub fn is_field(&self) -> bool {
        matches!(self.kind, Kind::Field { .. })
    }

    pub fn text(&self, cx: &gpui::App) -> Text {
        self.buffer.read(cx).document.text().clone()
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

    fn buffer_changed(&mut self, cx: &mut Context<Self>) {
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
        // Both sides of a comparison stay line by line next to each other.
        let folds = matches!(
            command,
            Command::Fold
                | Command::Unfold
                | Command::ToggleFold
                | Command::FoldAll
                | Command::UnfoldAll
                | Command::FoldLevel(_)
        );
        if folds && self.kind != Kind::Page {
            return Outcome::default();
        }
        let settings = cx.settings();
        let mut options = settings.options();
        options.line_length = self.line_length(cx);
        let pastes = matches!(
            command,
            Command::Paste | Command::PastePlain | Command::CopyAppend
        );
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
        let (outcome, edited, moved) = buffer.update(cx, |buffer, cx| {
            let revision = buffer.document.revision();
            let before = self.editor.selections().clone();
            let outcome = self.editor.run(&mut buffer.document, command, &mut context);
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
            (outcome, edited, moved)
        });
        if context.copied {
            write_clipboard(context.clip, cx);
        }
        self.follow = self.follow.max(outcome.scroll);
        if let Some(message) = &outcome.message {
            cx.emit(ViewEvent::Said {
                message: message.clone().into(),
                failed: outcome.failed,
            });
        }
        if !outcome.failed {
            cx.emit(ViewEvent::Ran(command.clone()));
        }
        self.after_change(edited, moved, window, cx);
        self.offer_after(command, cx);
        outcome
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
            self.find_same_words(cx);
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
        edits: Vec<pad_core::Edit>,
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
                pad_core::Transaction::new(edits),
                before,
                pad_core::history::EditKind::Other,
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
                    let size = (settings.font_size * cx.state().zoom).clamp(6.0, 96.0);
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
            x: (self.position.x + x).clamp(0.0, frame.widest_scroll),
        };
        if position != self.position {
            self.position = position;
            self.follow = Scroll::None;
            self.close_offers(cx);
            self.show_bars(cx);
            cx.emit(ViewEvent::Scrolled);
            cx.notify();
        }
    }

    // ----- scrollbars -------------------------------------------------------------------

    /// Shows the scrollbars for a moment, where they are usually hidden.
    fn show_bars(&mut self, cx: &mut Context<Self>) {
        self.scrolled = Some(Instant::now());
        if self.hiding_bars.is_some() || !cx.should_auto_hide_scrollbars() {
            return;
        }
        self.hiding_bars = Some(cx.spawn(async move |this, cx| {
            loop {
                let pause = this.read_with(cx, |this, _| {
                    let since = this.scrolled.map_or(BARS_GONE, |at| at.elapsed());
                    (since < BARS_GONE).then(|| {
                        // A few steps are enough to see it go.
                        BARS_FADE
                            .checked_sub(since)
                            .unwrap_or(Duration::from_millis(25))
                    })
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

    /// How visible the scrollbars are, from 0 to 1.
    fn bar_strength(&self, cx: &gpui::App) -> f32 {
        let is_held = matches!(
            self.drag,
            Some(mouse::Drag::Vertical(_) | mouse::Drag::Horizontal(_))
        );
        if self.near_bars || is_held || !cx.should_auto_hide_scrollbars() {
            return 1.0;
        }
        let Some(since) = self.scrolled.map(|at| at.elapsed()) else {
            return 0.0;
        };
        let fading = since.saturating_sub(BARS_FADE).as_secs_f32();
        let left = 1.0 - fading / (BARS_GONE - BARS_FADE).as_secs_f32();
        if cx.reduce_motion() && fading > 0.0 {
            return 0.0;
        }
        left.clamp(0.0, 1.0)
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

    /// Highlights the other places where the selected word is.
    fn find_same_words(&mut self, cx: &mut Context<Self>) {
        if self.is_field() {
            return;
        }
        let word = self
            .selected_text(cx)
            .filter(|_| self.selections().is_single() && cx.settings().highlight_same_words)
            .filter(|word| {
                let selection = self.selections().primary();
                let text = self.buffer.read(cx).document.text();
                let is_word = |c: char| c.is_alphanumeric() || c == '_';
                word.chars().all(is_word)
                    && word.chars().count() > 1
                    && !text.char_before(selection.start()).is_some_and(is_word)
                    && !text.char_at(selection.end()).is_some_and(is_word)
            });
        let Some(word) = word else {
            self.same_words_task = None;
            if !self.same_words.is_empty() {
                self.same_words = Arc::new([]);
            }
            return;
        };
        let text = self.text(cx);
        let revision = self.buffer.read(cx).document.revision();
        let work = cx.background_spawn(async move {
            let mut query = pad_core::search::Query::text(&word);
            query.match_case = true;
            query.whole_word = true;
            let finder = pad_core::search::Finder::new(&query).ok()?;
            let content = text.to_string();
            finder
                .find_all(&content, 0..content.len(), 50_000, &|| false)
                .ok()
        });
        self.same_words_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.buffer.read(cx).document.revision() != revision {
                    return;
                }
                let found = found.map(|found| found.matches).unwrap_or_default();
                // The selected one itself is no news.
                this.same_words = if found.len() > 1 {
                    found.into()
                } else {
                    Arc::new([])
                };
                cx.notify();
            });
        }));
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
    fn cell(&self) -> f32 {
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
        let width = f32::from(text_width);
        let wrap_width = match self.wrap(cx) {
            Wrap::Off => None,
            Wrap::Window => Some(width),
            Wrap::Column => Some((cell * self.line_length(cx) as f32).min(width)),
        }
        .map(|width| width.max(cell * 8.0));
        let top = self.top_line(cx);
        let buffer = self.buffer.clone();
        let document = &buffer.read(cx).document;
        let metrics = self.metrics.clone().filter(|_| is_new);
        let changed = self.editor.display_mut().configure(
            document.text(),
            metrics.map(|metrics| metrics as Arc<dyn pad_core::Metrics>),
            document.indent().width,
            wrap_width,
            WrapIndent::Aligned,
        );
        if changed && !self.is_field() {
            self.set_top_line(top, cx);
        }
    }

    /// How wide the longest line is, as far as is known.
    fn longest_width(&mut self, text: &Text, cx: &gpui::App) -> f32 {
        if self.editor.display().is_wrapped() {
            return 0.0;
        }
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
            let x = f32::from(point.x - frame.origin_x);
            display.offset_at(text, &row, x, Bias::Left)
        })
    }

    fn all_carets(&self) -> impl Iterator<Item = &Selection> {
        self.selections().iter()
    }
}

/// Runs a command in the view that has the focus.
#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = pad, no_json)]
pub struct Run(pub Command);

/// Whether a command makes sense in a field of a form. Everything else is for
/// the text the form is about.
fn suits_field(command: &Command) -> bool {
    use Command as C;
    use pad_core::command::Motion as M;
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
        let context = if self.is_field() { "Field" } else { "Editor" };
        div()
            .id("editor")
            .key_context(context)
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(Self::on_command))
            .child(element::EditorElement::new(cx.entity()))
            .children(self.offers_list(window, cx))
    }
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

fn write_clipboard(clip: Clip, cx: &gpui::App) {
    let item = match clip.shape {
        ClipShape::Plain => ClipboardItem::new_string(clip.text),
        shape => ClipboardItem::new_string_with_json_metadata(clip.text, shape),
    };
    cx.write_to_clipboard(item);
}
