//! What can be set, section by section.

use std::rc::Rc;

use gpui::{
    AccessibleAction, AnyElement, App, Context, Div, FontWeight, IntoElement, MouseButton,
    PromptLevel, Role, SharedString, Stateful, Window, div, prelude::*, px,
};
use pad_core::{
    LineEnding,
    editor::grouped,
    settings::{Appearance, Invisibles, LanguageSettings, LineNumbers, ScrollBars, Settings, Wrap},
    theme::Theme,
};

use super::{Preferences, Section};
use crate::{
    assets::Icon,
    commands::{AppCommand, Do},
    macros, palette,
    picker::{Choice, Opening},
    question, scripts,
    skin::{ActiveSkin, Skin, hsla},
    state::{AppState, update_settings},
    ui::{self, Named, Spoken},
};

/// There is nothing to follow on a Linux desktop.
const SCROLL_BARS: &[(ScrollBars, &str)] = if cfg!(any(target_os = "macos", target_os = "windows"))
{
    &[
        (ScrollBars::System, "Like the system"),
        (ScrollBars::Always, "Always"),
        (ScrollBars::Scrolling, "When scrolling"),
    ]
} else {
    &[
        (ScrollBars::Always, "Always"),
        (ScrollBars::Scrolling, "When scrolling"),
    ]
};

type Change = Rc<dyn Fn(&mut Settings)>;

/// One setting: what it is, what it does, and what to change it with.
pub struct Row {
    pub title: SharedString,
    /// The same for those who do not see what is around it.
    pub spoken: SharedString,
    pub about: SharedString,
    /// Other words someone may look for it with.
    words: &'static str,
    pub control: Option<AnyElement>,
    /// Sets it to what it is at first, if it is something else.
    pub put_back: Option<Change>,
}

impl Row {
    fn new(title: impl Into<SharedString>, about: impl Into<SharedString>) -> Self {
        let (title, about) = (title.into(), about.into());
        debug_assert!(about.is_empty() || about.ends_with('.'), "{about}");
        Self {
            spoken: title.clone(),
            title,
            about,
            words: "",
            control: None,
            put_back: None,
        }
    }

    fn words(mut self, words: &'static str) -> Self {
        self.words = words;
        self
    }

    /// Whoever listens is told about the setting when they get to this.
    fn control(mut self, control: Stateful<Div>) -> Self {
        let about = self.about.clone();
        let control = control.when(!about.is_empty(), |this| this.aria_description(about));
        self.control = Some(control.into_any_element());
        self
    }

    /// The same for several things, which have to say themselves what they do.
    fn controls(mut self, controls: impl IntoElement) -> Self {
        self.control = Some(controls.into_any_element());
        self
    }

    /// Offers to put back what `set` changes, if `get` says that it is not as it
    /// was at first.
    fn usual<T: PartialEq + 'static>(
        mut self,
        get: fn(&Settings) -> T,
        set: fn(&mut Settings, T),
        cx: &App,
    ) -> Self {
        if get(&cx.settings()) != get(&Settings::default()) {
            self.put_back = Some(Rc::new(move |settings| {
                set(settings, get(&Settings::default()));
            }));
        }
        self
    }

    /// One of a language. There is another one with the same title, for all of
    /// them.
    fn of_language(
        title: &'static str,
        language: &str,
        control: Stateful<Div>,
        put_back: Option<Change>,
    ) -> Self {
        let spoken = SharedString::from(format!("{title}, in {language}"));
        let control = control.aria_label(spoken.clone());
        Self {
            spoken,
            put_back,
            ..Self::new(title, format!("In {language}.")).controls(control)
        }
    }

    /// Whether every word of a question appears somewhere.
    pub fn matches(&self, query: &str) -> bool {
        let text = format!("{} {} {}", self.title, self.about, self.words).to_lowercase();
        query.split_whitespace().all(|word| text.contains(word))
    }
}

/// A setting that is on or off.
fn switch(
    title: &'static str,
    about: &'static str,
    get: fn(&Settings) -> bool,
    set: fn(&mut Settings, bool),
    cx: &App,
) -> Row {
    let is_on = get(&cx.settings());
    let control = ui::switch(title, title, is_on, cx)
        .on_press(move |_, _, cx| update_settings(cx, |settings| set(settings, !is_on)));
    Row::new(title, about).control(control).usual(get, set, cx)
}

/// A choice between a few things.
fn choice<T: Clone + PartialEq + 'static>(
    title: &'static str,
    about: &'static str,
    options: &[(T, &'static str)],
    get: fn(&Settings) -> T,
    set: fn(&mut Settings, T),
    cx: &App,
) -> Row {
    let chosen = get(&cx.settings());
    let control = ui::choices(title, title, options, &chosen, cx, move |value, _, cx| {
        let value = value.clone();
        update_settings(cx, |settings| set(settings, value));
    });
    Row::new(title, about).control(control).usual(get, set, cx)
}

/// What a number can be.
#[derive(Clone, Copy)]
struct Steps {
    step: f32,
    least: f32,
    most: f32,
    digits: usize,
}

impl Steps {
    /// Lands on round numbers, wherever it starts.
    fn near(self, value: f32) -> f32 {
        ((value / self.step).round() * self.step).clamp(self.least, self.most)
    }
}

/// A number with buttons to make it smaller and larger.
fn number(
    title: &'static str,
    about: impl Into<SharedString>,
    steps: Steps,
    get: fn(&Settings) -> f32,
    set: fn(&mut Settings, f32),
    cx: &App,
) -> Row {
    let value = get(&cx.settings());
    let control = stepper(title, value, steps, cx, move |value, cx| {
        update_settings(cx, |settings| set(settings, value));
    });
    Row::new(title, about).control(control).usual(get, set, cx)
}

/// It is one stop for the keyboard, where the arrow keys change the number.
fn stepper(
    label: &'static str,
    value: f32,
    steps: Steps,
    cx: &App,
    set: impl Fn(f32, &mut App) + 'static,
) -> Stateful<Div> {
    let skin = cx.skin();
    let ring = ui::outer_focus_ring(&skin, false);
    let text = format!("{value:.0$}", steps.digits);
    let set = Rc::new(set);
    let by_value = set.clone();
    let change = Rc::new(move |is_more: bool, cx: &mut App| {
        let by = if is_more { steps.step } else { -steps.step };
        set(steps.near(value + by), cx);
    });
    let button = |icon: Icon, name: &'static str, is_more: bool| {
        let change = change.clone();
        ui::icon_face(name, icon, 30.0, ui::Look::Quiet { is_on: false }, cx)
            .known_as(format!("{label}: {name}").into())
            .on_click(move |_, _, cx| change(is_more, cx))
    };
    let asked = |is_more: bool| {
        let change = change.clone();
        move |_: Option<&accesskit::ActionData>, _: &mut Window, cx: &mut App| change(is_more, cx)
    };
    let by_key = change.clone();
    div()
        .id(label)
        .role(Role::SpinButton)
        .aria_label(label)
        .aria_value(text.clone())
        .aria_numeric_value(value.into())
        .aria_min_numeric_value(steps.least.into())
        .aria_max_numeric_value(steps.most.into())
        .aria_numeric_value_step(steps.step.into())
        .tab_index(0)
        .focus_visible(move |style| style.shadow(ring.clone()))
        .on_mouse_down(MouseButton::Left, ui::keep_press)
        .on_a11y_action(AccessibleAction::Increment, asked(true))
        .on_a11y_action(AccessibleAction::Decrement, asked(false))
        .on_a11y_action(AccessibleAction::SetValue, move |data, _, cx| {
            if let Some(value) = ui::number_in(data) {
                by_value(steps.near(value), cx);
            }
        })
        .on_key_down(move |event, _, cx| {
            let is_more = match event.keystroke.key.as_str() {
                _ if event.keystroke.modifiers.modified() => return,
                "up" | "right" => true,
                "down" | "left" => false,
                _ => return,
            };
            cx.stop_propagation();
            by_key(is_more, cx);
        })
        .flex()
        .flex_none()
        .items_center()
        .h(px(32.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(skin.line)
        .bg(skin.field)
        .child(button(Icon::Minus, "less", false))
        .child(
            div()
                .w(px(46.0))
                .flex()
                .justify_center()
                .text_size(px(13.0))
                .child(text),
        )
        .child(button(Icon::Plus, "more", true))
}

const TAB_WIDTHS: Steps = Steps {
    step: 1.0,
    least: 1.0,
    most: 16.0,
    digits: 0,
};
const WRAPS: [(Wrap, &str); 3] = [
    (Wrap::Off, "Off"),
    (Wrap::Window, "At the window"),
    (Wrap::Column, "At a column"),
];

impl Preferences {
    pub(super) fn section_rows(
        &self,
        section: Section,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<Row> {
        match section {
            Section::General => self.general(cx),
            Section::Appearance => self.appearance(window, cx),
            Section::Editor => self.editor(cx),
            Section::Files => self.files(cx),
            Section::Languages => self.languages(cx),
            Section::Shortcuts | Section::Macros | Section::Scripts | Section::About => Vec::new(),
        }
    }

    fn general(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let mut rows = vec![
            switch(
                "Bring back windows",
                "Opens what was open last time. Unsaved text comes back in any case.",
                |s| s.restore_windows,
                |s, on| s.restore_windows = on,
                cx,
            )
            .words("session restore start launch reopen"),
            switch(
                "Open files as tabs",
                "Files from other apps go into the window in front instead of a new one.",
                |s| s.open_in_tabs,
                |s, on| s.open_in_tabs = on,
                cx,
            )
            .words("finder command line window"),
            switch(
                "Ask before closing unsaved files",
                "Without it they are closed at once. Reopen Closed Tab brings them back.",
                |s| s.confirm_close,
                |s, on| s.confirm_close = on,
                cx,
            )
            .words("confirm warning save"),
            switch(
                "Notice when files change",
                "Reads a file again when another app writes to it. Your own changes are never lost.",
                |s| s.check_for_changes,
                |s, on| s.check_for_changes = on,
                cx,
            )
            .words("reload external watch update"),
        ];
        if cfg!(target_os = "macos") {
            rows.push(
                Row::new(
                    "Command for the Terminal",
                    "Lets you type pad file.txt, and use pad --wait as the editor of git.",
                )
                .words("cli shell install command line tool")
                .control(
                    ui::button("install-command", "Install “pad”", false, cx)
                        .h(px(32.0))
                        .on_press(cx.listener(|this, _, _, cx| this.install_command(cx))),
                ),
            );
        }
        let folder = cx.state().folder.clone();
        rows.push(
            Row::new(
                "Settings file",
                "A text file with everything that is set here, to edit, copy or share.",
            )
            .words("toml config folder backup export import")
            .controls(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        ui::button("show-folder", "Show Folder", false, cx)
                            .aria_label("Show Folder with the settings")
                            .h(px(32.0))
                            .on_press(move |_, _, cx| {
                                let _ = std::fs::create_dir_all(&folder);
                                cx.open_with_system(&folder);
                            }),
                    )
                    .child(
                        ui::button("edit-settings", "Edit", false, cx)
                            .aria_label("Edit the settings file")
                            .h(px(32.0))
                            .on_press(|_, _, cx| {
                                crate::workspace::act_in_front(AppCommand::OpenSettingsFile, cx);
                            }),
                    ),
            ),
        );
        rows
    }

    fn appearance(&self, window: &Window, cx: &mut Context<Self>) -> Vec<Row> {
        let system = if cfg!(target_os = "macos") {
            "Match macOS appearance"
        } else {
            "Match the system’s appearance"
        };
        let is_dark = cx.skin().is_dark;
        let follows = cx.settings().appearance == Appearance::System;
        let follow = ui::switch("follow-system", system, follows, cx).on_press(move |_, _, cx| {
            update_settings(cx, |settings| {
                settings.appearance = match (follows, is_dark) {
                    (false, _) => Appearance::System,
                    (true, true) => Appearance::Dark,
                    (true, false) => Appearance::Light,
                };
            });
        });
        let font = cx.settings().font.clone();
        let fonts = if cfg!(target_os = "macos") {
            "Every font on this Mac is available. The ones for code come first."
        } else {
            "Every font on this computer is available. The ones for code come first."
        };
        let zoom = [ui::keys_for("zoom-in", cx), ui::keys_for("zoom-out", cx)];
        let zoom: Vec<String> = zoom.into_iter().flatten().collect();
        let zoom = if zoom.is_empty() {
            String::new()
        } else {
            format!(
                "To change it for a moment only, use {}.",
                zoom.join(" and ")
            )
        };
        let chosen_font = font.clone();
        vec![
            Row::new(
                system,
                "Switch between a light and a dark theme with the system.",
            )
            .words("dark mode light automatic night")
            .control(follow)
            .usual(|s| s.appearance, |s, value| s.appearance = value, cx),
            Row::new("Editor font", fonts)
                .words("typeface monospace family")
                .control(self.select(
                    "font",
                    "Editor font",
                    font,
                    cx,
                    move |this, below, window, cx| {
                        let fonts = this.fonts.clone();
                        let choices = fonts
                            .iter()
                            .map(|(name, is_fixed)| Choice {
                                title: name.clone(),
                                detail: if *is_fixed { "for code" } else { "" }.into(),
                                font: Some(name.clone()),
                            })
                            .collect();
                        let current = fonts.iter().position(|(name, _)| *name == chosen_font);
                        let choose =
                            move |_: &mut Self,
                                  index: usize,
                                  _: &mut Window,
                                  cx: &mut Context<Self>| {
                                let name = fonts[index].0.to_string();
                                update_settings(cx, |settings| settings.font = name);
                            };
                        let opening = Opening::below(below, 280.0, "Editor font", choices, current);
                        this.pick(opening, choose, window, cx);
                    },
                ))
                .usual(|s| s.font.clone(), |s, value| s.font = value, cx),
            number(
                "Font size",
                zoom,
                Steps {
                    step: 0.5,
                    least: 6.0,
                    most: 72.0,
                    digits: 1,
                },
                |s| s.font_size,
                |s, value| s.font_size = value,
                cx,
            )
            .words("text bigger smaller zoom"),
            number(
                "Line height",
                "Room between lines, as a multiple of the font size.",
                Steps {
                    step: 0.05,
                    least: 1.0,
                    most: 3.0,
                    digits: 2,
                },
                |s| s.line_height,
                |s, value| s.line_height = value,
                cx,
            )
            .words("spacing leading"),
            switch(
                "Ligatures",
                "Draws signs such as -> and != as one, if the font has them.",
                |s| s.ligatures,
                |s, on| s.ligatures = on,
                cx,
            )
            .words("arrows"),
            switch(
                "Margin line",
                "The line of a writing pad between the numbers and the text.",
                |s| s.page_margin,
                |s, on| s.page_margin = on,
                cx,
            )
            .words("red gutter"),
            switch(
                "Ruled paper",
                "Faint lines under the text, like a real pad. Some themes have them anyway.",
                |s| s.ruled_paper,
                |s, on| s.ruled_paper = on,
                cx,
            )
            .words("lines rules"),
            switch(
                "Document map",
                "A small picture of the whole file beside the text.",
                |s| s.document_map,
                |s, on| s.document_map = on,
                cx,
            )
            .words("minimap overview"),
            choice(
                "Scroll bars",
                "In the text and beside lists. Hidden ones come back when the pointer is close.",
                SCROLL_BARS,
                |s| match s.scroll_bars {
                    ScrollBars::System if SCROLL_BARS.len() == 2 => ScrollBars::Scrolling,
                    chosen => chosen,
                },
                |s, value| s.scroll_bars = value,
                cx,
            )
            .words("scrollbar thumb hide"),
            switch(
                "Highlight the current line",
                "A soft band behind the line you are on.",
                |s| s.highlight_current_line,
                |s, on| s.highlight_current_line = on,
                cx,
            )
            .words("caret cursor"),
            switch(
                "Indentation guides",
                "Thin lines that show what belongs together.",
                |s| s.indent_guides,
                |s, on| s.indent_guides = on,
                cx,
            )
            .words("tabs"),
            choice(
                "Line numbers",
                "Relative ones count from the line you are on.",
                &[
                    (LineNumbers::On, "On"),
                    (LineNumbers::Relative, "Relative"),
                    (LineNumbers::Off, "Off"),
                ],
                |s| s.line_numbers,
                |s, value| s.line_numbers = value,
                cx,
            )
            .words("gutter"),
            choice(
                "Invisible characters",
                "Shows spaces, tabs and line endings.",
                &[
                    (Invisibles::Always, "Always"),
                    (Invisibles::Selected, "In selections"),
                    (Invisibles::Never, "Never"),
                ],
                |s| s.invisibles,
                |s, value| s.invisibles = value,
                cx,
            )
            .words("whitespace blanks"),
            switch(
                "Blinking cursor",
                "",
                |s| s.blink_caret,
                |s, on| s.blink_caret = on,
                cx,
            )
            .words("caret"),
            Row::new("Rulers", "Columns to draw a line at, separated by commas.")
                .words("80 characters wide edge")
                .controls(div().w(px(140.0)).child(ui::field_box(
                    &self.rulers,
                    None,
                    None,
                    window,
                    cx,
                ))),
        ]
    }

    /// The numbers in the field for rulers, as far as it makes sense already.
    pub(super) fn rulers_edited(&mut self, cx: &mut Context<Self>) {
        let text = self.rulers.read(cx).text(cx).to_string();
        let columns: Vec<usize> = text
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|number| number.parse().ok())
            .filter(|column| (1..=1000).contains(column))
            .take(8)
            .collect();
        update_settings(cx, |settings| settings.rulers = columns);
    }

    fn editor(&self, cx: &mut Context<Self>) -> Vec<Row> {
        vec![
            choice(
                "Wrap long lines",
                "Shows them on several rows. The text itself stays as it is.",
                &WRAPS,
                |s| s.wrap,
                |s, value| s.wrap = value,
                cx,
            )
            .words("soft word"),
            number(
                "Column for wrapping",
                "Break Long Lines uses it too. An .editorconfig file can set another one.",
                Steps {
                    step: 1.0,
                    least: 20.0,
                    most: 1000.0,
                    digits: 0,
                },
                |s| s.wrap_column as f32,
                |s, value| s.wrap_column = value as usize,
                cx,
            )
            .words("80 characters width"),
            choice(
                "Indent with",
                "For new files, and for files that are not indented yet.",
                &[(false, "Spaces"), (true, "Tabs")],
                |s| s.indent_with_tabs,
                |s, value| s.indent_with_tabs = value,
                cx,
            )
            .words("tab key"),
            number(
                "Width of a tab",
                "How far one step of indentation goes.",
                TAB_WIDTHS,
                |s| s.tab_width as f32,
                |s, value| s.tab_width = value as usize,
                cx,
            )
            .words("indentation size spaces"),
            switch(
                "Do as the file does",
                "Indents the way a file is indented already, whatever is set here.",
                |s| s.detect_indent,
                |s, on| s.detect_indent = on,
                cx,
            )
            .words("detect indentation automatic guess"),
            switch(
                "Indent new lines",
                "Starts a line where the one above starts, or further in after a bracket.",
                |s| s.auto_indent,
                |s, on| s.auto_indent = on,
                cx,
            )
            .words("automatic smart"),
            switch(
                "Close brackets and quotes",
                "Typing the first one adds the second.",
                |s| s.auto_close,
                |s, on| s.auto_close = on,
                cx,
            )
            .words("automatic pairs parentheses"),
            switch(
                "Continue lists",
                "Starts the next line with a dash, number or comment sign as well.",
                |s| s.continue_lists,
                |s, on| s.continue_lists = on,
                cx,
            )
            .words("markdown bullets comments"),
            switch(
                "Copy the whole line",
                "Copy and Cut take the line if nothing is selected.",
                |s| s.copy_whole_line,
                |s, on| s.copy_whole_line = on,
                cx,
            )
            .words("clipboard"),
            switch(
                "Suggest words",
                "While writing code. The shortcut for Complete Word works everywhere.",
                |s| s.suggest_words,
                |s, on| s.suggest_words = on,
                cx,
            )
            .words("autocomplete completion"),
            switch(
                "Highlight the same text",
                "Marks the other places where the selected text appears.",
                |s| s.highlight_same_text,
                |s, on| s.highlight_same_text = on,
                cx,
            )
            .words("occurrences"),
            switch(
                "Scroll past the end",
                "Lets the last line go up to the top.",
                |s| s.scroll_past_end,
                |s, on| s.scroll_past_end = on,
                cx,
            ),
        ]
    }

    fn files(&self, cx: &mut Context<Self>) -> Vec<Row> {
        // Always about as long, so that nothing moves once it is known.
        let size = self.versions_size.map(palette::readable_size);
        let size = size.unwrap_or_else(|| "…".to_owned());
        let encoding = cx.settings().default_encoding();
        vec![
            switch(
                "Keep older versions",
                "Each time a file is saved, so that Older Versions can bring them back.",
                |s| s.keep_versions,
                |s, on| s.keep_versions = on,
                cx,
            )
            .words("backup history"),
            Row::new(
                "Delete older versions",
                format!("They take up {size} in Pad’s own folder on this computer."),
            )
            .words("backup history clean privacy")
            .control(
                ui::button("delete-versions", "Delete All…", false, cx)
                    .aria_label("Delete All older versions…")
                    .h(px(32.0))
                    .on_press(cx.listener(|this, _, window, cx| this.delete_versions(window, cx))),
            ),
            switch(
                "Remove blanks at line ends",
                "When a file is saved.",
                |s| s.trim_trailing_blanks,
                |s, on| s.trim_trailing_blanks = on,
                cx,
            )
            .words("trim trailing whitespace"),
            switch(
                "End files with a new line",
                "When a file is saved, as many tools expect.",
                |s| s.final_newline,
                |s, on| s.final_newline = on,
                cx,
            )
            .words("newline eof"),
            switch(
                "Follow .editorconfig files",
                "Projects say there how their files are to be written.",
                |s| s.editor_config,
                |s, on| s.editor_config = on,
                cx,
            )
            .words("project"),
            Row::new("Text encoding for new files", "")
                .words("utf-8 unicode charset")
                .control(self.select(
                    "encoding",
                    "Text encoding for new files",
                    encoding.name().to_owned(),
                    cx,
                    move |this, below, window, cx| {
                        let all: Vec<_> = pad_core::encoding::groups()
                            .into_iter()
                            .flat_map(|(_, encodings)| encodings)
                            .collect();
                        let choices = all
                            .iter()
                            .map(|encoding| Choice::new(encoding.name().to_owned()))
                            .collect();
                        let current = all.iter().position(|other| *other == encoding);
                        let choose =
                            move |_: &mut Self,
                                  index: usize,
                                  _: &mut Window,
                                  cx: &mut Context<Self>| {
                                let name = all[index].name().to_owned();
                                update_settings(cx, |settings| settings.encoding = name);
                            };
                        let opening =
                            Opening::below(below, 200.0, "Text encoding", choices, current);
                        this.pick(opening, choose, window, cx);
                    },
                ))
                .usual(|s| s.encoding.clone(), |s, value| s.encoding = value, cx),
            choice(
                "Line endings for new files",
                "LF on macOS and Linux, CRLF on Windows.",
                &[
                    (LineEnding::Lf, "LF"),
                    (LineEnding::CrLf, "CRLF"),
                    (LineEnding::Cr, "CR"),
                ],
                Settings::default_line_ending,
                |s, value| s.line_ending = value.name().to_owned(),
                cx,
            )
            .words("newline crlf"),
            switch(
                "Search hidden files",
                "When searching in folders, and in Go to File.",
                |s| s.search_hidden_files,
                |s, on| s.search_hidden_files = on,
                cx,
            )
            .words("find dot"),
            switch(
                "Search ignored files",
                "The ones that .gitignore leaves out.",
                |s| s.search_ignored_files,
                |s, on| s.search_ignored_files = on,
                cx,
            )
            .words("find gitignore node_modules"),
        ]
    }

    fn delete_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = question::ask(
            PromptLevel::Warning,
            "Delete every older version?",
            "Your files themselves stay as they are. This cannot be undone.",
            &["Delete", "Cancel"],
            window,
            cx,
        );
        let versions = cx.state().versions.clone();
        cx.spawn(async move |this, cx| {
            if answer.await != Some(0) {
                return;
            }
            let result = cx.background_spawn(async move { versions.clear() }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(()) => this.say("Deleted every older version", false, cx),
                    Err(error) => this.say(pad_core::storage::explain(&error), true, cx),
                }
                this.read_files(cx);
            });
        })
        .detach();
    }

    /// Names of languages to choose from, by id.
    fn language_choices(cx: &App) -> Vec<(String, String)> {
        let registry = &cx.state().registry;
        let own = |(id, name): (&str, &str)| (id.to_owned(), name.to_owned());
        let mut list = vec![("text".to_owned(), "Plain Text".to_owned())];
        list.extend(registry.list().map(own).filter(|(id, _)| id != "text"));
        list
    }

    fn language_name(id: &str, cx: &App) -> String {
        Self::language_choices(cx)
            .into_iter()
            .find(|(known, _)| known == id)
            .map_or_else(|| id.to_owned(), |(_, name)| name)
    }

    fn select_language(
        &self,
        id: &'static str,
        label: &'static str,
        current: &str,
        cx: &mut Context<Self>,
        choose: fn(&mut Self, String),
    ) -> Stateful<Div> {
        let current = current.to_owned();
        let name = Self::language_name(&current, cx);
        self.select(id, label, name, cx, move |this, below, window, cx| {
            let languages = Self::language_choices(cx);
            let choices = languages
                .iter()
                .map(|(id, name)| {
                    let extensions = cx.state().registry.extensions(id);
                    let extensions: Vec<&str> =
                        extensions.iter().take(3).map(String::as_str).collect();
                    Choice {
                        detail: extensions.join(", ").into(),
                        ..Choice::new(name.clone())
                    }
                })
                .collect();
            let position = languages.iter().position(|(id, _)| *id == current);
            let choose =
                move |this: &mut Self, index: usize, _: &mut Window, _: &mut Context<Self>| {
                    choose(this, languages[index].0.clone());
                };
            let opening = Opening::below(below, 280.0, label, choices, position);
            this.pick(opening, choose, window, cx);
        })
    }

    fn languages(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let id = self.language.clone();
        let own = cx
            .settings()
            .languages
            .get(&id)
            .cloned()
            .unwrap_or_default();
        let change = {
            let id = id.clone();
            move |cx: &mut App, change: &dyn Fn(&mut LanguageSettings)| {
                update_settings(cx, |settings| {
                    let own = settings.languages.entry(id.clone()).or_default();
                    change(own);
                    if *own == LanguageSettings::default() {
                        settings.languages.remove(&id);
                    }
                });
            }
        };
        let width = {
            let language = cx.state().registry.by_name(&id);
            let usual = language.map(|language| {
                let mut settings = (*cx.settings()).clone();
                settings.languages.remove(&id);
                settings.indent_for(&language).width
            });
            own.tab_width.or(usual).unwrap_or(cx.settings().tab_width)
        };
        let widths = {
            let change = change.clone();
            let set = move |width: f32, cx: &mut App| {
                change(cx, &move |own| own.tab_width = Some(width as usize));
            };
            stepper("Width of a tab here", width as f32, TAB_WIDTHS, cx, set)
        };
        let put_back = |is_usual: bool, back: fn(&mut LanguageSettings)| -> Option<Change> {
            let id = id.clone();
            (!is_usual).then(|| -> Change {
                Rc::new(move |settings| {
                    if let Some(own) = settings.languages.get_mut(&id) {
                        back(own);
                        if *own == LanguageSettings::default() {
                            settings.languages.remove(&id);
                        }
                    }
                })
            })
        };
        let on_off = [(None, "As usual"), (Some(true), "On"), (Some(false), "Off")];
        let with = [
            (None, "As usual"),
            (Some(false), "Spaces"),
            (Some(true), "Tabs"),
        ];
        let wraps = [
            (None, "As usual"),
            (Some(Wrap::Off), "Off"),
            (Some(Wrap::Window), "At the window"),
            (Some(Wrap::Column), "At a column"),
        ];
        let indent = {
            let change = change.clone();
            ui::choices(
                "own-tabs",
                "Indent with",
                &with,
                &own.indent_with_tabs,
                cx,
                move |value, _, cx| {
                    let value = *value;
                    change(cx, &move |own| own.indent_with_tabs = value);
                },
            )
        };
        let wrap = {
            let change = change.clone();
            ui::choices(
                "own-wrap",
                "Wrap long lines",
                &wraps,
                &own.wrap,
                cx,
                move |value, _, cx| {
                    let value = *value;
                    change(cx, &move |own| own.wrap = value);
                },
            )
        };
        let trim = ui::choices(
            "own-trim",
            "Remove blanks at line ends",
            &on_off,
            &own.trim_trailing_blanks,
            cx,
            move |value, _, cx| {
                let value = *value;
                change(cx, &move |own| own.trim_trailing_blanks = value);
            },
        );
        let name = Self::language_name(&id, cx);
        vec![
            Row::new("Language", "What is set below is only for this one.")
                .words("per language")
                .control(
                    self.select_language("language", "Language", &id, cx, |this, id| {
                        this.language = id;
                    }),
                ),
            Row::of_language(
                "Indent with",
                &name,
                indent,
                put_back(own.indent_with_tabs.is_none(), |own| {
                    own.indent_with_tabs = None;
                }),
            ),
            Row::of_language(
                "Width of a tab",
                &name,
                widths,
                put_back(own.tab_width.is_none(), |own| own.tab_width = None),
            ),
            Row::of_language(
                "Wrap long lines",
                &name,
                wrap,
                put_back(own.wrap.is_none(), |own| own.wrap = None),
            ),
            Row::of_language(
                "Remove blanks at line ends",
                &name,
                trim,
                put_back(own.trim_trailing_blanks.is_none(), |own| {
                    own.trim_trailing_blanks = None;
                }),
            ),
        ]
    }

    /// What comes after the rows of a section.
    pub(super) fn section_end(
        &self,
        section: Section,
        skin: &Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        match section {
            Section::Languages => self.file_types(skin, window, cx),
            Section::Macros => self.macro_list(skin, cx),
            Section::Scripts => self.script_list(skin, cx),
            Section::About => vec![self.about(skin, cx)],
            _ => Vec::new(),
        }
    }

    /// Which files are shown as what.
    fn file_types(&self, skin: &Skin, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut parts = vec![
            heading("File types", skin),
            explanation(
                "Files with these names are shown as that language, whatever they are otherwise. \
                 A star at the start stands for anything.",
                skin,
            ),
        ];
        let types = cx.settings().file_types.clone();
        for (index, (pattern, language)) in types.into_iter().enumerate() {
            let gone = pattern.clone();
            let name = Self::language_name(&language, cx);
            parts.push(
                div()
                    .id(("file-type", index))
                    .role(Role::Group)
                    .aria_label(format!("{pattern} is shown as {name}"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(16.0))
                    .h(px(36.0))
                    .border_b_1()
                    .border_color(skin.line)
                    .child(
                        div()
                            .flex_none()
                            .w(px(180.0))
                            .truncate()
                            .font_family(crate::assets::CODE_FONT)
                            .text_size(px(12.5))
                            .child(pattern.clone()),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(
                        ui::icon_button(
                            ("forget-type", index),
                            Icon::Close,
                            format!("Remove {pattern}"),
                            24.0,
                            false,
                            cx,
                        )
                        .on_press(move |_, _, cx| {
                            update_settings(cx, |settings| {
                                settings.file_types.remove(&gone);
                            });
                        }),
                    )
                    .into_any_element(),
            );
        }
        let typed = self.pattern.read(cx).text(cx).to_string();
        let can_add = !typed.trim().is_empty();
        let choose = self.select_language(
            "pattern-language",
            "Show as",
            &self.pattern_language,
            cx,
            |this, id| this.pattern_language = id,
        );
        parts.push(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(10.0))
                .py(px(12.0))
                .child(div().w(px(180.0)).child(ui::field_box(
                    &self.pattern,
                    None,
                    None,
                    window,
                    cx,
                )))
                .child(choose)
                .child(
                    ui::button("add-type", "Add", false, cx)
                        .aria_label("Add the file type")
                        .h(px(32.0))
                        .in_use(can_add)
                        .on_press(cx.listener(|this, _, window, cx| this.add_type(window, cx))),
                )
                .into_any_element(),
        );
        parts
    }

    fn add_type(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.pattern.read(cx).text(cx).to_string();
        let typed = typed.trim();
        if typed.is_empty() {
            return;
        }
        // `conf` and `.conf` mean files that end like that.
        let pattern = match typed.strip_prefix('.') {
            Some(ending) if !ending.contains('.') => format!("*.{ending}"),
            _ if typed.contains(['.', '*']) => typed.to_owned(),
            _ if typed.chars().next().is_some_and(char::is_uppercase) => typed.to_owned(),
            _ => format!("*.{typed}"),
        };
        let language = self.pattern_language.clone();
        update_settings(cx, |settings| {
            settings.file_types.insert(pattern, language);
        });
        self.pattern
            .update(cx, |field, cx| field.set_text("", window, cx));
    }

    fn macro_list(&self, skin: &Skin, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let record = ui::keys_for("record-macro", cx).unwrap_or_default();
        let play = ui::keys_for("play-macro", cx).unwrap_or_default();
        let mut parts = vec![explanation(
            format!(
                "Press {record} to record what you do, press it again to stop, and {play} to play \
                 it. Save Macro in the Tools menu keeps it here."
            ),
            skin,
        )];
        for (name, steps) in &self.macros {
            let about = pad_core::editor::count(*steps, "step", "steps");
            let id = format!("macro:{name}");
            parts.push(self.shortcut_row(id, Some(about), skin, cx));
        }
        if self.macros.is_empty() {
            parts.push(nothing("No macros yet", skin));
        }
        parts.push(buttons(vec![
            ui::button("show-macros", "Show Folder", false, cx)
                .aria_label("Show Folder with the macros")
                .h(px(32.0))
                .on_press(|_, _, cx| {
                    let folder = macros::macros_folder(cx);
                    let _ = std::fs::create_dir_all(&folder);
                    cx.open_with_system(&folder);
                })
                .into_any_element(),
        ]));
        parts
    }

    fn script_list(&self, skin: &Skin, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut parts = vec![explanation(
            "Programs of your own that work on text. They get what is selected, or everything, and \
             what they write takes its place.",
            skin,
        )];
        for (name, about) in &self.scripts {
            let id = format!("script:{name}");
            parts.push(self.shortcut_row(id, Some(about.clone()), skin, cx));
        }
        if self.scripts.is_empty() {
            parts.push(nothing("No scripts yet", skin));
        }
        let mut row = vec![
            ui::button("show-scripts", "Show Folder", false, cx)
                .aria_label("Show Folder with the scripts")
                .h(px(32.0))
                .on_press(|_, window, cx| {
                    window.dispatch_action(Box::new(Do(AppCommand::OpenScripts)), cx);
                })
                .into_any_element(),
        ];
        if cfg!(unix) {
            row.push(
                ui::button("add-examples", "Add Examples", false, cx)
                    .aria_label("Add Examples of scripts")
                    .h(px(32.0))
                    .on_press(cx.listener(|this, _, _, cx| {
                        match scripts::add_examples(cx) {
                            Ok(number) => this.say(
                                format!(
                                    "Added {}",
                                    pad_core::editor::count(number, "script", "scripts")
                                ),
                                false,
                                cx,
                            ),
                            Err(error) => this.say(pad_core::storage::explain(&error), true, cx),
                        }
                        this.read_files(cx);
                        crate::commands::set_menus(cx);
                    }))
                    .into_any_element(),
            );
        }
        parts.push(buttons(row));
        parts
    }

    fn about(&self, skin: &Skin, cx: &mut Context<Self>) -> AnyElement {
        let languages = Self::language_choices(cx).len() - 1;
        let commands = crate::commands::catalog().len();
        let line = |id: &'static str, text: String| {
            div()
                .id(id)
                .says(text.clone())
                .text_color(skin.ink_soft)
                .text_size(px(13.0))
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.0))
            .pt(px(36.0))
            .child(crate::assets::logo(96.0))
            .child(
                div()
                    .id("name")
                    .heads("Pad")
                    .pt(px(10.0))
                    .text_size(px(22.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Pad"),
            )
            .child(line(
                "version",
                format!("Version {}", env!("CARGO_PKG_VERSION")),
            ))
            .child(line(
                "size",
                format!(
                    "{} languages, {} commands",
                    grouped(languages),
                    grouped(commands)
                ),
            ))
            .child(
                div()
                    .id("about")
                    .says(ABOUT)
                    .pt(px(18.0))
                    .max_w(px(440.0))
                    .text_center()
                    .child(ABOUT),
            )
            .child(
                div()
                    .pt(px(18.0))
                    .flex()
                    .gap(px(8.0))
                    .child(
                        ui::button("website", "Pad on GitHub", false, cx)
                            .h(px(32.0))
                            .on_press(|_, _, cx| cx.open_url(crate::WEBSITE)),
                    )
                    .children(crate::licenses().map(|file| {
                        ui::button("licenses", "Licenses", false, cx)
                            .h(px(32.0))
                            .on_press(move |_, _, cx| {
                                crate::workspace::open_files(vec![file.clone().into()], cx);
                            })
                    })),
            )
            .child(
                div()
                    .id("thanks")
                    .says(THANKS)
                    .pt(px(22.0))
                    .max_w(px(480.0))
                    .text_center()
                    .text_size(px(12.0))
                    .text_color(skin.ink_soft)
                    .child(THANKS),
            )
            .into_any_element()
    }

    pub(super) fn theme_tiles(
        &self,
        skin: &Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The ones that are always there fill one row, up to where everything
        // below them ends.
        const IN_A_ROW: usize = 6;
        let room = super::page_width(window) - 2.0 * super::side(window);
        let width = ((room - 10.0 * TILE_RING) / 6.0).floor().max(62.0);
        let gap = ((room - 6.0 * width) / 5.0).max(0.0);
        let current = skin.name.clone();
        let themes: Vec<Theme> = cx.state().themes.iter().cloned().collect();
        let count = themes.len();
        let at = themes.iter().position(|theme| theme.name == *current);
        let known = themes
            .iter()
            .map(|theme| (theme.name.clone(), theme.is_dark));
        let known: Vec<(String, bool)> = known.collect();
        let has_keyboard = ui::shows_focus(&self.themes, window);
        let mut tiles = themes.into_iter().enumerate().map(|(index, theme)| {
            let is_on = Some(index) == at;
            theme_tile(theme, is_on, width, skin)
                .aria_position_in_set(index)
                .when(is_on, |this| {
                    this.aria_active_descendant()
                        .when(has_keyboard, |this| this.shadow(ui::focus_ring(skin)))
                })
        });
        let rows = (0..count.div_ceil(IN_A_ROW)).map(|_| {
            let row = div().flex().flex_none().gap(px(gap));
            row.children(tiles.by_ref().take(IN_A_ROW))
        });
        div()
            .id("themes")
            .role(Role::RadioGroup)
            .aria_label("Theme")
            .aria_size_of_set(count)
            .track_focus(&self.themes)
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_key_down(move |event, _, cx| {
                if let Some(next) = ui::arrow_key(event, at, count) {
                    cx.stop_propagation();
                    let (name, is_dark) = &known[next];
                    palette::choose_theme(name, *is_dark, cx);
                }
            })
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(14.0))
            // Room for the ring around the chosen one, and around the one that
            // has the keyboard.
            .mx(px(-TILE_RING))
            .px(px(TILE_RING))
            .pt(px(6.0))
            .pb(px(16.0))
            .children(rows)
            .into_any_element()
    }

    /// Makes `pad` work in a terminal.
    fn install_command(&mut self, cx: &mut Context<Self>) {
        let work = cx.background_spawn(async move { crate::instance::install_command() });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(message) => this.say(message, false, cx),
                Err(message) => this.say(message, true, cx),
            });
        })
        .detach();
    }
}

const ABOUT: &str = "A fast, friendly text editor that anyone may use, study, share and improve. \
                     Free software under the GNU General Public License, version 3 or later.";
const THANKS: &str = "Drawn with GPUI from the makers of Zed. Code is set in JetBrains Mono, and \
                      the icons are from Lucide.";

fn heading(title: &'static str, skin: &Skin) -> AnyElement {
    div()
        .id(title)
        .heads(title)
        .flex_none()
        .pt(px(26.0))
        .text_size(px(15.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(skin.ink)
        .child(title)
        .into_any_element()
}

fn explanation(text: impl Into<SharedString>, skin: &Skin) -> AnyElement {
    let text = text.into();
    div()
        .id("explanation")
        .says(text.clone())
        .flex_none()
        .pt(px(4.0))
        .pb(px(14.0))
        .text_size(px(13.0))
        .line_height(px(19.0))
        .text_color(skin.ink_soft)
        .child(text)
        .into_any_element()
}

fn nothing(text: &'static str, skin: &Skin) -> AnyElement {
    div()
        .id("nothing")
        .says(text)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(80.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(skin.line)
        .text_color(skin.ink_soft)
        .child(text)
        .into_any_element()
}

fn buttons(row: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .gap(px(8.0))
        .pt(px(16.0))
        .children(row)
        .into_any_element()
}

/// How much room there is around what can be seen of a theme's tile. Twice that
/// is between two of them at least.
const TILE_RING: f32 = 6.0;

/// A small page in the colours of a theme.
fn theme_tile(theme: Theme, is_on: bool, width: f32, skin: &Skin) -> Stateful<Div> {
    use pad_core::syntax::Style;
    let c = &theme.colors;
    let of = |style| theme.look(style).color.map_or(hsla(c.ink), hsla);
    let stroke = |share: f32, color: gpui::Hsla| {
        let length = ((width - 32.0) * share).round();
        div().w(px(length)).h(px(3.0)).rounded(px(1.5)).bg(color)
    };
    let edge = if theme.is_dark == skin.is_dark {
        skin.line
    } else {
        gpui::transparent_black()
    };
    let page = div()
        .flex()
        .w_full()
        .flex_1()
        .bg(hsla(c.sheet))
        .rounded_b(px(8.0))
        .child(
            div()
                .w(px(16.0))
                .h_full()
                .border_r_1()
                .border_color(hsla(c.margin)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .px(px(7.0))
                .py(px(8.0))
                .child(stroke(0.58, of(Style::Keyword)))
                .child(stroke(0.82, hsla(c.ink)))
                .child(stroke(0.45, of(Style::String))),
        );
    let picture = div()
        .flex()
        .flex_col()
        .w(px(width))
        .h(px((width * 0.69).round().max(50.0)))
        .rounded(px(9.0))
        .border_1()
        .border_color(edge)
        .bg(hsla(c.desk))
        .child(div().h(px(13.0)).flex_none())
        .child(page);
    let (name, is_dark) = (theme.name.clone(), theme.is_dark);
    let hover = skin.hover;
    div()
        .id(SharedString::from(format!("theme-{name}")))
        .role(Role::RadioButton)
        .named(name.clone())
        .aria_toggled(is_on.into())
        .group("theme")
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(px(9.0))
        // Larger than what is in it, for the ring of the keyboard.
        .w(px(width + 2.0 * TILE_RING))
        .m(px(-TILE_RING))
        .p(px(TILE_RING))
        .rounded(px(16.0))
        .child(
            div()
                .relative()
                // A ring around the chosen one, with a little space in between.
                .child(
                    div()
                        .absolute()
                        .inset(px(-4.0))
                        .rounded(px(13.0))
                        .border_2()
                        .border_color(if is_on {
                            skin.accent
                        } else {
                            gpui::transparent_black()
                        })
                        .when(!is_on, |this| {
                            this.group_hover("theme", move |style| style.border_color(hover))
                        }),
                )
                .child(picture),
        )
        .child(
            // A long one may reach out a little, but not as far as the next.
            div()
                .flex_none()
                .max_w(px(width + TILE_RING))
                .truncate()
                .text_size(px(12.5))
                .when(is_on, |this| this.font_weight(FontWeight::SEMIBOLD))
                .child(name.clone()),
        )
        .on_press(move |_, _, cx| palette::choose_theme(&name, is_dark, cx))
}
