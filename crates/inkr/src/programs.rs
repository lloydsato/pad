//! Starts the scripts that people write, and ends them with everything they
//! started.

use std::{
    io::{self, Read},
    path::Path,
    process::{Child, Command},
};

/// A process, and everything that it starts.
pub struct Process {
    pub child: Child,
    #[cfg(windows)]
    group: Option<windows::Group>,
}

impl Process {
    pub fn start(command: &mut Command) -> io::Result<Self> {
        // A group of its own, so that all of it can be ended.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(command, 0);
        let child = command.spawn()?;
        Ok(Self {
            #[cfg(windows)]
            group: windows::Group::around(&child),
            child,
        })
    }

    /// Ends all of it. Nobody has waited for it yet.
    pub fn kill(&mut self) {
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process_group};
            let group = i32::try_from(self.child.id()).ok().and_then(Pid::from_raw);
            if let Some(group) = group {
                let _ = kill_process_group(group, Signal::KILL);
            }
        }
        #[cfg(windows)]
        if let Some(group) = &self.group {
            group.end();
        }
        let _ = self.child.kill();
    }
}

const NO_PROGRAM: &str = "does not say which program it is for. Its first line can, such as \
                          “#!/usr/bin/env python3”";

/// How to start a script. If that is not possible, says what is wrong with it,
/// to go on after its name.
pub fn command_for(script: &Path) -> Result<Command, String> {
    #[cfg(not(windows))]
    return Ok(Command::new(script));
    #[cfg(windows)]
    windows::command_for(script)
}

/// Why a script could not be started, to go on after its name, if that is
/// something that its writer can change.
pub fn reason(script: &Path, error: &io::Error) -> Option<String> {
    if !cfg!(unix) {
        return None;
    }
    let start = start_of(script);
    let program = start
        .strip_prefix("#!")
        .and_then(|rest| rest.lines().next());
    /// The system does not know what to do with it.
    const NO_PROGRAM_IN_IT: i32 = 8;
    match error.kind() {
        io::ErrorKind::PermissionDenied => {
            Some("is not executable. “chmod +x” makes it so".to_owned())
        }
        io::ErrorKind::NotFound if script.exists() => Some(match program {
            // The system takes the sign at the end for a part of the name.
            Some(_) if start.lines().count() > 0 && has_windows_line(&start) => {
                "has the line endings of Windows, but needs those of macOS and Linux (LF)"
                    .to_owned()
            }
            Some(program) => missing(program.split_whitespace().next().unwrap_or_default()),
            None => NO_PROGRAM.to_owned(),
        }),
        _ if error.raw_os_error() == Some(NO_PROGRAM_IN_IT) => Some(NO_PROGRAM.to_owned()),
        _ => None,
    }
}

fn has_windows_line(start: &str) -> bool {
    start
        .split('\n')
        .next()
        .is_some_and(|line| line.ends_with('\r'))
}

fn missing(program: &str) -> String {
    format!("needs “{program}”, which is not on this computer")
}

/// As much of a script as is needed to know what it is for.
fn start_of(script: &Path) -> String {
    let mut start = Vec::new();
    if let Ok(file) = std::fs::File::open(script) {
        let _ = file.take(512).read_to_end(&mut start);
    }
    let start = String::from_utf8_lossy(&start);
    start.trim_start_matches('\u{feff}').to_owned()
}

/// How a script is started on Windows, where nothing looks into it for that.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
enum Starter<'s> {
    /// By its name, because it is a program itself.
    Itself,
    /// By the system's own command line.
    Batch,
    /// By a program, which gets a few words before the name of the script.
    Program(&'s str, Vec<&'s str>),
}

#[cfg(any(windows, test))]
impl<'s> Starter<'s> {
    fn of(name: &str, start: &'s str) -> Option<Self> {
        let ending = name.rsplit_once('.').map(|(_, ending)| ending);
        let ending = ending.unwrap_or_default().to_ascii_lowercase();
        match &*ending {
            "exe" | "com" => return Some(Self::Itself),
            "bat" | "cmd" => return Some(Self::Batch),
            _ => {}
        }
        // The path is that of another system, but the name says enough.
        let name = |path: &'s str| {
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            name.trim_end_matches(".exe")
        };
        let line = start.lines().next().unwrap_or_default();
        let line = line.strip_prefix("#!").unwrap_or_default();
        let mut words = line.split_whitespace();
        let mut program = words.next().map(name);
        if program == Some("env") {
            let is_program = |word: &&str| !word.starts_with('-') && !word.contains('=');
            program = words.find(is_program).map(name);
        }
        let by_ending = || {
            Some(match &*ending {
                "ps1" => "pwsh",
                "py" | "pyw" => "python",
                "sh" => "sh",
                "bash" => "bash",
                "js" | "mjs" | "cjs" => "node",
                "rb" => "ruby",
                "pl" => "perl",
                "lua" => "lua",
                "php" => "php",
                "r" => "Rscript",
                _ => return None,
            })
        };
        let program = program.or_else(by_ending)?;
        Some(Self::Program(program, words.collect()))
    }
}

/// What a program is called on Windows, the best one first.
#[cfg(any(windows, test))]
fn names_of(program: &str) -> Vec<&str> {
    match program {
        // The first one knows by itself which version a script is for.
        _ if program.starts_with("python") => vec!["py", "python", "python3"],
        "pwsh" => vec!["pwsh", "powershell"],
        "powershell" => vec!["powershell", "pwsh"],
        "sh" | "dash" => vec!["sh", "bash"],
        _ => vec![program],
    }
}

#[cfg(windows)]
mod windows {
    use std::{
        env,
        ffi::c_void,
        os::windows::{
            io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
            process::CommandExt,
        },
        path::{Path, PathBuf},
        process::{Child, Command},
        ptr::null,
    };

    use super::{NO_PROGRAM, Starter, missing, names_of, start_of};

    /// Programs for a terminal open one otherwise, if only for a moment.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub fn command_for(script: &Path) -> Result<Command, String> {
        let name = script.file_name().unwrap_or_default().to_string_lossy();
        let start = start_of(script);
        let starter = Starter::of(&name, &start).ok_or(NO_PROGRAM)?;
        let mut command = match starter {
            Starter::Itself => Command::new(script),
            Starter::Batch => in_utf8("\"%INKR_SCRIPT%\""),
            Starter::Program(name, before) => {
                let is_shell = matches!(name, "sh" | "dash" | "bash");
                let names = names_of(name);
                let program = names.iter().find_map(|name| find(name, is_shell));
                let program = program.ok_or_else(|| match is_shell {
                    true => format!("{}. It comes with Git for Windows", missing(name)),
                    false => missing(name),
                })?;
                if names.contains(&"powershell") {
                    let mut command = in_utf8(
                        "\"%INKR_PROGRAM%\" -NoProfile -NonInteractive -ExecutionPolicy Bypass \
                         -File \"%INKR_SCRIPT%\"",
                    );
                    command.env("INKR_PROGRAM", program);
                    command
                } else {
                    let mut command = Command::new(program);
                    command.args(before).arg(script);
                    command
                }
            }
        };
        command
            .env("INKR_SCRIPT", script)
            .env("PYTHONUTF8", "1")
            .creation_flags(CREATE_NO_WINDOW);
        Ok(command)
    }

    /// Something for the command line of the system, where text is UTF-8 both
    /// ways. Names are in variables, so no sign in them means anything.
    fn in_utf8(line: &str) -> Command {
        let mut command = Command::new("cmd.exe");
        command.raw_arg(format!("/d /s /c \"chcp 65001 >nul & {line}\""));
        command
    }

    fn find(name: &str, is_shell: bool) -> Option<PathBuf> {
        let folder = |variable: &str| env::var_os(variable).map(PathBuf::from);
        let mut folders = Vec::new();
        if is_shell {
            // Git brings it along, but tells nobody.
            let places = [
                ("ProgramFiles", "Git\\bin"),
                ("ProgramW6432", "Git\\bin"),
                ("LOCALAPPDATA", "Programs\\Git\\bin"),
            ];
            let places = places.iter();
            folders.extend(places.filter_map(|(start, rest)| Some(folder(start)?.join(rest))));
        }
        let path = env::var_os("PATH").unwrap_or_default();
        folders.extend(env::split_paths(&path).filter(|folder| {
            // What is called bash there is Linux, with other names for all files.
            let name = folder.file_name().unwrap_or_default().to_ascii_lowercase();
            let is_systems = name == "system32" || name == "windowsapps";
            folder.is_absolute() && !(is_shell && is_systems)
        }));
        let files = folders.iter().flat_map(|folder| {
            ["exe", "cmd", "bat"].map(|ending| folder.join(format!("{name}.{ending}")))
        });
        let is_file = |path: &PathBuf| path.symlink_metadata().is_ok_and(|it| !it.is_dir());
        files.into_iter().find(is_file)
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> RawHandle;
        fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
        fn TerminateJobObject(job: RawHandle, code: u32) -> i32;
    }

    /// Processes that can be ended together.
    pub struct Group(OwnedHandle);

    impl Group {
        /// A process, and everything that it starts from now on.
        pub fn around(child: &Child) -> Option<Self> {
            // SAFETY: Both things may be left out.
            let job = unsafe { CreateJobObjectW(null(), null()) };
            if job.is_null() {
                return None;
            }
            // SAFETY: It is open, and nobody else has it.
            let group = Self(unsafe { OwnedHandle::from_raw_handle(job) });
            // SAFETY: Both are open.
            let is_in =
                unsafe { AssignProcessToJobObject(group.0.as_raw_handle(), child.as_raw_handle()) };
            (is_in != 0).then_some(group)
        }

        pub fn end(&self) {
            // SAFETY: It is open.
            unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_say_what_they_are_for() {
        let program = |name: &str, start: &str| match Starter::of(name, start) {
            Some(Starter::Program(program, before)) => format!("{program} {}", before.join(" ")),
            other => format!("{other:?}"),
        };
        for (name, start, expected) in [
            // By the first line, whatever they are called.
            ("a", "#!/bin/sh\necho", "sh "),
            ("a.txt", "#! /bin/bash -e\r\necho", "bash -e"),
            ("a.py", "#!/usr/bin/env python3\n", "python3 "),
            (
                "a",
                "#!/usr/bin/env -S node --no-warnings\n",
                "node --no-warnings",
            ),
            ("a", "#!/usr/bin/env LANG=C perl -w\n", "perl -w"),
            ("a", "#!C:\\Python\\python.exe -u\n", "python -u"),
            ("a.ps1", "#!/usr/bin/env powershell\n", "powershell "),
            // By the end of their name.
            ("a.ps1", "# Sorts it\n", "pwsh "),
            ("A.PY", "import sys\n", "python "),
            ("a.b.js", "", "node "),
            ("a.cmd", "@echo off\r\n", "Some(Batch)"),
            ("a.bat", "#!/bin/sh\n", "Some(Batch)"),
            ("a.EXE", "MZ\0", "Some(Itself)"),
            // Not at all.
            ("a", "echo\n", "None"),
            ("a.txt", "", "None"),
            ("a", "#!\n", "None"),
            ("a", "#!/usr/bin/env\n", "None"),
        ] {
            assert_eq!(program(name, start), expected, "{name}: {start}");
        }
        assert_eq!(names_of("python3.11")[0], "py");
        assert_eq!(names_of("node"), ["node"]);
    }
}
