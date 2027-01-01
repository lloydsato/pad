//! Recording what is done and doing it again, and running scripts on text.
//!
//! A macro is a text file with one step after another, so it can be read,
//! changed and shared. A script is any program that reads text and writes text.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
    time::{Duration, Instant},
};

use gpui::{App, BorrowAppContext, Global};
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
    /// A command of the app, by its id in the catalog.
    App(String),
}

/// A macro as it is stored.
#[derive(Serialize, Deserialize)]
struct MacroFile {
    steps: Vec<Step>,
}

#[derive(Default)]
struct Macros {
    /// What was recorded so far, while recording.
    recording: Option<Vec<Step>>,
    last: Option<Vec<Step>>,
}

impl Global for Macros {}

fn with<R>(cx: &mut App, f: impl FnOnce(&mut Macros) -> R) -> R {
    if !cx.has_global::<Macros>() {
        cx.set_global(Macros::default());
    }
    cx.update_global(|macros: &mut Macros, _| f(macros))
}

/// Takes note of something that was done, if a macro is being recorded.
pub fn note(what: What, cx: &mut App) {
    if !cx
        .try_global::<Macros>()
        .is_some_and(|macros| macros.recording.is_some())
    {
        return;
    }
    let step = match what {
        What::Edit(command) => Step::Edit(command),
        What::App(command) => {
            // Only what makes sense to repeat. Dialogs and panels do not.
            let repeats = matches!(
                command,
                AppCommand::FindNext
                    | AppCommand::FindPrevious
                    | AppCommand::NextTab
                    | AppCommand::PreviousTab
                    | AppCommand::Save
                    | AppCommand::InsertDate
                    | AppCommand::OtherSide
            );
            let entry = commands::catalog()
                .iter()
                .find(|entry| entry.what == What::App(command.clone()));
            match entry {
                Some(entry) if repeats => Step::App(entry.id.to_owned()),
                _ => return,
            }
        }
    };
    with(cx, |macros| {
        if let Some(steps) = &mut macros.recording {
            push(steps, step);
        }
    });
}

/// Adds a step. Letters typed one after another become one step.
fn push(steps: &mut Vec<Step>, step: Step) {
    if let Step::Edit(Command::Type(more)) = &step
        && let Some(Step::Edit(Command::Type(typed))) = steps.last_mut()
    {
        // Brackets and quotes may do more than add themselves, which only
        // works if they are typed on their own.
        let is_plain = |text: &str| text.chars().all(|c| c.is_alphanumeric() || c == ' ');
        if is_plain(typed) && is_plain(more) {
            typed.push_str(more);
            return;
        }
    }
    steps.push(step);
}

pub fn toggle_recording(cx: &mut App) {
    with(cx, |macros| match macros.recording.take() {
        // An empty recording leaves the last macro alone.
        Some(steps) if steps.is_empty() => {}
        Some(steps) => macros.last = Some(steps),
        None => macros.recording = Some(Vec::new()),
    });
    cx.refresh_windows();
}

/// How many steps were recorded so far, while recording.
pub fn recording(cx: &App) -> Option<usize> {
    let macros = cx.try_global::<Macros>()?;
    macros.recording.as_ref().map(Vec::len)
}

/// The macro that was recorded last.
pub fn last(cx: &App) -> Option<Vec<Step>> {
    cx.try_global::<Macros>()?.last.clone()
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
        let mut steps = Vec::new();
        for letter in ["h", "i", " ", "1", "(", "x"] {
            push(&mut steps, Step::Edit(Command::Type(letter.into())));
        }
        push(&mut steps, Step::Edit(Command::Move(Motion::Left)));
        push(&mut steps, Step::Edit(Command::Type("y".into())));
        let typed = |text: &str| Step::Edit(Command::Type(text.into()));
        assert_eq!(
            steps,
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
