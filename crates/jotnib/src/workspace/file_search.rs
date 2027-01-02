//! Searching and replacing in many files: the form in the sidebar, and the work
//! behind it.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use gpui::{
    Anchor, App, AppContext, BorrowAppContext, Bounds, Context, Entity, Focusable, IntoElement,
    KeyDownEvent, PathPromptOptions, Pixels, PromptLevel, Render, Role, SharedString, Task,
    WeakEntity, Window, div, point, prelude::*, px,
};
use jotnib_core::{
    Text,
    command::Command,
    editor::count,
    files::{self, FileMatches, Scope},
    search::{Finder, Mode, Query, Template, as_pattern},
    session::remember,
};

use super::{
    Workspace,
    files::open_buffer,
    results::{Search, Source},
};
use crate::{
    assets::Icon,
    buffer::Buffer,
    editor::{EditorView, Run},
    menu::Line,
    paths::{path_text, readable_path},
    question, scroll,
    skin::ActiveSkin,
    state::{self, AppState, State},
    ui::{self, EDGE, Spoken},
};

/// Where to search.
#[derive(Clone, Debug, Default, PartialEq)]
enum Place {
    /// In every folder that is open, or else in the documents.
    #[default]
    Folders,
    /// In what is open in the window, saved or not.
    Documents,
    Folder(PathBuf),
}

/// What to look for, and where.
#[derive(Clone, PartialEq)]
struct Wanted {
    query: Query,
    scope: Scope,
    /// In what is open, and not in the folders.
    in_documents: bool,
}

pub struct FileSearch {
    workspace: WeakEntity<Workspace>,
    find: Entity<EditorView>,
    replace: Entity<EditorView>,
    files: Entity<EditorView>,
    match_case: bool,
    whole_word: bool,
    is_regex: bool,
    place: Place,
    /// Tells the search that is running to stop.
    cancel: Arc<AtomicBool>,
    running: Option<Task<()>>,
    /// What was searched last, and how the list knows it.
    searched: Option<(Wanted, Search)>,
    is_replacing: bool,
    problem: Option<SharedString>,
    scroll: gpui::ScrollHandle,
    _subscriptions: Vec<gpui::Subscription>,
}

/// What a search found before anyone looked at it.
type Batch = Arc<Mutex<Vec<FileMatches>>>;

impl FileSearch {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let find = EditorView::field("Find", "Find", true, window, cx);
        let replace = EditorView::field("Replace with", "Replace", true, window, cx);
        let files = EditorView::field(
            "File names to search in",
            "All files, or *.txt",
            true,
            window,
            cx,
        );
        let subscriptions = [&find, &replace, &files]
            .map(|field| cx.observe(field, |_, _, cx| cx.notify()))
            .into();
        Self {
            workspace,
            find,
            replace,
            files,
            match_case: false,
            whole_word: false,
            is_regex: false,
            place: Place::default(),
            cancel: Arc::default(),
            running: None,
            searched: None,
            is_replacing: false,
            problem: None,
            scroll: gpui::ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    /// Gets ready for typing what to look for.
    pub fn start(&mut self, text: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        // Whoever went to a result has it selected, and wants to go on with the
        // same search.
        let finder = Finder::new(&self.query(cx));
        let is_result = |text: &String| finder.as_ref().is_ok_and(|finder| finder.is_all_of(text));
        let text = text.filter(|text| !is_result(text));
        let is_regex = self.is_regex;
        self.find.update(cx, |find, cx| match text {
            Some(text) if is_regex => find.set_text(&as_pattern(&text), window, cx),
            Some(text) => find.set_text(&text, window, cx),
            None => {
                find.run(&Command::SelectAll, window, cx);
            }
        });
        let focus = self.find.focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Whether something is typed here.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        let fields = [&self.find, &self.replace, &self.files];
        fields
            .iter()
            .any(|field| field.focus_handle(cx).is_focused(window))
    }

    pub fn look_in(&mut self, folder: PathBuf, _: &mut Window, cx: &mut Context<Self>) {
        self.place = Place::Folder(folder);
        cx.notify();
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = match paths.await {
                Ok(Ok(chosen)) => chosen,
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.problem = Some(format!("No dialog could be opened: {error}").into());
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            if let Some(folder) = chosen.and_then(|paths| paths.into_iter().next()) {
                let _ = this.update_in(cx, |this, window, cx| this.look_in(folder, window, cx));
            }
        })
        .detach();
    }

    /// Offers everything there is to search in.
    fn choose_place(&mut self, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let line = |title: String, place: Place| {
            let this = this.clone();
            let is_chosen = self.place == place;
            Line::new(title, move |_, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.place = place.clone();
                    cx.notify();
                });
            })
            .checked(is_chosen)
        };
        let folders = self.folders(cx);
        let mut lines = Vec::new();
        match &*folders {
            [] => {}
            [folder] => lines.push(line(name_of(folder), Place::Folders)),
            _ => {
                lines.push(line(ALL_FOLDERS.to_owned(), Place::Folders));
                let each = folders.iter();
                lines.extend(each.map(|path| line(name_of(path), Place::Folder(path.clone()))));
            }
        }
        if let Place::Folder(folder) = &self.place
            && !(folders.len() > 1 && folders.contains(folder))
        {
            lines.push(line(self.title(&folders), self.place.clone()));
        }
        let documents = line(DOCUMENTS.to_owned(), Place::Documents);
        lines.push(documents.checked(self.searches_documents(&folders)));
        lines.push(Line::Separator);
        lines.push(Line::new("Choose Folder…", {
            let this = this.clone();
            move |window, cx| {
                let _ = this.update(cx, |this, cx| this.choose_folder(window, cx));
            }
        }));
        let _ = self.workspace.update(cx, |workspace, cx| {
            let position = at.bottom_left() + point(px(0.0), px(4.0));
            workspace.open_menu(lines, position, Anchor::TopLeft, window, cx);
        });
    }

    fn folders(&self, cx: &App) -> Vec<PathBuf> {
        self.workspace
            .read_with(cx, |workspace, _| workspace.folders.clone())
            .unwrap_or_default()
    }

    /// Without a folder the documents are all there is.
    fn searches_documents(&self, folders: &[PathBuf]) -> bool {
        self.place == Place::Documents || self.place == Place::Folders && folders.is_empty()
    }

    /// What the place to search in is called.
    fn title(&self, folders: &[PathBuf]) -> String {
        match (&self.place, folders) {
            (Place::Documents, _) | (Place::Folders, []) => DOCUMENTS.to_owned(),
            (Place::Folders, [folder]) => name_of(folder),
            (Place::Folders, _) => ALL_FOLDERS.to_owned(),
            (Place::Folder(path), _) => {
                let root = folders.iter().find(|folder| path.starts_with(folder));
                match root.and_then(|root| Some((root, path.strip_prefix(root).ok()?))) {
                    Some((root, rest)) => {
                        let path = Path::new(&name_of(root)).join(rest);
                        path.to_string_lossy().trim_end_matches('/').to_owned()
                    }
                    None => readable_path(path),
                }
            }
        }
    }

    /// Searches for a text right away.
    pub fn look_for(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.is_regex = false;
        self.start(Some(text.to_owned()), window, cx);
        self.run(false, window, cx);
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
            dot_all: false,
        }
    }

    fn wanted(&self, cx: &App) -> Wanted {
        let settings = cx.settings();
        let folders = self.folders(cx);
        let in_documents = self.searches_documents(&folders);
        let scope = Scope {
            folders: match &self.place {
                Place::Folder(folder) => vec![folder.clone()],
                Place::Folders => folders,
                Place::Documents => Vec::new(),
            },
            files: self.files.read(cx).text(cx).to_string(),
            skip_ignored: !settings.search_ignored_files,
            include_hidden: settings.search_hidden_files,
        };
        Wanted {
            query: self.query(cx),
            scope,
            in_documents,
        }
    }

    /// Searches, and then asks whether to replace if that is what was wanted.
    fn run(&mut self, then_replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.wanted(cx);
        if wanted.query.find.is_empty() {
            return;
        }
        let finder = match Finder::new(&wanted.query) {
            Ok(finder) => finder,
            Err(message) => {
                self.problem = Some(message.into());
                cx.notify();
                return;
            }
        };
        self.problem = None;
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        cx.update_global(|state: &mut State, _| {
            remember(&mut state.session.searches, wanted.query.find.clone(), 50);
        });
        let Ok((buffers, results)) = self.workspace.update(cx, |workspace, cx| {
            let buffers: Vec<Entity<Buffer>> = workspace
                .tabs
                .iter()
                .filter_map(|tab| tab.buffer().cloned())
                .collect();
            (buffers, workspace.show_results(window, cx))
        }) else {
            return;
        };
        let search = results.update(cx, |results, cx| results.begin(cx));
        self.searched = Some((wanted.clone(), search));

        let Wanted {
            scope,
            in_documents,
            ..
        } = wanted;
        // Documents are looked for by name as well.
        let mut problem = None;
        let documents: Vec<(Entity<Buffer>, Text)> = buffers
            .iter()
            .filter(|_| in_documents)
            .filter(|buffer| {
                let buffer = buffer.read(cx);
                let name = PathBuf::from(buffer.name().to_string());
                let included = scope.includes(buffer.path.as_deref().unwrap_or(&name));
                included.unwrap_or_else(|message| {
                    problem = Some(message);
                    false
                })
            })
            .map(|buffer| (buffer.clone(), buffer.read(cx).document.text().clone()))
            .collect();
        // Text that is not saved yet counts as it is on screen.
        let open: HashMap<PathBuf, Text> = buffers
            .iter()
            .filter_map(|buffer| {
                let buffer = buffer.read(cx);
                let path = buffer.path.clone()?;
                let is_changed = buffer.document.is_modified();
                is_changed.then(|| (path, buffer.document.text().clone()))
            })
            .collect();
        let (batch, cancel) = (Batch::default(), self.cancel.clone());
        let is_done = Arc::new(AtomicBool::new(false));
        let work = cx.background_spawn({
            let (batch, cancel, is_done) = (batch.clone(), cancel.clone(), is_done.clone());
            let texts: Vec<Text> = documents.iter().map(|(_, text)| text.clone()).collect();
            async move {
                let (in_buffers, mut summary) = if in_documents {
                    files::search_texts(&texts, None, &finder, &cancel)
                } else {
                    let summary = files::search(
                        &scope,
                        &finder,
                        &cancel,
                        &|path: &Path| open.get(path).map(ToString::to_string),
                        &|found| batch.lock().unwrap().push(found),
                    );
                    (Vec::new(), summary)
                };
                summary.problem = summary.problem.or(problem);
                is_done.store(true, Ordering::Release);
                (summary, in_buffers)
            }
        });
        self.running = Some(cx.spawn_in(window, async move |this, cx| {
            let take = || std::mem::take(&mut *batch.lock().unwrap());
            let mut pause = Duration::from_millis(15);
            while !is_done.load(Ordering::Acquire) {
                cx.background_executor().timer(pause).await;
                pause = Duration::from_millis(80);
                let found = take();
                let is_wanted = results.update(cx, |results, cx| {
                    results.add_files(search, found, cx);
                    results.is_of(search)
                });
                if !is_wanted {
                    // The list shows something else by now.
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            let (summary, in_buffers) = work.await;
            results.update(cx, |results, cx| {
                results.add_files(search, take(), cx);
                for ((buffer, _), lines) in documents.iter().zip(in_buffers) {
                    results.add_buffer(search, buffer, lines, cx);
                }
                results.finish(search, summary, cx);
            });
            let _ = this.update_in(cx, |this, window, cx| {
                this.running = None;
                if then_replace {
                    this.ask_to_replace(window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        // What was found so far stays. The search notices soon and comes to its
        // end the usual way.
        self.cancel.store(true, Ordering::Relaxed);
        cx.notify();
    }

    /// Replaces in everything that is listed, if that is what the form asks for.
    /// Otherwise it is looked for first.
    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.wanted(cx);
        let is_listed = self.running.is_none()
            && self.searched.as_ref().is_some_and(|(searched, search)| {
                *searched == wanted && self.listed(*search, cx).is_some()
            });
        if is_listed {
            self.ask_to_replace(window, cx);
        } else {
            self.run(true, window, cx);
        }
    }

    /// Where a search found something, and how much. Nothing if the list that
    /// can be seen is from another one.
    fn listed(&self, search: Search, cx: &App) -> Option<(Vec<Source>, usize)> {
        let workspace = self.workspace.upgrade()?;
        let workspace = workspace.read(cx);
        let results = workspace.results.read(cx);
        (workspace.results_open && results.is_of(search)).then(|| {
            let sources = results.groups.iter().map(|group| group.source.clone());
            (sources.collect(), results.matches())
        })
    }

    fn ask_to_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((wanted, search)) = self.searched.clone() else {
            return;
        };
        let Some((sources, matches)) = self.listed(search, cx) else {
            return;
        };
        let (query, with) = (wanted.query, self.replace.read(cx).text(cx).to_string());
        if sources.is_empty() {
            self.problem = Some("Nothing was found to replace".into());
            cx.notify();
            return;
        }
        let way_back = match cx.settings().keep_versions {
            true => "How they were is kept under Older Versions.",
            false => "This cannot be undone for them.",
        };
        let answer = question::ask(
            PromptLevel::Warning,
            &format!(
                "Replace {} in {}?",
                count(matches, "match", "matches"),
                count(sources.len(), "document", "documents")
            ),
            &format!(
                "{} Files that are not open are saved right away. {way_back}",
                what_changes(&query, &with)
            ),
            &["Replace All", "Cancel"],
            window,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Some(0) {
                return;
            }
            let work = this.update(cx, |this, cx| {
                // What is listed is not there any more.
                this.searched = None;
                this.is_replacing = true;
                cx.notify();
                this.replace_in(sources, query, with, cx)
            });
            let Ok(work) = work else {
                return;
            };
            let (replaced, problems) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.is_replacing = false;
                cx.notify();
                let (message, failed) = (outcome(replaced, &problems), !problems.is_empty());
                let _ = this.workspace.update(cx, |workspace, cx| {
                    workspace.say(message, failed, cx);
                    workspace.check_files(cx);
                });
            });
        })
        .detach();
    }

    /// Replaces in documents that are open, where it can be undone, and then in
    /// files. Gives how many matches were replaced, and which documents made
    /// trouble.
    fn replace_in(
        &mut self,
        sources: Vec<Source>,
        query: Query,
        with: String,
        cx: &mut Context<Self>,
    ) -> Task<(usize, Vec<Problem>)> {
        let (mut replaced, mut problems) = (0, Vec::new());
        let Ok(finder) = Finder::new(&query) else {
            return Task::ready((replaced, problems));
        };
        let mut files = Vec::new();
        for source in sources {
            let buffer = match &source {
                Source::File(path) => open_buffer(path, cx),
                Source::Note(buffer) => buffer.upgrade(),
            };
            let Some(buffer) = buffer else {
                if let Source::File(path) = source {
                    files.push(path);
                }
                continue;
            };
            let result = buffer.update(cx, |buffer, cx| {
                if buffer.document.read_only {
                    return Err("It is read-only".to_owned());
                }
                let content = buffer.document.text().to_string();
                let ending = buffer.document.line_ending();
                let template = Template::new(&with, query.mode, false, ending);
                let edits = finder.replace_all(&content, &[0..content.len()], &template)?;
                let number = edits.len();
                buffer.change_by(edits, cx);
                Ok(number)
            });
            match result {
                Ok(number) => replaced += number,
                Err(problem) => problems.push((buffer.read(cx).name().to_string(), problem)),
            }
        }
        let versions = cx
            .settings()
            .keep_versions
            .then(|| cx.state().versions.clone());
        let work = async move {
            for path in files {
                match files::replace_in_file(&path, &finder, &with, versions.as_ref()) {
                    Ok(number) => replaced += number,
                    Err(problem) => problems.push((name_of(&path), problem)),
                }
            }
            (replaced, problems)
        };
        state::see_through(work, cx)
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_focus(window, cx) {
            // The buttons are pressed with Enter, too.
            return;
        }
        let modifiers = event.keystroke.modifiers;
        match event.keystroke.key.as_str() {
            "enter" if !modifiers.modified() => {
                self.run(false, window, cx);
                cx.stop_propagation();
            }
            "down" | "up" if self.find.focus_handle(cx).is_focused(window) => {
                let older = event.keystroke.key == "up";
                let searches = cx.state().session.searches.clone();
                let field = self.find.clone();
                field.update(cx, |field, cx| {
                    if let Some(text) = from_history(&searches, &field.text(cx).to_string(), older)
                    {
                        field.set_text(&text, window, cx);
                    }
                });
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

/// The name of a document, and why it was left alone.
type Problem = (String, String);

/// What a replacement does, in words.
fn what_changes(query: &Query, with: &str) -> String {
    let short = |text: &str| match text.char_indices().nth(60) {
        Some((end, _)) => format!("“{}…”", &text[..end]),
        None => format!("“{text}”"),
    };
    let what = match query.mode {
        Mode::Regex => format!("What matches {}", short(&query.find)),
        Mode::Text | Mode::Escapes => short(&query.find),
    };
    match with {
        "" => format!("{what} is removed."),
        with => format!("{what} becomes {}.", short(with)),
    }
}

/// What came of it.
fn outcome(replaced: usize, problems: &[Problem]) -> String {
    let replaced = format!("Replaced {}", count(replaced, "match", "matches"));
    match problems {
        [] => replaced,
        [(name, problem)] => format!("{replaced}, but {name} was left alone. {problem}"),
        [(name, problem), ..] => format!(
            "{replaced}, but {} were left alone. {name}: {problem}",
            count(problems.len(), "document", "documents")
        ),
    }
}

const DOCUMENTS: &str = "Open Documents";
const ALL_FOLDERS: &str = "All Open Folders";

fn name_of(folder: &Path) -> String {
    match folder.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => folder.to_string_lossy().into_owned(),
    }
}

/// The search before or after the one in a field.
pub fn from_history(searches: &[String], current: &str, older: bool) -> Option<String> {
    let at = searches.iter().position(|search| search == current);
    let next = match (at, older) {
        (None, true) => Some(0),
        (None, false) => None,
        (Some(at), true) => Some(at + 1),
        (Some(at), false) => at.checked_sub(1),
    }?;
    searches.get(next).cloned()
}

/// One of the small switches inside a search field.
pub fn field_toggle(
    id: &'static str,
    icon: Icon,
    label: &'static str,
    is_on: bool,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let look = if is_on {
        ui::Look::Filled
    } else {
        ui::Look::Quiet { is_on }
    };
    ui::shaped_button(id, icon, label, 26.0, look, cx)
        .role(Role::Switch)
        .aria_toggled(is_on.into())
        .rounded(px(6.0))
}

impl Render for FileSearch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        let is_running = self.running.is_some();
        let can_search = !self.find.read(cx).text(cx).is_empty();
        let can_replace = can_search && !is_running && !self.is_replacing;
        let toggles = div()
            .flex()
            .flex_none()
            .gap(px(1.0))
            .mr(px(-6.0))
            .child(
                field_toggle(
                    "files-case",
                    Icon::CaseSensitive,
                    "Match Case",
                    self.match_case,
                    cx,
                )
                .on_press(cx.listener(|this, _, _, cx| {
                    this.match_case = !this.match_case;
                    cx.notify();
                })),
            )
            .child(
                field_toggle(
                    "files-word",
                    Icon::WholeWord,
                    "Whole Words",
                    self.whole_word,
                    cx,
                )
                .on_press(cx.listener(|this, _, _, cx| {
                    this.whole_word = !this.whole_word;
                    cx.notify();
                })),
            )
            .child(
                field_toggle(
                    "files-regex",
                    Icon::Regex,
                    "Regular Expression",
                    self.is_regex,
                    cx,
                )
                .on_press(cx.listener(|this, _, _, cx| {
                    this.is_regex = !this.is_regex;
                    cx.notify();
                })),
            );
        let folders = self.folders(cx);
        let icon = match self.searches_documents(&folders) {
            true => Icon::Notebook,
            false => Icon::Folder,
        };
        let choose = cx.listener(|this, at, window, cx| this.choose_place(*at, window, cx));
        let title = self.title(&folders);
        let shown = path_text(title.clone());
        let place = ui::drop_down(
            "place",
            "Search in",
            title.clone(),
            shown,
            Some(icon),
            cx,
            choose,
        )
        // Like the fields above it.
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(9.0))
        .rounded(px(9.0));
        let place = match &self.place {
            Place::Folder(folder) => place.tooltip(ui::tooltip(readable_path(folder), None)),
            _ => place,
        };
        let form = div()
            .id("file-search")
            .flex()
            .flex_col()
            .gap(px(8.0))
            .size_full()
            .px(px(EDGE))
            // What scrolls cuts off the ring around a field at its edge.
            .pt(px(4.0))
            .pb(px(EDGE))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .text_color(skin.ink)
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|this, Run(command): &Run, window, cx| {
                if *command != Command::Cancel {
                    cx.propagate();
                    return;
                }
                let workspace = this.workspace.clone();
                window.defer(cx, move |window, cx| {
                    let _ = workspace.update(cx, |workspace, cx| workspace.focus_text(window, cx));
                });
            }))
            .child(ui::field_box(
                &self.find,
                None,
                Some(toggles.into_any_element()),
                window,
                cx,
            ))
            .child(ui::field_box(&self.replace, None, None, window, cx))
            .child(
                ui::field_box(
                    &self.files,
                    Some(Icon::File.sized(14.0).into_any_element()),
                    None,
                    window,
                    cx,
                )
                .tooltip(ui::tooltip("Such as *.txt, docs/** or !*.log", None)),
            )
            .child(place)
            .child(
                // One below the other if the sidebar is narrow.
                div()
                    .flex()
                    .flex_shrink_0()
                    .flex_wrap()
                    .gap(px(8.0))
                    .pt(px(2.0))
                    .child(if is_running {
                        ui::button("stop-search", "Stop", false, cx)
                            .flex_1()
                            .on_press(cx.listener(|this, _, _, cx| this.stop(cx)))
                    } else {
                        ui::button("start-search", "Find All", true, cx)
                            .aria_label(format!("Find All in {title}"))
                            .flex_1()
                            .in_use(can_search)
                            .on_press(
                                cx.listener(|this, _, window, cx| this.run(false, window, cx)),
                            )
                    })
                    .child(
                        ui::button("replace-in-files", "Replace All…", false, cx)
                            .aria_label(format!("Replace All in {title}…"))
                            .flex_1()
                            .in_use(can_replace)
                            .on_press(cx.listener(move |this, _, window, cx| {
                                if can_replace {
                                    this.replace_all(window, cx);
                                }
                            })),
                    ),
            )
            .children(self.problem.clone().map(|problem| {
                div()
                    .id("problem")
                    .announces(problem.clone())
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(skin.on_removed)
                    .child(problem)
            }));
        div()
            .relative()
            .size_full()
            .child(form)
            .child(scroll::bar("bar", &self.scroll).in_gap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacements_in_words() {
        let words = |query: Query, with: &str| what_changes(&query, with);
        assert_eq!(
            words(Query::text("needle"), "pin"),
            "“needle” becomes “pin”."
        );
        assert_eq!(words(Query::text("needle"), ""), "“needle” is removed.");
        assert_eq!(
            words(Query::regex(r"(\w+) "), "$1"),
            r"What matches “(\w+) ” becomes “$1”."
        );
        let long = words(Query::text("é".repeat(61)), "x");
        assert_eq!(long, format!("“{}…” becomes “x”.", "é".repeat(60)));

        let problem = |name: &str| (name.to_owned(), "It is read-only".to_owned());
        assert_eq!(outcome(1, &[]), "Replaced 1 match");
        assert_eq!(
            outcome(2, &[problem("a.txt")]),
            "Replaced 2 matches, but a.txt was left alone. It is read-only"
        );
        assert_eq!(
            outcome(0, &[problem("a.txt"), problem("b.txt")]),
            "Replaced 0 matches, but 2 documents were left alone. a.txt: It is read-only"
        );
    }

    #[test]
    fn going_through_earlier_searches() {
        let searches: Vec<String> = ["c", "b", "a"].map(String::from).into();
        let go = |current: &str, older: bool| from_history(&searches, current, older);
        assert_eq!(go("", true).as_deref(), Some("c"));
        assert_eq!(go("c", true).as_deref(), Some("b"));
        assert_eq!(go("a", true), None);
        assert_eq!(go("b", false).as_deref(), Some("c"));
        assert_eq!(go("c", false), None);
        assert_eq!(go("something new", false), None);
    }
}
