//! The settings window. Everything in it is written to the settings file at
//! once; there is nothing to confirm.

mod rows;
mod shortcuts;

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight,
    IntoElement, KeyDownEvent, MouseButton, Pixels, Render, Role, ScrollHandle, SharedString,
    Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowDecorations, WindowHandle,
    WindowOptions, canvas, div, point, prelude::*, px, size,
};
use pad_core::command::Command;

use crate::{
    assets::Icon,
    commands::{AppCommand, Do},
    editor::{EditorView, Run, ViewEvent},
    frame, macros,
    menu::{Closed, Menu},
    picker::{Opening, Picker},
    skin::{ActiveSkin, Skin},
    state::AppState,
    ui,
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
    const ALL: [Self; 9] = [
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

    fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Editor => "Editor",
            Self::Files => "Files and Backup",
            Self::Languages => "Languages",
            Self::Shortcuts => "Shortcuts",
            Self::Macros => "Macros",
            Self::Scripts => "Scripts",
            Self::About => "About Pad",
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

pub struct Preferences {
    section: Section,
    search: Entity<EditorView>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    picker: Option<(Entity<Picker>, Subscription)>,
    menu: Option<(Entity<Menu>, Subscription)>,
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
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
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
    let bounds = Bounds::centered(None, size(px(880.0), px(680.0)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(740.0), px(440.0))),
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
    let opening = cx.open_window(options, |window, cx| {
        let this = cx.new(|cx| Preferences::new(window, cx));
        let focus = this.focus_handle(cx);
        window.focus(&focus, cx);
        this
    });
    cx.spawn(async move |cx| {
        let window: gpui::Result<WindowHandle<Preferences>> = opening.await;
        if let Ok(window) = window {
            let _ = window.update(cx, |this, window, cx| this.show(section, window, cx));
        }
    })
    .detach();
}

impl Preferences {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = EditorView::field("Search settings", false, window, cx);
        let pattern = EditorView::field("*.conf", true, window, cx);
        let rulers = EditorView::field("80, 120", true, window, cx);
        let subscriptions = vec![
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
            cx.observe_window_appearance(window, |_, window, cx| {
                crate::state::apply_theme(window.appearance(), cx);
            }),
        ];
        Self {
            section: Section::General,
            search,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            picker: None,
            menu: None,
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
        self.scripts = macros::scripts(cx)
            .into_iter()
            .map(|name| {
                let about = macros::about_script(&name, cx);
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

    // ----- drawing ----------------------------------------------------------------

    fn navigation(&self, is_searching: bool, skin: &Skin, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("navigation")
            .role(Role::TabList)
            .aria_label("Settings")
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.0))
            .w(px(212.0))
            .px(px(12.0))
            .children(Section::ALL.into_iter().map(|section| {
                let is_on = self.section == section && !is_searching;
                let ring = ui::focus_ring(skin);
                let hover = skin.hover.opacity(0.6);
                div()
                    .id(section.title())
                    .role(Role::Tab)
                    .aria_label(section.title())
                    .aria_selected(is_on)
                    .tab_index(0)
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(8.0))
                    // What the app is comes last, a little apart.
                    .when(section == Section::About, |this| this.mt(px(12.0)))
                    .text_color(if is_on { skin.ink } else { skin.ink_soft })
                    .when(is_on, |this| {
                        this.bg(skin.hover).font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!is_on, |this| this.hover(move |style| style.bg(hover)))
                    .focus_visible(move |style| style.shadow(ring.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show(section, window, cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .child(section.icon().show())
                            .text_color(if is_on { skin.accent } else { skin.ink_soft }),
                    )
                    .child(section.title())
            }))
            .into_any_element()
    }

    fn row(&self, row: Row, is_last: bool, skin: &Skin, cx: &App) -> AnyElement {
        let put_back = row.put_back.map(|put_back| {
            ui::icon_button(
                SharedString::from(format!("put-back-{}", row.title)),
                Icon::Restore,
                "Back to the usual setting",
                24.0,
                false,
                cx,
            )
            .on_click(move |_, _, cx| {
                crate::state::update_settings(cx, |settings| put_back(settings));
            })
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.0))
            .w_full()
            .min_h(px(61.0))
            .py(px(12.0))
            .when(!is_last, |this| this.border_b_1().border_color(skin.line))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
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
            .children(put_back)
            .children(row.control)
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
            parts.push(
                div()
                    .pt(px(40.0))
                    .text_color(skin.ink_soft)
                    .child(format!("No setting has to do with “{query}”"))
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
                parts.push(self.theme_tiles(&skin, cx));
            }
            let rows = self.section_rows(self.section, window, cx);
            parts.extend(self.rows(rows, &skin, cx));
            parts.extend(self.section_end(self.section, &skin, window, cx));
            parts
        } else {
            self.found(&query, window, cx)
        };
        div()
            .id("settings")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .px(px(28.0))
            .pb(px(20.0))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(parts)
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
    ) -> AnyElement {
        let skin = cx.skin();
        let value = value.into();
        let ring = ui::outer_focus_ring(&skin, false);
        let hover = skin.hover;
        let place = Rc::new(Cell::new(Bounds::default()));
        let placed = place.clone();
        div()
            .id(id)
            .role(Role::ComboBox)
            .aria_label(label)
            .aria_value(value.clone())
            .tab_index(0)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .w(px(200.0))
            .h(px(32.0))
            .pl(px(12.0))
            .pr(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(skin.line)
            .bg(skin.field)
            .text_size(px(13.0))
            .hover(move |style| style.bg(hover))
            .focus_visible(move |style| style.shadow(ring.clone()))
            .on_click(cx.listener(move |this, _, window, cx| {
                open(this, place.get(), window, cx);
            }))
            .child(
                canvas(move |bounds, _, _| placed.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .inset_0()
                    .size_full(),
            )
            .child(div().flex_1().min_w_0().truncate().child(value))
            .child(
                div()
                    .text_color(skin.ink_soft)
                    .child(Icon::ChevronDown.sized(14.0)),
            )
            .into_any_element()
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
        let buttons = frame::has_own_buttons(window).then(|| {
            ui::icon_button("close-settings", Icon::Close, "Close", 28.0, false, cx)
                .on_click(|_, window, _| window.remove_window())
        });
        let icon = Icon::Search.sized(15.0).text_color(skin.ink_soft);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .px(px(28.0))
            .pt(px(18.0))
            .pb(px(12.0))
            .child(
                div()
                    .id("title")
                    .role(Role::Heading)
                    .text_size(px(20.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(div().w(px(220.0)).child(ui::field_box(
                &self.search,
                "Search settings",
                Some(icon.into_any_element()),
                None,
                window,
                cx,
            )));
        let message = self.message.clone().map(|(text, failed)| {
            div()
                .id("message")
                .role(Role::Status)
                .flex()
                .flex_none()
                .items_center()
                .min_h(px(40.0))
                .px(px(28.0))
                .border_t_1()
                .border_color(skin.line)
                .text_color(if failed {
                    skin.on_removed
                } else {
                    skin.ink_soft
                })
                .child(text)
        });
        let asking = self.capture_bar(&skin, cx);
        let drag = |this: gpui::Div| {
            this.window_control_area(gpui::WindowControlArea::Drag)
                .on_mouse_down(MouseButton::Left, |event, window, _| {
                    if event.click_count == 2 {
                        window.titlebar_double_click();
                    } else {
                        window.start_window_move();
                    }
                })
        };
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
            .font_family(".SystemUIFont")
            .text_size(px(13.5))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .child(drag(div().flex_none().h(px(48.0)).w_full()))
                    .child(self.navigation(is_searching, &skin, cx)),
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
                    .rounded(px(10.0))
                    .bg(skin.sheet)
                    .child(drag(
                        div().w_full().flex_none().child(
                            div()
                                .flex()
                                .items_center()
                                .child(div().flex_1().min_w_0().child(header))
                                .children(buttons.map(|buttons| {
                                    div().flex_none().pr(px(14.0)).pt(px(6.0)).child(buttons)
                                })),
                        ),
                    ))
                    .child(contents)
                    .children(asking)
                    .children(message),
            )
            .children(self.picker.as_ref().map(|(picker, _)| picker.clone()))
            .children(self.menu.as_ref().map(|(menu, _)| menu.clone()));
        frame::framed(root, window, cx)
    }
}
