//! Recording what is done, and doing it again.
//!
//! A macro is a text file with one step after another, so it can be read,
//! changed and shared.

use std::{
    ops::DerefMut,
    path::{Path, PathBuf},
};

use gpui::{App, BorrowAppContext, EntityId, Global};
use openpad_core::command::Command;
use serde::{Deserialize, Serialize};

use crate::{
    commands::{self, AppCommand, MenuLine, What},
    state::AppState,
};

/// One thing that was done.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    Edit(Command),
    /// A snippet, in place of some letters before the caret.
    Snippet {
        text: String,
        #[serde(default)]
        before: usize,
    },
    /// On to the next place to fill in, or back to the one before.
    Stop {
        back: bool,
    },
    /// A command of the app, by its id in the catalog.
    App(String),
}

/// A macro as it is stored.
#[derive(Serialize, Deserialize)]
struct MacroFile {
    steps: Vec<Step>,
}

/// An entry in the history of a document, counted from the first one.
pub type Entry = (EntityId, usize);

/// Something that was recorded.
struct Recorded {
    step: Step,
    /// The entry that began with it. Undoing that leads to before this step.
    entry: Option<Entry>,
}

/// What was undone while recording, in case it is done again.
struct Undone {
    at: usize,
    steps: Vec<Recorded>,
}

#[derive(Default)]
struct Recording {
    steps: Vec<Recorded>,
    undone: Vec<Undone>,
}

impl Recording {
    fn add(&mut self, step: Step, entry: Option<Entry>) {
        // Letters typed one after another are one step as long as they are
        // undone together.
        if entry.is_none()
            && let Some(last) = self.steps.last_mut()
            && join(&mut last.step, &step)
        {
            return;
        }
        self.steps.push(Recorded { step, entry });
    }

    /// Something was undone, back to where an entry began. It is as if nothing
    /// since had ever happened.
    fn undo(&mut self, entry: Entry) {
        let began = |recorded: &Recorded| recorded.entry == Some(entry);
        let at = self.steps.iter().rposition(began);
        // What happened elsewhere in the meantime was not undone.
        let at = at.filter(|&at| {
            let mut since = self.steps[at..].iter();
            since.all(|recorded| !matches!(recorded.step, Step::App(_)))
        });
        let at = at.unwrap_or(self.steps.len());
        let steps = self.steps.split_off(at);
        self.undone.push(Undone { at, steps });
    }

    fn redo(&mut self) {
        if let Some(undone) = self.undone.pop() {
            self.steps.truncate(undone.at);
            self.steps.extend(undone.steps);
        }
    }

    fn into_steps(self) -> Vec<Step> {
        let mut steps: Vec<Step> = Vec::with_capacity(self.steps.len());
        for recorded in self.steps {
            let is_joined = steps
                .last_mut()
                .is_some_and(|last| join(last, &recorded.step));
            if !is_joined {
                steps.push(recorded.step);
            }
        }
        steps
    }
}

/// Makes letters typed one after another one step.
fn join(last: &mut Step, next: &Step) -> bool {
    // Brackets and quotes may do more than add themselves, which only works if
    // they are typed on their own.
    let is_plain = |text: &str| text.chars().all(|c| c.is_alphanumeric() || c == ' ');
    match (last, next) {
        (Step::Edit(Command::Type(typed)), Step::Edit(Command::Type(more)))
            if is_plain(typed) && is_plain(more) =>
        {
            typed.push_str(more);
            true
        }
        _ => false,
    }
}

#[derive(Default)]
struct Macros {
    /// What was done so far, while recording.
    recording: Option<Recording>,
    /// How many are at work that do not want to be recorded.
    quiet: usize,
    last: Option<Vec<Step>>,
}

impl Global for Macros {}

fn with<R>(cx: &mut App, f: impl FnOnce(&mut Macros) -> R) -> R {
    if !cx.has_global::<Macros>() {
        cx.set_global(Macros::default());
    }
    cx.update_global(|macros: &mut Macros, _| f(macros))
}

/// Takes note of something, if a macro is being recorded.
fn note(cx: &mut App, take: impl FnOnce(&mut Recording)) {
    let is_recording = cx
        .try_global::<Macros>()
        .is_some_and(|macros| macros.recording.is_some() && macros.quiet == 0);
    if is_recording {
        with(cx, |macros| macros.recording.as_mut().map(take));
    }
}

/// Does something that is no part of a macro: nobody did it by hand, or it is
/// part of a step that was noted already.
pub fn quietly<C: DerefMut<Target = App>, R>(cx: &mut C, act: impl FnOnce(&mut C) -> R) -> R {
    with(cx, |macros| macros.quiet += 1);
    let result = act(cx);
    with(cx, |macros| macros.quiet -= 1);
    result
}

/// A command ran in a text. `depth` is how many steps could be undone before and
/// after it.
pub fn note_edit(
    command: &Command,
    document: EntityId,
    depth: (usize, usize),
    edited: bool,
    cx: &mut App,
) {
    note(cx, |recording| match command {
        Command::Undo => recording.undo((document, depth.1)),
        Command::Redo => recording.redo(),
        command => {
            if edited {
                recording.undone.clear();
            }
            let entry = (depth.1 > depth.0).then_some((document, depth.0));
            recording.add(Step::Edit(command.clone()), entry);
        }
    });
}

/// Something else was done in a text.
pub fn note_step(step: Step, entry: Option<Entry>, cx: &mut App) {
    note(cx, |recording| {
        if entry.is_some() {
            recording.undone.clear();
        }
        recording.add(step, entry);
    });
}

pub fn note_command(command: &AppCommand, cx: &mut App) {
    // Only what makes sense to repeat. Dialogs and panels do not, and what the
    // find bar does is noted with what it looks for.
    let repeats = matches!(
        command,
        AppCommand::NextTab
            | AppCommand::PreviousTab
            | AppCommand::Save
            | AppCommand::InsertDate
            | AppCommand::OtherSide
    );
    let entry = commands::catalog()
        .iter()
        .find(|entry| repeats && entry.what == What::App(command.clone()));
    if let Some(entry) = entry {
        note_step(Step::App(entry.id.to_owned()), None, cx);
    }
}

pub fn toggle_recording(cx: &mut App) {
    with(cx, |macros| match macros.recording.take() {
        // An empty recording leaves the last macro alone.
        Some(recording) if recording.steps.is_empty() => {}
        Some(recording) => macros.last = Some(recording.into_steps()),
        None => macros.recording = Some(Recording::default()),
    });
    cx.refresh_windows();
}

/// How many steps were recorded so far, while recording.
pub fn recording(cx: &App) -> Option<usize> {
    let macros = cx.try_global::<Macros>()?;
    Some(macros.recording.as_ref()?.steps.len())
}

/// The macro that was recorded last.
pub fn last(cx: &App) -> Option<Vec<Step>> {
    cx.try_global::<Macros>()?.last.clone()
}

/// What to do in one go when a macro is played.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Edits(Vec<Command>),
    Snippet { text: String, before: usize },
    Stop { back: bool },
    App(AppCommand),
}

pub fn parts(steps: &[Step]) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    for step in steps {
        let command = match step {
            Step::Edit(command) => What::Edit(command.clone()),
            Step::Snippet { text, before } => {
                let (text, before) = (text.clone(), *before);
                parts.push(Part::Snippet { text, before });
                continue;
            }
            Step::Stop { back } => {
                parts.push(Part::Stop { back: *back });
                continue;
            }
            Step::App(id) => match commands::find(id) {
                Some(entry) => entry.what.clone(),
                None => continue,
            },
        };
        match command {
            What::Edit(command) => match parts.last_mut() {
                Some(Part::Edits(edits)) => edits.push(command),
                _ => parts.push(Part::Edits(vec![command])),
            },
            // A macro that plays macros might never end.
            What::App(
                AppCommand::PlayMacro
                | AppCommand::PlayMacroMany
                | AppCommand::RecordMacro
                | AppCommand::RunMacro(_)
                | AppCommand::RunScript(_),
            ) => {}
            What::App(command) => parts.push(Part::App(command)),
        }
    }
    parts
}

// ----- files ---------------------------------------------------------------------

/// A folder of ours, next to the settings.
pub fn folder_for(name: &str, cx: &App) -> PathBuf {
    let settings = &cx.state().settings_path;
    settings.parent().unwrap_or(Path::new("")).join(name)
}

pub fn macros_folder(cx: &App) -> PathBuf {
    folder_for("macros", cx)
}

/// Names of files in a folder, without what is hidden.
pub fn names(folder: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.') && !name.ends_with('~'))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

pub fn saved(cx: &App) -> Vec<String> {
    names(&macros_folder(cx))
        .into_iter()
        .filter_map(|name| name.strip_suffix(".json").map(str::to_owned))
        .collect()
}

/// Whether a name can be used for a file in a folder of ours.
pub fn is_file_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.starts_with('.')
        && name.len() < 200
        && !name.contains(['/', '\\', ':', '\0', '*', '?', '"', '<', '>', '|'])
}

pub fn save_last(name: &str, cx: &App) -> Result<(), String> {
    let name = name.trim();
    if !is_file_name(name) {
        return Err("That name cannot be used for a file".to_owned());
    }
    let steps = last(cx).ok_or("No macro was recorded yet")?;
    let source =
        serde_json::to_string_pretty(&MacroFile { steps }).map_err(|error| error.to_string())?;
    let folder = macros_folder(cx);
    std::fs::create_dir_all(&folder)
        .and_then(|()| {
            let path = folder.join(format!("{name}.json"));
            openpad_core::storage::write_atomically(&path, source.as_bytes())
        })
        .map_err(|error| openpad_core::storage::explain(&error))
}

pub fn load(name: &str, cx: &App) -> Result<Vec<Step>, String> {
    if !is_file_name(name) {
        return Err(format!("There is no macro called “{name}”"));
    }
    let path = macros_folder(cx).join(format!("{name}.json"));
    let source =
        std::fs::read_to_string(path).map_err(|_| format!("There is no macro called “{name}”"))?;
    serde_json::from_str::<MacroFile>(&source)
        .map(|file| file.steps)
        .map_err(|error| format!("The macro “{name}” could not be read: {error}"))
}

pub fn macro_lines(cx: &App) -> Vec<MenuLine> {
    let item = |name: String| MenuLine::new(name.clone(), AppCommand::RunMacro(name));
    saved(cx).into_iter().map(item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use openpad_core::command::Motion;

    #[test]
    fn the_documentation_shows_a_macro_that_works() {
        let page = include_str!("../../../docs/automation.md").replace("\r\n", "\n");
        let example = page.split("```json\n").nth(1).unwrap();
        let example = example.split("\n```").next().unwrap();
        let file: MacroFile = serde_json::from_str(example).unwrap();
        assert_eq!(
            file.steps,
            [
                Step::Edit(Command::SelectAll),
                Step::Edit(Command::Type("x".into())),
                Step::App("save".into()),
            ]
        );
        assert!(crate::commands::find("save").is_some());
    }

    #[test]
    fn typing_becomes_one_step() {
        let typed = |text: &str| Step::Edit(Command::Type(text.into()));
        let mut recording = Recording::default();
        for letter in ["h", "i", " ", "1", "(", "x"] {
            recording.add(typed(letter), None);
        }
        recording.add(Step::Edit(Command::Move(Motion::Left)), None);
        recording.add(typed("y"), None);
        assert_eq!(
            recording.into_steps(),
            [
                typed("hi 1"),
                typed("("),
                typed("x"),
                Step::Edit(Command::Move(Motion::Left)),
                typed("y"),
            ]
        );
    }

    #[test]
    fn macros_can_be_read_and_written_by_hand() {
        let source =
            r#"{"steps": [{"edit": "select-all"}, {"edit": {"type": "x"}}, {"app": "save"}]}"#;
        let file: MacroFile = serde_json::from_str(source).unwrap();
        assert_eq!(file.steps.len(), 3);
        assert_eq!(file.steps[2], Step::App("save".into()));
        let written = serde_json::to_string(&file).unwrap();
        let again: MacroFile = serde_json::from_str(&written).unwrap();
        assert_eq!(again.steps, file.steps);
    }

    #[test]
    fn names_stay_inside_their_folder() {
        assert!(is_file_name("Clean up"));
        for name in ["", " ", "../x", "a/b", "a\\b", ".hidden", "a:b"] {
            assert!(!is_file_name(name), "{name}");
        }
    }
}
