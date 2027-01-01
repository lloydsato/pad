//! Recording what is done and doing it again, and running scripts on text.
//!
//! A macro is a text file with one step after another, so it can be read,
//! changed and shared. A script is any program that reads text and writes text.

use std::{
    io::{Read, Write},
    ops::DerefMut,
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
    time::{Duration, Instant},
};

use gpui::{App, BorrowAppContext, EntityId, Global};
use pad_core::{Edit, Selections, Text, command::Command};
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

fn folder(name: &str, cx: &App) -> PathBuf {
    let settings = &cx.state().settings_path;
    settings.parent().unwrap_or(Path::new("")).join(name)
}

pub fn macros_folder(cx: &App) -> PathBuf {
    folder("macros", cx)
}

pub fn scripts_folder(cx: &App) -> PathBuf {
    folder("scripts", cx)
}

/// Names of files in a folder, without what is hidden.
fn names(folder: &Path) -> Vec<String> {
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

pub fn scripts(cx: &App) -> Vec<String> {
    names(&scripts_folder(cx))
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
            pad_core::storage::write_atomically(&path, source.as_bytes())
        })
        .map_err(|error| pad_core::storage::explain(&error))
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
    let item = |name: String| MenuLine::Item {
        title: name.clone(),
        what: What::App(AppCommand::RunMacro(name)),
        keys: None,
    };
    saved(cx).into_iter().map(item).collect()
}

pub fn script_lines(cx: &App) -> Vec<MenuLine> {
    let item = |name: String| MenuLine::Item {
        title: script_title(&name),
        what: What::App(AppCommand::RunScript(name)),
        keys: None,
    };
    let mut lines: Vec<MenuLine> = scripts(cx).into_iter().map(item).collect();
    if !lines.is_empty() {
        lines.push(MenuLine::Separator);
    }
    lines.push(MenuLine::Item {
        title: "Open Scripts Folder".to_owned(),
        what: What::App(AppCommand::OpenScripts),
        keys: None,
    });
    lines
}

/// The name of a script without its extension.
pub fn script_title(name: &str) -> String {
    let path = Path::new(name);
    path.file_stem()
        .map_or(name.to_owned(), |stem| stem.to_string_lossy().into_owned())
}

/// What a script says about itself: its first line with a comment.
pub fn about_script(name: &str, cx: &App) -> Option<String> {
    let mut start = Vec::new();
    let file = std::fs::File::open(scripts_folder(cx).join(name)).ok()?;
    file.take(2048).read_to_end(&mut start).ok()?;
    first_comment(&String::from_utf8_lossy(&start))
}

fn first_comment(source: &str) -> Option<String> {
    source
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("#!"))
        .find_map(|line| {
            let signs = ["#", "//", "--", ";", "REM ", "::"];
            let text = signs.iter().find_map(|sign| line.strip_prefix(sign))?;
            let text = text.trim().trim_end_matches('.');
            (!text.is_empty()).then(|| text.to_owned())
        })
}

/// Makes the folder for scripts, with a word about how they work in it.
pub fn prepare_scripts_folder(cx: &App) -> std::io::Result<PathBuf> {
    let folder = scripts_folder(cx);
    if !folder.exists() {
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join(".about.txt"), ABOUT_SCRIPTS)?;
    }
    Ok(folder)
}

/// Puts a few scripts to start from into the folder, without touching any that
/// are there. Says how many were added.
pub fn add_examples(cx: &App) -> std::io::Result<usize> {
    let folder = prepare_scripts_folder(cx)?;
    let mut number = 0;
    for (name, source) in EXAMPLES {
        let path = folder.join(name);
        if path.exists() {
            continue;
        }
        std::fs::write(&path, source)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
        number += 1;
    }
    Ok(number)
}

const EXAMPLES: [(&str, &str); 3] = [
    (
        "Number Lines.sh",
        "#!/bin/sh\n# Puts its number in front of each line.\nexec awk '{ printf \"%d\\t%s\\n\", NR, $0 }'\n",
    ),
    (
        "Count Words.sh",
        "#!/bin/sh\n# Lists every word with how often it is there, the most frequent first.\n\
         tr '[:upper:]' '[:lower:]' | tr -cs '[:alnum:]' '\\n' | grep . |\n  \
         sort | uniq -c | sort -rn | sed 's/^ *//'\n",
    ),
    (
        "Add File and Line.sh",
        "#!/bin/sh\n# Writes where the text is from in front of it.\n\
         printf '%s:%s\\n' \"${PAD_FILE:-Note}\" \"$PAD_LINE\"\nexec cat\n",
    ),
];

const ABOUT_SCRIPTS: &str = "\
Every program in this folder is in the menu under Tools > Scripts.

It gets the selected text, or the whole document if nothing is selected, on its
standard input. What it writes to its standard output replaces that text. What
it writes to its error output is shown if it fails.

These variables are set for it:
  PAD_FILE   the path of the file, if there is one
  PAD_LINE   the number of the line with the cursor, counted from 1

On macOS and Linux a script has to be executable (chmod +x).
";

// ----- running scripts -------------------------------------------------------------

/// What a script works on.
pub struct ScriptInput {
    /// Each piece of text and where it is from. One process handles them all,
    /// one after the other.
    pieces: Vec<(std::ops::Range<usize>, String)>,
    path: Option<PathBuf>,
    line: usize,
}

/// A script that takes longer than this is stopped.
const PATIENCE: Duration = Duration::from_secs(60);
/// More output than this is a mistake.
const OUTPUT_LIMIT: u64 = 256 << 20;

impl ScriptInput {
    pub fn new(text: &Text, selections: &Selections, path: Option<PathBuf>) -> Self {
        let mut pieces: Vec<_> = selections
            .iter()
            .filter(|selection| !selection.is_empty())
            .map(|selection| {
                let range = selection.range();
                (range.clone(), text.slice(range).into_owned())
            })
            .collect();
        if pieces.is_empty() {
            pieces.push((0..text.len(), text.to_string()));
        }
        Self {
            pieces,
            path,
            line: text.line_of(selections.primary().head) + 1,
        }
    }
}

/// Runs a script on each piece and returns what has to change. Blocks until it
/// is done.
pub fn run_script(folder: &Path, name: &str, input: &ScriptInput) -> Result<Vec<Edit>, String> {
    if !is_file_name(name) {
        return Err(format!("There is no script called “{name}”"));
    }
    let program = folder.join(name);
    let mut edits = Vec::new();
    for (range, text) in &input.pieces {
        let output = run(&program, text, input)?;
        if output != *text {
            edits.push(Edit::new(range.clone(), output));
        }
    }
    Ok(edits)
}

fn run(program: &Path, text: &str, input: &ScriptInput) -> Result<String, String> {
    let title = script_title(&program.file_name().unwrap_or_default().to_string_lossy());
    let is_open_ended = !text.ends_with('\n');
    let mut process = Process::new(program);
    process
        .env("PAD_LINE", input.line.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = &input.path {
        process.env("PAD_FILE", path);
        if let Some(folder) = path.parent().filter(|folder| folder.is_dir()) {
            process.current_dir(folder);
        }
    }
    let mut child = process.spawn().map_err(|error| match error.kind() {
        std::io::ErrorKind::PermissionDenied => {
            format!("{title} is not executable. “chmod +x” makes it so")
        }
        _ => format!(
            "{title} could not be started. {}",
            pad_core::storage::explain(&error)
        ),
    })?;
    // Reading and writing at the same time: a script may start to answer before
    // it has read everything, and would wait for ever if nobody listened.
    let mut to_script = child.stdin.take().expect("it is piped");
    let from_script = child.stdout.take().expect("it is piped");
    let complaints = child.stderr.take().expect("it is piped");
    let text = text.to_owned();
    std::thread::spawn(move || {
        // A script that does not read everything closes its end early. That is
        // its good right.
        let _ = to_script.write_all(text.as_bytes());
    });
    let output = std::thread::spawn(move || {
        let mut output = Vec::new();
        let result = from_script.take(OUTPUT_LIMIT).read_to_end(&mut output);
        result.map(|_| output)
    });
    let complaints = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = complaints.take(64 << 10).read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > PATIENCE => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{title} took more than a minute and was stopped"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(error) => return Err(pad_core::storage::explain(&error)),
        }
    };
    let output = output
        .join()
        .map_err(|_| "Its output was lost".to_owned())?;
    let output = output.map_err(|error| pad_core::storage::explain(&error))?;
    if !status.success() {
        let complaints = complaints.join().unwrap_or_default();
        let first = complaints.lines().find(|line| !line.trim().is_empty());
        return Err(match first {
            Some(line) => format!("{title} failed: {}", line.trim()),
            None => format!("{title} failed"),
        });
    }
    if output.len() as u64 >= OUTPUT_LIMIT {
        return Err(format!("{title} wrote far too much"));
    }
    let mut output = String::from_utf8(output)
        .map_err(|_| format!("{title} wrote something that is not text"))?;
    // Most tools end the last line too, even if it was not before.
    if is_open_ended && output.ends_with('\n') {
        output.pop();
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pad_core::{Selection, command::Motion};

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

    #[cfg(unix)]
    fn script(folder: &Path, name: &str, source: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = folder.join(name);
        std::fs::write(&path, source).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn scripts_change_what_is_selected() {
        let folder = tempfile::tempdir().unwrap();
        script(folder.path(), "upper.sh", "#!/bin/sh\ntr a-z A-Z\n");
        let text = Text::from("one two three");
        let selections = Selections::new([Selection::new(0, 3), Selection::new(8, 13)], 0);
        let input = ScriptInput::new(&text, &selections, None);
        let edits = run_script(folder.path(), "upper.sh", &input).unwrap();
        assert_eq!(edits, [Edit::new(0..3, "ONE"), Edit::new(8..13, "THREE")]);

        let all = ScriptInput::new(&text, &Selections::default(), None);
        let edits = run_script(folder.path(), "upper.sh", &all).unwrap();
        assert_eq!(edits, [Edit::new(0..13, "ONE TWO THREE")]);
    }

    #[test]
    fn scripts_say_what_they_are() {
        let about = |source| first_comment(source);
        assert_eq!(
            about("#!/bin/sh\n\n#\n# Sorts it.\nsort\n").as_deref(),
            Some("Sorts it")
        );
        assert_eq!(about("// One\n// Two").as_deref(), Some("One"));
        assert_eq!(about("#!/bin/sh\nsort"), None);
        for (name, source) in EXAMPLES {
            assert!(about(source).is_some(), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn examples_work() {
        let folder = tempfile::tempdir().unwrap();
        let run = |name: &str, text: &str| {
            let (_, source) = EXAMPLES.iter().find(|(known, _)| *known == name).unwrap();
            script(folder.path(), name, source);
            let path = Some(PathBuf::from("/notes/a.txt"));
            let input = ScriptInput::new(&Text::from(text), &Selections::default(), path);
            let edits = run_script(folder.path(), name, &input).unwrap();
            edits.into_iter().next().unwrap().text
        };
        assert_eq!(run("Number Lines.sh", "a\nb"), "1\ta\n2\tb");
        assert_eq!(
            run("Count Words.sh", "To be, or to\n"),
            "2 to\n1 or\n1 be\n"
        );
        assert_eq!(run("Add File and Line.sh", "x\n"), "/notes/a.txt:1\nx\n");
    }

    #[cfg(unix)]
    #[test]
    fn scripts_that_fail_say_why() {
        let folder = tempfile::tempdir().unwrap();
        script(
            folder.path(),
            "bad.sh",
            "#!/bin/sh\necho 'no such thing' >&2\nexit 3\n",
        );
        std::fs::write(folder.path().join("plain.sh"), "#!/bin/sh\n").unwrap();
        let input = ScriptInput::new(&Text::from("x"), &Selections::default(), None);
        let run = |name: &str| run_script(folder.path(), name, &input).unwrap_err();
        assert_eq!(run("bad.sh"), "bad failed: no such thing");
        assert_eq!(
            run("plain.sh"),
            "plain is not executable. “chmod +x” makes it so"
        );
        assert!(run("none.sh").starts_with("none could not be started"));
        assert!(run("../bad.sh").starts_with("There is no script"));
    }

    /// More text than fits into a pipe, both ways, by a script that writes
    /// before it has read everything, and by one that reads nothing.
    #[cfg(unix)]
    #[test]
    fn large_texts_do_not_get_stuck() {
        let folder = tempfile::tempdir().unwrap();
        script(folder.path(), "cat.sh", "#!/bin/sh\ncat\necho end\n");
        script(folder.path(), "deaf.sh", "#!/bin/sh\necho hello\n");
        let long = "line of text\n".repeat(100_000);
        let input = ScriptInput::new(&Text::from(long.as_str()), &Selections::default(), None);
        let edits = run_script(folder.path(), "cat.sh", &input).unwrap();
        assert_eq!(edits[0].text, format!("{long}end\n"));
        let edits = run_script(folder.path(), "deaf.sh", &input).unwrap();
        assert_eq!(edits[0].text, "hello\n");
    }
}
