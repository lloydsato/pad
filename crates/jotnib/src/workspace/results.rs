//! The list of matches below the text, from one document or from many files.

use std::{ops::Range, path::PathBuf};

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, HighlightStyle,
    IntoElement, KeyDownEvent, Render, Role, ScrollHandle, SharedString, StyledText, Subscription,
    WeakEntity, Window, div, prelude::*, px,
};
use jotnib_core::{
    editor::{count, grouped},
    files::{FileMatches, MatchingLine, Summary},
};

use super::{GoTo, Workspace};
use crate::{
    assets::Icon,
    buffer::Buffer,
    paths::{path_text, readable_path},
    scroll,
    skin::{ActiveSkin, Skin},
    state::AppState,
    ui::{self, EDGE, Named, Shortened, Spoken, Watched},
};

const GROUP: f32 = 28.0;
const LINE: f32 = 24.0;

/// Where a group of matches is from.
#[derive(Clone)]
pub enum Source {
    File(PathBuf),
    Note(WeakEntity<Buffer>),
}

pub struct Group {
    pub source: Source,
    pub name: SharedString,
    folder: SharedString,
    lines: Vec<MatchingLine>,
    matches: usize,
    is_closed: bool,
}

/// One search. What it finds is only taken while its list is the one on show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Search(usize);

pub struct Results {
    workspace: WeakEntity<Workspace>,
    /// The one that the list is from.
    search: Search,
    pub groups: Vec<Group>,
    pub summary: Option<Summary>,
    pub is_running: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    chosen: Option<(usize, Option<usize>)>,
    _subscriptions: [Subscription; 2],
}

impl Focusable for Results {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Results {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let subscriptions = [
            cx.on_focus(&focus, window, |this, window, cx| {
                // The mouse is at a row already.
                if this.chosen.is_none() && window.last_input_was_keyboard() {
                    this.chosen = this.rows().first().copied();
                }
                cx.notify();
            }),
            cx.on_blur(&focus, window, |_, _, cx| cx.notify()),
        ];
        Self {
            workspace,
            search: Search::default(),
            groups: Vec::new(),
            summary: None,
            is_running: false,
            scroll: ScrollHandle::new(),
            focus,
            chosen: None,
            _subscriptions: subscriptions,
        }
    }

    /// Makes room for a new search. Nothing is taken from earlier ones that are
    /// still going on.
    pub fn begin(&mut self, cx: &mut Context<Self>) -> Search {
        self.search.0 += 1;
        self.groups.clear();
        self.summary = None;
        self.is_running = true;
        self.scroll = ScrollHandle::new();
        self.chosen = None;
        cx.notify();
        self.search
    }

    /// Whether the list is that of a search, and not of a later one.
    pub fn is_of(&self, search: Search) -> bool {
        self.search == search
    }

    pub fn add_files(&mut self, search: Search, found: Vec<FileMatches>, cx: &mut Context<Self>) {
        if found.is_empty() || !self.is_of(search) {
            return;
        }
        let roots = self
            .workspace
            .read_with(cx, |workspace, _| workspace.folders.clone())
            .unwrap_or_default();
        for file in found {
            let parent = file.path.parent().unwrap_or(&file.path);
            // Below an open folder, the rest of the path says enough.
            let folder = roots
                .iter()
                .find_map(|root| parent.strip_prefix(root).ok())
                .map_or_else(|| readable_path(parent), |rest| rest.display().to_string());
            let name = file.path.file_name().unwrap_or_default();
            let group = Group {
                name: name.to_string_lossy().into_owned().into(),
                folder: folder.into(),
                matches: file.lines.iter().map(|line| line.ranges.len()).sum(),
                lines: file.lines,
                source: Source::File(file.path),
                is_closed: false,
            };
            // Files are searched side by side and come in any order. Sorted in,
            // they stay where they are from the start.
            let key = |group: &Group| match &group.source {
                Source::File(path) => path.clone(),
                Source::Note(_) => PathBuf::new(),
            };
            let at = self
                .groups
                .partition_point(|known| key(known) < key(&group));
            self.groups.insert(at, group);
        }
        cx.notify();
    }

    /// The matches in a document that is open.
    pub fn add_buffer(
        &mut self,
        search: Search,
        buffer: &Entity<Buffer>,
        lines: Vec<MatchingLine>,
        cx: &mut Context<Self>,
    ) {
        if lines.is_empty() || !self.is_of(search) {
            return;
        }
        let state = buffer.read(cx);
        let (source, folder) = match &state.path {
            Some(path) => (
                Source::File(path.clone()),
                path.parent().map(readable_path).unwrap_or_default(),
            ),
            None => (Source::Note(buffer.downgrade()), "Note".to_owned()),
        };
        self.groups.push(Group {
            source,
            name: state.name(),
            folder: folder.into(),
            matches: lines.iter().map(|line| line.ranges.len()).sum(),
            lines,
            is_closed: false,
        });
        cx.notify();
    }

    pub fn finish(&mut self, search: Search, summary: Summary, cx: &mut Context<Self>) {
        if !self.is_of(search) {
            return;
        }
        self.summary = Some(summary);
        self.is_running = false;
        cx.notify();
    }

    pub fn matches(&self) -> usize {
        self.groups.iter().map(|group| group.matches).sum()
    }

    /// Every row: a group, or a line of one.
    fn rows(&self) -> Vec<(usize, Option<usize>)> {
        let mut rows = Vec::new();
        for (index, group) in self.groups.iter().enumerate() {
            rows.push((index, None));
            if !group.is_closed {
                rows.extend((0..group.lines.len()).map(|line| (index, Some(line))));
            }
        }
        rows
    }

    fn open(
        &mut self,
        (group, line): (usize, Option<usize>),
        take_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(line) = line else {
            if let Some(group) = self.groups.get_mut(group) {
                group.is_closed = !group.is_closed;
            }
            cx.notify();
            return;
        };
        let Some(group) = self.groups.get(group) else {
            return;
        };
        let Some(line) = group.lines.get(line) else {
            return;
        };
        let target = GoTo::Found {
            line: line.line,
            offset: line.offset,
            length: line.length,
            snippet: line.text.clone(),
            within: line.ranges.first().map_or(0, |range| range.start),
        };
        let source = group.source.clone();
        let workspace = self.workspace.clone();
        let focus = self.focus.clone();
        window.defer(cx, move |window, cx| {
            let _ = workspace.update(cx, |workspace, cx| match source {
                Source::File(path) => {
                    workspace.open_path_as(path, Some(target), !take_focus, window, cx);
                }
                Source::Note(buffer) => {
                    if let Some(buffer) = buffer.upgrade() {
                        workspace.show_buffer(buffer, window, cx);
                        workspace.go_there(Some(target), window, cx);
                    }
                }
            });
            if !take_focus {
                window.focus(&focus, cx);
            }
        });
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let rows = self.rows();
        let at = self
            .chosen
            .and_then(|chosen| rows.iter().position(|row| *row == chosen));
        let last = rows.len().saturating_sub(1);
        let next = match event.keystroke.key.as_str() {
            "down" => at.map_or(0, |at| (at + 1).min(last)),
            "up" => at.map_or(last, |at| at.saturating_sub(1)),
            "home" => 0,
            "end" => last,
            key @ ("enter" | "space") => {
                if let Some(at) = at {
                    self.open(rows[at], key == "enter", window, cx);
                }
                cx.stop_propagation();
                return;
            }
            "left" | "right" => {
                if let Some((group, _)) = at.map(|at| rows[at]) {
                    self.groups[group].is_closed = event.keystroke.key == "left";
                    self.chosen = Some((group, None));
                    cx.notify();
                }
                cx.stop_propagation();
                return;
            }
            "escape" => {
                self.close(window, cx);
                cx.stop_propagation();
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        self.chosen = rows.get(next).copied();
        let heights: Vec<f32> = rows.iter().map(height).collect();
        ui::reveal_row(&self.scroll, &heights, next);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        window.defer(cx, move |window, cx| {
            let _ = workspace.update(cx, |workspace, cx| workspace.hide_results(window, cx));
        });
    }

    fn title(&self) -> (String, String) {
        let found = self.matches();
        if self.is_running {
            return match found {
                0 => ("Searching…".to_owned(), String::new()),
                found => (count(found, "match", "matches"), " so far".to_owned()),
            };
        }
        let Some(summary) = &self.summary else {
            return (String::new(), String::new());
        };
        if let Some(problem) = &summary.problem
            && found == 0
        {
            return (problem.clone(), String::new());
        }
        let many = if summary.is_partial { "More than " } else { "" };
        let title = format!("{many}{}", count(found, "match", "matches"));
        let rest = match summary.files_searched {
            0 | 1 if self.groups.len() <= 1 => match self.groups.first() {
                Some(group) => format!(" in {}", group.name),
                None => String::new(),
            },
            searched => format!(
                " in {} of {}",
                grouped(self.groups.len()),
                count(searched, "file", "files")
            ),
        };
        (title, rest)
    }

    fn group_row(
        &self,
        index: usize,
        position: usize,
        has_keyboard: bool,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = &self.groups[index];
        let is_chosen = self.chosen == Some((index, None));
        let icon = if group.is_closed {
            Icon::ChevronRight
        } else {
            Icon::ChevronDown
        };
        let state = if group.is_closed {
            "collapsed"
        } else {
            "expanded"
        };
        let matches = count(group.matches, "match", "matches");
        let mut spoken = format!("{}, {matches}", group.name);
        if !group.folder.is_empty() {
            spoken = format!("{spoken}, {}", group.folder);
        }
        div()
            .id(("group", index))
            .role(Role::ListItem)
            .aria_position_in_set(position)
            .known_as(spoken.clone().into())
            .aria_label(ui::spoken_with(spoken, &[ui::open_state(state)]))
            .aria_expanded(!group.is_closed)
            .when(is_chosen, |this| this.aria_active_descendant())
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(GROUP))
            .ml(px(EDGE))
            .mr(px(beside(cx)))
            .px(px(10.0))
            .rounded(px(6.0))
            .text_size(px(13.0))
            .when(is_chosen, |this| this.bg(skin.hover))
            .when(is_chosen && has_keyboard, |this| {
                this.shadow(ui::focus_ring(skin))
            })
            .hover(|style| style.bg(skin.hover.opacity(0.5)))
            .on_press(cx.listener(move |this, _, window, cx| {
                this.chosen = Some((index, None));
                this.open((index, None), false, window, cx);
            }))
            .child(
                div()
                    .flex_none()
                    .text_color(skin.ink_faint)
                    .child(icon.sized(13.0)),
            )
            .child(
                div()
                    .min_w_0()
                    .shortened()
                    .font_weight(FontWeight::SEMIBOLD)
                    .readable(&group.name)
                    .child(group.name.clone()),
            )
            .child(
                // Gives way long before the name does.
                div()
                    .min_w_0()
                    .flex_shrink(1000.0)
                    .within()
                    .text_color(skin.ink_soft)
                    .child(path_text(group.folder.clone())),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(skin.ink_soft)
                    .readable(&matches)
                    .child(matches),
            )
            .into_any_element()
    }

    fn line_row(
        &self,
        group: usize,
        index: usize,
        position: usize,
        has_keyboard: bool,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line = &self.groups[group].lines[index];
        let is_chosen = self.chosen == Some((group, Some(index)));
        // Tabs would be drawn as nothing.
        let text = line.text.replace('\t', " ");
        let style = HighlightStyle {
            background_color: Some(skin.same_text),
            ..HighlightStyle::default()
        };
        let highlights: Vec<(Range<usize>, HighlightStyle)> = line
            .ranges
            .iter()
            .filter(|range| !range.is_empty())
            .map(|range| (range.clone(), style))
            .collect();
        let row = (group, Some(index));
        div()
            .id(("line", group * 1_000_003 + index))
            .role(Role::ListItem)
            .aria_position_in_set(position)
            .named(match text.trim_end() {
                "" if text.is_empty() => format!("Line {}, empty", line.line + 1),
                "" => format!("Line {}, only blanks", line.line + 1),
                text => format!("Line {}: {text}", line.line + 1),
            })
            .when(is_chosen, |this| this.aria_active_descendant())
            .flex()
            .items_center()
            .gap(px(14.0))
            .h(px(LINE))
            .ml(px(EDGE))
            .mr(px(beside(cx)))
            .px(px(10.0))
            .rounded(px(6.0))
            .font_family(SharedString::from(cx.settings().font.clone()))
            .text_size(px(12.5))
            .when(is_chosen, |this| this.bg(skin.hover))
            .when(is_chosen && has_keyboard, |this| {
                this.shadow(ui::focus_ring(skin))
            })
            .hover(|style| style.bg(skin.hover.opacity(0.5)))
            .on_press(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    this.chosen = Some(row);
                    this.open(row, event.click_count() > 1, window, cx);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(62.0))
                    .text_color(skin.ink_faint)
                    .text_right()
                    .child((line.line + 1).to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .shortened()
                    .child(StyledText::new(text).with_highlights(highlights)),
            )
            .into_any_element()
    }
}

/// Between the rows and the edge, where a bar that is always there has room.
fn beside(cx: &App) -> f32 {
    if scroll::hides(cx) {
        EDGE
    } else {
        scroll::TRACK
    }
}

/// The bar in that room. It is below the one of the text if both are always there.
fn bar(scroll: &ScrollHandle, cx: &App) -> scroll::Bar {
    let bar = scroll::bar("bar", scroll);
    if scroll::hides(cx) { bar.in_gap() } else { bar }
}

fn height((_, line): &(usize, Option<usize>)) -> f32 {
    if line.is_some() { LINE } else { GROUP }
}

impl Render for Results {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        let rows = self.rows();
        let heights: Vec<f32> = rows.iter().map(height).collect();
        let (title, rest) = self.title();
        let problem = self
            .summary
            .as_ref()
            .and_then(|summary| summary.problem.clone())
            .filter(|_| !self.groups.is_empty());
        let spoken: Vec<&str> = [title.as_str(), rest.as_str()]
            .into_iter()
            .chain(problem.as_deref().map(|_| ". "))
            .chain(problem.as_deref())
            .collect();
        let spoken = spoken.concat();
        let scroll = self.scroll.clone();
        let has_keyboard = ui::shows_focus(&self.focus, window);
        let list = ui::long_list("results", &scroll, &heights, window, |index| {
            match rows[index] {
                (group, None) => self.group_row(group, index, has_keyboard, &skin, cx),
                (group, Some(line)) => self.line_row(group, line, index, has_keyboard, &skin, cx),
            }
        })
        .role(Role::List)
        .aria_label("Matches")
        .aria_size_of_set(rows.len())
        .track_focus(&self.focus)
        .on_key_down(cx.listener(Self::on_key));
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(px(38.0))
                    .pl(px(18.0))
                    .pr(px(12.0))
                    .text_size(px(13.0))
                    .child(
                        div()
                            .id("results-title")
                            // While it goes on, it is there to be read, but
                            // nobody wants to hear it count.
                            .map(|this| match self.is_running {
                                true => this.says(spoken),
                                false => this.announces(spoken),
                            })
                            .flex()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .shortened()
                                    .text_color(skin.ink_soft)
                                    .child(rest),
                            )
                            .children(problem.map(|problem| {
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .pl(px(12.0))
                                    .text_color(skin.on_removed)
                                    .child(problem)
                            })),
                    )
                    .child(
                        ui::icon_button(
                            "close-results",
                            Icon::Close,
                            "Close Results",
                            26.0,
                            false,
                            cx,
                        )
                        .on_press(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(list)
                    .child(bar(&scroll, cx)),
            )
    }
}
