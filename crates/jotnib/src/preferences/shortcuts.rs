//! Changing shortcuts by pressing them.

use accesskit::HasPopup;
use gpui::{
    Anchor, AnyElement, App, Context, Div, FontWeight, IntoElement, KeyDownEvent, Keystroke,
    MouseButton, Role, SharedString, Stateful, Subscription, Window, div, point, prelude::*, px,
};
use jotnib_core::settings::Settings;

use super::Preferences;
use crate::{
    commands::{self, Clash},
    macros,
    menu::{Closed, Line, Menu},
    scripts, scroll,
    skin::Skin,
    state::{AppState, update_settings},
    ui::{self, Named, Shortened, Spoken},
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
#[derive(Clone, Copy)]
enum Part {
    Heading(&'static str),
    Command(&'static str),
}

impl Part {
    fn height(&self) -> f32 {
        match self {
            Self::Heading(_) => HEADING,
            Self::Command(_) => ROW,
        }
    }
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

    /// What is in the list, under the names of the groups.
    fn listed(&self, query: &str, cx: &App) -> Vec<Part> {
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
        parts
    }

    /// Goes to a command in the list.
    fn choose_row(&mut self, parts: &[Part], row: usize, cx: &mut Context<Self>) {
        let Part::Command(id) = parts[row] else {
            return;
        };
        self.chosen = Some(id.to_owned());
        let heights: Vec<f32> = parts.iter().map(Part::height).collect();
        // The name of the group is good to see as well.
        if row > 0 && matches!(parts[row - 1], Part::Heading(_)) {
            ui::reveal_row(&self.scroll, &heights, row - 1);
        }
        ui::reveal_row(&self.scroll, &heights, row);
        cx.notify();
    }

    /// The list has the keyboard now.
    pub(super) fn enter_list(&mut self, window: &Window, cx: &mut Context<Self>) {
        cx.notify();
        // The mouse is at a row already.
        if !window.last_input_was_keyboard() {
            return;
        }
        let parts = self.listed(&self.query(cx), cx);
        let chosen =
            |part: &Part| matches!(part, Part::Command(id) if Some(*id) == self.chosen.as_deref());
        let first = |part: &Part| matches!(part, Part::Command(_));
        let row = parts.iter().position(chosen);
        if let Some(row) = row.or_else(|| parts.iter().position(first)) {
            self.choose_row(&parts, row, cx);
        }
    }

    fn on_list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if event.keystroke.modifiers.modified() {
            return;
        }
        if matches!(key, "enter" | "space") {
            cx.stop_propagation();
            return self.open_menu_here(window, cx);
        }
        let parts = self.listed(&self.query(cx), cx);
        let commands = parts
            .iter()
            .enumerate()
            .filter_map(|(row, part)| match part {
                Part::Command(id) => Some((row, *id)),
                Part::Heading(_) => None,
            });
        let commands: Vec<(usize, &str)> = commands.collect();
        let is_chosen = |(_, id): &(usize, &str)| Some(*id) == self.chosen.as_deref();
        let at = commands.iter().position(is_chosen);
        let page = (f32::from(self.scroll.bounds().size.height) / ROW) as usize;
        let next = match key {
            "pageup" => Some(at.unwrap_or_default().saturating_sub(page)),
            "pagedown" => Some(at.unwrap_or_default() + page),
            "left" | "right" => None,
            _ => ui::arrow_key(event, at, commands.len()),
        };
        let Some(next) = next.map(|next| next.min(commands.len().saturating_sub(1))) else {
            return;
        };
        cx.stop_propagation();
        if let Some((row, _)) = commands.get(next) {
            self.choose_row(&parts, *row, cx);
        }
    }

    /// Opens the menu of the command that the keyboard is at.
    pub(super) fn open_menu_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.chosen.clone() else {
            return;
        };
        let parts = self.listed(&self.query(cx), cx);
        let chosen = |part: &Part| matches!(part, Part::Command(other) if *other == id);
        let Some(row) = parts.iter().position(chosen) else {
            return;
        };
        let above: f32 = parts[..=row].iter().map(Part::height).sum();
        let list = self.scroll.bounds();
        let below = list.top() + self.scroll.offset().y + px(above);
        let below = below.max(list.top()).min(list.bottom());
        let position = point(list.left() + px(super::side(window)), below);
        self.shortcut_menu(id, position, window, cx);
    }

    pub(super) fn shortcut_list(
        &self,
        query: &str,
        skin: &Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side = super::side(window);
        let parts = self.listed(query, cx);
        if parts.is_empty() {
            let text = format!("No command has to do with “{query}”");
            return div()
                .id("nothing")
                .announces(text.clone())
                .flex_1()
                .px(px(side))
                .pt(px(40.0))
                .text_color(skin.ink_soft)
                .child(text)
                .into_any_element();
        }
        let has_keyboard = ui::shows_focus(&self.list, window);
        let heights: Vec<f32> = parts.iter().map(Part::height).collect();
        let list = ui::long_list("shortcuts", &self.scroll, &heights, window, |index| {
            let row = match parts[index] {
                Part::Heading(title) => div()
                    .id(title)
                    .heads(title)
                    .flex()
                    .items_end()
                    .h_full()
                    .pb(px(6.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(skin.ink_soft)
                    .child(title)
                    .into_any_element(),
                Part::Command(id) => {
                    let is_chosen = self.chosen.as_deref() == Some(id);
                    self.shortcut(id, None, skin, cx)
                        .role(Role::ListItem)
                        .aria_position_in_set(index)
                        .when(is_chosen, |this| {
                            this.aria_active_descendant()
                                .when(has_keyboard, |this| this.shadow(ui::focus_ring(skin)))
                        })
                        .into_any_element()
                }
            };
            div().px(px(side)).h_full().child(row).into_any_element()
        })
        .role(Role::List)
        .aria_label("Shortcuts")
        .aria_size_of_set(parts.len())
        .track_focus(&self.list)
        .on_key_down(cx.listener(Self::on_list_key));
        ui::watches(div(), &self.page)
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(list)
            .child(scroll::bar("bar", &self.scroll))
            .into_any_element()
    }

    /// A command and its shortcuts as a button, among other things on a page.
    pub(super) fn shortcut_row(
        &self,
        id: impl Into<String>,
        about: Option<String>,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ring = ui::focus_ring(skin);
        self.shortcut(id, about, skin, cx)
            .role(Role::Button)
            .tab_index(0)
            .focus_visible(move |style| style.shadow(ring.clone()))
            .on_mouse_down(MouseButton::Left, ui::keep_press)
            .into_any_element()
    }

    /// A command and its shortcuts. A click offers to change them.
    fn shortcut(
        &self,
        id: impl Into<String>,
        about: Option<String>,
        skin: &Skin,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = id.into();
        let settings = cx.settings();
        let keys = commands::keys_of(&id, &settings);
        let title = commands::title_of(&id);
        let is_waiting = self
            .capture
            .as_ref()
            .is_some_and(|capture| capture.id == id);
        let is_changed = is_changed(&id, &settings) && commands::find(&id).is_some();
        let spoken: Vec<String> = keys.iter().map(|keys| ui::spoken_keys(keys)).collect();
        let mut label = match spoken.is_empty() {
            true => format!("{title}, no shortcut"),
            false => format!("{title}, {}", spoken.join(" or ")),
        };
        if is_changed {
            label.push_str(", changed");
        }
        let hover = skin.hover.opacity(0.6);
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
        let has_menu = self.menu_for.as_ref() == Some(&id);
        let this = cx.weak_entity();
        div()
            .id(SharedString::from(format!("shortcut-{id}")))
            .named(label)
            .when_some(about.clone(), |this, about| this.aria_description(about))
            .fact(|node| node.set_has_popup(HasPopup::Menu))
            .group("shortcut")
            .relative()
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
            .on_open(move |place, event, window, cx| {
                let position = match event.is_keyboard() {
                    true => place.bottom_left() + point(px(10.0), px(0.0)),
                    false => event.position(),
                };
                let _ = this.update(cx, |this, cx| {
                    this.chosen = Some(id.clone());
                    this.shortcut_menu(id.clone(), position, window, cx);
                });
            })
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
                            .shortened()
                            .child(title),
                    )
                    .children(about.map(|about| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .shortened()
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
                let title = match keys.len() {
                    0 | 1 => "Remove Shortcut",
                    _ => "Remove Shortcuts",
                };
                Line::new(title, move |_, cx| {
                    update_settings(cx, |settings| commands::set_keys(&id, Vec::new(), settings));
                })
                .disabled(!has_keys)
            },
        ];
        // Without a usual one, removing it does the same.
        let usual = commands::find(&id).map_or(0, |entry| entry.default_keys().len());
        if usual > 0 {
            let (id, can) = (id.clone(), is_changed(&id, &settings));
            let title = match usual {
                1 => "Back to the Usual One",
                _ => "Back to the Usual Ones",
            };
            let go_back = Line::new(title, move |_, cx| {
                update_settings(cx, |settings| {
                    settings.shortcuts.remove(&id);
                });
            });
            lines.extend([Line::Separator, go_back.disabled(!can)]);
        } else if let Some((kind, name)) = id.split_once(':') {
            let file = match kind {
                "macro" => macros::macros_folder(cx).join(format!("{name}.json")),
                _ => scripts::folder(cx).join(name),
            };
            let shown = file.clone();
            let edit = Line::new("Edit", move |_, cx| {
                crate::workspace::open_files(vec![file.clone().into()], cx);
            });
            let show = Line::new("Show File", move |_, cx| reveal(&shown, cx));
            lines.extend([Line::Separator, edit, show]);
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
            // A usual one is not there any more as long as it is used here.
            if let Some(Clash::Same(other)) = &capture.clash
                && settings.shortcuts.contains_key(other)
            {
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
        let tell = |keys: &str| match &capture.clash {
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
            Some(Clash::Usual(what)) => (format!("{keys} {what}"), true),
            Some(Clash::Fixed | Clash::StartOf(_)) => {
                (format!("{keys} is needed for writing"), false)
            }
            None if capture.keys.is_empty() => (
                format!("Press the shortcut for “{title}”. Esc leaves it as it is."),
                false,
            ),
            None => (format!("{keys}, and then?"), false),
        };
        let (text, can_use) = tell(&ui::readable_keys(&capture.keys).join(" "));
        let (mut spoken, _) = tell(&ui::spoken_keys(&capture.keys));
        if can_use {
            // Every key is listened to, so nobody gets to the buttons with Tab.
            let enter = ui::spoken_keys("enter");
            spoken.push_str(&format!(
                ". {enter} uses it here, Escape leaves it as it is."
            ));
        }
        let bar = div()
            .id("capture")
            .role(Role::Group)
            .aria_label("New shortcut")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .min_h(px(54.0))
            .px(px(side))
            .border_t_1()
            .border_color(skin.line)
            .child(
                div()
                    .id("what")
                    .known_as(text.clone().into())
                    .announces(spoken)
                    .flex_1()
                    .min_w_0()
                    .child(text),
            )
            .when(can_use, |this| {
                this.child(
                    ui::button("use-shortcut", "Use It Here", true, cx)
                        .h(px(32.0))
                        .on_press(cx.listener(|this, _, _, cx| this.use_shortcut(cx))),
                )
            })
            .child(
                ui::button("leave-shortcut", "Cancel", false, cx)
                    .h(px(32.0))
                    .on_press(cx.listener(|this, _, _, cx| {
                        this.capture = None;
                        cx.notify();
                    })),
            );
        Some(bar.into_any_element())
    }
}
