//! What can be said on the command line.

use std::{ffi::OsString, path::PathBuf};

use serde::{Deserialize, Serialize};

pub const HELP: &str = "\
OpenPad++, a fast and friendly text editor

Usage: openpad [options] [file ...]

  file            A file or folder to open. A name that does not exist yet
                  starts a new file.
  file:12         The same, going to line 12
  file:12:8       The same, going to line 12, column 8
  +12 file        The same, as other editors write it
  -               Open what is piped in as a note

Options:
  -w, --wait        Wait until the files are closed again, for example as the
                    editor of git: git config --global core.editor \"openpad --wait\"
  -n, --new-window  Open the files in a window of their own
      --note        Start a new note, for example with a shortcut of your desktop
  -f, --foreground  Stay connected to the terminal
  -h, --help        Show this text
  -V, --version     Show the version
";

/// A file to open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub path: PathBuf,
    /// Line and column, counted from one.
    pub place: Option<(usize, usize)>,
}

/// What is wanted, in a form that can be handed to an app that is running
/// already.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub targets: Vec<Target>,
    /// Text for a new note.
    pub text: Option<String>,
    pub waits: bool,
    pub new_window: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    Help,
    Version,
    Open {
        request: Request,
        foreground: bool,
        /// The text for a note is to be read from the standard input.
        reads_input: bool,
    },
}

/// Understands the arguments after the name of the program. `folder` is where
/// relative paths start, and `exists` says whether there is such a file.
pub fn parse(
    arguments: impl IntoIterator<Item = OsString>,
    folder: &std::path::Path,
    exists: impl Fn(&std::path::Path) -> bool,
) -> Result<Wanted, String> {
    use lexopt::Arg;
    let mut request = Request::default();
    let (mut foreground, mut reads_input) = (false, false);
    let mut line = None;
    let mut parser = lexopt::Parser::from_args(arguments);
    while let Some(argument) = parser.next().map_err(|error| error.to_string())? {
        match argument {
            Arg::Short('h') | Arg::Long("help") => return Ok(Wanted::Help),
            Arg::Short('V' | 'v') | Arg::Long("version") => return Ok(Wanted::Version),
            Arg::Short('w') | Arg::Long("wait") => request.waits = true,
            Arg::Short('n') | Arg::Long("new-window") => request.new_window = true,
            Arg::Long("note") => request.text = Some(String::new()),
            Arg::Short('f') | Arg::Long("foreground") => foreground = true,
            Arg::Value(value) if value == "-" => reads_input = true,
            Arg::Value(value) => {
                let text = value.to_string_lossy();
                let number = text.strip_prefix('+').and_then(|text| text.parse().ok());
                if let Some(number) = number.filter(|_| !exists(&folder.join(&value))) {
                    line = Some(number);
                    continue;
                }
                let mut target = target(&value, folder, &exists);
                if let Some(line) = line.take() {
                    target.place.get_or_insert((line, 1));
                }
                request.targets.push(target);
            }
            other => return Err(format!("{}\n\nTry openpad --help", other.unexpected())),
        }
    }
    Ok(Wanted::Open {
        request,
        foreground,
        reads_input,
    })
}

/// The files that a text from another app names, one in each line. `~` stands
/// for the home folder.
pub fn files_named_in(
    text: &str,
    home: &std::path::Path,
    exists: impl Fn(&std::path::Path) -> bool,
) -> Vec<Target> {
    let quotes = ['"', '\'', '`', '“', '”', '‘', '’', '<', '>'];
    let lines = text.lines().map(|line| line.trim().trim_matches(quotes));
    let named = lines.filter(|line| !line.is_empty()).map(|line| {
        let line = line.strip_prefix("~/").unwrap_or(line);
        target(&line.into(), home, &exists)
    });
    named.filter(|target| exists(&target.path)).collect()
}

/// Takes `file:12:8` apart, unless there is a file that is called just that.
fn target(
    value: &OsString,
    folder: &std::path::Path,
    exists: &impl Fn(&std::path::Path) -> bool,
) -> Target {
    let whole = folder.join(value);
    let plain = Target {
        path: whole.clone(),
        place: None,
    };
    let Some(text) = value.to_str().filter(|_| !exists(&whole)) else {
        return plain;
    };
    // Compilers end a place with a colon.
    let text = text.trim_end_matches(':');
    let split = |text: &str| -> Option<(String, usize)> {
        let (rest, number) = text.rsplit_once(':')?;
        let number = number.parse().ok().filter(|number| *number > 0)?;
        (!rest.is_empty()).then(|| (rest.to_owned(), number))
    };
    let Some((rest, last)) = split(text) else {
        return plain;
    };
    let (name, place) = match split(&rest) {
        Some((name, line)) => (name, (line, last)),
        None => (rest, (last, 1)),
    };
    Target {
        path: folder.join(name),
        place: Some(place),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn ask(arguments: &[&str]) -> Result<Wanted, String> {
        let known = ["/work/a.txt", "/work/odd:7", "/work/+3"];
        parse(
            arguments.iter().map(OsString::from),
            Path::new("/work"),
            |path| known.iter().any(|known| path == Path::new(known)),
        )
    }

    fn file(path: &str, place: Option<(usize, usize)>) -> Target {
        let path = path.into();
        Target { path, place }
    }

    fn targets(arguments: &[&str]) -> Vec<Target> {
        match ask(arguments).unwrap() {
            Wanted::Open { request, .. } => request.targets,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_documentation_shows_what_works() {
        let page = include_str!("../../../docs/automation.md").replace("\r\n", "\n");
        let list = page.split("## The command line\n\n```\n").nth(1).unwrap();
        let mut number = 0;
        for line in list.split("\n```").next().unwrap().lines() {
            let (_, command) = line.split_once("openpad ").unwrap();
            let (command, about) = command.split_once("  ").unwrap();
            let arguments: Vec<&str> = command.split(' ').collect();
            let wanted = ask(&arguments).unwrap();
            number += 1;
            // Each says what it is for.
            let is_right = match &wanted {
                Wanted::Help => about.contains("tells"),
                Wanted::Version => false,
                Wanted::Open { reads_input, .. } if *reads_input => about.contains("piped in"),
                Wanted::Open { request, .. } => match &request.targets[..] {
                    [] => about.contains("new note") && request.text.is_some(),
                    [target] => match target.place {
                        Some(place) => place == (120, 8) && about.contains("line 120, column 8"),
                        None => {
                            request.waits == about.contains("waits")
                                && request.new_window == about.contains("window of its own")
                        }
                    },
                    _ => false,
                },
            };
            assert!(is_right, "{line}: {wanted:?}");
            // What the help says is the same.
            for option in arguments.iter().filter(|it| it.starts_with("--")) {
                assert!(HELP.contains(option), "{option}");
            }
        }
        assert!(number > 5);
    }

    #[test]
    fn files_in_a_selection() {
        let exists = |path: &Path| path.starts_with("/home/ana");
        let found = |text: &str| files_named_in(text, Path::new("/home/ana"), exists);
        assert_eq!(
            found(" /home/ana/a b.txt\n"),
            [file("/home/ana/a b.txt", None)]
        );
        assert_eq!(
            found("“~/x.rs”\n\n/other/y\n/home/ana/z"),
            [file("/home/ana/x.rs", None), file("/home/ana/z", None)]
        );
        assert_eq!(found(""), []);
    }

    #[test]
    fn files_and_places() {
        let found = |path: &str, place| vec![file(path, place)];
        assert_eq!(targets(&["a.txt"]), found("/work/a.txt", None));
        assert_eq!(targets(&["a.txt:3"]), found("/work/a.txt", Some((3, 1))));
        assert_eq!(targets(&["a.txt:3:9"]), found("/work/a.txt", Some((3, 9))));
        assert_eq!(targets(&["a.txt:3:9:"]), found("/work/a.txt", Some((3, 9))));
        assert_eq!(
            targets(&["new.txt:4"]),
            found("/work/new.txt", Some((4, 1)))
        );
        assert_eq!(targets(&["/other/b.txt"]), found("/other/b.txt", None));
        // A file may really be called like a place.
        assert_eq!(targets(&["odd:7"]), found("/work/odd:7", None));
        assert_eq!(
            targets(&["+5", "a.txt"]),
            found("/work/a.txt", Some((5, 1)))
        );
        assert_eq!(targets(&["+3"]), found("/work/+3", None));
        assert_eq!(targets(&["a.txt:0"]), found("/work/a.txt:0", None));
    }

    #[test]
    fn options() {
        assert_eq!(ask(&["--help"]).unwrap(), Wanted::Help);
        assert_eq!(ask(&["-V"]).unwrap(), Wanted::Version);
        assert!(ask(&["--colour"]).unwrap_err().contains("--colour"));
        let Wanted::Open {
            request,
            foreground,
            reads_input,
        } = ask(&["-wn", "a.txt", "-", "--foreground"]).unwrap()
        else {
            panic!();
        };
        assert!(request.waits && request.new_window && foreground && reads_input);
        assert_eq!(request.targets.len(), 1);
    }
}
