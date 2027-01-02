//! The box in the middle of the window that finds commands, files, symbols and
//! lines, and that every choice from a list is made with.

use std::{
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

use gpui::{
    AnyElement, App, AppContext, BorrowAppContext, Context, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, HighlightStyle, IntoElement, KeyDownEvent, MouseButton, Render, Role,
    ScrollStrategy, SharedString, StyledText, Task, UniformListScrollHandle, WeakEntity, Window,
    deferred, div, prelude::*, px, uniform_list,
};
use jotnib_core::{
    LineEnding, Selections,
    command::Command,
    document::Indent,
    editor::{Times, count, grouped},
    files::Scope,
    fuzzy::{self, Fit},
    inspect,
    session::remember,
    snippets::Snippet,
    stats::{Stats, Sum, readable},
    storage::Version,
};

use crate::{
    assets::Icon,
    buffer::Buffer,
    commands,
    editor::{Chosen, EditorView, Run, ViewEvent, put_on_clipboard},
    frame, macros,
    menu::Closed,
    paths::{path_text, readable_path},
    scripts, scroll,
    skin::{self, ActiveSkin, Skin},
    state::{AppState, State, update_settings},
    ui::{self, Named, Shortened, Spoken, Watched},
    workspace::{Workspace, file_icon},
};

/// What can be seen at the bottom, in words.
const HINTS: &str = "Start with an at sign for a symbol, a colon for a line, \
                     or a number sign for text in files";

/// What the box is open for.
#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    /// Commands first, then files.
    Commands,
    /// Files first, then commands.
    Files,
    Line,
    Symbols,
    Languages,
    Encodings,
    LineEndings,
    Indents,
    Themes,
    Versions,
    Statistics,
    Characters,
    Snippets,
    /// What was copied before.
    Clips,
    PlayMacro,
    SaveMacro,
    Rename(PathBuf),
    NewFile(PathBuf),
    NewFolder(PathBuf),
}

impl Mode {
    fn placeholder(&self) -> &'static str {
        match self {
            Self::Commands => "Type a command or a file name",
            Self::Files => "Type a file name or a command",
            Self::Line => "Line, or line:column",
            Self::Symbols => "Go to a symbol in this document",
            Self::Languages => "Show as which language?",
            Self::Encodings => "Which text encoding?",
            Self::LineEndings => "Which line endings?",
            Self::Indents => "Indent with what?",
            Self::Themes => "Which theme?",
            Self::Versions => "Which older version?",
            Self::Statistics => "Statistics",
            Self::Characters => "Characters",
            Self::Snippets => "Which snippet?",
            Self::Clips => "Paste which copy?",
            Self::PlayMacro => "How many times?",
            Self::SaveMacro => "Name of the macro",
            Self::Rename(_) => "New name",
            Self::NewFile(_) => "Name of the new file",
            Self::NewFolder(_) => "Name of the new folder",
        }
    }

    /// What the box is called when it opens. Its field says what to type.
    fn title(&self) -> &'static str {
        match self {
            Self::Commands | Self::Files => "Commands and files",
            Self::Line => "Go to line",
            Self::Symbols => "Go to symbol",
            Self::Languages => "Language",
            Self::Encodings => "Text encoding",
            Self::LineEndings => "Line endings",
            Self::Indents => "Indentation",
            Self::Themes => "Theme",
            Self::Versions => "Older versions",
            Self::Statistics => "Statistics",
            Self::Characters => "Characters",
            Self::Snippets => "Insert snippet",
            Self::Clips => "Paste from history",
            Self::PlayMacro => "Play macro many times",
            Self::SaveMacro => "Save macro",
            Self::Rename(_) => "Rename",
            Self::NewFile(_) => "New file",
            Self::NewFolder(_) => "New folder",
        }
    }

    /// What to know about a question before answering it.
    fn explanation(&self) -> Option<String> {
        let name = |path: &Path| match path.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => path.display().to_string(),
        };
        Some(match self {
            Self::PlayMacro => "Leave it empty to play to the end of the text".to_owned(),
            Self::SaveMacro => "It will be in the menu under Tools › Saved Macros".to_owned(),
            Self::Rename(path) => format!("Renames “{}”", name(path)),
            Self::NewFile(folder) => format!("A new file in “{}”", name(folder)),
            Self::NewFolder(folder) => format!("A new folder in “{}”", name(folder)),
            _ => return None,
        })
    }

    /// Whether what is typed is the answer, rather than a filter for a list.
    fn is_question(&self) -> bool {
        matches!(
            self,
            Self::PlayMacro
                | Self::SaveMacro
                | Self::Rename(_)
                | Self::NewFile(_)
                | Self::NewFolder(_)
        )
    }
}

type Act = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

/// One line to choose.
#[derive(Clone)]
struct Item {
    title: SharedString,
    /// The parts of the title that match what was typed, and how well.
    ranges: Vec<Range<usize>>,
    fit: Fit,
    detail: SharedString,
    /// Whether the detail is where a file is.
    is_path: bool,
    keys: Option<String>,
    icon: Option<Icon>,
    is_current: bool,
    act: Act,
}

impl Item {
    fn new(
        title: impl Into<SharedString>,
        act: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            ranges: Vec::new(),
            fit: Fit::default(),
            detail: SharedString::default(),
            is_path: false,
            keys: None,
            icon: None,
            is_current: false,
            act: Rc::new(act),
        }
    }

    fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = detail.into();
        self
    }

    fn folder(mut self, folder: String) -> Self {
        self.is_path = true;
        self.detail(folder)
    }

    fn current(mut self, is_current: bool) -> Self {
        self.is_current = is_current;
        self
    }

    /// Everything that its row shows.
    fn spoken(&self) -> String {
        let keys = self.keys.as_deref().map(ui::spoken_keys);
        let current = self.is_current.then(|| "Current".to_owned());
        let all = [self.title.to_string(), self.detail.to_string()];
        let all = all.into_iter().chain(current).chain(keys);
        all.filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
}

/// How things were before something was tried out.
enum Before {
    Theme,
    Place {
        view: Entity<EditorView>,
        selections: Selections,
        top: (usize, f32),
    },
}

pub struct Palette {
    workspace: WeakEntity<Workspace>,
    mode: Mode,
    field: Entity<EditorView>,
    items: Vec<Item>,
    chosen: usize,
    scroll: UniformListScrollHandle,
    /// Files in the open folders, as they are found.
    files: Arc<[PathBuf]>,
    roots: Vec<PathBuf>,
    listing: Option<Task<()>>,
    cancel: Arc<AtomicBool>,
    versions: Vec<Version>,
    statistics: Option<(Stats, Option<Sum>, bool)>,
    before: Option<Before>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl EventEmitter<Closed> for Palette {}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Drop for Palette {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

const ROW: f32 = 40.0;
const WIDTH: f32 = 620.0;

impl Palette {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = mode.placeholder();
        let field = EditorView::field(name, name, false, window, cx);
        let subscriptions = vec![
            cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
                ViewEvent::Edited => {
                    this.chosen = 0;
                    this.refresh(window, cx);
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    this.try_out(window, cx);
                }
                _ => cx.notify(),
            }),
            cx.on_blur(&field.focus_handle(cx), window, |this, window, cx| {
                // Another window in front is no reason to close.
                if window.is_window_active() {
                    this.cancel(window, cx);
                }
            }),
        ];
        Self {
            workspace,
            mode,
            field,
            items: Vec::new(),
            chosen: 0,
            scroll: UniformListScrollHandle::new(),
            files: Arc::new([]),
            roots: Vec::new(),
            listing: None,
            cancel: Arc::default(),
            versions: Vec::new(),
            statistics: None,
            before: None,
            _subscriptions: subscriptions,
        }
    }

    /// Gathers what there is to choose from, once the window can be asked.
    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        self.roots = workspace.read(cx).folders.clone();
        let text = match &self.mode {
            Mode::Rename(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            _ => None,
        };
        if let Some(text) = text {
            self.field
                .update(cx, |field, cx| field.set_text(&text, window, cx));
            // The ending usually stays.
            if matches!(self.mode, Mode::Rename(_))
                && let Some(dot) = text.rfind('.').filter(|dot| *dot > 0)
            {
                let stem = Selections::single(jotnib_core::Selection::new(0, dot));
                self.field
                    .update(cx, |field, cx| field.select(stem, window, cx));
            }
        }
        match &self.mode {
            Mode::Commands | Mode::Files => self.list_files(cx),
            Mode::Versions => {
                let path = workspace
                    .read(cx)
                    .active_buffer()
                    .and_then(|buffer| buffer.read(cx).path.clone());
                if let Some(path) = path {
                    let versions = cx.state().versions.clone();
                    self.versions = versions.list(&path);
                }
            }
            Mode::Statistics => self.count_up(cx),
            _ => {}
        }
        self.refresh(window, cx);
        if let Some(current) = self.items.iter().position(|item| item.is_current) {
            self.chosen = current;
            self.scroll.scroll_to_item(current, ScrollStrategy::Center);
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.field.read(cx).text(cx).to_string()
    }

    /// Lists the files of the open folders in the background.
    fn list_files(&mut self, cx: &mut Context<Self>) {
        if self.roots.is_empty() {
            return;
        }
        let settings = cx.settings();
        let scope = Scope {
            folders: self.roots.clone(),
            skip_ignored: !settings.search_ignored_files,
            include_hidden: settings.search_hidden_files,
            ..Scope::default()
        };
        let cancel = self.cancel.clone();
        let work = cx.background_spawn(async move { scope.list(&cancel, 200_000) });
        self.listing = Some(cx.spawn(async move |this, cx| {
            let files = work.await;
            let _ = this.update(cx, |this, cx| {
                this.files = files.into();
                this.listing = None;
                this.collect(cx);
            });
        }));
    }

    /// Counts words and everything else, of what is selected if something is.
    fn count_up(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self
            .workspace
            .upgrade()
            .and_then(|workspace| workspace.read(cx).active_view(cx))
        else {
            return;
        };
        let (text, selections) = {
            let view = view.read(cx);
            (view.text(cx), view.selections().clone())
        };
        let work = cx.background_spawn(async move {
            let is_part = selections.has_ranges();
            let pieces: Vec<String> = if is_part {
                selections
                    .iter()
                    .filter(|selection| !selection.is_empty())
                    .map(|selection| text.slice(selection.range()).into_owned())
                    .collect()
            } else {
                vec![text.to_string()]
            };
            let stats = Stats::of(pieces.iter().map(String::as_str));
            let sum = Sum::of(pieces.iter().flat_map(|piece| piece.lines()));
            (stats, sum, is_part)
        });
        self.listing = Some(cx.spawn(async move |this, cx| {
            let statistics = work.await;
            let _ = this.update(cx, |this, cx| {
                this.statistics = Some(statistics);
                this.listing = None;
                this.collect(cx);
            });
        }));
    }

    // ----- what there is to choose ---------------------------------------------------------

    pub fn refresh(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.collect(cx);
    }

    fn collect(&mut self, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        // A sign at the start says what is looked for.
        let (mode, query) = match (&self.mode, typed.chars().next()) {
            (Mode::Commands | Mode::Files, Some('@')) => (Mode::Symbols, typed[1..].to_owned()),
            (Mode::Commands | Mode::Files, Some(':')) => (Mode::Line, typed[1..].to_owned()),
            (Mode::Commands | Mode::Files, Some('#')) => {
                self.items = find_items(typed[1..].trim());
                self.chosen = 0;
                cx.notify();
                return;
            }
            (mode, _) => (mode.clone(), typed),
        };
        let query = query.trim().to_owned();
        self.items = match &mode {
            Mode::Commands => {
                let mut items = command_items(&query, cx);
                if !query.is_empty() {
                    items.extend(self.file_items(&query, 50, cx));
                }
                fuzzy::leave_out_scattered(&mut items, |item| item.fit);
                items
            }
            Mode::Files => {
                let mut items = self.file_items(&query, 200, cx);
                if !query.is_empty() {
                    items.extend(command_items(&query, cx).into_iter().take(20));
                }
                fuzzy::leave_out_scattered(&mut items, |item| item.fit);
                items
            }
            Mode::Line => self.line_items(&query, cx),
            Mode::Symbols => self.symbol_items(&query, cx),
            Mode::Languages => matching(self.language_items(cx), &query),
            Mode::Encodings => matching(self.encoding_items(cx), &query),
            Mode::LineEndings => matching(self.line_ending_items(cx), &query),
            Mode::Indents => matching(self.indent_items(cx), &query),
            Mode::Themes => matching(theme_items(cx), &query),
            Mode::Versions => matching(self.version_items(), &query),
            Mode::Statistics => matching(self.statistic_items(), &query),
            Mode::Characters => matching(self.character_items(cx), &query),
            Mode::Snippets => matching(self.snippet_items(cx), &query),
            Mode::Clips => matching(clip_items(cx), &query),
            Mode::PlayMacro
            | Mode::SaveMacro
            | Mode::Rename(_)
            | Mode::NewFile(_)
            | Mode::NewFolder(_) => Vec::new(),
        };
        self.chosen = self.chosen.min(self.items.len().saturating_sub(1));
        cx.notify();
    }

    fn file_items(&self, query: &str, limit: usize, cx: &App) -> Vec<Item> {
        let item = |path: &Path| {
            let root = self.roots.iter().find(|root| path.starts_with(root));
            let shown = match root {
                Some(root) => path
                    .strip_prefix(root)
                    .unwrap_or(path)
                    .display()
                    .to_string(),
                None => readable_path(path),
            };
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let folder = shown
                .strip_suffix(&name)
                .unwrap_or_default()
                .trim_end_matches(['/', '\\'])
                .to_owned();
            let icon = file_icon(&name);
            let path = path.to_owned();
            Item::new(name, move |workspace, window, cx| {
                workspace.open_path(path.clone(), None, window, cx);
            })
            .folder(folder)
            .icon(icon)
        };
        let recent = &cx.state().session.recent_files;
        if query.is_empty() {
            return recent.iter().take(limit).map(|path| item(path)).collect();
        }
        // Recent ones first, as they are the likeliest.
        let mut all: Vec<&PathBuf> = recent.iter().collect();
        let known: std::collections::HashSet<&PathBuf> = recent.iter().collect();
        all.extend(self.files.iter().filter(|path| !known.contains(path)));
        let names: Vec<(String, &PathBuf)> = all
            .into_iter()
            .map(|path| {
                let root = self.roots.iter().find(|root| path.starts_with(root));
                let shown = root.and_then(|root| path.strip_prefix(root).ok());
                (shown.unwrap_or(path).to_string_lossy().into_owned(), path)
            })
            .collect();
        fuzzy::rank(query, names.iter(), |(name, _)| name.as_str(), limit)
            .into_iter()
            .map(|((shown, path), found)| {
                let mut item = item(path);
                item.fit = found.fit;
                // What matched in the path, as far as it is in the name.
                let start = shown.len() - item.title.len().min(shown.len());
                item.ranges = found
                    .ranges
                    .iter()
                    .filter(|range| range.start >= start)
                    .map(|range| range.start - start..range.end - start)
                    .collect();
                item
            })
            .collect()
    }

    fn view(&self, cx: &App) -> Option<Entity<EditorView>> {
        self.workspace.upgrade()?.read(cx).active_view(cx)
    }

    fn buffer(&self, cx: &App) -> Option<Entity<Buffer>> {
        Some(self.view(cx)?.read(cx).buffer.clone())
    }

    fn line_items(&self, query: &str, cx: &App) -> Vec<Item> {
        let Some(view) = self.view(cx) else {
            return vec![nothing("Nothing is open")];
        };
        let text = view.read(cx).text(cx);
        let lines = text.line_count();
        let mut parts = query.split([':', ',', '.', ' ']).map(str::trim);
        let line = parts.next().and_then(|part| part.parse::<usize>().ok());
        let column = parts.next().and_then(|part| part.parse::<usize>().ok());
        let Some(line) = line else {
            let head = view.read(cx).selections().primary().head;
            return vec![nothing(format!(
                "Line {} of {}. Type a number to go there",
                grouped(text.line_of(head) + 1),
                grouped(lines)
            ))];
        };
        let target = line.clamp(1, lines);
        let preview: String = text.line(target - 1).trim().chars().take(80).collect();
        let title = match column {
            Some(column) => format!("Go to line {}, column {column}", grouped(target)),
            None => format!("Go to line {}", grouped(target)),
        };
        vec![
            Item::new(title, move |workspace, window, cx| {
                let there = crate::workspace::GoTo::Line(target, column.unwrap_or(1));
                workspace.go_there(Some(there), window, cx);
            })
            .detail(preview),
        ]
    }

    fn symbol_items(&self, query: &str, cx: &App) -> Vec<Item> {
        let Some(buffer) = self.buffer(cx) else {
            return vec![nothing("Nothing is open")];
        };
        let symbols = buffer.read(cx).symbols.clone();
        if symbols.is_empty() {
            return vec![nothing("Nothing to list in this document")];
        }
        let item = |index: usize, ranges: Vec<Range<usize>>| {
            let symbol = &symbols[index];
            let offset = symbol.offset;
            let length = symbol.name.len();
            let mut item = Item::new(symbol.name.clone(), move |workspace, window, cx| {
                let there = crate::workspace::GoTo::Range(offset..offset + length);
                workspace.go_there(Some(there), window, cx);
            })
            .detail(format!(
                "{}, line {}",
                symbol.kind.label(),
                grouped(symbol.line + 1)
            ));
            item.ranges = ranges;
            item
        };
        if query.is_empty() {
            return (0..symbols.len())
                .map(|index| item(index, Vec::new()))
                .collect();
        }
        let names: Vec<(usize, &str)> = symbols
            .iter()
            .enumerate()
            .map(|(index, symbol)| (index, symbol.name.as_str()))
            .collect();
        fuzzy::rank(query, names.iter(), |(_, name)| *name, 500)
            .into_iter()
            .map(|((index, _), found)| item(*index, found.ranges))
            .collect()
    }

    fn language_items(&self, cx: &App) -> Vec<Item> {
        let Some(buffer) = self.buffer(cx) else {
            return Vec::new();
        };
        let current = buffer.read(cx).document.language().id.clone();
        let registry = cx.state().registry.clone();
        let mut languages: Vec<(String, String)> = registry
            .list()
            .map(|(id, name)| (id.to_owned(), name.to_owned()))
            .collect();
        languages.sort_by_key(|(_, name)| name.to_lowercase());
        languages.insert(0, ("text".to_owned(), "Plain Text".to_owned()));
        languages
            .into_iter()
            .map(|(id, name)| {
                let endings = registry.extensions(&id);
                let detail: Vec<String> = endings
                    .iter()
                    .take(4)
                    .map(|ending| format!(".{ending}"))
                    .collect();
                let is_current = id == current;
                let buffer = buffer.clone();
                Item::new(name, move |_, _, cx| {
                    let Some(language) = cx.state().registry.by_name(&id) else {
                        return;
                    };
                    buffer.update(cx, |buffer, cx| buffer.choose_language(language, cx));
                })
                .detail(detail.join("  "))
                .current(is_current)
            })
            .collect()
    }

    fn encoding_items(&self, cx: &App) -> Vec<Item> {
        let Some(buffer) = self.buffer(cx) else {
            return Vec::new();
        };
        let current = buffer.read(cx).document.encoding();
        let mut items = Vec::new();
        for (_, encodings) in jotnib_core::encoding::groups() {
            for encoding in encodings {
                let buffer = buffer.clone();
                let (title, name) = (encoding.label(), encoding.name());
                items.push(
                    Item::new(title, move |workspace, window, cx| {
                        workspace.choose_encoding(buffer.clone(), encoding, window, cx);
                    })
                    .detail(if name == title { "" } else { name })
                    .current(encoding == current),
                );
            }
        }
        items
    }

    fn line_ending_items(&self, cx: &App) -> Vec<Item> {
        let Some(buffer) = self.buffer(cx) else {
            return Vec::new();
        };
        let current = buffer.read(cx).document.line_ending();
        let counts = buffer.read(cx).document.line_endings();
        [
            (LineEnding::Lf, "LF", "macOS and Linux"),
            (LineEnding::CrLf, "CRLF", "Windows"),
            (LineEnding::Cr, "CR", "Mac OS 9 and before"),
        ]
        .into_iter()
        .map(|(ending, name, who)| {
            let number = counts.count(ending);
            let detail = match number {
                0 => who.to_owned(),
                number => format!("{who}, {} here", count(number, "line", "lines")),
            };
            Item::new(name, move |workspace, window, cx| {
                if let Some(view) = workspace.active_view(cx) {
                    let command = Command::ConvertLineEndings(ending);
                    view.update(cx, |view, cx| view.run(&command, window, cx));
                }
            })
            .detail(detail)
            .current(ending == current)
        })
        .collect()
    }

    fn indent_items(&self, cx: &App) -> Vec<Item> {
        let Some(buffer) = self.buffer(cx) else {
            return Vec::new();
        };
        let current = buffer.read(cx).document.indent();
        let mut items = Vec::new();
        for (tabs, name) in [(false, "Spaces"), (true, "Tabs")] {
            for width in [2, 3, 4, 8] {
                let indent = Indent { width, tabs };
                let buffer = buffer.clone();
                let detail = if tabs {
                    format!("Shown {width} characters wide")
                } else {
                    format!("{width} for each level")
                };
                items.push(
                    Item::new(format!("{name}: {width}"), move |_, _, cx| {
                        buffer.update(cx, |buffer, cx| {
                            buffer.document.set_indent(indent);
                            cx.notify();
                        });
                    })
                    .detail(detail)
                    .current(indent == current),
                );
            }
        }
        let run = |title: &'static str, id: &'static str| {
            Item::new(title, move |_, window, cx| {
                if let Some(entry) = commands::find(id) {
                    window.dispatch_action(entry.what.action(), cx);
                }
            })
            .detail("Changes the text")
        };
        items.push(run("Turn indentation into spaces", "indent-to-spaces"));
        items.push(run("Turn indentation into tabs", "spaces-to-tabs"));
        items
    }

    fn version_items(&self) -> Vec<Item> {
        if self.versions.is_empty() {
            return vec![nothing(
                "No older versions yet. One is kept each time this file is saved",
            )];
        }
        self.versions
            .iter()
            .map(|version| {
                let path = version.path.clone();
                let when = readable_time(version.time);
                let title = when.clone();
                Item::new(when, move |workspace, window, cx| {
                    workspace.compare_with_version(path.clone(), &title, window, cx);
                })
                .detail(readable_size(version.length))
                .icon(Icon::History)
            })
            .collect()
    }

    fn statistic_items(&self) -> Vec<Item> {
        let Some((stats, sum, is_part)) = &self.statistics else {
            return vec![nothing("Counting…")];
        };
        let copied = |title: &str, value: String| {
            let text = value.clone();
            Item::new(title.to_owned(), move |workspace, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                workspace.say(format!("Copied {text}"), false, cx);
            })
            .detail(value)
        };
        let minutes = stats.reading_minutes();
        let time = if minutes < 1.0 {
            "less than a minute".to_owned()
        } else {
            count(minutes.round() as usize, "minute", "minutes")
        };
        let mut items = vec![
            copied("Characters", grouped(stats.characters)),
            copied("Characters without spaces", grouped(stats.letters)),
            copied("Words", grouped(stats.words)),
            copied("Lines", grouped(stats.lines)),
            copied("Paragraphs", grouped(stats.paragraphs)),
            copied("Bytes in UTF-8", grouped(stats.bytes)),
            copied("Time to read", time),
        ];
        if let Some(sum) = sum {
            items.extend([
                copied("Numbers", grouped(sum.count)),
                copied("Sum", readable(sum.total)),
                copied("Average", readable(sum.average())),
                copied("Smallest", readable(sum.smallest)),
                copied("Largest", readable(sum.largest)),
            ]);
        }
        if *is_part {
            for item in &mut items {
                item.title = format!("{} selected", item.title).into();
            }
        }
        items
    }

    /// The characters at the caret or in the selection, and below them
    /// everything in the document that deserves a second look.
    fn character_items(&self, cx: &App) -> Vec<Item> {
        let Some(view) = self.view(cx) else {
            return Vec::new();
        };
        let text = view.read(cx).text(cx);
        let selection = view.read(cx).selections().primary();
        let start = selection.start();
        let end = if selection.is_empty() {
            text.next_grapheme(start)
        } else {
            selection.end()
        };
        let mut items = Vec::new();
        for c in text.chars_from(start).take(40) {
            if items.iter().map(|(length, _)| length).sum::<usize>() >= end - start {
                break;
            }
            let code = format!("U+{:04X}", c as u32);
            let name = match (inspect::name(c), inspect::looks_like(c)) {
                (Some(name), _) => ui::capitalized(name),
                (None, Some(latin)) => format!("{}, looks like {latin}", inspect::kind(c)),
                (None, None) => inspect::kind(c).to_owned(),
            };
            let shown = match inspect::picture(c) {
                Some(picture) => format!("{picture}   {code}"),
                None => code.clone(),
            };
            let copied = code.clone();
            let item = Item::new(shown, move |workspace, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()));
                workspace.say(format!("Copied {copied}"), false, cx);
            })
            .detail(name);
            items.push((c.len_utf8(), item));
        }
        let mut items: Vec<Item> = items.into_iter().map(|(_, item)| item).collect();

        let findings = inspect::findings(&text.to_string(), 2000);
        if !findings.is_empty() {
            let number = count(findings.len(), "character", "characters");
            items.push(
                Item::new(format!("Clean up {number}"), |workspace, window, cx| {
                    workspace.clean_up(window, cx);
                })
                .detail("Invisible and lookalike characters")
                .icon(Icon::Check),
            );
        }
        for finding in findings.into_iter().take(200) {
            let c = finding.character;
            let line = text.line_of(finding.range.start) + 1;
            let what = match (finding.concern, inspect::looks_like(c)) {
                (inspect::Concern::Lookalike, Some(latin)) => {
                    format!("“{c}” is a {}, not {latin}", inspect::kind(c))
                }
                _ => {
                    let name = inspect::name(c).unwrap_or("invisible character");
                    format!("U+{:04X} {name}", c as u32)
                }
            };
            let range = finding.range.clone();
            items.push(
                Item::new(what, move |workspace, window, cx| {
                    workspace.go_to(range.clone(), window, cx);
                })
                .detail(format!("Line {}", grouped(line)))
                .icon(Icon::Alert),
            );
        }
        items
    }

    fn snippet_items(&self, cx: &App) -> Vec<Item> {
        let Some(buffer) = self.buffer(cx) else {
            return Vec::new();
        };
        let language = buffer.read(cx).document.language().id.clone();
        cx.state()
            .snippets
            .iter()
            .filter(|snippet| snippet.fits(&language))
            .map(|snippet: &Snippet| {
                let text = snippet.text.clone();
                let detail = match &snippet.trigger {
                    Some(trigger) => format!("{trigger}, then Tab"),
                    None => String::new(),
                };
                Item::new(snippet.name.clone(), move |workspace, window, cx| {
                    if let Some(view) = workspace.active_view(cx) {
                        view.update(cx, |view, cx| view.insert_snippet(&text, 0, window, cx));
                    }
                })
                .detail(detail)
            })
            .collect()
    }

    // ----- choosing ---------------------------------------------------------------------------

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.items.len() as isize;
        if count == 0 {
            return;
        }
        let next = self.chosen as isize + by;
        self.chosen = if by.abs() == 1 {
            next.rem_euclid(count) as usize
        } else {
            next.clamp(0, count - 1) as usize
        };
        self.scroll
            .scroll_to_item(self.chosen, ScrollStrategy::Nearest);
        self.try_out(window, cx);
        cx.notify();
    }

    /// Shows what a theme looks like, or the place that would be gone to,
    /// before it is chosen.
    fn try_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed(cx);
        let goes_somewhere = matches!(self.mode, Mode::Symbols | Mode::Line)
            || (matches!(self.mode, Mode::Commands | Mode::Files)
                && typed.len() > 1
                && typed.starts_with(['@', ':']));
        let Some(item) = self.items.get(self.chosen).cloned() else {
            return;
        };
        if self.mode == Mode::Themes {
            self.before.get_or_insert(Before::Theme);
            let state = cx.state();
            let theme = state.themes.iter().find(|theme| theme.name == *item.title);
            if let Some(theme) = theme.cloned() {
                let is_ruled = cx.settings().ruled_paper;
                skin::set(skin::Skin::new(&theme, is_ruled), cx);
                cx.refresh_windows();
            }
        } else if goes_somewhere && let Some(view) = self.view(cx) {
            if self.before.is_none() {
                let (selections, top) = {
                    let view = view.read(cx);
                    (view.selections().clone(), view.top_line(cx))
                };
                self.before = Some(Before::Place {
                    view,
                    selections,
                    top,
                });
            }
            let workspace = self.workspace.clone();
            window.defer(cx, move |window, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.only_looking(|workspace, cx| (item.act)(workspace, window, cx), cx);
                });
            });
        }
    }

    /// Puts things back to how they were before trying something out.
    pub fn undo_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.before.take() {
            Some(Before::Theme) => crate::state::apply_theme(window.appearance(), cx),
            Some(Before::Place {
                view,
                selections,
                top,
            }) => view.update(cx, |view, cx| {
                view.select(selections, window, cx);
                view.set_top_line(top, cx);
            }),
            None => {}
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.undo_preview(window, cx);
        cx.emit(Closed);
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode.is_question() {
            self.answer(window, cx);
            return;
        }
        let Some(item) = self.items.get(self.chosen).cloned() else {
            return;
        };
        // Going somewhere starts from where it was, so that going back leads
        // there.
        self.undo_preview(window, cx);
        cx.emit(Closed);
        let workspace = self.workspace.clone();
        // Once the focus is back in the text.
        window.defer(cx, move |window, cx| {
            let _ = workspace.update(cx, |workspace, cx| (item.act)(workspace, window, cx));
        });
    }

    fn answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed(cx).trim().to_owned();
        let mode = self.mode.clone();
        if typed.is_empty() && mode != Mode::PlayMacro {
            return;
        }
        if mode == Mode::PlayMacro && !typed.is_empty() && typed.parse::<usize>().is_err() {
            window.play_system_bell();
            return;
        }
        cx.emit(Closed);
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            let _ = workspace.update(cx, |workspace, cx| match mode {
                Mode::PlayMacro => {
                    // Nothing typed plays it until the end of the document.
                    let times = typed.parse().map_or(Times::ToTheEnd, Times::Many);
                    workspace.play_macro(times, window, cx);
                }
                Mode::SaveMacro => match macros::save_last(&typed, cx) {
                    Ok(()) => {
                        commands::set_menus(cx);
                        workspace.say(format!("Saved the macro “{typed}”"), false, cx);
                    }
                    Err(message) => workspace.say(message, true, cx),
                },
                Mode::Rename(path) => workspace.rename_to(&path, &typed, cx),
                Mode::NewFile(folder) => workspace.create_file(&folder, &typed, window, cx),
                Mode::NewFolder(folder) => workspace.create_folder(&folder, &typed, cx),
                _ => {}
            });
        });
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        // As in every list on a Mac.
        let emacs = keystroke.modifiers.control && cfg!(target_os = "macos");
        match keystroke.key.as_str() {
            "down" => self.step(1, window, cx),
            "up" => self.step(-1, window, cx),
            "n" if emacs => self.step(1, window, cx),
            "p" if emacs => self.step(-1, window, cx),
            "pagedown" => self.step(8, window, cx),
            "pageup" => self.step(-8, window, cx),
            "enter" => self.confirm(window, cx),
            "escape" => self.cancel(window, cx),
            "tab" => {}
            _ => return,
        }
        cx.stop_propagation();
    }

    // ----- drawing -------------------------------------------------------------------------------

    fn row(&self, index: usize, skin: &Skin, cx: &mut Context<Self>) -> AnyElement {
        let item = &self.items[index];
        let is_chosen = index == self.chosen;
        let found = HighlightStyle {
            color: Some(if is_chosen {
                skin.on_accent
            } else {
                skin.accent
            }),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..HighlightStyle::default()
        };
        let highlights: Vec<(Range<usize>, HighlightStyle)> = item
            .ranges
            .iter()
            .filter(|range| item.title.get((*range).clone()).is_some())
            .map(|range| (range.clone(), found))
            .collect();
        let has_icons = self.items.iter().any(|item| item.icon.is_some());
        let has_current = self.items.iter().any(|item| item.is_current);
        let (soft, caps) = if is_chosen {
            (skin.on_accent.opacity(0.85), skin.on_accent.opacity(0.16))
        } else {
            (skin.ink_soft, skin.hover)
        };
        div()
            .id(index)
            .role(Role::ListBoxOption)
            .aria_position_in_set(index)
            .named(item.spoken())
            .aria_selected(is_chosen)
            .flex()
            .items_center()
            .gap(px(10.0))
            .size_full()
            .px(px(14.0))
            .rounded(px(9.0))
            .when(is_chosen, |this| {
                this.bg(skin.accent).text_color(skin.on_accent)
            })
            .when(has_current, |this| {
                this.child(
                    div()
                        .flex_none()
                        .w(px(15.0))
                        .when(item.is_current, |this| this.child(Icon::Check.sized(15.0))),
                )
            })
            .when(has_icons, |this| {
                this.child(
                    div()
                        .flex_none()
                        .w(px(16.0))
                        .text_color(soft)
                        .children(item.icon.map(|icon| icon.sized(16.0))),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .shortened()
                    .readable(&item.title)
                    .child(StyledText::new(item.title.clone()).with_highlights(highlights)),
            )
            .child(
                // Gives way long before the title does.
                div()
                    .flex()
                    .flex_1()
                    .flex_basis(gpui::auto())
                    .flex_shrink(1000.0)
                    .justify_end()
                    .min_w_0()
                    .child(
                        div()
                            .min_w_0()
                            .max_w(px(300.0))
                            .shortened()
                            .text_right()
                            .text_size(px(12.0))
                            .text_color(soft)
                            .child(match item.is_path {
                                true => path_text(item.detail.clone()).into_any_element(),
                                false => item.detail.clone().into_any_element(),
                            }),
                    ),
            )
            .children(item.keys.as_ref().map(|keys| {
                div().flex().flex_none().gap(px(3.0)).children(
                    ui::readable_keys(keys).into_iter().map(|stroke| {
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .min_w(px(20.0))
                            .h(px(20.0))
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .bg(caps)
                            .text_color(soft)
                            .text_size(px(12.0))
                            .child(stroke)
                    }),
                )
            }))
            .on_mouse_move(cx.listener(move |this, _, window, cx| {
                if this.chosen != index {
                    this.chosen = index;
                    this.try_out(window, cx);
                    cx.notify();
                }
            }))
            .on_press(cx.listener(move |this, _, window, cx| {
                this.chosen = index;
                this.confirm(window, cx);
            }))
            .into_any_element()
    }
}

/// An item that says something and does nothing.
fn nothing(title: impl Into<SharedString>) -> Item {
    Item::new(title, |_, _, _| {})
}

/// The items whose titles match, the best first. Without a query all of them,
/// in the order they came in.
fn matching(items: Vec<Item>, query: &str) -> Vec<Item> {
    if query.is_empty() {
        return items;
    }
    fuzzy::rank(query, items.iter(), |item| item.title.as_ref(), 500)
        .into_iter()
        .map(|(item, found)| Item {
            ranges: found.ranges,
            fit: found.fit,
            ..item.clone()
        })
        .collect()
}

fn command_items(query: &str, cx: &App) -> Vec<Item> {
    let settings = cx.settings();
    let recent = &cx.state().session.recent_commands;
    let item = |entry: &'static commands::Entry| {
        let mut item = Item::new(
            entry.title.trim_end_matches('…').to_owned(),
            move |_, window, cx| run_entry(entry, window, cx),
        )
        .detail(entry.group);
        item.keys = entry.keys(&settings).into_iter().next();
        item
    };
    let mut entries: Vec<&'static commands::Entry> =
        recent.iter().filter_map(|id| commands::find(id)).collect();
    let others = commands::catalog()
        .iter()
        .filter(|entry| !recent.iter().any(|id| id == entry.id));
    entries.extend(others);
    // What the palette itself does is no use in the palette.
    entries.retain(|entry| !matches!(entry.id, "command-palette" | "cancel"));
    let mut items: Vec<Item> = entries.into_iter().map(item).collect();
    items.extend(macros::saved(cx).into_iter().map(|name| {
        Item::new(name.clone(), move |workspace, window, cx| {
            workspace.run_saved_macro(&name, window, cx);
        })
        .detail("Macro")
    }));
    items.extend(scripts::all(cx).into_iter().map(|name| {
        Item::new(scripts::title(&name), move |workspace, window, cx| {
            workspace.run_script(&name, window, cx);
        })
        .detail("Script")
    }));
    matching(items, query)
}

fn run_entry(entry: &'static commands::Entry, window: &mut Window, cx: &mut App) {
    cx.update_global(|state: &mut State, _| {
        remember(&mut state.session.recent_commands, entry.id.to_owned(), 20);
    });
    window.dispatch_action(entry.what.action(), cx);
}

/// For `#`: searching in files.
fn find_items(query: &str) -> Vec<Item> {
    if query.is_empty() {
        return vec![nothing("Type what to find in files")];
    }
    let text = query.to_owned();
    vec![
        Item::new(
            format!("Find “{query}” in files"),
            move |workspace, window, cx| workspace.find_in_files(&text, window, cx),
        )
        .icon(Icon::Search),
    ]
}

/// What was copied before, newest first. Choosing puts it on the clipboard
/// again and pastes it.
fn clip_items(cx: &App) -> Vec<Item> {
    let clips = &cx.state().clips;
    if clips.is_empty() {
        return vec![nothing("Nothing has been copied in Jotnib yet")];
    }
    clips
        .iter()
        .map(|clip| {
            let first = clip
                .text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty());
            let title: String = match first {
                Some(line) => line.chars().take(200).collect(),
                None => "Only blanks".to_owned(),
            };
            let detail = match clip.text.lines().count() {
                0 | 1 => count(clip.text.chars().count(), "character", "characters"),
                lines => count(lines, "line", "lines"),
            };
            let clip = clip.clone();
            Item::new(title, move |workspace, window, cx| {
                put_on_clipboard(clip.clone(), cx);
                if let Some(view) = workspace.active_view(cx) {
                    view.update(cx, |view, cx| view.run(&Command::Paste, window, cx));
                }
            })
            .detail(detail)
        })
        .collect()
}

fn theme_items(cx: &App) -> Vec<Item> {
    let current = cx.skin().name.clone();
    cx.state()
        .themes
        .iter()
        .map(|theme| {
            let (name, is_dark) = (theme.name.clone(), theme.is_dark);
            Item::new(name.clone(), move |_, _, cx| {
                choose_theme(&name, is_dark, cx)
            })
            .detail(if is_dark { "Dark" } else { "Light" })
            .current(theme.name == *current)
        })
        .collect()
}

/// Uses a theme from now on. One for the other time of day turns following the
/// system off, as it could not be seen otherwise.
pub fn choose_theme(name: &str, is_dark: bool, cx: &mut App) {
    use jotnib_core::settings::Appearance;
    let shown_dark = cx.skin().is_dark;
    update_settings(cx, |settings| {
        if is_dark {
            settings.dark_theme = name.to_owned();
        } else {
            settings.light_theme = name.to_owned();
        }
        let follows = settings.appearance == Appearance::System;
        if !follows || shown_dark != is_dark {
            settings.appearance = if is_dark {
                Appearance::Dark
            } else {
                Appearance::Light
            };
        }
    });
}

/// "Today, 14:03" or "12 March 2026, 14:03".
fn readable_time(time: std::time::SystemTime) -> String {
    let Ok(then) = jiff::Timestamp::try_from(time) else {
        return "Some time ago".to_owned();
    };
    let zone = jiff::tz::TimeZone::system();
    let then = then.to_zoned_datetime(zone.clone());
    let now = jiff::Timestamp::now().to_zoned_datetime(zone);
    let clock = then.strftime("%H:%M");
    if then.date() == now.date() {
        return format!("Today, {clock}");
    }
    if now.date().yesterday().is_ok_and(|day| day == then.date()) {
        return format!("Yesterday, {clock}");
    }
    format!("{}, {clock}", then.strftime("%-d %B %Y"))
}

pub fn readable_size(bytes: u64) -> String {
    let in_tenths = |unit: f64| (bytes as f64 / unit * 10.0).round() / 10.0;
    match bytes {
        0..1_000 => count(bytes as usize, "byte", "bytes"),
        1_000..999_950 => format!("{} KB", in_tenths(1e3)),
        _ => format!("{} MB", in_tenths(1e6)),
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        let height = f32::from(frame::size(window).height);
        let width = (f32::from(frame::size(window).width) - 48.0).min(WIDTH);
        // As tall as what is in it, up to ten rows or what the window has room
        // for.
        let room = ((height * 0.9 - 200.0) / ROW).floor().clamp(3.0, 10.0);
        let rows = (self.items.len() as f32).min(room);
        let top = (height * 0.1).clamp(24.0, 96.0);
        let total = self.items.len();
        let list = uniform_list(
            "items",
            total,
            cx.processor(move |this: &mut Self, range: Range<usize>, _, cx| {
                let skin = cx.skin();
                let boxed = |row| div().w_full().h(px(ROW)).px(px(8.0)).child(row);
                range
                    .map(|index| boxed(this.row(index, &skin, cx)))
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .h(px(rows * ROW));
        let chosen = self.items.get(self.chosen).map(|item| Chosen {
            name: item.spoken().into(),
            place: self.chosen,
            count: total,
            bounds: ui::row_bounds(&self.scroll, self.chosen, ROW),
        });
        self.field.update(cx, |field, _| field.chosen = chosen);
        let says_hints = matches!(self.mode, Mode::Commands | Mode::Files);
        let has_typed = !self.typed(cx).trim().is_empty();
        let is_empty = self.items.is_empty() && has_typed && !self.mode.is_question();
        let hint = |sign: &'static str, what: &'static str| {
            div()
                .flex()
                .gap(px(4.0))
                .child(div().text_color(skin.ink).child(sign))
                .child(what)
        };
        let line = || div().h(px(1.0)).w_full().bg(skin.line);
        let footer = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(20.0))
                .h(px(36.0))
                .px(px(21.0))
                .text_size(px(12.0))
                .text_color(skin.ink_soft)
        };
        let panel = div()
            .id("palette")
            .role(Role::Dialog)
            .named(self.mode.title())
            .when_some(
                self.mode
                    .explanation()
                    .or_else(|| says_hints.then(|| HINTS.to_owned())),
                |this, text| this.aria_description(text),
            )
            .fact(|node| node.set_modal())
            .key_context(ui::IN_POPUP)
            .occlude()
            .flex()
            .flex_col()
            .w(px(width))
            .rounded(px(16.0))
            .bg(skin.sheet)
            .text_color(skin.ink)
            .text_size(px(14.0))
            .shadow(ui::floating(&skin))
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|this, Run(command): &Run, window, cx| {
                if *command == Command::Cancel {
                    this.cancel(window, cx);
                } else {
                    // Nothing typed here is meant for the text behind it.
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.cancel(window, cx)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.0))
                    .h(px(56.0))
                    .px(px(21.0))
                    .child(
                        div()
                            .text_color(skin.ink_soft)
                            .child(if self.mode.is_question() {
                                Icon::Pencil.sized(17.0)
                            } else {
                                Icon::Search.sized(17.0)
                            }),
                    )
                    .child(
                        div()
                            .id("palette-field")
                            .known_as(self.mode.placeholder().into())
                            .flex_1()
                            .child(self.field.clone()),
                    ),
            )
            .when(total > 0, |this| {
                this.child(line()).child(
                    div()
                        .id("list")
                        .role(Role::ListBox)
                        .aria_label("Results")
                        .aria_size_of_set(total)
                        .relative()
                        .py(px(8.0))
                        .child(list)
                        .child(scroll::bar_of_rows("bar", &self.scroll).in_gap()),
                )
            })
            .when(is_empty, |this| {
                let text = if self.listing.is_some() {
                    "Looking through your folders…"
                } else {
                    "Nothing has a name like that"
                };
                this.child(line()).child(
                    div()
                        .id("nothing")
                        .announces(text)
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(72.0))
                        .text_color(skin.ink_soft)
                        .child(text),
                )
            })
            .when(says_hints, |this| {
                this.child(line()).child(
                    footer()
                        .child(hint("@", "symbol"))
                        .child(hint(":", "line"))
                        .child(hint("#", "text in files")),
                )
            })
            .children(self.mode.explanation().map(|text| {
                let text = div().min_w_0().shortened().child(text);
                div().child(line()).child(footer().child(text))
            }));
        deferred(
            frame::cornered(div(), window)
                .absolute()
                .inset_0()
                .size_full()
                .above_the_rest()
                .occlude()
                .flex()
                .flex_col()
                .items_center()
                .pt(px(top))
                .bg(gpui::black().opacity(if skin.is_dark { 0.35 } else { 0.12 }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(panel),
        )
        .with_priority(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_well() {
        assert_eq!(readable_size(1), "1 byte");
        assert_eq!(readable_size(900), "900 bytes");
        assert_eq!(readable_size(1536), "1.5 KB");
        assert_eq!(readable_size(4_012), "4 KB");
        assert_eq!(readable_size(999_960), "1 MB");
        assert_eq!(readable_size(3_140_000), "3.1 MB");
    }

    #[test]
    fn times_read_well() {
        let now = std::time::SystemTime::now();
        assert!(readable_time(now).starts_with("Today, "));
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        assert!(readable_time(old).contains("September 2001"));
    }
}
