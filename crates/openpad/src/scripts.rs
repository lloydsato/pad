//! Scripts: any program that reads text and writes text, run on what is
//! selected or on everything.

use std::{
    io::{ErrorKind, Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui::App;
use openpad_core::{Edit, Selections, Text, line_ending::LineEnding, storage::explain};

use crate::{
    commands::{AppCommand, MenuLine},
    macros::{folder_for, is_file_name, names},
    programs::{Process, command_for, not_found, reason},
};

pub fn folder(cx: &App) -> PathBuf {
    folder_for("scripts", cx)
}

pub fn all(cx: &App) -> Vec<String> {
    names(&folder(cx))
}

pub fn menu_lines(cx: &App) -> Vec<MenuLine> {
    let item = |name: String| MenuLine::new(title(&name), AppCommand::RunScript(name));
    let mut lines: Vec<MenuLine> = all(cx).into_iter().map(item).collect();
    if !lines.is_empty() {
        lines.push(MenuLine::Separator);
    }
    let folder = MenuLine::new("Open Scripts Folder".to_owned(), AppCommand::OpenScripts);
    lines.push(folder);
    lines
}

/// The name of a script without its extension.
pub fn title(name: &str) -> String {
    let path = Path::new(name);
    path.file_stem()
        .map_or(name.to_owned(), |stem| stem.to_string_lossy().into_owned())
}

/// What a script says about itself: its first line with a comment.
pub fn about(name: &str, cx: &App) -> Option<String> {
    let mut start = Vec::new();
    let file = std::fs::File::open(folder(cx).join(name)).ok()?;
    file.take(2048).read_to_end(&mut start).ok()?;
    first_comment(&String::from_utf8_lossy(&start))
}

fn first_comment(source: &str) -> Option<String> {
    source
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("#!"))
        .find_map(|line| {
            let remark = line.trim_start_matches('@');
            let remark = match remark.split_at_checked(4) {
                Some((start, text)) if start.eq_ignore_ascii_case("rem ") => Some(text),
                _ => None,
            };
            let signs = ["#", "//", "--", ";", "::"];
            let mut comments = signs.iter().filter_map(|sign| line.strip_prefix(sign));
            let text = remark.or_else(|| comments.next())?;
            let text = text.trim().trim_end_matches('.');
            // Some are for other programs.
            let others = [
                "-*-",
                "vim:",
                "SPDX-",
                "shellcheck ",
                "Requires -",
                "frozen_string",
            ];
            let is_for_people = text.starts_with(|c: char| c.is_alphanumeric());
            let is_ours = is_for_people && !others.iter().any(|start| text.starts_with(start));
            is_ours.then(|| text.to_owned())
        })
}

/// Makes the folder for scripts, with a word about how they work in it.
pub fn prepare_folder(cx: &App) -> std::io::Result<PathBuf> {
    let folder = folder(cx);
    if !folder.exists() {
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join(".about.txt"), ABOUT_SCRIPTS)?;
    }
    Ok(folder)
}

/// Puts a few scripts to start from into the folder, without touching any that
/// are there. Says how many were added.
pub fn add_examples(cx: &App) -> std::io::Result<usize> {
    let folder = prepare_folder(cx)?;
    let mut number = 0;
    for (name, source) in examples() {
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

fn examples() -> [(&'static str, &'static str); 3] {
    if cfg!(windows) {
        POWERSHELL_EXAMPLES
    } else {
        SHELL_EXAMPLES
    }
}

const POWERSHELL_EXAMPLES: [(&str, &str); 3] = [
    (
        "Number Lines.ps1",
        "# Puts its number in front of each line.\n\
         $number = 0\n\
         $input | ForEach-Object { $number++; \"$number`t$_\" }\n",
    ),
    (
        "Count Words.ps1",
        "# Lists every word with how often it is there, the most frequent first.\n\
         $text = (@($input) -join \"`n\").ToLower()\n\
         [regex]::Matches($text, \"[\\p{L}\\p{N}]+\") | Group-Object Value |\n    \
         Sort-Object @{ Expression = \"Count\"; Descending = $true }, Name |\n    \
         ForEach-Object { \"$($_.Count) $($_.Name)\" }\n",
    ),
    (
        "Add File and Line.ps1",
        "# Writes where the text is from in front of it.\n\
         $file = if ($env:OPENPAD_FILE) { $env:OPENPAD_FILE } else { \"Note\" }\n\
         \"${file}:$env:OPENPAD_LINE\"\n\
         $input\n",
    ),
];

const SHELL_EXAMPLES: [(&str, &str); 3] = [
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
         printf '%s:%s\\n' \"${OPENPAD_FILE:-Note}\" \"$OPENPAD_LINE\"\nexec cat\n",
    ),
];

const ABOUT_SCRIPTS: &str = "\
Every program in this folder is in the menu under Tools > Scripts.

It gets the selected text, or the whole document if nothing is selected, on its
standard input. What it writes to its standard output replaces that text. What
it writes to its error output is shown if it fails.

These variables are set for it:
  OPENPAD_FILE   the path of the file, if there is one
  OPENPAD_LINE   the number of the line with the cursor, counted from 1

The first line of a script (#!) or the end of its name says which program it is
for.
";

// ----- running them ----------------------------------------------------------------

/// What a script works on.
pub struct Input {
    /// Each piece of text and where it is from. They are handled one after the
    /// other, each by a process of its own. All lines end in the way that
    /// programs know, whatever the document does.
    pieces: Vec<(Range<usize>, String)>,
    line_ending: LineEnding,
    path: Option<PathBuf>,
    line: usize,
}

/// More output than this is a mistake.
const OUTPUT_LIMIT: usize = 256 << 20;

impl Input {
    pub fn new(
        text: &Text,
        line_ending: LineEnding,
        selections: &Selections,
        path: Option<PathBuf>,
    ) -> Self {
        let mut ranges: Vec<_> = selections
            .iter()
            .filter(|selection| !selection.is_empty())
            .map(|selection| selection.range())
            .collect();
        if ranges.is_empty() {
            ranges.push(0..text.len());
        }
        let piece = |range: Range<usize>| {
            let text = text.slice(range.clone());
            (range, LineEnding::Lf.normalize(&text).into_owned())
        };
        Self {
            pieces: ranges.into_iter().map(piece).collect(),
            line_ending,
            path,
            line: text.line_of(selections.primary().head) + 1,
        }
    }
}

#[derive(Default)]
enum Stage {
    /// Not started yet, between two pieces, or done.
    #[default]
    Waiting,
    Running(Process),
    /// Nobody wants it any more. Whoever waits for the process tidies it up.
    Stopped(Option<Process>),
}

type Shared = Arc<Mutex<Stage>>;

fn lock(stage: &Shared) -> MutexGuard<'_, Stage> {
    stage.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A script at work. It is stopped once this is gone, with everything it
/// started.
pub struct Running {
    pub title: String,
    stage: Shared,
}

impl Running {
    /// Runs a script on each piece of text. Gives what has to change.
    pub fn start(
        name: String,
        input: Input,
        cx: &App,
    ) -> (
        Self,
        impl Future<Output = Result<Vec<Edit>, String>> + 'static,
    ) {
        let stage = Shared::default();
        let running = Self {
            title: title(&name),
            stage: stage.clone(),
        };
        let folder = folder(cx);
        let (sender, result) = oneshot::channel();
        // It may take for ever, so it gets a thread of its own. The others are
        // needed for everything else.
        std::thread::spawn(move || {
            let _ = sender.send(run_on_all(&folder, &name, &input, &stage));
        });
        let lost = |_| Err("The script was lost".to_owned());
        (running, async move { result.await.unwrap_or_else(lost) })
    }

    /// Whether it is this one that somebody waited for.
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.stage).addr()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut stage = lock(&self.stage);
        *stage = match std::mem::take(&mut *stage) {
            Stage::Running(mut process) => {
                process.kill();
                Stage::Stopped(Some(process))
            }
            _ => Stage::Stopped(None),
        };
    }
}

/// Blocks until all is done.
fn run_on_all(
    folder: &Path,
    name: &str,
    input: &Input,
    stage: &Shared,
) -> Result<Vec<Edit>, String> {
    if !is_file_name(name) {
        return Err(format!("There is no script called “{name}”"));
    }
    let program = folder.join(name);
    let mut edits = Vec::new();
    for (range, text) in &input.pieces {
        let output = run(&program, text, input, stage)?;
        if output != *text {
            let output = input.line_ending.normalize(&output).into_owned();
            edits.push(Edit::new(range.clone(), output));
        }
    }
    Ok(edits)
}

/// Reads on the side. Something that a script leaves behind may hold on to the
/// other end for ever.
struct Reader {
    bytes: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

impl Reader {
    /// Keeps up to so many bytes. What comes after them is either read and
    /// forgotten, or nobody listens any more, which ends most programs.
    fn new(mut source: impl Read + Send + 'static, limit: usize, goes_on: bool) -> Self {
        let (sender, done) = mpsc::channel();
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let shared = bytes.clone();
        std::thread::spawn(move || {
            let _sender = sender;
            let mut piece = vec![0; 64 << 10];
            loop {
                let length = match source.read(&mut piece) {
                    Ok(0) => break,
                    Ok(length) => length,
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                let mut bytes = shared.lock().unwrap_or_else(PoisonError::into_inner);
                let room = limit - bytes.len();
                bytes.extend_from_slice(&piece[..length.min(room)]);
                if length >= room && !goes_on {
                    break;
                }
            }
        });
        Self { bytes, done }
    }

    /// What was written, once the script itself is over.
    fn finish(self) -> Vec<u8> {
        let _ = self.done.recv_timeout(Duration::from_secs(1));
        std::mem::take(&mut self.bytes.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn run(program: &Path, text: &str, input: &Input, stage: &Shared) -> Result<String, String> {
    let title = title(&program.file_name().unwrap_or_default().to_string_lossy());
    let stopped = || format!("{title} was stopped");
    let mut command = command_for(program).map_err(|problem| format!("{title} {problem}"))?;
    command
        .env("OPENPAD_LINE", input.line.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = &input.path {
        command.env("OPENPAD_FILE", path);
        // The command line of Windows complains about folders on other
        // computers, in the middle of what a script writes.
        let can_start_in = |folder: &&Path| {
            let is_far_away = cfg!(windows) && folder.to_string_lossy().starts_with(r"\\");
            folder.is_dir() && !is_far_away
        };
        if let Some(folder) = path.parent().filter(can_start_in) {
            command.current_dir(folder);
        }
    }

    let begin = Instant::now();
    let (to_script, output, complaints) = loop {
        let mut stage = lock(stage);
        if matches!(*stage, Stage::Stopped(_)) {
            return Err(stopped());
        }
        let mut process = match Process::start(&mut command) {
            Ok(process) => process,
            // What was written a moment ago can still be open in another
            // program that was being started just then.
            Err(error)
                if error.kind() == ErrorKind::ExecutableFileBusy
                    && begin.elapsed() < Duration::from_secs(2) =>
            {
                drop(stage);
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            Err(error) => {
                return Err(match reason(program, &error) {
                    Some(reason) => format!("{title} {reason}"),
                    None => format!("{title} could not be started. {}", explain(&error)),
                });
            }
        };
        let child = &mut process.child;
        let to_script = child.stdin.take();
        let output = child.stdout.take();
        let output = output.map(|output| Reader::new(output, OUTPUT_LIMIT, false));
        let complaints = child.stderr.take();
        let complaints = complaints.map(|it| Reader::new(it, 64 << 10, true));
        *stage = Stage::Running(process);
        break (to_script, output, complaints);
    };
    // Reading and writing at the same time: a script may start to answer before
    // it has read everything, and would wait for ever if nobody listened.
    if let Some(mut to_script) = to_script {
        let text = text.to_owned();
        std::thread::spawn(move || {
            // A script that does not read everything closes its end early. That
            // is its good right.
            let _ = to_script.write_all(text.as_bytes());
        });
    }

    let mut pause = Duration::from_millis(2);
    let status = loop {
        {
            let mut stage = lock(stage);
            let process = match &mut *stage {
                Stage::Running(process) => process,
                Stage::Waiting | Stage::Stopped(None) => return Err(stopped()),
                Stage::Stopped(Some(process)) => {
                    let _ = process.child.wait();
                    return Err(stopped());
                }
            };
            match process.child.try_wait() {
                Ok(Some(status)) => {
                    *stage = Stage::Waiting;
                    break status;
                }
                Ok(None) => {}
                Err(error) => {
                    process.kill();
                    *stage = Stage::Waiting;
                    return Err(explain(&error));
                }
            }
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    };
    let output = output.map(Reader::finish).unwrap_or_default();
    if output.len() >= OUTPUT_LIMIT {
        return Err(format!("{title} wrote far too much"));
    }
    if !status.success() {
        let complaints = complaints.map(Reader::finish).unwrap_or_default();
        let complaints = String::from_utf8_lossy(&complaints);
        let first = complaints.lines().find(|line| !line.trim().is_empty());
        let problem = first.and_then(|line| not_found(program, status.code(), line));
        if let Some(problem) = problem {
            return Err(format!("{title} {problem}"));
        }
        return Err(match first {
            Some(line) => format!("{title} failed: {}", line.trim()),
            None => format!("{title} failed"),
        });
    }
    let output = String::from_utf8(output)
        .map_err(|_| format!("{title} wrote something that is not text"))?;
    // Some programs begin everything they write with a mark.
    let output = match output.strip_prefix('\u{feff}') {
        Some(rest) if !text.starts_with('\u{feff}') => rest,
        _ => &output,
    };
    let mut output = LineEnding::Lf.normalize(output).into_owned();
    // Most tools end the last line too, even if it was not before.
    if !text.ends_with('\n') && output.ends_with('\n') {
        output.pop();
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_on(folder: &Path, name: &str, input: &Input) -> Result<Vec<Edit>, String> {
        run_on_all(folder, name, input, &Shared::default())
    }

    fn script(folder: &Path, name: &str, source: &str) {
        let path = folder.join(name);
        std::fs::write(&path, source).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// Everything in a text.
    fn whole(text: &str) -> Input {
        let text = Text::from(text);
        Input::new(&text, LineEnding::Lf, &Selections::default(), None)
    }

    /// What a script makes of a text.
    fn result_of(folder: &Path, name: &str, text: &str) -> String {
        let edits = run_on(folder, name, &whole(text)).unwrap_or_else(|error| panic!("{error}"));
        match edits.into_iter().next() {
            Some(edit) => edit.text,
            None => text.to_owned(),
        }
    }

    /// A script that gives back what it gets, whatever that is.
    const SAME: (&str, &str) = if cfg!(windows) {
        ("same.cmd", "@findstr \"^\"\r\n")
    } else {
        ("same.sh", "#!/bin/sh\ncat\n")
    };

    #[cfg(unix)]
    #[test]
    fn scripts_change_what_is_selected() {
        let folder = tempfile::tempdir().unwrap();
        script(folder.path(), "upper.sh", "#!/bin/sh\ntr a-z A-Z\n");
        let text = Text::from("one two three");
        let selections = Selections::new(
            [(0, 3), (8, 13)].map(|(start, end)| openpad_core::Selection::new(start, end)),
            0,
        );
        let input = Input::new(&text, LineEnding::Lf, &selections, None);
        let edits = run_on(folder.path(), "upper.sh", &input).unwrap();
        assert_eq!(edits, [Edit::new(0..3, "ONE"), Edit::new(8..13, "THREE")]);
        let edits = run_on(folder.path(), "upper.sh", &whole("one two three")).unwrap();
        assert_eq!(edits, [Edit::new(0..13, "ONE TWO THREE")]);
    }

    /// Scripts get lines as they know them, and what they write fits to the
    /// rest of the text.
    #[test]
    fn line_endings_stay_what_they_are() {
        let folder = tempfile::tempdir().unwrap();
        let (same, source) = SAME;
        script(folder.path(), same, source);
        let more = match cfg!(windows) {
            true => ("more.cmd", "@findstr \"^\"\r\n@echo end\r\n"),
            false => ("more.sh", "#!/bin/sh\ncat\necho end\n"),
        };
        script(folder.path(), more.0, more.1);
        for (line_ending, text, expected) in [
            (LineEnding::CrLf, "a\r\nb\r\n", "a\r\nb\r\nend\r\n"),
            (LineEnding::Lf, "a\nb\n", "a\nb\nend\n"),
            (LineEnding::Cr, "a\rb\r", "a\rb\rend\r"),
            // Mixed ones as well, as long as nothing changes.
            (LineEnding::CrLf, "a\nb\r\n", "a\r\nb\r\nend\r\n"),
        ] {
            let text = Text::from(text);
            let input = Input::new(&text, line_ending, &Selections::default(), None);
            assert_eq!(run_on(folder.path(), same, &input).unwrap(), []);
            let edits = run_on(folder.path(), more.0, &input).unwrap();
            assert_eq!(edits, [Edit::new(0..text.len(), expected)]);
        }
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
        let batch = "@echo off\r\nrem It sorts.\r\nsort\r\n";
        assert_eq!(about(batch).as_deref(), Some("It sorts"));
        // Not what is for other programs.
        let python = "#!/usr/bin/env python3\n# -*- coding: utf-8 -*-\n# Sorts it.\n";
        assert_eq!(about(python).as_deref(), Some("Sorts it"));
        assert_eq!(
            about("<#\n.SYNOPSIS\n#>\n# Sorts it").as_deref(),
            Some("Sorts it")
        );
        for (name, source) in SHELL_EXAMPLES.into_iter().chain(POWERSHELL_EXAMPLES) {
            assert!(about(source).is_some(), "{name}");
        }
    }

    #[test]
    fn examples_work() {
        let folder = tempfile::tempdir().unwrap();
        for (name, source) in examples() {
            script(folder.path(), name, source);
        }
        let run = |name: &str, text: &str| {
            let (name, _) = examples()
                .into_iter()
                .find(|it| title(it.0) == name)
                .unwrap();
            let path = Some(PathBuf::from("/notes/a.txt"));
            let text = Text::from(text);
            let input = Input::new(&text, LineEnding::Lf, &Selections::default(), path);
            let edits = run_on(folder.path(), name, &input);
            let edits = edits.unwrap_or_else(|error| panic!("{error}"));
            edits.into_iter().next().unwrap().text
        };
        assert_eq!(run("Number Lines", "ä\nb"), "1\tä\n2\tb");
        let words = run("Count Words", "To be, or to\n");
        assert!(words.starts_with("2 to\n"), "{words}");
        assert_eq!(words.lines().count(), 3);
        assert_eq!(run("Add File and Line", "x\n"), "/notes/a.txt:1\nx\n");
    }

    #[cfg(unix)]
    #[test]
    fn scripts_that_fail_say_why() {
        let folder = tempfile::tempdir().unwrap();
        let fails = |name: &str, source: &str| {
            script(folder.path(), name, source);
            run_on(folder.path(), name, &whole("x")).unwrap_err()
        };
        assert_eq!(
            fails("bad.sh", "#!/bin/sh\necho 'no such thing' >&2\nexit 3\n"),
            "bad failed: no such thing"
        );
        assert!(
            fails("odd.txt", "echo\n").starts_with("odd does not say which program it is for.")
        );
        assert_eq!(
            fails("lost.sh", "#!/no/such/thing -x\n"),
            "lost needs “/no/such/thing”, which is not on this computer"
        );
        assert_eq!(
            fails("gone", "#!/usr/bin/env no-such-thing\n"),
            "gone needs “no-such-thing”, which is not on this computer"
        );
        assert!(
            fails("theirs.sh", "#!/bin/sh\r\ncat\r\n")
                .starts_with("theirs has the line endings of Windows")
        );
        assert_eq!(
            fails("other.cmd", "@echo off\r\n"),
            "other is for the command line of Windows"
        );
        // A program, and nobody may start it.
        std::fs::write(folder.path().join("made"), "\u{7f}ELF\0\0").unwrap();
        let run = |name: &str| run_on(folder.path(), name, &whole("x")).unwrap_err();
        assert_eq!(
            run("made"),
            "made is not executable. “chmod +x” makes it so"
        );
        assert!(run("none.sh").starts_with("none could not be started"));
        assert!(run("../bad.sh").starts_with("There is no script"));
    }

    /// Nobody has to know about first lines and permissions.
    #[cfg(unix)]
    #[test]
    fn the_end_of_a_name_says_what_it_is_for() {
        let folder = tempfile::tempdir().unwrap();
        let result = |name: &str, source: &str| {
            std::fs::write(folder.path().join(name), source).unwrap();
            result_of(folder.path(), name, "x")
        };
        assert_eq!(result("a.sh", "tr x y\n"), "y");
        assert_eq!(result("b.sh", "#!/bin/sh\ntr x z\n"), "z");
        assert_eq!(result("c.txt", "\u{feff}#!/bin/sh\ntr x w\n"), "w");
        let has_python = std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_ok();
        if has_python {
            let source = "import sys\r\nsys.stdout.write(sys.stdin.read() * 2)\r\n";
            assert_eq!(result("d.py", source), "xx");
            let source = format!("#!/usr/bin/env python3\r\n{source}");
            assert_eq!(result("e.py", &source), "xx");
        }
    }

    /// Every program gets to know for a moment what this one is writing to.
    #[cfg(unix)]
    #[test]
    fn a_script_that_was_written_only_just_now() {
        let folder = tempfile::tempdir().unwrap();
        script(folder.path(), "new.sh", "#!/bin/sh\ncat\necho end\n");
        let path = folder.path().join("new.sh");
        let file = std::fs::File::options().append(true).open(path).unwrap();
        let writing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(file);
        });
        assert_eq!(result_of(folder.path(), "new.sh", "x\n"), "x\nend\n");
        writing.join().unwrap();
    }

    /// More text than fits into a pipe, both ways, by a script that writes
    /// before it has read everything, and by one that reads nothing.
    #[test]
    fn large_texts_do_not_get_stuck() {
        let folder = tempfile::tempdir().unwrap();
        let [all, deaf] = match cfg!(windows) {
            true => [
                ("all.cmd", "@findstr \"^\"\r\n@echo end\r\n"),
                ("deaf.cmd", "@echo hello\r\n"),
            ],
            false => [
                ("all.sh", "#!/bin/sh\ncat\necho end\n"),
                ("deaf.sh", "#!/bin/sh\necho hello\n"),
            ],
        };
        for (name, source) in [all, deaf] {
            script(folder.path(), name, source);
        }
        let long = "line of text\n".repeat(100_000);
        assert!(result_of(folder.path(), all.0, &long) == format!("{long}end\n"));
        assert_eq!(result_of(folder.path(), deaf.0, &long), "hello\n");
    }

    /// What a script started in the background may outlive it, and it does not
    /// have to be waited for.
    #[test]
    fn what_a_script_leaves_behind_is_not_waited_for() {
        let folder = tempfile::tempdir().unwrap();
        let (name, source) = match cfg!(windows) {
            true => (
                "leave.cmd",
                "@start /b ping -n 20 127.0.0.1 >nul\r\n@echo done\r\n",
            ),
            false => ("leave.sh", "#!/bin/sh\nsleep 20 &\necho done\n"),
        };
        script(folder.path(), name, source);
        let start = Instant::now();
        assert_eq!(result_of(folder.path(), name, "x\n"), "done\n");
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    /// Whether a process runs, by its number.
    fn runs(id: u32) -> bool {
        #[cfg(unix)]
        {
            let id = rustix::process::Pid::from_raw(id.cast_signed()).unwrap();
            // It is gone as soon as the system has cleaned up after it.
            let state = std::fs::read_to_string(format!("/proc/{}/stat", id.as_raw_nonzero()));
            let is_zombie = state.is_ok_and(|state| state.contains(") Z"));
            !is_zombie && rustix::process::test_kill_process(id).is_ok()
        }
        #[cfg(windows)]
        {
            let mut list = std::process::Command::new("tasklist");
            let list = list.args(["/nh", "/fo", "csv", "/fi", &format!("PID eq {id}")]);
            let list = String::from_utf8_lossy(&list.output().unwrap().stdout).into_owned();
            list.contains(&format!("\"{id}\""))
        }
    }

    #[test]
    fn stopping_a_script_stops_what_it_started() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_owned();
        let (name, source) = match cfg!(windows) {
            true => (
                "long.ps1",
                "$child = Start-Process ping -ArgumentList '-n', '600', '127.0.0.1' \
                 -WindowStyle Hidden -PassThru\n\
                 Set-Content child $child.Id\n$child.WaitForExit()\n",
            ),
            false => ("long.sh", "#!/bin/sh\nsleep 600 &\necho $! > child\nwait\n"),
        };
        script(&path, name, source);
        let text = Text::from("x");
        let file = Some(path.join("x.txt"));
        let input = Input::new(&text, LineEnding::Lf, &Selections::default(), file);
        let stage = Shared::default();
        let running = Running {
            title: String::new(),
            stage: stage.clone(),
        };
        let work = {
            let path = path.clone();
            std::thread::spawn(move || run_on_all(&path, name, &input, &stage))
        };
        let start = Instant::now();
        let child = loop {
            let id = std::fs::read_to_string(path.join("child")).unwrap_or_default();
            if let Ok(id) = id.trim().parse::<u32>() {
                break id;
            }
            assert!(!work.is_finished(), "{:?}", work.join().unwrap());
            assert!(start.elapsed() < Duration::from_secs(60), "it never began");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(runs(child));
        drop(running);
        assert_eq!(work.join().unwrap().unwrap_err(), "long was stopped");
        let start = Instant::now();
        while runs(child) {
            assert!(start.elapsed() < Duration::from_secs(10), "it still runs");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Nothing there looks into a file to see what it is for.
    #[cfg(windows)]
    #[test]
    fn every_kind_of_script_works_on_windows() {
        let folder = tempfile::tempdir().unwrap();
        // No sign in a name means anything.
        let folder = folder.path().join("100% & (mine)! it's ^ %PATH%");
        std::fs::create_dir(&folder).unwrap();
        for (name, source, expected) in [
            (
                "new & 50%.ps1",
                "#!/usr/bin/env pwsh\n$input | ForEach-Object { $_.ToUpper() }\n",
                "ÜBER\nZWEI",
            ),
            (
                "old %PATH%.ps1",
                "#!/usr/bin/env powershell\n$input | ForEach-Object { $_.ToUpper() }\n",
                "ÜBER\nZWEI",
            ),
            (
                "raw.ps1",
                "$text = [Console]::In.ReadToEnd()\n[Console]::Out.Write($text.ToUpper())\n",
                "ÜBER\nZWEI",
            ),
            (
                "Number (^1)!.cmd",
                "@echo off\r\nfindstr /n \"^\"\r\n",
                "1:über\n2:zwei",
            ),
            (
                "Upper.py",
                "import sys\nprint(sys.stdin.read().upper())\n",
                "ÜBER\nZWEI",
            ),
            (
                "Upper it's",
                "#!/usr/bin/env python3\nimport sys\nsys.stdout.write(sys.stdin.read().upper())\n",
                "ÜBER\nZWEI",
            ),
            ("Upper.sh", "tr a-z A-Z\n", "üBER\nZWEI"),
            ("Upper.txt", "#!/bin/bash -e\ntr a-z A-Z\n", "üBER\nZWEI"),
            (
                "Upper.js",
                "const all = require('fs').readFileSync(0, 'utf8');\nconsole.log(all.toUpperCase());\n",
                "ÜBER\nZWEI",
            ),
        ] {
            script(&folder, name, source);
            match run_on(&folder, name, &whole("über\nzwei")) {
                Ok(edits) => assert_eq!(edits, [Edit::new(0..10, expected)], "{name}"),
                // Not everybody has everything, but the computers on GitHub do.
                Err(error) if error.contains("needs “") && std::env::var_os("CI").is_none() => {
                    println!("{error}");
                }
                Err(error) => panic!("{name}: {error}"),
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn scripts_that_fail_say_why_on_windows() {
        let folder = tempfile::tempdir().unwrap();
        let run = |name: &str, source: &str| {
            script(folder.path(), name, source);
            run_on(folder.path(), name, &whole("x")).unwrap_err()
        };
        let source = "[Console]::Error.WriteLine('no such thing')\nexit 3\n";
        assert_eq!(run("bad.ps1", source), "bad failed: no such thing");
        let source = "@echo no such thing 1>&2\r\n@exit /b 3\r\n";
        assert_eq!(run("bad.cmd", source), "bad failed: no such thing");
        assert_eq!(run("quiet.cmd", "@exit /b 3\r\n"), "quiet failed");
        let broken = run("broken.ps1", "if (\n");
        assert!(broken.starts_with("broken failed: "), "{broken}");
        assert!(run("odd.txt", "echo").starts_with("odd does not say which program it is for."));
        assert_eq!(
            run("lost", "#!/usr/bin/env no-such-program\n"),
            "lost needs “no-such-program”, which is not on this computer"
        );
        assert!(run("none.exe", "nothing").starts_with("none could not be started"));
    }
}
