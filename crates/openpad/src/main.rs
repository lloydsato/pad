//! OpenPad++: a fast, friendly, native text editor.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod assets;
mod buffer;
mod cli;
mod commands;
mod compare;
mod editor;
mod frame;
mod instance;
mod macros;
mod menu;
mod metrics;
mod own;
mod palette;
mod paths;
mod picker;
mod preferences;
mod problems;
mod programs;
mod question;
mod scripts;
mod scroll;
mod skin;
mod state;
mod system;
mod ui;
mod workspace;

use std::{
    io::{self, IsTerminal, Read},
    path::{Path, PathBuf},
    process::ExitCode,
    rc::Rc,
    time::Duration,
};

use futures::{StreamExt, channel::mpsc};
use gpui::App;
use openpad_core::storage;

use crate::{
    cli::{Request, Wanted},
    commands::{AppCommand, Do},
    instance::{Claim, Done, Incoming},
    state::State,
    system::Asked,
    workspace::{GoTo, Wish},
};

const WEBSITE: &str = "https://github.com/lloydsato/pad";
/// The name that systems know the app by.
const APP_ID: &str = "io.github.lloydsato.openpad";

/// Set by the command for the terminals of Windows.
const IN_TERMINAL: &str = "OPENPAD_IN_TERMINAL";

fn main() -> ExitCode {
    if std::env::var_os(IN_TERMINAL).is_some() {
        system::join_terminal();
    }
    let here = std::env::current_dir().unwrap_or_default();
    let arguments = std::env::args_os().skip(1);
    // Some versions of macOS add a number of their own.
    let arguments = arguments.filter(|argument| !argument.to_string_lossy().starts_with("-psn_"));
    let (mut request, foreground, reads_input) =
        match cli::parse(arguments, &here, |path| path.exists()) {
            Ok(Wanted::Open {
                request,
                foreground,
                reads_input,
            }) => (request, foreground, reads_input),
            Ok(Wanted::Help) => {
                print!("{}", cli::HELP);
                return ExitCode::SUCCESS;
            }
            Ok(Wanted::Version) => {
                println!("OpenPad++ {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Err(message) => {
                eprintln!("{message}");
                return ExitCode::from(2);
            }
        };
    if reads_input {
        let mut bytes = Vec::new();
        if let Err(error) = io::stdin().read_to_end(&mut bytes) {
            eprintln!("Nothing could be read from the standard input: {error}");
            return ExitCode::FAILURE;
        }
        request.text = Some(openpad_core::Encoding::detect(&bytes).text);
    }

    let folder = folder();
    let result = match instance::claim(&folder) {
        Some(claim) if foreground || !(request.waits || is_in_terminal()) => {
            run(folder, claim, request);
            return ExitCode::SUCCESS;
        }
        // The terminal is free again while the app runs on its own.
        Some(claim) => {
            drop(claim);
            instance::launch()
                .and_then(|()| instance::hand_over_soon(&folder, &request, Duration::from_secs(20)))
        }
        None => instance::hand_over_soon(&folder, &request, Duration::from_secs(8)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("OpenPad++ could not be reached: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Where settings, notes and everything else that OpenPad++ keeps are.
fn folder() -> PathBuf {
    if let Some(folder) = std::env::var_os("OPENPAD_HOME") {
        return folder.into();
    }
    let name = if cfg!(any(windows, target_os = "macos")) {
        "OpenPad"
    } else {
        "openpad"
    };
    dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(name)
}

/// The licenses of everything that OpenPad++ is built with. They come with the app,
/// but are not there when it is run from where it was built.
fn licenses() -> Option<PathBuf> {
    let program = storage::real_path(&std::env::current_exe().ok()?).ok()?;
    let folder = program.parent()?;
    let places = [
        folder.join("../Resources/Licenses.txt"),
        folder.join("../share/doc/openpad/Licenses.txt"),
        folder.join("Licenses.txt"),
    ];
    places.iter().find_map(|file| storage::real_path(file).ok())
}

/// Whether a file came with OpenPad++ and is there to be read only. On a Mac, every
/// change would break the signature of the app.
fn came_with_openpad(path: &Path) -> bool {
    licenses().is_some_and(|file| file == path)
}

fn is_in_terminal() -> bool {
    std::env::var_os(IN_TERMINAL).is_some()
        || io::stdin().is_terminal()
        || io::stdout().is_terminal()
        || io::stderr().is_terminal()
}

fn run(folder: PathBuf, claim: Claim, request: Request) {
    let incoming = instance::listen(&folder, &claim);
    let application = gpui_platform::application().with_assets(assets::Assets);
    let (sender, asked) = mpsc::unbounded();
    system::leave_menus_alone();
    // Files that the system hands over, at the start or at any time later.
    let (opener, opened) = mpsc::unbounded();
    application.on_open_urls(move |urls| {
        let _ = opener.unbounded_send(urls);
    });
    application.on_reopen(|cx| {
        if workspace::open_windows(cx).is_empty() {
            workspace::restore(Vec::new(), cx);
        }
    });
    application.run(move |cx| {
        // So that all windows are one app in the taskbar of Windows, and the same
        // one as its shortcut.
        cx.set_app_identity(APP_ID, "OpenPad++");
        start(folder, cx);
        match incoming {
            Ok(incoming) => answer(incoming, cx),
            Err(error) => eprintln!("Other programs cannot hand over files: {error}"),
        }
        open_what_the_system_sends(opened, cx);
        answer_other_apps(asked, cx);
        system::listen(sender);
        system::tell_where_the_keyboard_is();
        workspace::restore(wishes(&request, None), cx);
        if let Some(text) = request.text {
            workspace::open_text(text, None, cx);
        }
        cx.activate(true);
    });
    drop(claim);
}

fn start(folder: PathBuf, cx: &mut App) {
    if let Err(error) = assets::load_fonts(cx) {
        eprintln!("The fonts that come with OpenPad++ could not be loaded: {error}");
    }
    frame::init(cx);
    cx.set_global(State::new(folder));
    state::apply_theme(cx.window_appearance(), cx);
    state::bind_keys(cx);
    question::prepare(cx);
    cx.on_action(act);
    cx.on_app_quit(|cx| {
        workspace::prepare_to_quit(cx);
        async {}
    })
    .detach();
    own::watch(cx);
    // Which key a shortcut is on depends on the keyboard.
    cx.on_keyboard_layout_change(state::bind_keys).detach();
    cx.on_text_scale_factor_change(App::refresh_windows)
        .detach();
}

/// What is to be opened, as the window wants it.
fn wishes(request: &Request, waiting: Option<&Rc<Done>>) -> Vec<Wish> {
    let wish = |target: &cli::Target| Wish {
        path: target.path.clone(),
        then: target.place.map(|(line, column)| GoTo::Line(line, column)),
        waiting: waiting.cloned(),
    };
    request.targets.iter().map(wish).collect()
}

/// Does what other processes ask for.
fn answer(mut incoming: mpsc::UnboundedReceiver<Incoming>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Some(Incoming { request, done }) = incoming.next().await {
            cx.update(|cx| {
                // Lets go of the other process at once, unless it waits.
                let waiting = request.waits.then(|| Rc::new(done));
                let wishes = wishes(&request, waiting.as_ref());
                if request.new_window {
                    workspace::open_new_window(wishes, cx);
                } else {
                    workspace::open_from_outside(wishes, cx);
                }
                if let Some(text) = request.text {
                    workspace::open_text(text, waiting, cx);
                }
                cx.activate(true);
            });
        }
    })
    .detach();
}

fn open_what_the_system_sends(mut opened: mpsc::UnboundedReceiver<Vec<String>>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Some(urls) = opened.next().await {
            let files = urls.iter().filter_map(|url| path_of(url));
            let wishes: Vec<Wish> = files.map(Wish::from).collect();
            if !wishes.is_empty() {
                cx.update(|cx| workspace::open_from_outside(wishes, cx));
            }
        }
    })
    .detach();
}

/// Does what is asked for while another app is in front.
fn answer_other_apps(mut asked: mpsc::UnboundedReceiver<Asked>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Some(asked) = asked.next().await {
            cx.update(|cx| {
                match asked {
                    Asked::Note(text) => workspace::open_text(text, None, cx),
                    Asked::Open(text) => {
                        let home = dirs::home_dir().unwrap_or_default();
                        let targets = cli::files_named_in(&text, &home, |path| path.exists());
                        if targets.is_empty() {
                            workspace::open_text(text, None, cx);
                        } else {
                            let request = Request {
                                targets,
                                ..Request::default()
                            };
                            workspace::open_from_outside(wishes(&request, None), cx);
                        }
                    }
                }
                cx.activate(true);
            });
        }
    })
    .detach();
}

/// The path in a `file:` address.
fn path_of(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    // What comes before the first slash is the name of a computer.
    let rest = &rest[rest.find('/')?..];
    let mut bytes = Vec::with_capacity(rest.len());
    let mut left = rest.as_bytes();
    while let [first, tail @ ..] = left {
        let escaped = tail
            .get(..2)
            .filter(|_| *first == b'%')
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        bytes.push(escaped.unwrap_or(*first));
        left = if escaped.is_some() { &tail[2..] } else { tail };
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(std::ffi::OsString::from_vec(bytes).into())
    }
    #[cfg(not(unix))]
    {
        let path = String::from_utf8(bytes).ok()?;
        Some(path.trim_start_matches('/').into())
    }
}

/// Commands that no window takes care of.
fn act(Do(command): &Do, cx: &mut App) {
    use AppCommand as A;
    match command {
        A::Quit => cx.quit(),
        A::NewWindow => workspace::open_new_window(Vec::new(), cx),
        A::Settings => preferences::open(preferences::Section::General, cx),
        A::Shortcuts => preferences::open(preferences::Section::Shortcuts, cx),
        A::About => preferences::open(preferences::Section::About, cx),
        A::Website => cx.open_url(WEBSITE),
        A::Hide => cx.hide(),
        A::HideOthers => cx.hide_other_apps(),
        A::ShowAll => cx.unhide_other_apps(),
        A::OpenScripts => {
            if let Ok(folder) = scripts::prepare_folder(cx) {
                cx.open_with_system(&folder);
            }
        }
        // Another window of the app is in front, or there is none.
        _ => workspace::act_in_front(command.clone(), cx),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_files() {
        let path = |url| path_of(url).map(|path| path.display().to_string());
        if cfg!(unix) {
            assert_eq!(
                path("file:///Users/ana/My%20notes/%C3%A4.txt").as_deref(),
                Some("/Users/ana/My notes/ä.txt")
            );
            assert_eq!(path("file://localhost/a%2").as_deref(), Some("/a%2"));
            assert_eq!(path("file:///100%25").as_deref(), Some("/100%"));
        }
        assert_eq!(path("https://example.org/a"), None);
        assert_eq!(path("file://"), None);
    }
}
