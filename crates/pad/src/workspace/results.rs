//! The list of matches below the text, from one document or from many files.

use std::{ops::Range, path::PathBuf};

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, HighlightStyle,
    IntoElement, KeyDownEvent, Render, Role, ScrollHandle, SharedString, StyledText, WeakEntity,
    Window, div, prelude::*, px,
};
use pad_core::{
    editor::{count, grouped},
    files::{FileMatches, MatchingLine, Summary},
};

use super::{GoTo, Workspace, readable_path};
use crate::{
    assets::{CODE_FONT, Icon},
    buffer::Buffer,
    skin::{ActiveSkin, Skin},
    state::AppState,
    ui::{self, Named, Watched},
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

pub struct Results {
    workspace: WeakEntity<Workspace>,
    pub groups: Vec<Group>,
    pub summary: Option<Summary>,
    pub is_running: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    chosen: Option<(usize, Option<usize>)>,
}

impl Focusable for Results {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Results {
    pub fn new(workspace: WeakEntity<Workspace>, cx: &mut Context<Self>) -> Self {
        Self {
            workspace,
            groups: Vec::new(),
            summary: None,
            is_running: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            chosen: None,
        }
    }

    /// Makes room for a new search.
    pub fn begin(&mut self, cx: &mut Context<Self>) {
        self.groups.clear();
        self.summary = None;
        self.is_running = true;
        self.scroll = ScrollHandle::new();
        self.chosen = None;
        cx.notify();
    }

    pub fn add_files(&mut self, found: Vec<FileMatches>, cx: &mut Context<Self>) {
        if found.is_empty() {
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
        buffer: &Entity<Buffer>,
        lines: Vec<MatchingLine>,
        cx: &mut Context<Self>,
    ) {
        if lines.is_empty() {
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

    pub fn finish(&mut self, summary: Summary, cx: &mut Context<Self>) {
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

    fn group_row(&self, index: usize, skin: &Skin, cx: &mut Context<Self>) -> AnyElement {
        let group = &self.groups[index];
        let is_chosen = self.chosen == Some((index, None));
        let icon = if group.is_closed {
            Icon::ChevronRight
        } else {
            Icon::ChevronDown
        };
        let matches = count(group.matches, "match", "matches");
        div()
            .id(("group", index))
            .role(Role::ListItem)
            .named(format!("{}, {matches}", group.name))
            .aria_expanded(!group.is_closed)
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(GROUP))
            .px(px(18.0))
            .text_size(px(13.0))
            .when(is_chosen, |this| this.bg(skin.hover))
            .hover(|style| style.bg(skin.hover.opacity(0.5)))
            .on_click(cx.listener(move |this, _, window, cx| {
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
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .readable(&group.name)
                    .child(group.name.clone()),
            )
            .child(
                // Gives way long before the name does.
                div()
                    .min_w_0()
                    .flex_shrink(1000.0)
                    .truncate()
                    .text_color(skin.ink_soft)
                    .child(group.folder.clone()),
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
            .named(format!("Line {}: {text}", line.line + 1))
            .flex()
            .items_center()
            .gap(px(14.0))
            .h(px(LINE))
            .pl(px(18.0))
            .pr(px(18.0))
            .font_family(SharedString::from(cx.settings().font.clone()))
            .text_size(px(12.5))
            .when(is_chosen, |this| this.bg(skin.hover))
            .hover(|style| style.bg(skin.hover.opacity(0.5)))
            .on_click(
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
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(StyledText::new(text).with_highlights(highlights)),
            )
            .into_any_element()
    }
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
        let scroll = self.scroll.clone();
        let _ = CODE_FONT;
        let list = ui::long_list("results", &scroll, &heights, window, |index| {
            match rows[index] {
                (group, None) => self.group_row(group, &skin, cx),
                (group, Some(line)) => self.line_row(group, line, &skin, cx),
            }
        })
        .role(Role::List)
        .named("Matches")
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
                            .role(Role::Status)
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
                                    .truncate()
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
                        .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    ),
            )
            .child(div().flex_1().min_h_0().w_full().pb(px(6.0)).child(list))
    }
}
