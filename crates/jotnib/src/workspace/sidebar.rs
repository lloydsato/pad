//! The sidebar: open documents and folders, searching in files, symbols, and
//! bookmarks with everything that was highlighted.

use std::{
    ops::Range,
    path::{Path, PathBuf},
};

use gpui::{
    Anchor, AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, Render, Role, ScrollHandle,
    SharedString, Stateful, WeakEntity, Window, div, point, prelude::*, px,
};
use jotnib_core::{
    Text,
    fuzzy::{self, Fit},
    syntax::{Style, Symbol, SymbolKind},
};

use super::{
    Content, Workspace,
    file_search::FileSearch,
    find_bar::PEN_NAMES,
    reveal, schedule_session_save,
    tree::{Tree, TreeRow},
};
use crate::{
    assets::Icon,
    buffer::Buffer,
    commands,
    editor::{EditorView, ViewEvent},
    menu::Line,
    palette::Mode,
    paths::readable_path,
    scroll,
    skin::{ActiveSkin, Skin},
    ui::{self, EDGE, Named, Shortened, Spoken, Watched},
};

const ROW: f32 = 26.0;
const TITLE: f32 = 32.0;
const INDENT: f32 = 14.0;
const DEEPEST_SYMBOL: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Files,
    Search,
    Symbols,
    Marks,
}

impl Section {
    const ALL: [(Self, Icon, &'static str); 4] = [
        (Self::Files, Icon::Folder, "Files"),
        (Self::Search, Icon::Search, "Find in Files"),
        (Self::Symbols, Icon::ListTree, "Symbols"),
        (Self::Marks, Icon::Bookmark, "Bookmarks and Highlights"),
    ];

    /// For the session file.
    pub fn name(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Search => "search",
            Self::Symbols => "symbols",
            Self::Marks => "marks",
        }
    }

    pub fn parse(name: &str) -> Self {
        Self::ALL
            .into_iter()
            .map(|(section, ..)| section)
            .find(|section| section.name() == name)
            .unwrap_or_default()
    }
}

/// One line of whatever is on show.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    Title {
        text: SharedString,
        /// The folder it stands for, if it does.
        folder: Option<PathBuf>,
    },
    Tab(usize),
    Tree(TreeRow),
    Symbol(usize),
    Bookmark(usize),
    Mark(usize),
    Note(SharedString),
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Self::Title { .. } => TITLE,
            _ => ROW,
        }
    }

    fn is_choosable(&self) -> bool {
        !matches!(
            self,
            Self::Title { folder: None, .. } | Self::Note(_) | Self::Tree(TreeRow::Note { .. })
        )
    }
}

pub struct Sidebar {
    workspace: WeakEntity<Workspace>,
    /// How much room there is for it.
    pub width: f32,
    pub section: Section,
    pub(super) tree: Tree,
    pub search: Entity<FileSearch>,
    symbol_filter: Entity<EditorView>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    /// The sections are one stop for the keyboard.
    sections: FocusHandle,
    /// The row the keyboard is at.
    chosen: Option<Row>,
    typed: ui::Typed,
    _subscriptions: Vec<gpui::Subscription>,
}

impl Focusable for Sidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Sidebar {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let symbol_filter =
            EditorView::field("Filter symbols", "Filter symbols", false, window, cx);
        let search = cx.new(|cx| FileSearch::new(workspace.clone(), window, cx));
        let focus = cx.focus_handle().tab_stop(true);
        let subscriptions = vec![
            cx.subscribe(&symbol_filter, |this, _, event, cx| {
                if matches!(event, ViewEvent::Edited) {
                    this.chosen = None;
                    cx.notify();
                }
            }),
            cx.on_focus(&focus, window, |this, window, cx| {
                // The mouse is at a row already.
                let rows = this.rows(cx);
                let is_there = this.chosen.as_ref().is_some_and(|row| rows.contains(row));
                if !is_there && window.last_input_was_keyboard() {
                    this.chosen = this.current_row(cx);
                }
                cx.notify();
            }),
            cx.on_blur(&focus, window, |_, _, cx| cx.notify()),
        ];
        Self {
            workspace,
            width: 0.0,
            section: Section::Files,
            tree: Tree::default(),
            search,
            symbol_filter,
            scroll: ScrollHandle::new(),
            focus,
            sections: cx.focus_handle().tab_stop(true),
            chosen: None,
            typed: ui::Typed::default(),
            _subscriptions: subscriptions,
        }
    }

    fn roots(&self, cx: &App) -> Vec<PathBuf> {
        self.workspace
            .read_with(cx, |workspace, _| workspace.folders.clone())
            .unwrap_or_default()
    }

    /// Reads the folders again. The window may be in the middle of changing, so
    /// this waits until it is done.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let this = cx.entity();
        cx.defer(move |cx| {
            this.update(cx, |this, cx| {
                let roots = this.roots(cx);
                this.read_folders(false, roots, cx);
            });
        });
    }

    /// Reads the folders that changed.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        let this = cx.entity();
        cx.defer(move |cx| {
            this.update(cx, |this, cx| {
                if this.section == Section::Files {
                    let roots = this.roots(cx);
                    this.read_folders(true, roots, cx);
                }
            });
        });
    }

    pub fn show(
        &mut self,
        section: Section,
        text: Option<String>,
        take_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (is_new, had_focus) = (self.section != section, self.has_focus(window, cx));
        if is_new {
            self.section = section;
            self.chosen = None;
            self.scroll = ScrollHandle::new();
        }
        if section == Section::Files {
            self.check(cx);
        }
        if section == Section::Search && take_focus {
            self.search
                .update(cx, |search, cx| search.start(text, window, cx));
        } else if take_focus {
            self.chosen = self.current_row(cx);
            self.reveal_chosen(cx);
            window.focus(&self.focus, cx);
        } else if is_new && had_focus {
            // What had it is not there any more.
            self.leave(window, cx);
        }
        cx.notify();
    }

    /// Puts the keyboard into what is shown.
    pub fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(self.section, None, true, window, cx);
    }

    /// Opens the menu of the row that the keyboard is at.
    pub fn open_menu_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.chosen.clone() else {
            return;
        };
        let rows = self.rows(cx);
        let Some(index) = rows.iter().position(|other| *other == row) else {
            return;
        };
        let above: f32 = rows[..=index].iter().map(Row::height).sum();
        let list = self.scroll.bounds();
        let below = list.top() + self.scroll.offset().y + px(above);
        let below = below.max(list.top()).min(list.bottom());
        self.open_row_menu(&row, point(list.left() + px(27.0), below), window, cx);
    }

    /// Whether the keyboard is in what is shown.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window)
            || self.symbol_filter.focus_handle(cx).is_focused(window)
            || self.search.read(cx).has_focus(window, cx)
    }

    /// Back to the text.
    fn leave(&self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            let _ = workspace.update(cx, |workspace, cx| workspace.focus_text(window, cx));
        });
    }

    fn buffer(&self, cx: &App) -> Option<Entity<Buffer>> {
        self.workspace
            .read_with(cx, |workspace, _| workspace.active_buffer())
            .ok()?
    }

    // ----- rows ---------------------------------------------------------------------------

    fn rows(&self, cx: &App) -> Vec<Row> {
        match self.section {
            Section::Files => self.file_rows(cx),
            Section::Symbols => self.symbol_rows(cx),
            Section::Marks => self.mark_rows(cx),
            Section::Search => Vec::new(),
        }
    }

    fn file_rows(&self, cx: &App) -> Vec<Row> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Vec::new();
        };
        let workspace = workspace.read(cx);
        let mut rows = vec![Row::Title {
            text: "Open".into(),
            folder: None,
        }];
        rows.extend(workspace.tabs.iter().map(|tab| Row::Tab(tab.id)));
        if workspace.tabs.is_empty() {
            rows.push(Row::Note("Nothing is open".into()));
        }
        for folder in &workspace.folders {
            let name = folder.file_name().map_or_else(
                || readable_path(folder),
                |name| name.to_string_lossy().into(),
            );
            rows.push(Row::Title {
                text: name.into(),
                folder: Some(folder.clone()),
            });
            rows.extend(self.tree.rows(folder).into_iter().map(Row::Tree));
        }
        rows
    }

    fn symbol_rows(&self, cx: &App) -> Vec<Row> {
        let Some(buffer) = self.buffer(cx) else {
            return vec![Row::Note("Nothing is open".into())];
        };
        let symbols = &buffer.read(cx).symbols;
        if symbols.is_empty() {
            return vec![Row::Note("Nothing to list in this document".into())];
        }
        let filter = self.symbol_filter.read(cx).text(cx).to_string();
        let filter = filter.trim();
        let found = symbols.iter().enumerate().filter_map(|(index, symbol)| {
            let found = fuzzy::fuzzy_match(filter, &symbol.name)?;
            Some((Row::Symbol(index), found.fit))
        });
        let mut found: Vec<(Row, Fit)> = found.collect();
        fuzzy::leave_out_scattered(&mut found, |(_, fit)| *fit);
        if found.is_empty() {
            return vec![Row::Note("No symbol has a name like that".into())];
        }
        found.into_iter().map(|(row, _)| row).collect()
    }

    fn mark_rows(&self, cx: &App) -> Vec<Row> {
        let Some(buffer) = self.buffer(cx) else {
            return vec![Row::Note("Nothing is open".into())];
        };
        let document = &buffer.read(cx).document;
        let title = |text: &str| Row::Title {
            text: text.to_owned().into(),
            folder: None,
        };
        let mut rows = vec![title("Bookmarks")];
        rows.extend(document.bookmarks().map(Row::Bookmark));
        if rows.len() == 1 {
            let keys = ui::keys_for("toggle-bookmark", cx).unwrap_or_default();
            rows.push(Row::Note(format!("{keys} sets one").into()));
        }
        rows.push(title("Highlights"));
        rows.extend((0..document.marks().len()).map(Row::Mark));
        if document.marks().is_empty() {
            let keys = ui::keys_for("mark-yellow", cx).unwrap_or_default();
            rows.push(Row::Note(format!("{keys} marks what is selected").into()));
        }
        rows
    }

    /// The row for where the text is: its file, or the symbol with the caret.
    fn current_row(&self, cx: &App) -> Option<Row> {
        let rows = self.rows(cx);
        let workspace = self.workspace.upgrade()?;
        let workspace = workspace.read(cx);
        let here = match self.section {
            Section::Files => {
                let path = workspace.active_path(cx);
                let is_file = |row: &&Row| match row {
                    Row::Tree(TreeRow::Node { path: other, .. }) => Some(other) == path.as_ref(),
                    _ => false,
                };
                let tab = workspace.active_tab().map(|tab| Row::Tab(tab.id));
                let is_tab = |row: &&Row| Some(*row) == tab.as_ref();
                rows.iter()
                    .find(is_file)
                    .or_else(|| rows.iter().find(is_tab))
            }
            Section::Symbols => {
                let buffer = self.buffer(cx)?;
                let (symbols, line) = (&buffer.read(cx).symbols, self.caret_line(cx));
                let is_current = |row: &&Row| match row {
                    Row::Symbol(index) => is_current_symbol(symbols, *index, line),
                    _ => false,
                };
                rows.iter().find(is_current)
            }
            _ => None,
        };
        here.or_else(|| rows.iter().find(|row| row.is_choosable()))
            .cloned()
    }

    /// What a row is called, for finding it by typing.
    fn name_of(&self, row: &Row, cx: &App) -> Option<String> {
        match row {
            Row::Tab(id) => {
                let workspace = self.workspace.upgrade()?;
                let name = workspace.read(cx).tab(*id)?.name(cx);
                Some(name.to_string())
            }
            Row::Tree(TreeRow::Node { name, .. }) => Some(name.clone()),
            Row::Symbol(index) => {
                let buffer = self.buffer(cx)?;
                let symbol = buffer.read(cx).symbols.get(*index)?;
                Some(symbol.name.to_string())
            }
            _ => None,
        }
    }

    fn reveal_chosen(&self, cx: &App) {
        let rows = self.rows(cx);
        let index = rows
            .iter()
            .position(|row| Some(row) == self.chosen.as_ref());
        if let Some(index) = index {
            let heights: Vec<f32> = rows.iter().map(Row::height).collect();
            ui::reveal_row(&self.scroll, &heights, index);
        }
    }

    // ----- what rows do ---------------------------------------------------------------------

    /// Does what a click on a row does. `stay` keeps the focus here, and a file
    /// opened that way makes room for the next one.
    fn activate(&mut self, row: &Row, stay: bool, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        match row.clone() {
            Row::Tree(TreeRow::Node {
                path,
                is_folder: true,
                ..
            }) => {
                self.toggle_folder(&path, cx);
                schedule_session_save(cx);
            }
            // There is nothing else to do with it.
            Row::Title { .. } => self.open_menu_here(window, cx),
            row => {
                window.defer(cx, move |window, cx| {
                    let _ = workspace.update(cx, |workspace, cx| match row {
                        Row::Tab(id) => workspace.activate(id, window, cx),
                        Row::Tree(TreeRow::Node { path, .. }) => {
                            workspace.open_path_as(path, None, stay, window, cx);
                        }
                        Row::Symbol(index) => {
                            let Some(buffer) = workspace.active_buffer() else {
                                return;
                            };
                            let offset = buffer.read(cx).symbols.get(index).map(|it| it.offset);
                            if let Some(offset) = offset {
                                workspace.go_to(offset..offset, window, cx);
                            }
                        }
                        Row::Bookmark(line) => {
                            let Some(buffer) = workspace.active_buffer() else {
                                return;
                            };
                            let text = buffer.read(cx).document.text().clone();
                            if line < text.line_count() {
                                let start = text.line_start(line);
                                workspace.go_to(start..start, window, cx);
                            }
                        }
                        Row::Mark(index) => {
                            let Some(buffer) = workspace.active_buffer() else {
                                return;
                            };
                            let mark = buffer.read(cx).document.marks().iter().nth(index).cloned();
                            if let Some(mark) = mark {
                                workspace.go_to(mark.range, window, cx);
                            }
                        }
                        _ => {}
                    });
                });
            }
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        let keystroke = &event.keystroke;
        let is_letter = ui::letter_of(keystroke).is_some();
        let has_modifiers = keystroke.modifiers.modified();
        let for_trash = match cfg!(target_os = "macos") {
            true => keystroke.modifiers.platform && keystroke.key == "backspace",
            false => !has_modifiers && keystroke.key == "delete",
        };
        if has_modifiers && !for_trash && !is_letter {
            return;
        }
        let rows = self.rows(cx);
        let at = self
            .chosen
            .as_ref()
            .and_then(|chosen| rows.iter().position(|row| row == chosen));
        if let Some(Row::Tree(TreeRow::Node { path, .. })) = at.map(|at| &rows[at]) {
            let (workspace, path) = (self.workspace.clone(), path.clone());
            if for_trash {
                cx.stop_propagation();
                self.chosen = at
                    .and_then(|at| rows.get(at + 1).or_else(|| rows.get(at.checked_sub(1)?)))
                    .filter(|row| row.is_choosable())
                    .cloned();
                return window.defer(cx, move |window, cx| {
                    let _ = workspace.update(cx, |this, cx| this.trash(path, window, cx));
                });
            }
            if keystroke.key == "f2" {
                cx.stop_propagation();
                return window.defer(cx, move |window, cx| {
                    let mode = Mode::Rename(path);
                    let _ = workspace.update(cx, |this, cx| this.open_palette(mode, window, cx));
                });
            }
        }
        let step = |from: Option<usize>, forward: bool| -> Option<usize> {
            let choosable = |index: &usize| rows[*index].is_choosable();
            match (from, forward) {
                (None, true) => (0..rows.len()).find(choosable),
                (None, false) => (0..rows.len()).rev().find(choosable),
                (Some(at), true) => (at + 1..rows.len()).find(choosable).or(Some(at)),
                (Some(at), false) => (0..at).rev().find(choosable).or(Some(at)),
            }
        };
        let names: Vec<_> = rows.iter().map(|row| self.name_of(row, cx)).collect();
        let now = cx.background_executor().now();
        let found = self.typed.find(keystroke, at, &names, now);
        let next = match event.keystroke.key.as_str() {
            _ if found.is_some() => found,
            "down" => step(at, true),
            "up" => step(at, false),
            "home" => step(None, true),
            "end" => step(None, false),
            "enter" | "space" => {
                if let Some(row) = at.map(|at| rows[at].clone()) {
                    self.activate(&row, event.keystroke.key == "space", window, cx);
                }
                at
            }
            "right" | "left" => {
                let opens = event.keystroke.key == "right";
                match at.map(|at| &rows[at]) {
                    Some(Row::Tree(TreeRow::Node {
                        path,
                        is_folder: true,
                        is_expanded,
                        ..
                    })) if *is_expanded != opens => {
                        let path = path.clone();
                        self.toggle_folder(&path, cx);
                        // The row is another one now that it is open or closed.
                        let rows = self.rows(cx);
                        self.chosen = rows
                            .into_iter()
                            .find(|row| matches!(row, Row::Tree(TreeRow::Node { path: other, .. }) if *other == path));
                        cx.stop_propagation();
                        return;
                    }
                    Some(Row::Tree(TreeRow::Node { path, .. })) if !opens => {
                        // To the folder it is in.
                        let parent = path.parent().map(Path::to_owned);
                        rows.iter()
                            .position(|row| {
                                matches!(row, Row::Tree(TreeRow::Node { path, .. }) if Some(path) == parent.as_ref())
                            })
                            .or(at)
                    }
                    _ => step(at, opens),
                }
            }
            "escape" => {
                self.leave(window, cx);
                at
            }
            _ if is_letter => at,
            _ => return,
        };
        cx.stop_propagation();
        self.chosen = next.map(|index| rows[index].clone());
        self.reveal_chosen(cx);
        cx.notify();
    }

    /// From the filter straight to what it left over.
    fn on_filter_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if event.keystroke.modifiers.modified() || !matches!(key, "down" | "enter") {
            return;
        }
        cx.stop_propagation();
        let first = self.rows(cx).into_iter().find(Row::is_choosable);
        match first {
            Some(row) if key == "enter" => self.activate(&row, false, window, cx),
            Some(row) => {
                self.chosen = Some(row);
                window.focus(&self.focus, cx);
                cx.notify();
            }
            None => {}
        }
    }

    fn open_row_menu(
        &mut self,
        row: &Row,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity();
        let workspace = self.workspace.clone();
        let (path, is_folder, is_root) = match row {
            Row::Tree(TreeRow::Node {
                path, is_folder, ..
            }) => (path.clone(), *is_folder, false),
            Row::Title {
                folder: Some(folder),
                ..
            } => (folder.clone(), true, true),
            Row::Tab(id) => {
                let id = *id;
                window.defer(cx, move |window, cx| {
                    let _ = workspace.update(cx, |workspace, cx| {
                        workspace.activate(id, window, cx);
                        workspace.open_tab_menu(position, window, cx);
                    });
                });
                return;
            }
            _ => return,
        };
        let folder = match is_folder {
            true => path.clone(),
            false => path.parent().unwrap_or(Path::new("/")).to_owned(),
        };
        let ask = |title: &'static str, mode: Mode| {
            let workspace = workspace.clone();
            Line::new(title, move |window, cx| {
                let mode = mode.clone();
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.open_palette(mode, window, cx);
                });
            })
        };
        let mut lines = vec![
            ask("New File…", Mode::NewFile(folder.clone())),
            ask("New Folder…", Mode::NewFolder(folder.clone())),
            Line::Separator,
        ];
        if is_folder {
            let (search, within) = (this.clone(), path.clone());
            lines.push(Line::new("Find in This Folder…", move |window, cx| {
                let within = within.clone();
                search.update(cx, |sidebar, cx| {
                    sidebar.show(Section::Search, None, true, window, cx);
                    sidebar
                        .search
                        .update(cx, |search, cx| search.look_in(within, window, cx));
                });
            }));
        }
        let copied = path.clone();
        lines.push(Line::new("Copy Path", move |_, cx| {
            let text = copied.to_string_lossy().into_owned();
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }));
        let revealed = path.clone();
        let title = if cfg!(target_os = "macos") {
            "Show in Finder"
        } else {
            "Show in File Manager"
        };
        lines.push(Line::new(title, move |_, cx| reveal(&revealed, cx)));
        lines.push(Line::Separator);
        if is_root {
            let (workspace, folder) = (workspace.clone(), path);
            lines.push(Line::new("Remove from Sidebar", move |_, cx| {
                let _ = workspace.update(cx, |workspace, cx| workspace.close_folder(&folder, cx));
            }));
        } else {
            lines.push(ask("Rename…", Mode::Rename(path.clone())));
            let workspace = workspace.clone();
            lines.push(Line::new("Move to Trash", move |window, cx| {
                let path = path.clone();
                let _ = workspace.update(cx, |workspace, cx| workspace.trash(path, window, cx));
            }));
        }
        window.defer(cx, move |window, cx| {
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.open_menu(lines, position, Anchor::TopLeft, window, cx);
            });
        });
    }

    // ----- drawing ------------------------------------------------------------------------------

    fn section_tabs(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_keyboard = ui::shows_focus(&self.sections, window);
        let ring = ui::focus_ring(&cx.skin());
        let count = Section::ALL.len();
        div()
            .id("sections")
            .track_focus(&self.sections)
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let is_here = |(section, ..): &(Section, _, _)| *section == this.section;
                let at = Section::ALL.iter().position(is_here);
                if let Some(next) = ui::arrow_key(event, at, Section::ALL.len()) {
                    cx.stop_propagation();
                    this.show(Section::ALL[next].0, None, false, window, cx);
                    schedule_session_save(cx);
                } else if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.enter(window, cx);
                }
            }))
            .flex()
            .flex_none()
            .gap(px(4.0))
            .px(px(EDGE))
            .pt(px(4.0))
            .pb(px(4.0))
            .role(Role::TabList)
            .named("Sidebar sections")
            .aria_size_of_set(count)
            .children(Section::ALL.into_iter().enumerate().map(|(index, entry)| {
                let (section, icon, label) = entry;
                let is_on = self.section == section;
                let look = if is_on {
                    ui::Look::Raised
                } else {
                    ui::Look::Quiet { is_on }
                };
                ui::icon_face(label, icon, 32.0, look, cx)
                    .role(Role::Tab)
                    .named(label)
                    .aria_selected(is_on)
                    .aria_position_in_set(index)
                    .when(is_on, |this| this.aria_active_descendant())
                    .when(is_on && has_keyboard, |this| this.shadow(ring.clone()))
                    .tooltip(ui::tooltip(label, None))
                    .on_mouse_down(MouseButton::Left, ui::keep_press)
                    .on_press(cx.listener(move |this, _, window, cx| {
                        let take_focus = section == Section::Search;
                        this.show(section, None, take_focus, window, cx);
                        schedule_session_save(cx);
                    }))
            }))
    }

    /// How many levels there are in what is listed.
    fn deepest(&self, rows: &[Row], cx: &App) -> usize {
        let buffer = self.buffer(cx).map(|buffer| buffer.read(cx));
        let symbols = buffer.map(|buffer| &buffer.symbols);
        let depths = rows.iter().map(|row| match row {
            Row::Tree(TreeRow::Node { depth, .. }) => *depth,
            Row::Symbol(index) => symbols
                .and_then(|symbols| symbols.get(*index))
                .map_or(0, |symbol| symbol.depth.min(DEEPEST_SYMBOL)),
            _ => 0,
        });
        depths.max().unwrap_or(0)
    }

    fn row(
        &self,
        index: usize,
        row: &Row,
        step: f32,
        has_keyboard: bool,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Row::Title { text, folder } = row {
            return self.title_row(index, text, folder.as_deref(), has_keyboard, skin, cx);
        }
        let hover = skin.hover.opacity(0.6);
        let base = div()
            .id(("row", index))
            .group("row")
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(ROW))
            .mx(px(EDGE))
            .pr(px(EDGE))
            .rounded(px(6.0));
        let note = match row {
            Row::Note(text) => Some((text.clone(), None)),
            Row::Tree(TreeRow::Note { text, depth }) => Some((text.clone().into(), Some(depth))),
            _ => None,
        };
        if let Some((text, depth)) = note {
            return base
                .says(text.clone())
                .map(|this| match depth {
                    Some(depth) => this
                        .pl(px(EDGE + *depth as f32 * step))
                        .child(arrow_place(None, skin)),
                    None => this.pl(px(EDGE)),
                })
                .text_color(skin.ink_faint)
                .child(div().shortened().child(text.clone()))
                .into_any_element();
        }
        let clicked = row.clone();
        let base = base
            .role(Role::ListItem)
            .aria_position_in_set(index)
            .hover(move |style| style.bg(hover))
            .when(has_keyboard, |this| {
                this.shadow(ui::focus_ring(skin)).aria_active_descendant()
            })
            .on_press(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    this.chosen = None;
                    // A file that was clicked once is only looked at. A second click
                    // means it.
                    let stay = event.click_count() < 2;
                    this.activate(&clicked, stay, window, cx);
                }),
            )
            .on_mouse_down(MouseButton::Right, {
                let row = row.clone();
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_row_menu(&row, event.position, window, cx);
                })
            });
        match row {
            Row::Tab(id) => self.tab_row(base, *id, skin, cx),
            Row::Tree(row) => self.tree_row(base, row, step, skin, cx),
            Row::Symbol(symbol) => self.symbol_row(base, *symbol, step, skin, cx),
            Row::Bookmark(line) => self.line_row(base, *line, None, skin, cx),
            Row::Mark(mark) => {
                let found = self.buffer(cx).and_then(|buffer| {
                    let document = &buffer.read(cx).document;
                    let mark = document.marks().iter().nth(*mark)?;
                    Some((document.text().line_of(mark.range.start), mark.clone()))
                });
                match found {
                    Some((line, mark)) => self.line_row(base, line, Some(mark), skin, cx),
                    None => base.into_any_element(),
                }
            }
            Row::Title { .. } | Row::Note(_) => base.into_any_element(),
        }
    }

    fn title_row(
        &self,
        index: usize,
        text: &SharedString,
        folder: Option<&Path>,
        has_keyboard: bool,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = SharedString::from(format!("title-{index}"));
        let folder = folder.map(Path::to_owned);
        let row = Row::Title {
            text: text.clone(),
            folder: folder.clone(),
        };
        div()
            .id(("title", index))
            .group(group.clone())
            .relative()
            .flex()
            .items_center()
            .h(px(TITLE))
            .pt(px(8.0))
            .mx(px(EDGE))
            .pl(px(EDGE))
            .pr(px(2.0))
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(skin.ink_soft)
            .map(|this| match folder {
                Some(_) => this
                    .role(Role::ListItem)
                    .aria_position_in_set(index)
                    .named(format!("{text}, folder")),
                None => this.heads(text.clone()),
            })
            .child(div().flex_1().shortened().child(text.clone()))
            .when(has_keyboard, |this| {
                let ring = div().absolute().top(px(6.0)).bottom_0().left_0().right_0();
                let ring = ring.rounded(px(6.0)).shadow(ui::focus_ring(skin));
                this.aria_active_descendant().child(ring)
            })
            .when_some(folder, |this, folder| {
                let workspace = self.workspace.clone();
                let ring = ui::focus_ring(skin);
                let add = ui::icon_button(
                    ("new-file", index),
                    Icon::FilePlus,
                    "New File in This Folder",
                    24.0,
                    false,
                    cx,
                );
                this.child(
                    // Only there for the eye when it can be of use.
                    add.opacity(0.0)
                        .group_hover(group, |style| style.opacity(1.0))
                        .focus_visible(move |style| style.opacity(1.0).shadow(ring.clone()))
                        .aria_label(format!("New File in {text}"))
                        .on_press(move |_, window, cx| {
                            let mode = Mode::NewFile(folder.clone());
                            let _ = workspace.update(cx, |workspace, cx| {
                                workspace.open_palette(mode, window, cx);
                            });
                        }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_row_menu(&row, event.position, window, cx);
                    }),
                )
            })
            .into_any_element()
    }

    fn tab_row(
        &self,
        base: Stateful<Div>,
        id: usize,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(workspace) = self.workspace.upgrade() else {
            return base.into_any_element();
        };
        let workspace = workspace.read(cx);
        let Some(tab) = workspace.tab(id) else {
            return base.into_any_element();
        };
        let is_active = workspace.active_tab().is_some_and(|tab| tab.id == id);
        let (name, is_dirty) = (tab.name(cx), tab.is_dirty(cx));
        let icon = match &tab.content {
            Content::Page(buffer) => match buffer.read(cx).is_note() {
                true => Icon::Notebook,
                false => file_icon(&name),
            },
            Content::Compare(_) => Icon::FileDiff,
        };
        let close = self.workspace.clone();
        base.pl(px(EDGE))
            .named(tab.spoken_name(cx))
            .aria_selected(is_active)
            .when(is_active, |this| this.bg(skin.hover).text_color(skin.ink))
            .child(arrow_place(None, skin))
            .child(icon.sized(15.0))
            .child(
                div()
                    .flex_1()
                    .shortened()
                    .when(tab.is_preview, |this| this.italic())
                    .child(name.clone()),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .mr(px(-4.5))
                    .when(is_dirty, |this| {
                        this.child(
                            ui::dot(skin.accent, 7.0)
                                .group_hover("row", |style| style.opacity(0.0)),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .opacity(0.0)
                            .group_hover("row", |style| style.opacity(1.0))
                            .child(
                                ui::small_button(
                                    ("close", id),
                                    Icon::Close.sized(12.0),
                                    skin.line,
                                    skin,
                                )
                                .known_as(format!("Close {name}").into())
                                .aria_label(format!("Close {}", tab.name_in_words(cx)))
                                .absolute()
                                .inset(px(-4.0))
                                .on_press(move |_, window, cx| {
                                    cx.stop_propagation();
                                    let _ = close.update(cx, |workspace, cx| {
                                        workspace.close_tab(id, window, cx).detach();
                                    });
                                }),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn tree_row(
        &self,
        base: Stateful<Div>,
        row: &TreeRow,
        step: f32,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match row {
            TreeRow::Note { .. } => base.into_any_element(),
            TreeRow::Node {
                path,
                name,
                depth,
                is_folder,
                is_expanded,
            } => {
                let is_active = !is_folder
                    && self
                        .buffer(cx)
                        .is_some_and(|buffer| buffer.read(cx).path.as_ref() == Some(path));
                let chevron = match (is_folder, is_expanded) {
                    (true, true) => Some(Icon::ChevronDown),
                    (true, false) => Some(Icon::ChevronRight),
                    _ => None,
                };
                let icon = match (is_folder, is_expanded) {
                    (true, true) => Icon::FolderOpen,
                    (true, false) => Icon::Folder,
                    _ => file_icon(name),
                };
                let is_hidden = name.starts_with('.');
                let state = match (is_folder, is_expanded) {
                    (true, true) => "expanded",
                    (true, false) => "collapsed",
                    _ => "",
                };
                base.pl(px(EDGE + *depth as f32 * step))
                    .known_as(name.clone().into())
                    .aria_label(ui::spoken_with(name.clone(), &[ui::open_state(state)]))
                    .aria_level(*depth)
                    .aria_selected(is_active)
                    .when(*is_folder, |this| this.aria_expanded(*is_expanded))
                    .when(is_active, |this| this.bg(skin.hover).text_color(skin.ink))
                    .child(arrow_place(chevron, skin))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.0))
                            .when(is_hidden, |this| this.text_color(skin.ink_faint))
                            .child(icon.sized(15.0))
                            .child(
                                div()
                                    .flex_1()
                                    .shortened()
                                    .readable(name)
                                    .child(name.clone()),
                            ),
                    )
                    .into_any_element()
            }
        }
    }

    fn symbol_row(
        &self,
        base: Stateful<Div>,
        index: usize,
        step: f32,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(buffer) = self.buffer(cx) else {
            return base.into_any_element();
        };
        let buffer = buffer.read(cx);
        let Some(symbol) = buffer.symbols.get(index) else {
            return base.into_any_element();
        };
        let line = self.caret_line(cx);
        let is_current = is_current_symbol(&buffer.symbols, index, line);
        base.pl(px(EDGE + symbol.depth.min(DEEPEST_SYMBOL) as f32 * step))
            .named(format!("{} {}", symbol.kind.label(), symbol.name))
            .aria_selected(is_current)
            .when(is_current, |this| this.bg(skin.hover).text_color(skin.ink))
            .child(kind_badge(symbol.kind, skin))
            .child(
                div()
                    .flex_1()
                    .shortened()
                    .readable(&symbol.name)
                    .child(symbol.name.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(skin.ink_faint)
                    .child((symbol.line + 1).to_string()),
            )
            .into_any_element()
    }

    /// A line of the document that is marked in some way.
    fn line_row(
        &self,
        base: Stateful<Div>,
        line: usize,
        mark: Option<jotnib_core::marks::Mark>,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(buffer) = self.buffer(cx) else {
            return base.into_any_element();
        };
        let text = buffer.read(cx).document.text().clone();
        if line >= text.line_count() {
            return base.into_any_element();
        }
        let content = match &mark {
            Some(mark) => beginning(&text, &mark.range).unwrap_or("Blank space".to_owned()),
            None => beginning(&text, &text.line_range(line)).unwrap_or("Empty line".to_owned()),
        };
        // Which highlighter it is must not be told by its color alone.
        let pen = mark.map(|mark| mark.pen as usize % PEN_NAMES.len());
        let place = match pen {
            Some(pen) => format!("Line {}, {}", line + 1, PEN_NAMES[pen].to_lowercase()),
            None => format!("Line {}", line + 1),
        };
        base.pl(px(EDGE))
            .gap(px(8.0))
            .named(format!("{place}: {content}"))
            .child(match pen {
                // It takes as much room as the sign of a bookmark.
                Some(pen) => div()
                    .id("pen")
                    .flex_none()
                    .px(px(8.0))
                    .py(px(7.0))
                    .m(px(-7.0))
                    .tooltip(ui::tooltip(PEN_NAMES[pen], None))
                    .child(
                        ui::dot(skin.pens[pen], 11.0)
                            .border_1()
                            .border_color(skin.ink_faint.opacity(0.5)),
                    )
                    .into_any_element(),
                None => div()
                    .flex_none()
                    .text_color(skin.accent)
                    .child(Icon::Bookmark.sized(13.0))
                    .into_any_element(),
            })
            .child(div().flex_1().shortened().child(content))
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.0))
                    .text_color(skin.ink_faint)
                    .child((line + 1).to_string()),
            )
            .into_any_element()
    }

    fn caret_line(&self, cx: &App) -> usize {
        self.workspace
            .read_with(cx, |workspace, cx| {
                let view = workspace.active_view(cx)?;
                let view = view.read(cx);
                let text = view.text(cx);
                let head = view.selections().primary().head;
                Some(text.line_of(head.min(text.len())))
            })
            .ok()
            .flatten()
            .unwrap_or(0)
    }
}

/// Where the arrow of a folder is. Rows without one have the place as well, so
/// that everything after it is in line, whatever the size of a pixel.
fn arrow_place(arrow: Option<Icon>, skin: &Skin) -> Div {
    div()
        .flex_none()
        .w(px(13.0))
        .text_color(skin.ink_faint)
        .children(arrow.map(|icon| icon.sized(13.0)))
}

/// Whether a line is in a symbol, but in none of the ones after it.
fn is_current_symbol(symbols: &[Symbol], index: usize, line: usize) -> bool {
    symbols[index].line <= line && symbols.get(index + 1).is_none_or(|next| next.line > line)
}

/// A letter on a coloured ground for what kind of symbol something is.
fn kind_badge(kind: SymbolKind, skin: &Skin) -> Div {
    let label = kind.label();
    let style = match kind {
        SymbolKind::Function | SymbolKind::Method => Style::Function,
        SymbolKind::Heading => Style::Heading,
        SymbolKind::Constant | SymbolKind::Variable | SymbolKind::Property => Style::Constant,
        _ => Style::Type,
    };
    let color = skin.look(style).color;
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.0))
        .rounded(px(5.0))
        .bg(color.opacity(if skin.is_dark { 0.2 } else { 0.12 }))
        .text_color(color)
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.chars().next().unwrap_or('?').to_string())
}

/// A picture for a file, by its name.
pub fn file_icon(name: &str) -> Icon {
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    match extension.to_ascii_lowercase().as_str() {
        "lock" | "pem" | "key" | "crt" => Icon::FileLock,
        "diff" | "patch" => Icon::FileDiff,
        "rs" | "js" | "ts" | "tsx" | "jsx" | "py" | "rb" | "go" | "c" | "h" | "cpp" | "hpp"
        | "cs" | "java" | "kt" | "swift" | "php" | "html" | "css" | "scss" | "sh" | "lua"
        | "sql" | "vue" | "svelte" | "zig" | "json" | "xml" | "yaml" | "yml" | "toml" => {
            Icon::FileCode
        }
        _ => Icon::FileText,
    }
}

/// How far each level is indented. Where the sidebar is narrow, and something is
/// deep down, the names need the room more.
fn indent(width: f32, deepest: usize) -> f32 {
    // Everything else in a row, and as much of a name as can be read.
    const REST: f32 = 64.0 + 80.0;
    let step = (width - REST) / deepest.max(1) as f32;
    step.clamp(2.0, INDENT)
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        let base = div()
            .flex()
            .flex_col()
            .size_full()
            .text_size(px(13.0))
            .text_color(skin.ink_soft)
            .child(self.section_tabs(window, cx));
        if self.section == Section::Search {
            return base.child(div().flex_1().min_h_0().child(self.search.clone()));
        }
        let rows = self.rows(cx);
        let heights: Vec<f32> = rows.iter().map(Row::height).collect();
        let scroll = self.scroll.clone();
        let has_focus = self.focus.is_focused(window);
        let has_folder = self
            .workspace
            .read_with(cx, |workspace, _| !workspace.folders.is_empty())
            .unwrap_or(false);
        let step = indent(self.width, self.deepest(&rows, cx));
        let list = ui::long_list("rows", &scroll, &heights, window, |index| {
            let has_keyboard = has_focus && self.chosen.as_ref() == Some(&rows[index]);
            self.row(index, &rows[index], step, has_keyboard, &skin, cx)
        })
        .role(Role::List)
        .aria_size_of_set(rows.len())
        .aria_label(match self.section {
            Section::Files => "Files",
            Section::Symbols => "Symbols",
            _ => "Bookmarks and highlights",
        })
        .track_focus(&self.focus)
        .pb(px(8.0))
        .on_key_down(cx.listener(Self::on_key));
        let base = base.child(div().flex_none().h(px(4.0)));
        base.when(self.section == Section::Symbols, |this| {
            let icon = Icon::Filter.sized(14.0).into_any_element();
            let filter = &self.symbol_filter;
            let field = ui::field_box(filter, Some(icon), None, window, cx)
                .h(px(30.0))
                .rounded(px(8.0));
            this.child(
                div()
                    .flex_none()
                    .px(px(EDGE))
                    .pb(px(8.0))
                    .on_key_down(cx.listener(Self::on_filter_key))
                    .child(field),
            )
        })
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list)
                .child(scroll::bar("bar", &scroll).in_gap()),
        )
        .when(self.section == Section::Files && !has_folder, |this| {
            let what = commands::find("open-folder")
                .expect("it exists")
                .what
                .clone();
            this.child(
                div().flex_none().p(px(EDGE)).child(
                    ui::button("sidebar-open-folder", "Open Folder…", false, cx)
                        .w_full()
                        .on_press(move |_, window, cx| {
                            window.dispatch_action(what.action(), cx);
                        }),
                ),
            )
        })
    }
}

/// How a part of a text begins, as soon as there is something to read.
fn beginning(text: &Text, range: &Range<usize>) -> Option<String> {
    /// More characters than a row has room for.
    const ENOUGH: usize = 120;
    let lines = text.line_of(range.start)..=text.line_of(range.end);
    lines.take(100).find_map(|line| {
        let own = text.line_range(line);
        let (mut at, end) = (range.start.max(own.start), range.end.min(own.end));
        // A line can be as long as the whole file.
        let characters = text.chars_from(at).take(10_000).take_while(|character| {
            at += character.len_utf8();
            at <= end
        });
        let characters = characters.skip_while(|character| character.is_whitespace());
        let content: String = characters.take(ENOUGH + 1).collect();
        let content = content.trim_end();
        Some(match content.char_indices().nth(ENOUGH) {
            Some((cut, _)) => format!("{}…", content[..cut].trim_end()),
            None if content.is_empty() => return None,
            None => content.to_owned(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_marked_is_told_by_how_it_begins() {
        let text = Text::from("one two\n\n   \n\tthree\nfour");
        let of = |range: Range<usize>| beginning(&text, &range);
        assert_eq!(of(4..7).as_deref(), Some("two"));
        assert_eq!(of(0..27).as_deref(), Some("one two"));
        // From the end of a line on, it is what comes next.
        assert_eq!(of(7..27).as_deref(), Some("three"));
        assert_eq!(of(3..4), None);
        assert_eq!(of(7..12), None);
        assert_eq!(of(27..27), None);
        let long = Text::from("é".repeat(200));
        assert_eq!(beginning(&long, &(0..400)), Some("é".repeat(120) + "…"));
        assert_eq!(beginning(&long, &(0..240)), Some("é".repeat(120)));
        let words = Text::from("ab ".repeat(100));
        assert_eq!(beginning(&words, &(0..300)).unwrap().len(), 119 + 3);
        let blanks = Text::from(" ".repeat(200_000));
        assert_eq!(beginning(&blanks, &(0..200_000)), None);
    }
}
