//! Changing shortcuts by pressing them.

use gpui::{
    Anchor, AnyElement, Context, FontWeight, IntoElement, Keystroke, Role, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use pad_core::settings::Settings;

use super::Preferences;
use crate::{
    commands::{self, Clash},
    macros,
    menu::{Closed, Line, Menu},
    scripts,
    skin::Skin,
    state::{AppState, update_settings},
    ui::{self, Named},
    workspace::reveal,
};

const ROW: f32 = 36.0;
const HEADING: f32 = 44.0;

/// Waits for a shortcut to be pressed.
pub struct Capture {
    /// The command it is for, or a macro or script.
    id: String,
    /// Whether the ones it has already stay.
    adds: bool,
    /// What was pressed so far.
    keys: String,
    /// What is in the way.
    clash: Option<Clash>,
    problem: Option<SharedString>,
    _listening: Subscription,
}

/// Something in the list.
enum Part {
    Heading(&'static str),
    Command(&'static str),
}

fn is_changed(id: &str, settings: &Settings) -> bool {
    settings.shortcuts.contains_key(id)
}

impl Preferences {
    /// Commands whose name, group or shortcut has to do with what was typed.
    pub(super) fn matching_commands(&self, query: &str, cx: &gpui::App) -> Vec<String> {
        let settings = cx.settings();
        commands::catalog()
            .iter()
            .filter(|entry| {
                let keys: Vec<String> = entry
                    .keys(&settings)
                    .iter()
                    .flat_map(|keys| [keys.clone(), ui::readable_keys(keys).join(" ")])
                    .collect();
                let text = format!("{} {} {}", entry.title, entry.group, keys.join(" "));
                let text = text.to_lowercase();
                query.split_whitespace().all(|word| text.contains(word))
            })
            .map(|entry| entry.id.to_owned())
            .collect()
    }

    pub(super) fn shortcut_list(
        &self,
        query: &str,
        skin: &Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side = super::side(window);
        let matching = self.matching_commands(query, cx);
        let mut parts = Vec::new();
        let mut group = "";
        for entry in commands::catalog() {
            if !query.is_empty() && !matching.iter().any(|id| id == entry.id) {
                continue;
            }
            if entry.group != group {
                group = entry.group;
                parts.push(Part::Heading(group));
            }
            parts.push(Part::Command(entry.id));
        }
        if parts.is_empty() {
            return div()
                .flex_1()
                .px(px(side))
                .pt(px(40.0))
                .text_color(skin.ink_soft)
                .child(format!("No command has to do with “{query}”"))
                .into_any_element();
        }
        let heights: Vec<f32> = parts
            .iter()
            .map(|part| match part {
                Part::Heading(_) => HEADING,
                Part::Command(_) => ROW,
            })
            .collect();
        let list = ui::long_list("shortcuts", &self.scroll, &heights, window, |index| {
            let row = match parts[index] {
                Part::Heading(title) => div()
                    .flex()
                    .items_end()
                    .h_full()
                    .pb(px(6.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(skin.ink_soft)
                    .child(title)
                    .into_any_element(),
                Part::Command(id) => self.shortcut_row(id.to_owned(), None, skin, cx),
            };
            div().px(px(side)).h_full().child(row).into_any_element()
        });
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .pb(px(8.0))
            .child(list)
            .into_any_element()
    }

    /// A command and its shortcuts. A click offers to change them.
    pub(super) fn shortcut_row(
        &self,
        id: impl Into<String>,
        about: Option<String>,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = id.into();
        let settings = cx.settings();
        let keys = commands::keys_of(&id, &settings);
        let title = commands::title_of(&id);
        let is_waiting = self
            .capture
            .as_ref()
            .is_some_and(|capture| capture.id == id);
        let spoken: Vec<String> = keys
            .iter()
            .map(|keys| ui::readable_keys(keys).join(" "))
            .collect();
        let label = if spoken.is_empty() {
            format!("{title}, no shortcut")
        } else {
            format!("{title}, {}", spoken.join(" or "))
        };
        let hover = skin.hover.opacity(0.6);
        let ring = ui::focus_ring(skin);
        let shown = if is_waiting {
            div()
                .text_color(skin.accent)
                .font_weight(FontWeight::MEDIUM)
                .child("Press the new shortcut")
        } else if keys.is_empty() {
            div()
                .text_color(skin.ink_soft)
                .opacity(0.0)
                .group_hover("shortcut", |style| style.opacity(1.0))
                .child("Add a shortcut")
        } else {
            div()
                .flex()
                .gap(px(10.0))
                .children(keys.iter().map(|keys| ui::key_caps(keys, skin)))
        };
        let is_changed = is_changed(&id, &settings) && commands::find(&id).is_some();
        let has_menu = self.menu_for.as_ref() == Some(&id);
        div()
            .id(SharedString::from(format!("shortcut-{id}")))
            .role(Role::Button)
            .named(label)
            .tab_index(0)
            .group("shortcut")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.0))
            .h(px(ROW))
            .mx(px(-10.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .when(is_waiting, |this| this.bg(skin.accent.opacity(0.1)))
            .when(has_menu, |this| this.bg(hover))
            .when(!is_waiting, |this| this.hover(move |style| style.bg(hover)))
            .focus_visible(move |style| style.shadow(ring.clone()))
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    this.shortcut_menu(id.clone(), event.position(), window, cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .map(|this| match about {
                                Some(_) => this.flex_none().max_w(gpui::relative(0.6)),
                                None => this.flex_1(),
                            })
                            .truncate()
                            .child(title),
                    )
                    .children(about.map(|about| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(skin.ink_soft)
                            .child(about)
                    })),
            )
            .when(is_changed, |this| {
                this.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(skin.ink_soft)
                        .child("Changed"),
                )
            })
            .child(shown)
            .into_any_element()
    }

    fn shortcut_menu(
        &mut self,
        id: String,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let settings = cx.settings();
        let keys = commands::keys_of(&id, &settings);
        let this = cx.weak_entity();
        let capture = |title: &'static str, adds: bool| {
            let (this, id) = (this.clone(), id.clone());
            Line::new(title, move |window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.wait_for_shortcut(id.clone(), adds, window, cx);
                });
            })
        };
        let has_keys = !keys.is_empty();
        let mut lines = vec![
            capture(
                if has_keys {
                    "Change Shortcut…"
                } else {
                    "Add Shortcut…"
                },
                false,
            ),
            capture("Add Another…", true).disabled(!has_keys),
            {
                let id = id.clone();
                Line::new("Remove Shortcut", move |_, cx| {
                    update_settings(cx, |settings| commands::set_keys(&id, Vec::new(), settings));
                })
                .disabled(!has_keys)
            },
        ];
        if commands::find(&id).is_some() {
            let id = id.clone();
            let can = is_changed(&id, &settings);
            lines.push(Line::Separator);
            lines.push(
                Line::new("Back to the Usual One", move |_, cx| {
                    update_settings(cx, |settings| {
                        settings.shortcuts.remove(&id);
                    });
                })
                .disabled(!can),
            );
        } else if let Some((kind, name)) = id.split_once(':') {
            let folder = match kind {
                "macro" => macros::macros_folder(cx).join(format!("{name}.json")),
                _ => scripts::folder(cx).join(name),
            };
            let shown = folder.clone();
            let edited = folder;
            lines.push(Line::Separator);
            lines.push(Line::new("Edit", move |_, cx| {
                crate::workspace::open_files(vec![edited.clone().into()], cx);
            }));
            lines.push(Line::new("Show File", move |_, cx| reveal(&shown, cx)));
        }
        let menu = Menu::open(lines, position, Anchor::TopLeft, window, cx);
        let closed = cx.subscribe(&menu, |this, _, _: &Closed, cx| {
            this.menu = None;
            this.menu_for = None;
            cx.notify();
        });
        self.menu = Some((menu, closed));
        self.menu_for = Some(id);
        cx.notify();
    }

    fn wait_for_shortcut(
        &mut self,
        id: String,
        adds: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let own = window.window_handle();
        let listening = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != own {
                return;
            }
            cx.stop_propagation();
            let (this, stroke) = (this.clone(), event.keystroke.clone());
            window.defer(cx, move |_, cx| {
                let _ = this.update(cx, |this, cx| this.pressed(&stroke, cx));
            });
        });
        self.message = None;
        self.capture = Some(Capture {
            id,
            adds,
            keys: String::new(),
            clash: None,
            problem: None,
            _listening: listening,
        });
        cx.notify();
    }

    fn pressed(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) {
        let settings = cx.settings();
        let Some(capture) = &mut self.capture else {
            return;
        };
        cx.notify();
        let held = stroke.modifiers;
        let has_modifier = held.control || held.alt || held.platform || held.function;
        if stroke.key == "escape" && !has_modifier && !held.shift {
            self.capture = None;
            return;
        }
        if stroke.key == "enter" && !has_modifier && capture.clash.is_some() {
            self.use_shortcut(cx);
            return;
        }
        let is_function_key = stroke.key.len() > 1
            && stroke.key.starts_with('f')
            && stroke.key[1..].parse::<u8>().is_ok();
        // The second part of a longer one may be a plain letter.
        let goes_on = capture.clash.is_none() && !capture.keys.is_empty();
        if !(has_modifier || is_function_key || goes_on) {
            let signs = if cfg!(target_os = "macos") {
                "⌘, ⌃ or ⌥"
            } else {
                "Ctrl or Alt"
            };
            capture.problem = Some(format!("A shortcut needs {signs} in it").into());
            return;
        }
        let stroke = commands::spelled(stroke);
        let keys = if goes_on {
            format!("{} {stroke}", capture.keys)
        } else {
            stroke
        };
        let clash = commands::clash(&keys, &capture.id, &settings);
        capture.problem = None;
        capture.keys = keys;
        match clash {
            // The first of two key presses, such as ⌘K: the second is to come.
            Some(Clash::StartOf(_)) => capture.clash = None,
            None => {
                capture.clash = None;
                self.use_shortcut(cx);
            }
            clash => capture.clash = clash,
        }
    }

    /// Takes what was pressed, away from another command if need be.
    fn use_shortcut(&mut self, cx: &mut Context<Self>) {
        let Some(capture) = self.capture.take() else {
            return;
        };
        cx.notify();
        let (id, keys) = (capture.id, capture.keys);
        if matches!(capture.clash, Some(Clash::Fixed | Clash::StartsWith(_))) {
            return;
        }
        update_settings(cx, |settings| {
            if let Some(Clash::Same(other)) = &capture.clash {
                let wanted = commands::canonical(&keys);
                let mut left = commands::keys_of(other, settings);
                left.retain(|keys| commands::canonical(keys) != wanted);
                commands::set_keys(other, left, settings);
            }
            let mut all = if capture.adds {
                commands::keys_of(&id, settings)
            } else {
                Vec::new()
            };
            if !all.contains(&keys) {
                all.push(keys);
            }
            commands::set_keys(&id, all, settings);
        });
        if let Some(Clash::Same(other)) = &capture.clash {
            let other = commands::title_of(other);
            self.say(format!("“{other}” does not have it any more"), false, cx);
        }
    }

    /// Says what is going on while a shortcut is being pressed.
    pub(super) fn capture_bar(
        &self,
        side: f32,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let capture = self.capture.as_ref()?;
        let title = commands::title_of(&capture.id);
        let keys = ui::readable_keys(&capture.keys).join(" ");
        let (text, can_use) = match &capture.clash {
            _ if capture.problem.is_some() => (
                capture.problem.clone().unwrap_or_default().to_string(),
                false,
            ),
            Some(Clash::Same(other)) => {
                let other = commands::title_of(other);
                (format!("{keys} is the shortcut for “{other}”"), true)
            }
            Some(Clash::StartsWith(other)) => {
                let other = commands::title_of(other);
                (
                    format!("The first part of {keys} is the shortcut for “{other}”"),
                    false,
                )
            }
            Some(Clash::Fixed | Clash::StartOf(_)) => {
                (format!("{keys} moves the cursor and always does"), false)
            }
            None if capture.keys.is_empty() => (
                format!("Press the shortcut for “{title}”. Esc leaves it as it is."),
                false,
            ),
            None => (format!("{keys}, and then?"), false),
        };
        let bar = div()
            .id("capture")
            .role(Role::Status)
            .named(text.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .min_h(px(54.0))
            .px(px(side))
            .border_t_1()
            .border_color(skin.line)
            .child(div().flex_1().min_w_0().child(text))
            .when(can_use, |this| {
                this.child(
                    ui::button("use-shortcut", "Use It Here", true, cx)
                        .h(px(32.0))
                        .on_click(cx.listener(|this, _, _, cx| this.use_shortcut(cx))),
                )
            })
            .child(
                ui::button("leave-shortcut", "Cancel", false, cx)
                    .h(px(32.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.capture = None;
                        cx.notify();
                    })),
            );
        Some(bar.into_any_element())
    }
}
