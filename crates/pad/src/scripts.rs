//! Scripts: any program that reads text and writes text, run on what is
//! selected or on everything.

use std::{
    io::{ErrorKind, Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc},
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui::App;
use pad_core::{Edit, Selections, Text, storage::explain};

use crate::{
    commands::{AppCommand, MenuLine},
    macros::{folder_for, is_file_name, names},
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
            let signs = ["#", "//", "--", ";", "REM ", "::"];
            let text = signs.iter().find_map(|sign| line.strip_prefix(sign))?;
            let text = text.trim().trim_end_matches('.');
            (!text.is_empty()).then(|| text.to_owned())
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

// ----- running them ----------------------------------------------------------------

/// What a script works on.
pub struct Input {
    /// Each piece of text and where it is from. They are handled one after the
    /// other, each by a process of its own.
    pieces: Vec<(Range<usize>, String)>,
    path: Option<PathBuf>,
    line: usize,
}

/// More output than this is a mistake.
const OUTPUT_LIMIT: usize = 256 << 20;

impl Input {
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

#[derive(Default)]
enum Stage {
    /// Not started yet, between two pieces, or done.
    #[default]
    Waiting,
    Running(Child),
    /// Nobody wants it any more. Whoever waits for the process tidies it up.
    Stopped(Option<Child>),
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
            Stage::Running(mut child) => {
                kill(&mut child);
                Stage::Stopped(Some(child))
            }
            _ => Stage::Stopped(None),
        };
    }
}

/// Ends a process that was not waited for yet, and everything it started.
fn kill(child: &mut Child) {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
        if let Some(group) = group {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
    let _ = child.kill();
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
    let mut process = Command::new(program);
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
    // A group of its own, so that all of it can be stopped.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut process, 0);

    let begin = Instant::now();
    let (to_script, output, complaints) = loop {
        let mut stage = lock(stage);
        if matches!(*stage, Stage::Stopped(_)) {
            return Err(stopped());
        }
        let mut child = match process.spawn() {
            Ok(child) => child,
            Err(error) => match error.kind() {
                // What was written a moment ago can still be open in another
                // program that was being started just then.
                ErrorKind::ExecutableFileBusy if begin.elapsed() < Duration::from_secs(2) => {
                    drop(stage);
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                ErrorKind::PermissionDenied => {
                    return Err(format!("{title} is not executable. “chmod +x” makes it so"));
                }
                _ => {
                    return Err(format!("{title} could not be started. {}", explain(&error)));
                }
            },
        };
        let to_script = child.stdin.take();
        let output = child.stdout.take();
        let output = output.map(|output| Reader::new(output, OUTPUT_LIMIT, false));
        let complaints = child.stderr.take();
        let complaints = complaints.map(|it| Reader::new(it, 64 << 10, true));
        *stage = Stage::Running(child);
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
            let child = match &mut *stage {
                Stage::Running(child) => child,
                Stage::Waiting | Stage::Stopped(None) => return Err(stopped()),
                Stage::Stopped(Some(child)) => {
                    let _ = child.wait();
                    return Err(stopped());
                }
            };
            match child.try_wait() {
                Ok(Some(status)) => {
                    *stage = Stage::Waiting;
                    break status;
                }
                Ok(None) => {}
                Err(error) => {
                    kill(child);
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
        return Err(match first {
            Some(line) => format!("{title} failed: {}", line.trim()),
            None => format!("{title} failed"),
        });
    }
    let mut output = String::from_utf8(output)
        .map_err(|_| format!("{title} wrote something that is not text"))?;
    // Most tools end the last line too, even if it was not before.
    if !text.ends_with('\n') && output.ends_with('\n') {
        output.pop();
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use pad_core::Selection;

    #[cfg(unix)]
    fn run_on(folder: &Path, name: &str, input: &Input) -> Result<Vec<Edit>, String> {
        run_on_all(folder, name, input, &Shared::default())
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
        let input = Input::new(&text, &selections, None);
        let edits = run_on(folder.path(), "upper.sh", &input).unwrap();
        assert_eq!(edits, [Edit::new(0..3, "ONE"), Edit::new(8..13, "THREE")]);

        let all = Input::new(&text, &Selections::default(), None);
        let edits = run_on(folder.path(), "upper.sh", &all).unwrap();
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
            let input = Input::new(&Text::from(text), &Selections::default(), path);
            let edits = run_on(folder.path(), name, &input).unwrap();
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
        let input = Input::new(&Text::from("x"), &Selections::default(), None);
        let run = |name: &str| run_on(folder.path(), name, &input).unwrap_err();
        assert_eq!(run("bad.sh"), "bad failed: no such thing");
        assert_eq!(
            run("plain.sh"),
            "plain is not executable. “chmod +x” makes it so"
        );
        assert!(run("none.sh").starts_with("none could not be started"));
        assert!(run("../bad.sh").starts_with("There is no script"));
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
        let input = Input::new(&Text::from("x\n"), &Selections::default(), None);
        let edits = run_on(folder.path(), "new.sh", &input).unwrap();
        assert_eq!(edits[0].text, "x\nend\n");
        writing.join().unwrap();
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
        let input = Input::new(&Text::from(long.as_str()), &Selections::default(), None);
        let edits = run_on(folder.path(), "cat.sh", &input).unwrap();
        assert_eq!(edits[0].text, format!("{long}end\n"));
        let edits = run_on(folder.path(), "deaf.sh", &input).unwrap();
        assert_eq!(edits[0].text, "hello\n");
    }

    /// What a script started in the background may outlive it, and it does not
    /// have to be waited for.
    #[cfg(unix)]
    #[test]
    fn what_a_script_leaves_behind_is_not_waited_for() {
        let folder = tempfile::tempdir().unwrap();
        script(
            folder.path(),
            "leave.sh",
            "#!/bin/sh\nsleep 20 &\necho done\n",
        );
        let input = Input::new(&Text::from("x\n"), &Selections::default(), None);
        let start = Instant::now();
        let edits = run_on(folder.path(), "leave.sh", &input).unwrap();
        assert_eq!(edits[0].text, "done\n");
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn stopping_a_script_stops_what_it_started() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().to_owned();
        script(
            &path,
            "long.sh",
            "#!/bin/sh\nsleep 600 &\necho $! > child\nwait\n",
        );
        let text = Text::from("x");
        let input = Input::new(&text, &Selections::default(), Some(path.join("x.txt")));
        let stage = Shared::default();
        let running = Running {
            title: String::new(),
            stage: stage.clone(),
        };
        let work = {
            let path = path.clone();
            std::thread::spawn(move || run_on_all(&path, "long.sh", &input, &stage))
        };
        let child = loop {
            let id = std::fs::read_to_string(path.join("child")).unwrap_or_default();
            if let Ok(id) = id.trim().parse::<i32>() {
                break rustix::process::Pid::from_raw(id).unwrap();
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(rustix::process::test_kill_process(child).is_ok());
        drop(running);
        assert_eq!(work.join().unwrap().unwrap_err(), "long was stopped");
        // It is gone as soon as the system has cleaned up after it.
        let is_gone = || {
            let state = std::fs::read_to_string(format!("/proc/{}/stat", child.as_raw_nonzero()));
            let is_zombie = state.is_ok_and(|state| state.contains(") Z"));
            is_zombie || rustix::process::test_kill_process(child).is_err()
        };
        let start = Instant::now();
        while !is_gone() {
            assert!(start.elapsed() < Duration::from_secs(10), "it still runs");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
