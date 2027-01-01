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
    AppContext, BorrowAppContext, Context, Entity, Focusable, IntoElement, KeyDownEvent,
    PromptLevel, Render, Role, SharedString, Task, WeakEntity, Window, div, prelude::*, px,
};
use pad_core::{
    Text,
    command::Command,
    editor::count,
    files::{self, FileMatches, Scope, Summary},
    search::{Finder, Mode, Query, Template},
    session::remember,
};

use super::{Workspace, files::open_buffer, readable_path, results::Source};
use crate::{
    assets::Icon,
    buffer::Buffer,
    editor::{EditorView, Run},
    question,
    skin::ActiveSkin,
    state::{self, AppState, State},
    ui,
};

pub struct FileSearch {
    workspace: WeakEntity<Workspace>,
    find: Entity<EditorView>,
    replace: Entity<EditorView>,
    files: Entity<EditorView>,
    match_case: bool,
    whole_word: bool,
    is_regex: bool,
    /// Only this folder instead of all that are open.
    within: Option<PathBuf>,
    /// Tells the search that is running to stop.
    cancel: Arc<AtomicBool>,
    running: Option<Task<()>>,
    /// What the results on show were searched with.
    searched: Option<Query>,
    problem: Option<SharedString>,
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
        let find = EditorView::field("Find", true, window, cx);
        let replace = EditorView::field("Replace", true, window, cx);
        let files = EditorView::field("All files, or *.txt", true, window, cx);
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
            within: None,
            cancel: Arc::default(),
            running: None,
            searched: None,
            problem: None,
            _subscriptions: subscriptions,
        }
    }

    /// Gets ready for typing what to look for.
    pub fn start(&mut self, text: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.find.update(cx, |find, cx| match text {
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
    pub fn has_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        let fields = [&self.find, &self.replace, &self.files];
        fields
            .iter()
            .any(|field| field.focus_handle(cx).is_focused(window))
    }

    pub fn look_in(&mut self, folder: PathBuf, _: &mut Window, cx: &mut Context<Self>) {
        self.within = Some(folder);
        cx.notify();
    }

    /// Searches for a text right away.
    pub fn look_for(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.start(Some(text.to_owned()), window, cx);
        self.is_regex = false;
        self.run(false, window, cx);
    }

    fn query(&self, cx: &gpui::App) -> Query {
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

    /// Searches, and then asks whether to replace if that is what was wanted.
    fn run(&mut self, then_replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query(cx);
        if query.find.is_empty() {
            return;
        }
        let finder = match Finder::new(&query) {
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
        self.searched = Some(query.clone());
        cx.update_global(|state: &mut State, _| {
            remember(&mut state.session.searches, query.find.clone(), 50);
        });
        let Ok((folders, buffers, results)) = self.workspace.update(cx, |workspace, cx| {
            let buffers: Vec<Entity<Buffer>> = workspace
                .tabs
                .iter()
                .filter_map(|tab| tab.buffer().cloned())
                .collect();
            let results = workspace.show_results(cx);
            (workspace.folders.clone(), buffers, results)
        }) else {
            return;
        };
        results.update(cx, |results, cx| results.begin(cx));

        let settings = cx.settings();
        let scope = Scope {
            folders: match &self.within {
                Some(folder) => vec![folder.clone()],
                None => folders,
            },
            files: self.files.read(cx).text(cx).to_string(),
            skip_ignored: !settings.search_ignored_files,
            include_hidden: settings.search_hidden_files,
        };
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
        // Notes are in no folder, and without a folder the open documents are
        // all there is to search.
        let searches_folders = !scope.folders.is_empty();
        let others: Vec<(Entity<Buffer>, Text)> = buffers
            .iter()
            .filter(|buffer| !searches_folders || buffer.read(cx).path.is_none())
            .filter(|_| self.within.is_none())
            .map(|buffer| (buffer.clone(), buffer.read(cx).document.text().clone()))
            .collect();

        let (batch, cancel) = (Batch::default(), self.cancel.clone());
        let is_done = Arc::new(AtomicBool::new(false));
        let work = cx.background_spawn({
            let (batch, cancel, is_done) = (batch.clone(), cancel.clone(), is_done.clone());
            let texts: Vec<Text> = others.iter().map(|(_, text)| text.clone()).collect();
            async move {
                let mut in_buffers = Vec::new();
                let mut problem = None;
                for text in &texts {
                    match files::search_text(&finder, &text.to_string(), 100_000) {
                        Ok(lines) => in_buffers.push(lines),
                        Err(message) => {
                            in_buffers.push(Vec::new());
                            problem = Some(message);
                        }
                    }
                }
                let mut summary = if searches_folders {
                    files::search(
                        &scope,
                        &finder,
                        &cancel,
                        &|path: &Path| open.get(path).map(ToString::to_string),
                        &|found| batch.lock().unwrap().push(found),
                    )
                } else {
                    Summary::default()
                };
                summary.files_searched += texts.len();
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
                results.update(cx, |results, cx| results.add_files(found, cx));
            }
            let (summary, in_buffers) = work.await;
            results.update(cx, |results, cx| {
                results.add_files(take(), cx);
                for ((buffer, _), lines) in others.iter().zip(in_buffers) {
                    results.add_buffer(buffer, lines, cx);
                }
                results.finish(summary, cx);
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

    /// Replaces in every file that is listed.
    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_none() && self.searched.as_ref() == Some(&self.query(cx)) {
            self.ask_to_replace(window, cx);
        } else {
            self.run(true, window, cx);
        }
    }

    fn ask_to_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.searched.clone() else {
            return;
        };
        let with = self.replace.read(cx).text(cx).to_string();
        let Ok(results) = self
            .workspace
            .read_with(cx, |workspace, _| workspace.results.clone())
        else {
            return;
        };
        let (sources, matches) = {
            let results = results.read(cx);
            let sources: Vec<Source> = results
                .groups
                .iter()
                .map(|group| group.source.clone())
                .collect();
            (sources, results.matches())
        };
        if sources.is_empty() {
            self.problem = Some("Nothing was found to replace".into());
            cx.notify();
            return;
        }
        let keeps_versions = cx.settings().keep_versions;
        let answer = question::ask(
            PromptLevel::Warning,
            &format!(
                "Replace {} in {}?",
                count(matches, "match", "matches"),
                count(sources.len(), "document", "documents")
            ),
            if keeps_versions {
                "Files that are not open are saved right away. How they were is kept under Older \
                 Versions."
            } else {
                "Files that are not open are saved right away, and this cannot be undone for them."
            },
            &["Replace All", "Cancel"],
            window,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Some(0) {
                return;
            }
            let Ok(work) = this.update(cx, |this, cx| this.replace_in(sources, query, with, cx))
            else {
                return;
            };
            let (replaced, problems) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.searched = None;
                let message = match problems.first() {
                    Some(problem) => format!("Replaced {replaced}, but {problem}"),
                    None => format!("Replaced {replaced}"),
                };
                let failed = !problems.is_empty();
                let _ = this.workspace.update(cx, |workspace, cx| {
                    workspace.say(message, failed, cx);
                    workspace.check_files(cx);
                });
            });
        })
        .detach();
    }

    /// Replaces in documents that are open, where it can be undone, and then in
    /// files. Gives what was replaced and what went wrong.
    fn replace_in(
        &mut self,
        sources: Vec<Source>,
        query: Query,
        with: String,
        cx: &mut Context<Self>,
    ) -> Task<(String, Vec<String>)> {
        let mut problems = Vec::new();
        let Ok(finder) = Finder::new(&query) else {
            return Task::ready((count(0, "match", "matches"), problems));
        };
        let mut replaced = 0;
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
                    return Err(format!("{} is read-only", buffer.name()));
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
                Err(problem) => problems.push(problem),
            }
        }
        let versions = cx
            .settings()
            .keep_versions
            .then(|| cx.state().versions.clone());
        let work = async move {
            for path in files {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if let Some(versions) = &versions {
                    let _ = versions.record_file(&path);
                }
                match files::replace_in_file(&path, &finder, &with, false) {
                    Ok(number) => replaced += number,
                    Err(problem) => {
                        problems.push(format!("{name} could not be changed: {problem}"))
                    }
                }
            }
            (count(replaced, "match", "matches"), problems)
        };
        state::see_through(work, cx)
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
    cx: &gpui::App,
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
                .on_click(cx.listener(|this, _, _, cx| {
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
                .on_click(cx.listener(|this, _, _, cx| {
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
                .on_click(cx.listener(|this, _, _, cx| {
                    this.is_regex = !this.is_regex;
                    cx.notify();
                })),
            );
        let (folders, has_folder) = self
            .workspace
            .read_with(cx, |workspace, _| {
                let folders = &workspace.folders;
                (folders.len(), !folders.is_empty())
            })
            .unwrap_or((0, false));
        let place = match &self.within {
            Some(folder) => format!("In {}", readable_path(folder)),
            None if folders > 1 => "In all open folders".to_owned(),
            None if has_folder => "In the open folder".to_owned(),
            None => "In open documents. Open a folder to search all of it".to_owned(),
        };
        div()
            .id("file-search")
            .flex()
            .flex_col()
            .gap(px(8.0))
            .size_full()
            .px(px(12.0))
            .overflow_y_scroll()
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
                "Find",
                None,
                Some(toggles.into_any_element()),
                window,
                cx,
            ))
            .child(ui::field_box(
                &self.replace,
                "Replace with",
                None,
                None,
                window,
                cx,
            ))
            .child(
                ui::field_box(
                    &self.files,
                    "File names to search in",
                    Some(Icon::File.sized(14.0).into_any_element()),
                    None,
                    window,
                    cx,
                )
                .tooltip(ui::tooltip("Such as *.txt, docs/** or !*.log", None)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.0))
                    .text_color(skin.ink_soft)
                    .child(div().min_w_0().child(place))
                    .when(self.within.is_some(), |this| {
                        this.child(
                            ui::icon_button(
                                "search-everywhere",
                                Icon::Close,
                                "Search All Folders",
                                20.0,
                                false,
                                cx,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.within = None;
                                cx.notify();
                            })),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .pt(px(2.0))
                    .child(if is_running {
                        ui::button("stop-search", "Stop", false, cx)
                            .flex_1()
                            .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
                    } else {
                        ui::button("start-search", "Find All", true, cx)
                            .flex_1()
                            .when(!can_search, |this| this.opacity(0.5))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.run(false, window, cx)),
                            )
                    })
                    .child(
                        ui::button("replace-in-files", "Replace All…", false, cx)
                            .flex_1()
                            .when(!can_search || is_running, |this| this.opacity(0.5))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.running.is_none() {
                                    this.replace_all(window, cx);
                                }
                            })),
                    ),
            )
            .children(self.problem.clone().map(|problem| {
                div()
                    .text_size(px(12.0))
                    .text_color(skin.on_removed)
                    .child(problem)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
