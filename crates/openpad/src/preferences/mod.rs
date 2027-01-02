//! The settings window. Everything in it is written to the settings file at
//! once; there is nothing to confirm.

mod rows;
mod shortcuts;

use std::rc::Rc;

use accesskit::Orientation;
use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    IntoElement, KeyDownEvent, Pixels, Render, Role, ScrollHandle, SharedString, Stateful,
    Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowButton, WindowDecorations,
    WindowOptions, div, point, prelude::*, px,
};
use openpad_core::command::Command;

use crate::{
    assets::Icon,
    commands::{AppCommand, Do},
    editor::{EditorView, Run, ViewEvent},
    frame::{self, Grip},
    macros,
    menu::{Closed, Menu},
    picker::{Opening, Picker},
    problems, scripts, scroll,
    skin::{ActiveSkin, Skin},
    state::AppState,
    ui::{self, EDGE, Named, Rounding, Spoken, Watched},
};
use rows::Row;
use shortcuts::Capture;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    General,
    Appearance,
    Editor,
    Files,
    Languages,
    Shortcuts,
    Macros,
    Scripts,
    About,
}

impl Section {
    pub const ALL: [Self; 9] = [
        Self::General,
        Self::Appearance,
        Self::Editor,
        Self::Files,
        Self::Languages,
        Self::Shortcuts,
        Self::Macros,
        Self::Scripts,
        Self::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Editor => "Editor",
            Self::Files => "Files and Backup",
            Self::Languages => "Languages",
            Self::Shortcuts => "Shortcuts",
            Self::Macros => "Macros",
            Self::Scripts => "Scripts",
            Self::About => "About OpenPad++",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::General => Icon::Settings,
            Self::Appearance => Icon::Palette,
            Self::Editor => Icon::Type,
            Self::Files => Icon::History,
            Self::Languages => Icon::Languages,
            Self::Shortcuts => Icon::Keyboard,
            Self::Macros => Icon::Play,
            Self::Scripts => Icon::Terminal,
            Self::About => Icon::Info,
        }
    }
}

const NAVIGATION: f32 = 212.0;
const IS_MAC: bool = cfg!(target_os = "macos");
/// How high each of them is there, and how much room there is above the title.
const SECTION: f32 = 32.0;
const HEADER: f32 = 18.0;
/// Beside the settings, and how wide they are at most: a switch should not be
/// far from what it is for.
const MARGIN: f32 = 28.0;
const WIDEST: f32 = 720.0;
/// The room of the button that closes the window. Its cross, in the middle of 28
/// points and 8 wide, ends where the switches do.
const CLOSE: f32 = MARGIN - 10.0 + 28.0;

/// The room for the page beside the names of the sections.
fn page_width(window: &Window) -> f32 {
    f32::from(frame::size(window).width) - NAVIGATION - 8.0
}

/// How much of it is left empty on both sides.
fn side(window: &Window) -> f32 {
    ((page_width(window) - WIDEST) / 2.0).max(MARGIN).floor()
}

pub struct Preferences {
    section: Section,
    search: Entity<EditorView>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    /// The names of the sections are one stop for the keyboard, and so are the
    /// themes and the list of shortcuts.
    sections: FocusHandle,
    themes: FocusHandle,
    list: FocusHandle,
    /// The command in that list which the keyboard is at.
    chosen: Option<String>,
    page: FocusHandle,
    parts: ui::Parts,
    picker: Option<(Entity<Picker>, Subscription)>,
    menu: Option<(Entity<Menu>, Subscription)>,
    grip: Grip,
    /// The command the menu is for.
    menu_for: Option<String>,
    capture: Option<Capture>,
    /// The language whose own settings are on show.
    language: String,
    /// What a new file type looks like, and what it is shown as.
    pattern: Entity<EditorView>,
    pattern_language: String,
    rulers: Entity<EditorView>,
    /// Every font, and whether its letters are all the same width.
    fonts: Rc<[(SharedString, bool)]>,
    looking_for_fonts: Option<Task<()>>,
    /// Macros with the number of their steps.
    macros: Vec<(String, usize)>,
    /// Scripts with what they say about themselves.
    scripts: Vec<(String, String)>,
    /// How much room older versions take up, in bytes.
    versions_size: Option<u64>,
    message: Option<(SharedString, bool)>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Preferences {
    /// Where the keyboard is at first. Nothing shows it until a key is pressed.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.sections.clone()
    }
}

/// Shows the settings, in the window that is open already if there is one.
pub fn open(section: Section, cx: &mut App) {
    let open = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<Preferences>());
    if let Some(open) = open {
        let _ = open.update(cx, |this, window, cx| {
            window.activate_window();
            this.show(section, window, cx);
        });
        return;
    }
    let bounds = Bounds::centered(None, frame::around(880.0, 680.0), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(frame::around(740.0, 440.0)),
        titlebar: Some(TitlebarOptions {
            title: Some("Settings".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(18.0), px(19.0))),
        }),
        app_owns_titlebar_drag: true,
        window_decorations: Some(WindowDecorations::Client),
        window_background: frame::background(),
        app_id: Some(crate::APP_ID.to_owned()),
        ..WindowOptions::default()
    };
    let opening = frame::open(options, cx, |window, cx| {
        let this = cx.new(|cx| Preferences::new(window, cx));
        let focus = this.focus_handle(cx);
        window.focus(&focus, cx);
        this
    });
    cx.spawn(async move |cx| {
        if let Ok(window) = opening.await {
            let _ = window.update(cx, |this, window, cx| this.show(section, window, cx));
        }
    })
    .detach();
}

impl Preferences {
    #[cfg(test)]
    pub fn has_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = EditorView::field("Search settings", "Search settings", false, window, cx);
        let pattern = EditorView::field("File name or ending", "*.conf", true, window, cx);
        let name = "Rulers: columns to draw a line at, separated by commas";
        let rulers = EditorView::field(name, "80, 120", true, window, cx);
        let stop = || cx.focus_handle().tab_stop(true);
        let (sections, themes, list) = (stop(), stop(), stop());
        let subscriptions = vec![
            cx.on_focus(&list, window, |this, window, cx| {
                this.enter_list(window, cx)
            }),
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, ViewEvent::Edited) {
                    this.scroll.set_offset(point(px(0.0), px(0.0)));
                }
                cx.notify();
            }),
            cx.observe(&pattern, |_, _, cx| cx.notify()),
            cx.subscribe(&rulers, |this, _, event, cx| {
                if matches!(event, ViewEvent::Edited) {
                    this.rulers_edited(cx);
                }
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                // Macros and scripts are files that may have changed meanwhile.
                if window.is_window_active() {
                    this.read_files(cx);
                }
                cx.notify();
            }),
            // A button that is gone once it was pressed takes the focus along.
            cx.on_focus_lost(window, |_, window, cx| {
                cx.defer_in(window, |this, window, cx| {
                    if !this.parts.stay(window, cx) {
                        window.focus(&this.sections, cx);
                    }
                });
            }),
            cx.observe_button_layout_changed(window, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, window, cx| {
                crate::state::apply_theme(window.appearance(), cx);
            }),
        ];
        Self {
            section: Section::General,
            search,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            sections,
            themes,
            list,
            chosen: None,
            page: cx.focus_handle(),
            parts: ui::Parts::default(),
            picker: None,
            menu: None,
            grip: Grip::default(),
            menu_for: None,
            capture: None,
            language: "markdown".to_owned(),
            pattern,
            pattern_language: "text".to_owned(),
            rulers,
            fonts: Rc::new([]),
            looking_for_fonts: None,
            macros: Vec::new(),
            scripts: Vec::new(),
            versions_size: None,
            message: None,
            _subscriptions: subscriptions,
        }
    }

    fn show(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.section = section;
        self.capture = None;
        self.message = None;
        self.scroll.set_offset(point(px(0.0), px(0.0)));
        // Where the keyboard was on one page means nothing on the next.
        self.parts = ui::Parts::default();
        if !self.query(cx).is_empty() {
            self.search
                .update(cx, |search, cx| search.set_text("", window, cx));
        }
        let rulers: Vec<String> = cx.settings().rulers.iter().map(usize::to_string).collect();
        self.rulers.update(cx, |field, cx| {
            field.set_text(&rulers.join(", "), window, cx)
        });
        self.read_files(cx);
        self.look_for_fonts(cx);
        cx.notify();
    }

    fn query(&self, cx: &App) -> String {
        let text = self.search.read(cx).text(cx).to_string();
        text.trim().to_lowercase()
    }

    fn read_files(&mut self, cx: &mut Context<Self>) {
        self.macros = macros::saved(cx)
            .into_iter()
            .map(|name| {
                let steps = macros::load(&name, cx).map_or(0, |steps| steps.len());
                (name, steps)
            })
            .collect();
        self.scripts = scripts::all(cx)
            .into_iter()
            .map(|name| {
                let about = scripts::about(&name, cx);
                let about = about.unwrap_or_else(|| name.clone());
                (name, about)
            })
            .collect();
        let versions = cx.state().versions.clone();
        let work = cx.background_spawn(async move { versions.size() });
        cx.spawn(async move |this, cx| {
            let size = work.await;
            let _ = this.update(cx, |this, cx| {
                this.versions_size = Some(size);
                cx.notify();
            });
        })
        .detach();
    }

    /// Finds out which fonts are there, and which are meant for code. Measuring
    /// hundreds of them takes a moment.
    fn look_for_fonts(&mut self, cx: &mut Context<Self>) {
        if !self.fonts.is_empty() || self.looking_for_fonts.is_some() {
            return;
        }
        let text_system = cx.text_system().clone();
        let work = cx.background_spawn(async move {
            let mut names = text_system.all_font_names();
            names.push(crate::assets::CODE_FONT.to_owned());
            // Names with a dot are for the system itself.
            names.retain(|name| !name.starts_with('.') && !name.trim().is_empty());
            names.sort_by_key(|name| name.to_lowercase());
            names.dedup();
            let mut fonts: Vec<(SharedString, bool)> = names
                .into_iter()
                .map(|name| {
                    let name = SharedString::from(name);
                    let id = text_system.resolve_font(&gpui::font(name.clone()));
                    let width = |letter| {
                        text_system
                            .advance(id, px(16.0), letter)
                            .map(|advance| f32::from(advance.width))
                    };
                    let is_fixed = match (width('i'), width('W')) {
                        (Ok(narrow), Ok(wide)) => narrow > 0.0 && (narrow - wide).abs() < 0.01,
                        _ => false,
                    };
                    (name, is_fixed)
                })
                .collect();
            // The ones for code first.
            fonts.sort_by_key(|(_, is_fixed)| !is_fixed);
            fonts
        });
        self.looking_for_fonts = Some(cx.spawn(async move |this, cx| {
            let fonts = work.await;
            let _ = this.update(cx, |this, cx| {
                this.fonts = fonts.into();
                this.looking_for_fonts = None;
                cx.notify();
            });
        }));
    }

    fn say(&mut self, text: impl Into<SharedString>, failed: bool, cx: &mut Context<Self>) {
        self.message = Some((text.into(), failed));
        cx.notify();
    }

    /// Opens a list to choose from.
    fn pick(
        &mut self,
        opening: Opening,
        act: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let act = move |index, window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                act(this, index, window, cx);
                cx.notify();
            });
        };
        let picker = Picker::open(opening, act, window, cx);
        let closed = cx.subscribe(&picker, |this, _, _: &Closed, cx| {
            this.picker = None;
            cx.notify();
        });
        self.picker = Some((picker, closed));
        cx.notify();
    }

    /// Goes from the names of the sections to the search field, to the page and
    /// around again.
    fn go_to_part(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() || self.menu.is_some() {
            return;
        }
        let search = self.search.focus_handle(cx);
        let parts = [self.sections.clone(), search, self.page.clone()];
        let has_focus = |part: &FocusHandle| part.contains_focused(window, cx);
        let here = parts.iter().position(has_focus);
        let next = &parts[ui::next_part(here, back, parts.len())];
        if *next == self.page {
            ui::enter(next, window, cx);
        } else {
            window.focus(next, cx);
        }
    }

    // ----- drawing ----------------------------------------------------------------

    fn navigation(
        &self,
        is_searching: bool,
        skin: &Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_keyboard = ui::shows_focus(&self.sections, window);
        div()
            .id("navigation")
            .role(Role::TabList)
            .aria_label("Settings")
            .aria_size_of_set(Section::ALL.len())
            .aria_orientation(Orientation::Vertical)
            .track_focus(&self.sections)
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let at = Section::ALL.iter().position(|it| *it == this.section);
                if let Some(next) = ui::arrow_key(event, at, Section::ALL.len()) {
                    cx.stop_propagation();
                    this.show(Section::ALL[next], window, cx);
                } else if matches!(event.keystroke.key.as_str(), "enter" | "space")
                    && !event.keystroke.modifiers.modified()
                {
                    cx.stop_propagation();
                    // What was found gives way to the section.
                    this.show(this.section, window, cx);
                    ui::enter(&this.page.clone(), window, cx);
                }
            }))
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.0))
            .w(px(NAVIGATION))
            .px(px(EDGE))
            .children(
                Section::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, section)| {
                        let is_on = self.section == section && !is_searching;
                        let ring = ui::focus_ring(skin);
                        let hover = skin.hover.opacity(0.6);
                        div()
                            .id(section.title())
                            .role(Role::Tab)
                            .named(section.title())
                            .aria_selected(is_on)
                            .aria_position_in_set(index)
                            .when(self.section == section, |this| {
                                this.aria_active_descendant()
                                    .when(has_keyboard, |this| this.shadow(ring))
                            })
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .h(px(SECTION))
                            .px(px(EDGE))
                            .rounded(px(8.0))
                            // What the app is comes last, a little apart.
                            .when(section == Section::About, |this| this.mt(px(12.0)))
                            .text_color(if is_on { skin.ink } else { skin.ink_soft })
                            .when(is_on, |this| {
                                this.bg(skin.hover).font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!is_on, |this| this.hover(move |style| style.bg(hover)))
                            .on_press(cx.listener(move |this, _, window, cx| {
                                this.show(section, window, cx);
                            }))
                            .child(
                                div()
                                    .flex_none()
                                    .child(section.icon().show())
                                    .text_color(if is_on { skin.accent } else { skin.ink_soft }),
                            )
                            .child(section.title())
                    }),
            )
            .into_any_element()
    }

    fn row(&self, row: Row, is_last: bool, skin: &Skin, cx: &App) -> AnyElement {
        let put_back = row.put_back.map(|put_back| {
            ui::icon_button(
                SharedString::from(format!("put-back-{}", row.spoken)),
                Icon::Restore,
                "Back to the usual setting",
                24.0,
                false,
                cx,
            )
            .aria_label(format!("{}: back to the usual setting", row.spoken))
            .on_press(move |_, _, cx| {
                crate::state::update_settings(cx, |settings| put_back(settings));
            })
        });
        // What is wide goes below the text if that would get too narrow.
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_x(px(16.0))
            .gap_y(px(8.0))
            .w_full()
            .min_h(px(61.0))
            .py(px(12.0))
            .when(!is_last, |this| this.border_b_1().border_color(skin.line))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .flex_basis(px(150.0))
                    .min_w_0()
                    .gap(px(2.0))
                    .watched(|| format!("the text {}", row.title), 120.0)
                    .child(div().text_size(px(14.0)).child(row.title))
                    .when(!row.about.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(px(12.5))
                                .text_color(skin.ink_soft)
                                .child(row.about),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .ml_auto()
                    .gap(px(16.0))
                    .children(put_back)
                    .children(row.control),
            )
            .into_any_element()
    }

    fn rows(&self, rows: Vec<Row>, skin: &Skin, cx: &App) -> Vec<AnyElement> {
        let last = rows.len().saturating_sub(1);
        rows.into_iter()
            .enumerate()
            .map(|(index, row)| self.row(row, index == last, skin, cx))
            .collect()
    }

    /// Everything that matches what was typed, under the names of the sections
    /// it is from.
    fn found(&self, query: &str, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let skin = cx.skin();
        let heading = |title: &'static str| {
            div()
                .id(title)
                .heads(title)
                .flex_none()
                .pt(px(18.0))
                .pb(px(2.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(skin.ink_soft)
                .child(title)
                .into_any_element()
        };
        let mut parts = Vec::new();
        for section in Section::ALL {
            let rows = self.section_rows(section, window, cx);
            let rows: Vec<Row> = rows.into_iter().filter(|row| row.matches(query)).collect();
            if !rows.is_empty() {
                parts.push(heading(section.title()));
                parts.extend(self.rows(rows, &skin, cx));
            }
        }
        let ids = self.matching_commands(query, cx);
        if !ids.is_empty() {
            parts.push(heading(Section::Shortcuts.title()));
            for id in ids.into_iter().take(40) {
                parts.push(self.shortcut_row(id, None, &skin, cx));
            }
        }
        if parts.is_empty() {
            let text = format!("No setting has to do with “{query}”");
            parts.push(
                div()
                    .id("nothing")
                    .announces(text.clone())
                    .pt(px(40.0))
                    .text_color(skin.ink_soft)
                    .child(text)
                    .into_any_element(),
            );
        }
        parts
    }

    fn contents(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let skin = cx.skin();
        let query = self.query(cx);
        if self.section == Section::Shortcuts {
            return self.shortcut_list(&query, &skin, window, cx);
        }
        let parts = if query.is_empty() {
            let mut parts = Vec::new();
            if self.section == Section::Appearance {
                parts.push(self.theme_tiles(&skin, window, cx));
            }
            let rows = self.section_rows(self.section, window, cx);
            parts.extend(self.rows(rows, &skin, cx));
            parts.extend(self.section_end(self.section, &skin, window, cx));
            parts
        } else {
            self.found(&query, window, cx)
        };
        self.parts.follow(&self.scroll, window, cx);
        let parts = self.parts.of(parts, cx);
        let page = ui::watches(div().id("settings"), &self.page)
            .flex()
            .flex_col()
            .size_full()
            .px(px(side(window)))
            .pb(px(20.0))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(parts);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(page)
            .child(scroll::bar("bar", &self.scroll))
            .into_any_element()
    }

    /// A button that opens a list.
    fn select(
        &self,
        id: &'static str,
        label: &'static str,
        value: impl Into<SharedString>,
        cx: &mut Context<Self>,
        open: impl Fn(&mut Self, Bounds<Pixels>, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let open = cx.listener(move |this, bounds, window, cx| open(this, *bounds, window, cx));
        let value = value.into();
        ui::drop_down(id, label, value.clone(), value, None, cx, open).w(px(200.0))
    }
}

impl Render for Preferences {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = cx.skin();
        let is_searching = !self.query(cx).is_empty() && self.section != Section::Shortcuts;
        let title = if is_searching {
            "Search Results"
        } else {
            self.section.title()
        };
        let contents = self.contents(window, cx);
        // There is only one, on the side where the desktop has it.
        let [before, after] = frame::buttons(window, cx);
        let close = |buttons: Vec<WindowButton>, at_right: bool| {
            let is_there = buttons.contains(&WindowButton::Close);
            is_there.then(|| frame::button(WindowButton::Close, Some(at_right), window, cx))
        };
        let (before, after) = (close(before, false), close(after, true));
        // Where there is no button above it, the first section is in line with
        // the title.
        let top = match IS_MAC || before.is_some() {
            true => 48.0,
            false => 8.0 + HEADER + (ui::FIELD - SECTION) / 2.0,
        };
        let icon = Icon::Search.sized(15.0).text_color(skin.ink_soft);
        let side = side(window);
        // The button that closes the window is in the same row.
        let end = match after {
            Some(_) => (side - CLOSE).max(MARGIN),
            None => side,
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .pl(px(side))
            .pr(px(end))
            .pt(px(HEADER))
            .pb(px(12.0))
            .child(
                div()
                    .id("title")
                    .heads(title)
                    .flex_none()
                    .text_size(px(20.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                frame::pressable(div().w(px(220.0)).min_w(px(110.0))).child(ui::field_box(
                    &self.search,
                    Some(icon.into_any_element()),
                    None,
                    window,
                    cx,
                )),
            );
        let message = self.message.clone().map(|(text, failed)| {
            div()
                .id("message")
                .announces(text.clone())
                .flex()
                .flex_none()
                .items_center()
                .min_h(px(40.0))
                .px(px(side))
                .border_t_1()
                .border_color(skin.line)
                .text_color(if failed {
                    skin.on_removed
                } else {
                    skin.ink_soft
                })
                .child(text)
        });
        let asking = self.capture_bar(side, &skin, cx);
        let root = div()
            .key_context("Settings")
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, Do(command): &Do, window, cx| match command {
                    AppCommand::CloseTab | AppCommand::CloseWindow => window.remove_window(),
                    AppCommand::Find => {
                        let focus = this.search.focus_handle(cx);
                        window.focus(&focus, cx);
                    }
                    AppCommand::NextPart => this.go_to_part(false, window, cx),
                    AppCommand::PreviousPart => this.go_to_part(true, window, cx),
                    AppCommand::OpenMenu if this.list.is_focused(window) => {
                        this.open_menu_here(window, cx);
                    }
                    _ => cx.propagate(),
                }),
            )
            .on_action(cx.listener(|this, Run(command): &Run, window, cx| {
                if *command == Command::Cancel && !this.query(cx).is_empty() {
                    this.search
                        .update(cx, |search, cx| search.set_text("", window, cx));
                }
            }))
            .on_key_down(|event: &KeyDownEvent, window, cx| ui::move_focus(event, window, cx))
            .relative()
            .flex()
            .bg(skin.desk)
            .text_color(skin.ink)
            .font_family(ui::FONT)
            .text_size(px(13.5))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .child(
                        self.grip
                            .bar(div().flex_none().h(px(top)).w_full())
                            // In line with the icons below it.
                            .pt(px(12.0))
                            .pl(px(10.0))
                            .children(before),
                    )
                    .child(self.navigation(is_searching, &skin, window, cx)),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .my(px(8.0))
                    .mr(px(8.0))
                    .bg(skin.sheet)
                    .child(
                        self.grip.bar(
                            div().w_full().flex_none().child(
                                div()
                                    .flex()
                                    .items_center()
                                    .child(div().flex_1().min_w_0().child(header))
                                    .children(after.map(|close| {
                                        let place = div().flex_none().w(px(CLOSE));
                                        place.pt(px(6.0)).child(close)
                                    })),
                            ),
                        ),
                    )
                    .child(contents)
                    .children(asking)
                    .children(message)
                    .children(problems::bar(cx))
                    .child(ui::corner_covers(Rounding::all(10.0), skin.desk)),
            )
            .child(self.grip.watch())
            .children(self.picker.as_ref().map(|(picker, _)| picker.clone()))
            .children(self.menu.as_ref().map(|(menu, _)| menu.clone()));
        frame::framed(root, window, cx)
    }
}
