//! Finding, replacing, filtering and highlighting in the document that is being
//! worked in.

use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use accesskit::HasPopup;
use gpui::{
    App, BorrowAppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Pixels, Point, Render, Role, SharedString, Task, Window, div, point, prelude::*,
    px,
};
use jotnib_core::{
    Selections,
    command::{Command, LineAction},
    editor::{count, grouped},
    filter,
    search::{Finder, Mode, Query, as_pattern, match_from},
    session::remember,
};

use super::file_search::{field_toggle, from_history};
use crate::{
    assets::Icon,
    editor::{EditorView, Run, ViewEvent},
    menu::Line,
    skin::ActiveSkin,
    state::{AppState, State},
    ui::{self, Named, Spoken},
};

/// More matches than this are not shown one by one.
const LIMIT: usize = 100_000;

pub const PEN_NAMES: [&str; 5] = ["Yellow", "Green", "Pink", "Blue", "Orange"];

/// What the window has to do for the bar.
pub enum FindEvent {
    Close,
    /// Goes back to the text, leaving the bar where it is.
    FocusText,
    Menu(Vec<Line>, gpui::Point<gpui::Pixels>),
    /// Lists the matches below the text.
    List(Query),
    Said(SharedString, bool),
}

impl Focusable for FindBar {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.find.focus_handle(cx)
    }
}

pub struct FindBar {
    /// The text that is searched.
    target: Option<Entity<EditorView>>,
    find: Entity<EditorView>,
    replace: Entity<EditorView>,
    is_open: bool,
    shows_replace: bool,
    match_case: bool,
    whole_word: bool,
    is_regex: bool,
    dot_all: bool,
    preserve_case: bool,
    /// Shows only the lines that match.
    filters: bool,
    filter: filter::Options,
    matches: Arc<[Range<usize>]>,
    is_partial: bool,
    problem: Option<SharedString>,
    searching: Option<Task<()>>,
    /// The matches are not known yet.
    is_busy: bool,
    cancel: Arc<AtomicBool>,
    /// What was selected before typing began. Matches are looked for from
    /// there.
    origin: Option<Selections>,
    /// How wide the page is, to leave out what does not fit.
    pub width: f32,
    _subscriptions: Vec<gpui::Subscription>,
}

impl EventEmitter<FindEvent> for FindBar {}

impl FindBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find = EditorView::field("Find", "Find", true, window, cx);
        let replace = EditorView::field("Replace with", "Replace", true, window, cx);
        let subscriptions = vec![
            cx.subscribe(&find, |this, _, event, cx| match event {
                ViewEvent::Edited => {
                    this.search(true, Duration::ZERO, cx);
                    cx.notify();
                }
                ViewEvent::Said { message, failed } => {
                    cx.emit(FindEvent::Said(message.clone(), *failed));
                }
                _ => {}
            }),
            cx.observe(&find, |_, _, cx| cx.notify()),
            cx.observe(&replace, |_, _, cx| cx.notify()),
        ];
        Self {
            target: None,
            find,
            replace,
            is_open: false,
            shows_replace: false,
            match_case: false,
            whole_word: false,
            is_regex: false,
            dot_all: false,
            preserve_case: false,
            filters: false,
            filter: filter::Options::default(),
            matches: Arc::new([]),
            is_partial: false,
            problem: None,
            searching: None,
            is_busy: false,
            cancel: Arc::default(),
            origin: None,
            width: 1000.0,
            _subscriptions: subscriptions,
        }
    }

    pub fn query(&self, cx: &App) -> Query {
        Query {
            find: self.find.read(cx).text(cx).to_string(),
            mode: if self.is_regex {
                Mode::Regex
            } else {
                Mode::Text
            },
            match_case: self.match_case,
            whole_word: self.whole_word,
            dot_all: self.dot_all,
        }
    }

    // ----- opening and closing ---------------------------------------------------------

    pub fn open(
        &mut self,
        text: Option<String>,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_open = std::mem::replace(&mut self.is_open, true);
        self.shows_replace |= replace;
        // What this bar has selected itself is not what someone wants to look for.
        let is_own = was_open && self.has_selected(cx);
        let text = text.filter(|_| !is_own);
        if let Some(target) = self.target.clone() {
            let selections = target.read(cx).selections().clone();
            self.origin = Some(selections.clone());
            let text = target.read(cx).text(cx);
            let spans_lines = selections
                .iter()
                .any(|selection| text.line_of(selection.start()) != text.line_of(selection.end()));
            // Whoever selects several lines first wants to look inside of them.
            if spans_lines && !is_own {
                target.update(cx, |target, cx| target.set_scope(Some(selections), cx));
            }
        }
        let is_regex = self.is_regex;
        self.find.update(cx, |find, cx| match &text {
            Some(text) if is_regex => find.set_text(&as_pattern(text), window, cx),
            Some(text) => find.set_text(text, window, cx),
            None => {
                find.run(&Command::SelectAll, window, cx);
            }
        });
        let has_text = !self.find.read(cx).text(cx).is_empty();
        let field = if replace && has_text && was_open {
            &self.replace
        } else {
            &self.find
        };
        let focus = field.focus_handle(cx);
        window.focus(&focus, cx);
        self.search(false, Duration::ZERO, cx);
        cx.notify();
    }

    /// Whether what is selected in the text is a match that was gone to, or what
    /// was selected before and came back because there is no match.
    fn has_selected(&self, cx: &App) -> bool {
        let Some(target) = &self.target else {
            return false;
        };
        let selections = target.read(cx).selections();
        if self.matches.is_empty() {
            return self.origin.as_ref() == Some(selections);
        }
        self.matches.contains(&selections.primary().range())
    }

    /// Takes everything it has shown in the text away again.
    pub fn closed(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        self.filters = false;
        self.searching = None;
        self.is_busy = false;
        self.cancel.store(true, Ordering::Relaxed);
        self.matches = Arc::new([]);
        if let Some(target) = &self.target {
            target.update(cx, |target, cx| {
                target.set_matches(Arc::new([]), cx);
                target.set_filter(None, cx);
                target.set_scope(None, cx);
            });
        }
        self.keep_search(cx);
    }

    /// Another text is being worked in now.
    pub fn set_target(&mut self, target: Option<Entity<EditorView>>, cx: &mut Context<Self>) {
        if self.target == target {
            return;
        }
        if let Some(old) = self.target.take() {
            old.update(cx, |old, cx| {
                old.set_matches(Arc::new([]), cx);
                old.set_filter(None, cx);
                old.set_scope(None, cx);
            });
        }
        self.target = target;
        self.origin = None;
        self.matches = Arc::new([]);
        if self.is_open {
            self.search(false, Duration::ZERO, cx);
        }
        cx.notify();
    }

    pub fn target_edited(&mut self, cx: &mut Context<Self>) {
        if self.is_open {
            self.search(false, Duration::from_millis(120), cx);
        }
    }

    // ----- searching ---------------------------------------------------------------------

    /// Finds all matches in the background. `jump` goes to the first one, as
    /// happens while typing.
    fn search(&mut self, jump: bool, delay: Duration, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.searching = None;
        self.is_busy = false;
        let Some(target) = self.target.clone() else {
            return;
        };
        let query = self.query(cx);
        self.problem = None;
        if query.find.is_empty() {
            self.show(Arc::new([]), false, cx);
            target.update(cx, |target, cx| target.set_filter(None, cx));
            return;
        }
        let finder = match Finder::new(&query) {
            Ok(finder) => finder,
            Err(problem) => {
                self.problem = Some(problem.into());
                self.show(Arc::new([]), false, cx);
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let filters = self.filters && self.can_filter(cx);
        let options = filters.then_some(self.filter);
        self.is_busy = true;
        self.searching = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let snapshot = target.read_with(cx, |target, cx| {
                let document = &target.buffer.read(cx).document;
                let text = document.text().clone();
                (text, document.revision(), target.scope_ranges())
            });
            let (text, revision, scope) = snapshot;
            let work = cx.background_spawn(async move {
                let content = text.to_string();
                let is_cancelled = || cancel.load(Ordering::Relaxed);
                let scope = scope.unwrap_or_else(|| vec![0..content.len()]);
                let found = finder.find_within(&content, &scope, LIMIT, &is_cancelled)?;
                let shown = match options {
                    Some(options) => filter::lines(&text, &finder, options, &is_cancelled)?,
                    None => None,
                };
                Ok::<_, String>((found.matches, found.is_partial, shown))
            });
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let now = target.read(cx).buffer.read(cx).document.revision();
                if now != revision || this.target.as_ref() != Some(&target) {
                    // Edited meanwhile: another search is on its way.
                    return;
                }
                this.is_busy = false;
                match result {
                    Ok((matches, is_partial, shown)) => {
                        this.show(matches.into(), is_partial, cx);
                        let filters = this.filters;
                        target.update(cx, |target, cx| {
                            let lines = shown.map(|shown| shown.lines.into());
                            target.set_filter(lines.filter(|_| filters), cx);
                        });
                        if jump {
                            this.jump(cx);
                        }
                    }
                    Err(problem) => {
                        this.problem = Some(problem.into());
                        this.show(Arc::new([]), false, cx);
                    }
                }
            });
        }));
    }

    fn show(&mut self, matches: Arc<[Range<usize>]>, is_partial: bool, cx: &mut Context<Self>) {
        self.matches = matches.clone();
        self.is_partial = is_partial;
        if let Some(target) = &self.target {
            target.update(cx, |target, cx| target.set_matches(matches, cx));
        }
        cx.notify();
    }

    /// Goes to the first match after where the search began.
    fn jump(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else {
            return;
        };
        let origin = self.origin.clone().unwrap_or_default();
        let from = origin.primary().start();
        let index = match_from(&self.matches, from);
        let hit = self.matches.get(index).or(self.matches.first()).cloned();
        target.update(cx, |target, cx| match hit {
            Some(hit) => target.look_at(hit, cx),
            None => target.look_at(origin.primary().range(), cx),
        });
    }

    /// Goes to the next or the previous match.
    pub fn go(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut query = self.query(cx);
        if query.find.is_empty() {
            let Some(last) = cx.state().session.searches.first().cloned() else {
                return;
            };
            self.find
                .update(cx, |find, cx| find.set_text(&last, window, cx));
            query.find = last;
        }
        self.keep_search(cx);
        let command = if back {
            Command::FindPrevious(query)
        } else {
            Command::FindNext(query)
        };
        self.run(command, window, cx);
    }

    /// Searches for something without opening the bar.
    pub fn look_for(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.find
            .update(cx, |find, cx| find.set_text(text, window, cx));
        if self.is_regex {
            self.set_regex(false, cx);
        }
        self.keep_search(cx);
        if self.is_open {
            self.search(false, Duration::ZERO, cx);
        }
    }

    /// Runs a command on the text that is searched.
    fn run(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = &self.target {
            target.update(cx, |target, cx| target.run(&command, window, cx));
            self.origin = Some(target.read(cx).selections().clone());
        }
        cx.notify();
    }

    /// Remembers what was looked for.
    fn keep_search(&self, cx: &mut Context<Self>) {
        let text = self.find.read(cx).text(cx).to_string();
        let with = self.replace.read(cx).text(cx).to_string();
        cx.update_global(|state: &mut State, _| {
            if !text.is_empty() {
                remember(&mut state.session.searches, text, 50);
            }
            if !with.is_empty() {
                remember(&mut state.session.replacements, with, 50);
            }
        });
    }

    fn replace_one(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = Command::Replace {
            query: self.query(cx),
            with: self.replace.read(cx).text(cx).to_string(),
            preserve_case: self.preserve_case,
        };
        self.keep_search(cx);
        self.run(command, window, cx);
    }

    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query(cx);
        let with = self.replace.read(cx).text(cx).to_string();
        let preserve_case = self.preserve_case;
        let command = |in_selection| Command::ReplaceAll {
            query,
            with,
            preserve_case,
            in_selection,
        };
        self.run_in_scope(command, window, cx);
    }

    /// Does something with every match that is counted in the bar. What is
    /// selected is the one that was found last, and not what was selected when
    /// the search was narrowed down to it.
    fn run_in_scope(
        &mut self,
        command: impl FnOnce(bool) -> Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.target.clone() else {
            return;
        };
        self.keep_search(cx);
        let scope = target.read(cx).scope().cloned();
        let command = command(scope.is_some());
        let leaves_all = !command.edits() && !matches!(command, Command::SelectMatches { .. });
        let before = target.read(cx).selections().clone();
        let has_scope = scope.is_some();
        if let Some(scope) = scope {
            target.update(cx, |target, cx| target.select(scope, window, cx));
        }
        self.run(command, window, cx);
        if has_scope && leaves_all {
            self.origin = Some(before.clone());
            target.update(cx, |target, cx| target.select(before, window, cx));
        }
    }

    fn can_filter(&self, cx: &App) -> bool {
        let target = self.target.as_ref();
        target.is_none_or(|target| target.read(cx).can_hide_lines())
    }

    pub fn toggle_filter(&mut self, cx: &mut Context<Self>) {
        if !self.can_filter(cx) {
            let message = "Lines cannot be hidden in a comparison".into();
            cx.emit(FindEvent::Said(message, true));
            return;
        }
        self.filters = !self.filters;
        if !self.filters
            && let Some(target) = &self.target
        {
            target.update(cx, |target, cx| target.set_filter(None, cx));
        }
        self.search(false, Duration::ZERO, cx);
        cx.notify();
    }

    fn toggle_scope(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else {
            return;
        };
        let has_scope = target.read(cx).scope().is_some();
        let selections = target.read(cx).selections().clone();
        if !has_scope && !selections.has_ranges() {
            cx.emit(FindEvent::Said("Select some text first".into(), true));
            return;
        }
        target.update(cx, |target, cx| {
            target.set_scope((!has_scope).then_some(selections), cx);
        });
        self.search(false, Duration::ZERO, cx);
        cx.notify();
    }

    /// Marks every match with a pen, or takes those marks off again.
    fn mark(&mut self, pen: u8, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query(cx);
        if query.find.is_empty() {
            return;
        }
        let command = |in_selection| Command::MarkMatches {
            query,
            pen,
            in_selection,
        };
        self.run_in_scope(command, window, cx);
    }

    /// The pen that all matches are marked with.
    fn marked(&self, cx: &App) -> Option<u8> {
        let target = self.target.as_ref()?.read(cx);
        let marks = target.buffer.read(cx).document.marks();
        let pen = marks.in_range(self.matches.first()?.clone()).next()?.pen;
        let is_marked = self.matches.iter().all(|hit| marks.covers(hit, pen));
        is_marked.then_some(pen)
    }

    fn set_regex(&mut self, is_regex: bool, cx: &mut Context<Self>) {
        self.is_regex = is_regex;
        let language = if is_regex {
            cx.state().registry.by_name("regex")
        } else {
            None
        };
        let language = language.unwrap_or_else(jotnib_core::syntax::Language::plain);
        let buffer = self.find.read(cx).buffer.clone();
        buffer.update(cx, |buffer, cx| {
            buffer.document.set_language(language);
            cx.notify();
        });
        self.search(true, Duration::ZERO, cx);
        cx.notify();
    }

    // ----- input ----------------------------------------------------------------------------

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let in_replace = self.replace.focus_handle(cx).is_focused(window);
        if !in_replace && !self.find.focus_handle(cx).is_focused(window) {
            // The buttons are pressed with Enter, too.
            return;
        }
        match event.keystroke.key.as_str() {
            "enter" if modifiers.alt => self.select_all(window, cx),
            "enter" if in_replace && modifiers.secondary(cx) => self.replace_all(window, cx),
            "enter" if in_replace && !modifiers.shift => self.replace_one(window, cx),
            "enter" => self.go(modifiers.shift, window, cx),
            "up" | "down" if !modifiers.modified() => {
                let older = event.keystroke.key == "up";
                let session = &cx.state().session;
                let (field, list) = if in_replace {
                    (self.replace.clone(), session.replacements.clone())
                } else {
                    (self.find.clone(), session.searches.clone())
                };
                field.update(cx, |field, cx| {
                    let current = field.text(cx).to_string();
                    if let Some(text) = from_history(&list, &current, older) {
                        field.set_text(&text, window, cx);
                    }
                });
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// A caret at every match.
    fn select_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query(cx);
        let command = |in_selection| Command::SelectMatches {
            query,
            in_selection,
        };
        self.run_in_scope(command, window, cx);
        cx.emit(FindEvent::FocusText);
    }

    /// Shows every match in the panel below.
    pub fn list(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.keep_search(cx);
        if !query.find.is_empty() {
            cx.emit(FindEvent::List(query));
        }
    }

    fn open_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let this = cx.entity();
        let line = |title: &str, act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let this = this.clone();
            Line::new(title.to_owned(), move |window, cx| {
                this.update(cx, |this, cx| act(this, window, cx));
            })
        };
        let on_lines = |title: &str, action: LineAction| {
            let this = this.clone();
            Line::new(title.to_owned(), move |window, cx| {
                this.update(cx, |this, cx| {
                    let query = this.query(cx);
                    let command = |in_selection| Command::MatchingLines {
                        query,
                        action,
                        in_selection,
                    };
                    this.run_in_scope(command, window, cx);
                });
            })
        };
        let can_filter = self.can_filter(cx);
        let around = [0, 1, 2, 3, 5, 10].map(|lines| {
            let this = this.clone();
            let title = match lines {
                0 => "None".to_owned(),
                lines => lines.to_string(),
            };
            Line::new(title, move |_, cx| {
                this.update(cx, |this, cx| {
                    this.filter.context = lines;
                    if !this.filters {
                        this.toggle_filter(cx);
                    }
                    this.search(false, Duration::ZERO, cx);
                });
            })
            .checked(self.filter.context == lines)
            .disabled(!can_filter)
        });
        let pens = PEN_NAMES.iter().enumerate().map(|(pen, name)| {
            let this = this.clone();
            Line::new(*name, move |window, cx| {
                this.update(cx, |this, cx| this.mark(pen as u8, window, cx));
            })
        });
        let recent = cx.state().session.searches.iter().take(15).map(|search| {
            let (this, search) = (this.clone(), search.clone());
            let title: String = search.chars().take(48).collect();
            Line::new(title, move |window, cx| {
                this.update(cx, |this, cx| {
                    this.find
                        .update(cx, |find, cx| find.set_text(&search, window, cx));
                    this.search(true, Duration::ZERO, cx);
                });
            })
        });
        let lines = vec![
            line("List All Matches", |this, _, cx| this.list(cx)),
            line("Select All Matches", Self::select_all),
            line("Bookmark Matching Lines", |this, window, cx| {
                let query = this.query(cx);
                let command = |in_selection| Command::BookmarkMatches {
                    query,
                    in_selection,
                };
                this.run_in_scope(command, window, cx);
            }),
            on_lines("Copy Matching Lines", LineAction::Copy),
            on_lines("Cut Matching Lines", LineAction::Cut),
            on_lines("Delete Matching Lines", LineAction::Remove),
            on_lines("Keep Only Matching Lines", LineAction::Keep),
            Line::Separator,
            Line::Submenu {
                title: "Highlight Matches".into(),
                lines: pens.collect(),
            },
            Line::Submenu {
                title: "Lines Around Filtered Ones".into(),
                lines: around.into(),
            },
            line("Hide Matching Lines Instead", |this, _, cx| {
                this.filter.inverted = !this.filter.inverted;
                if !this.filters {
                    this.toggle_filter(cx);
                }
                this.search(false, Duration::ZERO, cx);
            })
            .checked(self.filter.inverted)
            .disabled(!can_filter),
            Line::Separator,
            line("Keep Capitals When Replacing", |this, _, cx| {
                this.preserve_case = !this.preserve_case;
                cx.notify();
            })
            .checked(self.preserve_case),
            line("Dot Matches Line Breaks", |this, _, cx| {
                this.dot_all = !this.dot_all;
                this.search(true, Duration::ZERO, cx);
            })
            .checked(self.dot_all),
            Line::Separator,
            Line::Submenu {
                title: "Recent Searches".into(),
                lines: recent.collect(),
            },
        ];
        cx.emit(FindEvent::Menu(lines, position));
    }

    /// "3 of 12", in as many words as there is room for, and whether that is bad
    /// news. What exactly is wrong with a pattern takes more words.
    fn status(&self, room: f32, window: &Window, cx: &App) -> (String, bool) {
        if let Some(problem) = &self.problem {
            let text = match problem.as_ref() == jotnib_core::search::TOO_SLOW {
                true => "Too slow",
                false => "Not valid",
            };
            return (text.to_owned(), true);
        }
        if self.find.read(cx).text(cx).is_empty() {
            return (String::new(), false);
        }
        let number = self.matches.len();
        if number == 0 {
            return match self.is_busy {
                true => (String::new(), false),
                false => ("No matches".to_owned(), true),
            };
        }
        let current = self.target.as_ref().and_then(|target| {
            let range = target.read(cx).selections().primary().range();
            let index = match_from(&self.matches, range.start);
            (self.matches.get(index) == Some(&range)).then_some(index + 1)
        });
        let many = if self.is_partial { "+" } else { "" };
        let all = format!("{}{many}", grouped(number));
        let (text, short) = match current {
            Some(current) => {
                let current = grouped(current);
                (format!("{current} of {all}"), format!("{current}/{all}"))
            }
            None => (format!("{}{many}", count(number, "match", "matches")), all),
        };
        let fits = ui::text_width(&text, SIZE, window) <= room;
        (if fits { text } else { short }, false)
    }
}

const MARGIN: f32 = 18.0;
const GAP: f32 = 6.0;
const BUTTON: f32 = 30.0;
const SIZE: f32 = 13.0;
/// What there should be room for beside the field, whatever the font.
const USUAL: &str = "8,888 matches";
const STATUS_MARGIN: f32 = 4.0;
const PEN: f32 = 22.0;
const PEN_GAP: f32 = 7.0;

/// What there is room for. The fields are as wide as possible, and do not
/// depend on what the bar has to say at the moment, so that nothing jumps about
/// while typing.
#[derive(Debug, PartialEq)]
struct Layout {
    field: f32,
    /// For how many matches there are.
    status: f32,
    /// The field is above everything else, for lack of room beside it.
    is_stacked: bool,
    shows_find_all: bool,
    shows_pens: bool,
}

impl Layout {
    const MOST: f32 = 430.0;
    const LEAST: f32 = 190.0;
    /// The margins, of which the button at the end takes a little.
    const AROUND: f32 = 2.0 * MARGIN - 8.0;
    /// What is always there apart from the status: seven buttons.
    const ALWAYS: f32 = Self::AROUND + 7.0 * (BUTTON + GAP) + 2.0 * GAP;
    const FIND_ALL: f32 = 80.0 + GAP;
    const PENS: f32 = 17.0 + 5.0 * (PEN + PEN_GAP) + GAP;

    fn for_width(width: f32, status: f32) -> Self {
        let rest = width - Self::ALWAYS - status;
        if rest < Self::LEAST {
            // The six buttons below the field always fit.
            let row = width - 2.0 * MARGIN + STATUS_MARGIN - 6.0 * BUTTON - 7.0 * GAP;
            return Self {
                field: width - Self::AROUND - BUTTON - GAP,
                status: status.min(row).max(0.0),
                is_stacked: true,
                shows_find_all: false,
                shows_pens: false,
            };
        }
        let shows_find_all = rest - Self::FIND_ALL >= Self::LEAST;
        let rest = rest - if shows_find_all { Self::FIND_ALL } else { 0.0 };
        let shows_pens = rest - Self::PENS >= 250.0;
        let rest = rest - if shows_pens { Self::PENS } else { 0.0 };
        Self {
            status,
            field: rest.min(Self::MOST).floor(),
            is_stacked: false,
            shows_find_all,
            shows_pens,
        }
    }
}

impl Render for FindBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        let has_matches = !self.matches.is_empty();
        let has_scope = self
            .target
            .as_ref()
            .is_some_and(|target| target.read(cx).scope().is_some());
        let room = ui::text_width(USUAL, SIZE, window);
        let layout = Layout::for_width(self.width, room + 2.0 * STATUS_MARGIN);
        let room = room.min(layout.status - 2.0 * STATUS_MARGIN);
        let (status, is_problem) = self.status(room, window, cx);
        let toggles = div()
            .flex()
            .flex_none()
            .gap(px(2.0))
            .mr(px(-6.0))
            .child(
                field_toggle(
                    "find-case",
                    Icon::CaseSensitive,
                    "Match Case",
                    self.match_case,
                    cx,
                )
                .on_press(cx.listener(|this, _, _, cx| {
                    this.match_case = !this.match_case;
                    this.search(true, Duration::ZERO, cx);
                    cx.notify();
                })),
            )
            .child(
                field_toggle(
                    "find-word",
                    Icon::WholeWord,
                    "Whole Words",
                    self.whole_word,
                    cx,
                )
                .on_press(cx.listener(|this, _, _, cx| {
                    this.whole_word = !this.whole_word;
                    this.search(true, Duration::ZERO, cx);
                    cx.notify();
                })),
            )
            .child(
                field_toggle(
                    "find-regex",
                    Icon::Regex,
                    "Regular Expression",
                    self.is_regex,
                    cx,
                )
                .on_press(cx.listener(|this, _, _, cx| this.set_regex(!this.is_regex, cx))),
            );
        let field = |view: &Entity<EditorView>, icon: Icon, after| {
            let icon = div().text_color(skin.ink_faint).child(icon.sized(15.0));
            let before = Some(icon.into_any_element());
            ui::field_box(view, before, after, window, cx)
                .flex_none()
                .w(px(layout.field))
        };
        let icon = |id: &'static str, icon: Icon, label: &'static str, is_on: bool| {
            ui::icon_button(id, icon, label, BUTTON, is_on, cx)
                .rounded(px(8.0))
                .when(is_on, |this| this.bg(skin.hover).text_color(skin.accent))
        };
        let marked = self.marked(cx);
        let pens = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(PEN_GAP))
            .child(
                div()
                    .text_color(skin.ink_soft)
                    .mr(px(1.0))
                    .child(Icon::Highlighter.sized(16.0)),
            )
            .children(PEN_NAMES.iter().enumerate().map(|(pen, name)| {
                let is_on = marked == Some(pen as u8);
                let ring = ui::focus_ring(&skin);
                let label = format!("Highlight all matches in {}", name.to_lowercase());
                ui::as_button(div().id(("pen", pen)), label.clone(), ring)
                    .aria_toggled(is_on.into())
                    .size(px(PEN))
                    .rounded(px(PEN / 2.0))
                    .bg(skin.pens[pen])
                    .border_1()
                    .border_color(skin.ink.opacity(0.18))
                    .in_use(has_matches)
                    .when(is_on, |this| {
                        this.shadow(vec![
                            gpui::BoxShadow {
                                color: skin.accent,
                                offset: point(px(0.0), px(0.0)),
                                blur_radius: px(0.0),
                                spread_radius: px(4.0),
                                inset: false,
                            },
                            gpui::BoxShadow {
                                color: skin.sheet,
                                offset: point(px(0.0), px(0.0)),
                                blur_radius: px(0.0),
                                spread_radius: px(2.0),
                                inset: false,
                            },
                        ])
                    })
                    .tooltip(ui::tooltip(label, None))
                    .on_press(cx.listener(move |this, _, window, cx| {
                        this.mark(pen as u8, window, cx);
                    }))
            }));
        let told: SharedString = match &self.problem {
            Some(problem) => problem.clone(),
            None => status.clone().into(),
        };
        let status = div()
            .id("find-status")
            .known_as(told.clone())
            .announces(told)
            .flex_none()
            .w(px(layout.status))
            .px(px(STATUS_MARGIN))
            .whitespace_nowrap()
            .when_some(self.problem.clone(), |this, problem| {
                this.tooltip(ui::tooltip(problem, None))
            })
            .text_color(if is_problem {
                skin.on_removed
            } else {
                skin.ink_soft
            })
            .child(status);
        let controls = [
            icon("find-up", Icon::ArrowUp, "Previous Match", false)
                .on_press(cx.listener(|this, _, window, cx| this.go(true, window, cx)))
                .into_any_element(),
            icon("find-down", Icon::ArrowDown, "Next Match", false)
                .on_press(cx.listener(|this, _, window, cx| this.go(false, window, cx)))
                .into_any_element(),
        ];
        let find_all = layout.shows_find_all.then(|| {
            ui::button("find-all", "Find All", false, cx)
                .on_press(cx.listener(|this, _, _, cx| this.list(cx)))
                .into_any_element()
        });
        let can_filter = self.can_filter(cx);
        let filters = self.filters && can_filter;
        let more = [
            icon(
                "find-filter",
                Icon::Filter,
                "Show Only Matching Lines",
                filters,
            )
            .aria_toggled(filters.into())
            .in_use(can_filter)
            .on_press(cx.listener(|this, _, _, cx| this.toggle_filter(cx)))
            .into_any_element(),
            icon(
                "find-scope",
                Icon::Selection,
                "Only in the Selection",
                has_scope,
            )
            .aria_toggled(has_scope.into())
            .on_press(cx.listener(|this, _, _, cx| this.toggle_scope(cx)))
            .into_any_element(),
            icon(
                "find-replace",
                Icon::Replace,
                "Show Replace",
                self.shows_replace,
            )
            .aria_toggled(self.shows_replace.into())
            .on_press(cx.listener(|this, _, _, cx| {
                this.shows_replace = !this.shows_replace;
                cx.notify();
            }))
            .into_any_element(),
            icon("find-more", Icon::More, "More", false)
                .fact(|node| node.set_has_popup(HasPopup::Menu))
                .on_open({
                    let this = cx.weak_entity();
                    move |place, _, _, cx| {
                        let at = place.bottom_left() + point(px(0.0), px(4.0));
                        let _ = this.update(cx, |this, cx| this.open_menu(at, cx));
                    }
                })
                .into_any_element(),
        ];
        let controls = controls.into_iter().chain(find_all).chain(more);
        let close = icon("find-close", Icon::Close, "Close", false)
            .mr(px(-8.0))
            .on_press(cx.listener(|_, _, _, cx| cx.emit(FindEvent::Close)));
        let row = |gap: f32| div().flex().w_full().items_center().gap(px(gap));
        let find = field(&self.find, Icon::Search, Some(toggles.into_any_element()));
        let rows = if layout.is_stacked {
            vec![
                row(GAP).child(find).child(close),
                row(GAP)
                    .child(status.ml(px(-STATUS_MARGIN)))
                    .child(div().flex_1())
                    .children(controls),
            ]
        } else {
            vec![
                row(GAP)
                    .child(find)
                    .child(status)
                    .children(controls)
                    .child(div().flex_1())
                    .when(layout.shows_pens, |this| this.child(pens))
                    .child(close),
            ]
        };
        let replace = row(8.0)
            .child(
                field(&self.replace, Icon::Replace, None)
                    .when(layout.is_stacked, |this| this.flex_1().min_w_0()),
            )
            .child(
                ui::button("replace-one", "Replace", false, cx)
                    .ml(px(2.0))
                    .in_use(has_matches)
                    .on_press(cx.listener(|this, _, window, cx| this.replace_one(window, cx))),
            )
            .child(
                ui::button("replace-all", "Replace All", false, cx)
                    .in_use(has_matches)
                    .on_press(cx.listener(|this, _, window, cx| this.replace_all(window, cx))),
            );
        div()
            .id("find-bar")
            .role(Role::Search)
            .named("Find")
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .gap(px(9.0))
            .pt(px(12.0))
            .pb(px(11.0))
            .px(px(MARGIN))
            .border_b_1()
            .border_color(skin.line)
            .text_size(px(SIZE))
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|_, Run(command): &Run, _, cx| {
                if *command == Command::Cancel {
                    cx.emit(FindEvent::Close);
                } else {
                    cx.propagate();
                }
            }))
            .children(rows)
            .when(self.shows_replace, |this| this.child(replace))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_fits_however_narrow_it_is() {
        let mut last = 0.0;
        for width in 340..1600 {
            let width = width as f32;
            let layout = Layout::for_width(width, 106.0);
            let (all, pens) = (layout.shows_find_all, layout.shows_pens);
            let used = match layout.is_stacked {
                true => Layout::AROUND + BUTTON + GAP,
                false => Layout::ALWAYS + layout.status,
            };
            let used = used
                + layout.field
                + if all { Layout::FIND_ALL } else { 0.0 }
                + if pens { Layout::PENS } else { 0.0 };
            assert!(used <= width, "{width}: {layout:?}");
            assert!(layout.field >= Layout::LEAST);
            assert!(layout.is_stacked || layout.field <= Layout::MOST);
            // The pens go before the other button does.
            assert!(all || !pens);
            last = layout.field;
        }
        assert_eq!(last, Layout::MOST);
        // The second row, down to the narrowest page there can be.
        for width in 300..600 {
            let width = width as f32;
            let layout = Layout::for_width(width, 106.0);
            let row = layout.status - STATUS_MARGIN + 6.0 * BUTTON + 7.0 * GAP;
            assert!(!layout.is_stacked || 2.0 * MARGIN + row <= width);
            // Enough for `8,888/8,888`.
            assert!(
                width < 340.0 || layout.status >= 78.0,
                "{width}: {layout:?}"
            );
        }
    }
}
