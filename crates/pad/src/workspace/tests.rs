//! The whole app, used the way a person would, but without a screen. What runs
//! in the background is put in another order each time, which is how races show.

use std::{fs, time::Duration};

use gpui::{Action, Modifiers, MouseButton, TestAppContext, WindowHandle, point, px, size};
use pad_core::command::Motion;
use tempfile::TempDir;

use super::{AppCommand as A, *};
use crate::commands;

const CODE: &str = "use std::io;\n\n/// Says hello.\nfn main() {\n\tlet name = \"Zoë 👋🏽\";\n\tif name.is_empty() {\n\t\treturn;\n\t}\n\tprintln!(\"{name} {}\", 1 + 2);\n}\n\nstruct Note {\n    title: String,\n}\n";
const TABLE: &str = "name,count,price\r\napples,3,1.50\r\n\"pears, ripe\",12,0.75\r\n";
const DATA: &str = "{\"notes\": [{\"title\": \"One\", \"done\": false}, {\"title\": \"Two\"}]}";
const PROSE: &str = "# A list\n\n- one\n- two\n  - three\n\n1. first\n2. second\n\nSome *words*, and   more words.\nشكرا and 漢字 and e\u{301}.\n";

/// The app with one window, on folders of its own.
struct Bench {
    cx: TestAppContext,
    window: WindowHandle<Workspace>,
    files: Rc<TempDir>,
    home: Rc<TempDir>,
}

impl Bench {
    fn new(cx: &mut TestAppContext) -> Self {
        let home = Rc::new(tempfile::tempdir().unwrap());
        let files = Rc::new(tempfile::tempdir().unwrap());
        for (name, text) in [
            ("main.rs", CODE),
            ("table.csv", TABLE),
            ("data.json", DATA),
            ("prose.md", PROSE),
            ("empty.txt", ""),
        ] {
            fs::write(files.path().join(name), text).unwrap();
        }
        Self::start(cx, home, files)
    }

    fn start(cx: &mut TestAppContext, home: Rc<TempDir>, files: Rc<TempDir>) -> Self {
        let folder = home.path().to_owned();
        cx.update(|cx| {
            crate::start(folder, cx);
            restore(Vec::new(), cx);
        });
        cx.run_until_parked();
        let window = cx.update(|cx| open_windows(cx)[0]);
        Self {
            cx: cx.clone(),
            window,
            files,
            home,
        }
    }

    /// Ends the app and starts it again.
    fn restart(self) -> Self {
        let mut cx = self.cx.new_app();
        self.cx.quit();
        Self::start(&mut cx, self.home, self.files)
    }

    fn settle(&self) {
        self.cx.run_until_parked();
    }

    fn wait(&self, milliseconds: u64) {
        for _ in 0..milliseconds.div_ceil(100) {
            self.cx.executor().advance_clock(Duration::from_millis(100));
            self.settle();
        }
    }

    fn act(&mut self, action: Box<dyn Action>) {
        self.window
            .update(&mut self.cx, |_, window, cx| {
                window.dispatch_action(action, cx);
            })
            .unwrap();
        self.settle();
    }

    fn run(&mut self, command: A) {
        self.act(Box::new(Do(command)));
    }

    fn click(&mut self, position: Point<Pixels>, button: MouseButton, count: usize) {
        let window = self.window.into();
        let modifiers = Modifiers::none();
        for click_count in 1..=count {
            let press = gpui::MouseDownEvent {
                button,
                position,
                modifiers,
                click_count,
                first_mouse: false,
            };
            let release = gpui::MouseUpEvent {
                button,
                position,
                modifiers,
                click_count,
            };
            let mut cx = gpui::VisualTestContext::from_window(window, &self.cx);
            cx.simulate_mouse_move(position, None, modifiers);
            cx.simulate_event(press);
            // It may have closed the window.
            if self.cx.windows().contains(&window) {
                cx.simulate_event(release);
            }
        }
    }

    fn edit(&mut self, command: Command) {
        self.act(Box::new(Run(command)));
    }

    fn open(&mut self, name: &str) {
        let path = self.files.path().join(name);
        self.run(A::OpenPath(path));
    }

    fn select(&mut self, ranges: &[Range<usize>]) {
        let list = ranges
            .iter()
            .map(|range| Selection::new(range.start, range.end));
        let selections = Selections::new(list, 0);
        self.with_view(|view, window, cx| view.select(selections, window, cx));
        self.settle();
    }

    fn with_view<R>(
        &mut self,
        act: impl FnOnce(&mut EditorView, &mut Window, &mut Context<EditorView>) -> R,
    ) -> R {
        self.window
            .update(&mut self.cx, |workspace, window, cx| {
                let view = workspace.active_view(cx).expect("no text is open");
                view.update(cx, |view, cx| act(view, window, cx))
            })
            .unwrap()
    }

    fn text(&mut self) -> String {
        self.with_view(|view, _, cx| view.text(cx).to_string())
    }

    fn names(&mut self) -> Vec<String> {
        self.window
            .update(&mut self.cx, |workspace, _, cx| {
                let names = workspace.tabs.iter().map(|tab| tab.name(cx).to_string());
                names.collect()
            })
            .unwrap()
    }

    /// Some commands close the window. Goes on in another one then.
    fn find_window(&mut self) {
        let open = |cx: &mut App| open_windows(cx).first().copied();
        if !self.cx.windows().contains(&self.window.into()) {
            if self.cx.update(open).is_none() {
                self.cx.update(|cx| restore(Vec::new(), cx));
                self.settle();
            }
            self.window = self.cx.update(open).expect("no window opens");
        }
    }

    /// Answers every question with a no.
    fn decline(&mut self) {
        self.answer(&|_| 0);
    }

    /// Answers every question that comes up. Nought is the careful answer.
    fn answer(&mut self, pick: &dyn Fn(usize) -> usize) {
        let files = self.files.path().to_owned();
        let some = |names: &[&str]| files.join(names[pick(names.len())]);
        for _ in 0..40 {
            if self.cx.did_prompt_for_paths() {
                let path = some(&["prose.md", "main.rs", "data.json"]);
                let paths = (pick(3) > 0).then(|| vec![path]);
                self.cx.simulate_path_prompt_response(|_| paths);
            } else if self.cx.did_prompt_for_new_path() {
                let path = some(&["new.txt", "empty.txt", "other.rs", "main.rs"]);
                let path = (pick(3) > 0).then_some(path);
                self.cx.simulate_new_path_selection(|_| path);
            } else if let Some((message, _)) = self.cx.pending_prompt() {
                let answers = answers_to(&message);
                let answer = answers[answers.len() - 1 - pick(answers.len())];
                println!("  {message} {answer}");
                self.cx.simulate_prompt_answer(answer);
            } else {
                return;
            }
            self.settle();
        }
        panic!("There is no end to the questions");
    }

    /// What has to be true at any time.
    fn check(&mut self) {
        let check = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
            let ids: Vec<usize> = workspace.tabs.iter().map(|tab| tab.id).collect();
            let pinned = workspace.tabs.iter().filter(|tab| tab.is_pinned).count();
            assert!(workspace.tabs[..pinned].iter().all(|tab| tab.is_pinned));
            assert!(workspace.tabs.iter().filter(|tab| tab.is_preview).count() <= 1);
            assert!((1..=2).contains(&workspace.panes.len()));
            assert!(workspace.active_pane < workspace.panes.len());
            for pane in &workspace.panes {
                assert_eq!(pane.tab.is_none(), ids.is_empty(), "an empty side");
                assert!(pane.tab.is_none_or(|tab| ids.contains(&tab)));
                for (tab, view, _) in &pane.views {
                    assert!(ids.contains(tab), "a view of a closed tab");
                    let view = view.read(cx);
                    let text = view.text(cx);
                    for selection in view.selections().iter() {
                        for offset in [selection.anchor, selection.head] {
                            assert!(offset <= text.len() && text.is_char_boundary(offset));
                        }
                    }
                }
            }
        };
        self.window.update(&mut self.cx, check).unwrap();
    }

    /// As it was at the start, with nothing open.
    fn clear(&mut self) {
        let clear =
            |workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
                workspace.palette = None;
                workspace.menu = None;
                workspace.find_open = false;
                workspace.results_open = false;
                workspace.sidebar_open = true;
                while let Some(tab) = workspace.tabs.last() {
                    workspace.forget_tab(tab.id, window, cx);
                }
                workspace.closed.clear();
                workspace.focus_text(window, cx);
            };
        self.window.update(&mut self.cx, clear).unwrap();
        self.cx.update(|cx| {
            update_settings(cx, |settings| *settings = Default::default());
        });
        self.settle();
    }
}

/// The buttons under a question, the careful one last.
fn answers_to(question: &str) -> &'static [&'static str] {
    let all: [(&str, &[&str]); 8] = [
        ("save the note", &["Save…", "Delete Note", "Cancel"]),
        ("save the changes", &["Save", "Don’t Save", "Cancel"]),
        ("unsaved changes.", &["Save All", "Don’t Save", "Cancel"]),
        ("could not be saved", &["Save Somewhere Else", "OK"]),
        ("Use ", &["Read Again", "Convert", "Cancel"]),
        (
            "cannot be saved as",
            &["Save as UTF-8", "Show Them", "Cancel"],
        ),
        ("Replace ", &["Replace All", "Cancel"]),
        ("Delete ", &["Delete", "Cancel"]),
    ];
    let known = all.iter().find(|(words, _)| question.contains(words));
    known.unwrap_or_else(|| panic!("“{question}” is new")).1
}

/// Without what the test platform cannot do, and what leaves the app.
fn commands() -> impl Iterator<Item = &'static commands::Entry> {
    let leaves = [
        A::Hide,
        A::HideOthers,
        A::ShowAll,
        A::Reveal,
        A::Minimize,
        A::Quit,
        A::CloseWindow,
    ];
    commands::catalog().iter().filter(move |entry| {
        !leaves
            .iter()
            .any(|command| entry.what == What::App(command.clone()))
    })
}

/// Runs every command there is, each time after the same preparation.
fn try_everything(cx: &mut TestAppContext, prepare: impl Fn(&mut Bench)) {
    let mut bench = Bench::new(cx);
    for entry in commands() {
        // Only seen if it fails, which makes it the last one.
        println!("{}", entry.id);
        bench.clear();
        prepare(&mut bench);
        bench.act(entry.what.action());
        bench.decline();
        bench.find_window();
        bench.check();
    }
}

#[gpui::test]
fn every_command_with_nothing_open(cx: &mut TestAppContext) {
    try_everything(cx, |_| {});
}

#[gpui::test]
fn every_command_in_an_empty_note(cx: &mut TestAppContext) {
    try_everything(cx, |bench| bench.run(A::NewNote));
}

#[gpui::test]
fn every_command_at_a_caret(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("main.rs");
        bench.select(&[46..46]);
    });
}

#[gpui::test]
fn every_command_at_the_end(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("prose.md");
        bench.select(&[PROSE.len()..PROSE.len()]);
    });
}

#[gpui::test]
fn every_command_with_a_word_selected(cx: &mut TestAppContext) {
    let at = CODE.find("name").unwrap();
    try_everything(cx, |bench| {
        bench.open("main.rs");
        bench.select(&[at..at + 4]);
    });
}

#[gpui::test]
fn every_command_with_everything_selected(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("prose.md");
        bench.edit(Command::SelectAll);
    });
}

#[gpui::test]
fn every_command_at_several_carets(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("table.csv");
        bench.select(&[0..4, 18..18, 24..30, 34..40]);
    });
}

#[gpui::test]
fn every_command_in_a_document_that_is_locked(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("data.json");
        bench.run(A::ToggleReadOnly);
    });
}

#[gpui::test]
fn every_command_beside_another_document(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("main.rs");
        bench.run(A::SplitRight);
        bench.open("data.json");
    });
}

#[gpui::test]
fn every_command_in_a_comparison(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("main.rs");
        bench.edit(Command::Insert("// new\n".into()));
        bench.run(A::CompareWithSaved);
    });
}

#[gpui::test]
fn every_command_while_searching(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("main.rs");
        bench.run(A::Replace);
        bench.cx.simulate_input(bench.window.into(), "na");
        bench.wait(300);
    });
}

#[gpui::test]
fn every_command_while_lines_are_hidden(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("main.rs");
        bench.run(A::FilterLines);
        bench.cx.simulate_input(bench.window.into(), "name");
        bench.wait(300);
    });
}

#[gpui::test]
fn every_command_while_the_palette_is_open(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("main.rs");
        bench.run(A::Palette);
        bench.cx.simulate_input(bench.window.into(), "li");
    });
}

#[gpui::test]
fn every_command_in_wrapped_and_folded_text(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("main.rs");
        bench.run(A::ToggleWrap);
        bench.edit(Command::FoldAll);
        bench.edit(Command::Move(Motion::DocumentEnd));
    });
}

#[gpui::test]
fn every_command_after_changes(cx: &mut TestAppContext) {
    try_everything(cx, |bench| {
        bench.open("main.rs");
        bench.open("prose.md");
        bench.edit(Command::Insert("More\n".into()));
        bench.edit(Command::Delete(Motion::WordLeft));
        bench.edit(Command::Undo);
    });
}

#[gpui::test]
fn closing_tabs_one_by_one(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    for name in ["main.rs", "data.json", "prose.md"] {
        bench.open(name);
    }
    assert_eq!(bench.names(), ["main.rs", "data.json", "prose.md"]);
    bench.run(A::PreviousTab);
    bench.run(A::CloseTab);
    assert_eq!(bench.names(), ["main.rs", "prose.md"]);
    bench.run(A::CloseTab);
    bench.run(A::CloseTab);
    bench.check();
    bench.run(A::ReopenClosed);
    bench.run(A::ReopenClosed);
    assert_eq!(bench.names().len(), 2);
    bench.check();
}

#[gpui::test]
fn a_document_in_two_windows(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    bench.edit(Command::Insert("// changed\n".into()));
    bench.run(A::NewWindow);
    let windows = bench.cx.update(|cx| open_windows(cx));
    assert_eq!(windows.len(), 2);
    let first = bench.window;
    bench.window = windows.into_iter().find(|other| *other != first).unwrap();
    bench.open("main.rs");
    // The same document, with the changes that are in no file yet.
    assert!(bench.text().starts_with("// changed\n"));
    // Nothing is lost by closing one of the two, so nobody is asked.
    bench.run(A::CloseTab);
    assert!(!bench.cx.has_pending_prompt());
    bench.window = first;
    assert!(bench.text().starts_with("// changed\n"));
    // The other one is the last, though.
    bench.run(A::CloseTab);
    assert!(bench.cx.has_pending_prompt());
    bench.decline();
    assert!(bench.text().starts_with("// changed\n"));
}

#[gpui::test]
fn a_comparison_goes_with_its_document(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    bench.edit(Command::Insert("// changed\n".into()));
    bench.run(A::CompareWithSaved);
    assert_eq!(bench.names(), ["main.rs", "Saved file ↔ main.rs"]);
    // Its left side is no note that anyone wants back.
    let bench = &mut bench.restart();
    bench.wait(500);
    assert_eq!(bench.names(), ["main.rs"]);
    bench.run(A::CompareWithSaved);
    bench.run(A::PreviousTab);
    bench.run(A::CloseTab);
    bench.cx.simulate_prompt_answer("Don’t Save");
    bench.settle();
    assert!(!bench.names().iter().any(|name| name.contains("main.rs")));
    // What was not wanted is not there when the file is opened again.
    bench.open("main.rs");
    assert_eq!(bench.text(), CODE);
}

/// What is open, by window: names and texts.
fn everything_open(cx: &TestAppContext) -> Vec<Vec<(String, String)>> {
    cx.update(|cx| {
        let mut all: Vec<Vec<(String, String)>> = open_windows(cx)
            .into_iter()
            .map(|window| {
                let list =
                    |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
                        let pages = workspace.tabs.iter().filter_map(|tab| {
                            let text = tab.buffer()?.read(cx).document.text().to_string();
                            Some((tab.name(cx).to_string(), text))
                        });
                        pages.collect()
                    };
                window.update(cx, list).unwrap()
            })
            .collect();
        all.sort();
        all
    })
}

#[gpui::test]
fn everything_is_back_after_quitting(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    bench.edit(Command::Insert("// not saved\n".into()));
    bench.run(A::NewNote);
    bench.edit(Command::Insert("A note".into()));
    bench.run(A::NewWindow);
    let windows = bench.cx.update(|cx| open_windows(cx));
    let first = bench.window;
    bench.window = windows.into_iter().find(|other| *other != first).unwrap();
    bench.edit(Command::Insert("Another note".into()));
    let before = everything_open(&bench.cx);
    // With a shortcut, so while the window is busy, and with no time to write
    // anything down before.
    bench.run(A::Quit);
    let bench = bench.restart();
    bench.wait(500);
    assert_eq!(everything_open(&bench.cx), before);
}

#[gpui::test]
fn the_settings_window_shows_everything(cx: &mut TestAppContext) {
    use crate::preferences::{Preferences, Section, open};
    let bench = Bench::new(cx);
    for section in Section::ALL {
        bench.cx.update(|cx| open(section, cx));
        bench.settle();
    }
    let settings = bench
        .cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<Preferences>())
        .expect("no settings window");
    let mut cx = bench.cx.clone();
    for text in ["tab", "line end", "nothing like this", ""] {
        cx.simulate_keystrokes(settings.into(), "ctrl-a cmd-a backspace");
        cx.simulate_input(settings.into(), text);
    }
    for _ in 0..40 {
        cx.simulate_keystrokes(settings.into(), "tab space escape");
    }
}

/// What Pad calls saved has to be in the file.
fn check_files(bench: &mut Bench) {
    let check = |cx: &mut App| {
        for buffer in cx.state().buffers.clone() {
            let Some(buffer) = buffer.upgrade() else {
                continue;
            };
            let buffer = buffer.read(cx);
            let Some(path) = buffer.path.as_ref().filter(|_| !buffer.is_closed()) else {
                continue;
            };
            if buffer.needs_saving() {
                continue;
            }
            let encoding = buffer.document.encoding();
            let file = pad_core::storage::load(path, Some(encoding)).unwrap();
            let text = buffer.document.text();
            assert_eq!(file.text.to_string(), text.to_string(), "{path:?}");
        }
    };
    bench.cx.update(check);
}

/// Someone who does not know what they are doing.
fn wander(cx: &mut TestAppContext, steps: usize, pick: &dyn Fn(usize) -> usize) {
    const KEYS: &str = "escape enter tab shift-tab up down left right backspace delete home end \
        pageup pagedown shift-down shift-right shift-end alt-up alt-down space f3 \
        ctrl-d ctrl-z ctrl-a ctrl-x ctrl-v ctrl-s ctrl-f ctrl-p \
        cmd-d cmd-z cmd-a cmd-x cmd-v cmd-s cmd-f cmd-p";
    const TYPED: [&str; 10] = ["a", "fn ", "{", "}", "\"", "1,2", "é", " ", "- ", "na"];
    let keys: Vec<&str> = KEYS.split_whitespace().collect();
    let names = ["main.rs", "table.csv", "data.json", "prose.md", "empty.txt"];
    let all: Vec<_> = commands().collect();
    let mut bench = Bench::new(cx);
    for _ in 0..steps {
        let window = bench.window.into();
        // Not on the title bar: the test platform cannot move windows.
        let somewhere = || point(px(pick(1200) as f32), px(45.0 + pick(750) as f32));
        match pick(22) {
            0..=8 => {
                let entry = all[pick(all.len())];
                println!("command {}", entry.id);
                bench.act(entry.what.action());
            }
            9 | 10 => {
                let key = keys[pick(keys.len())];
                println!("key {key}");
                bench.cx.simulate_keystrokes(window, key);
            }
            11 | 12 => {
                let text = TYPED[pick(TYPED.len())];
                println!("type {text:?}");
                bench.cx.simulate_input(window, text);
            }
            13 | 14 => {
                let name = names[pick(names.len())];
                println!("open {name}");
                bench.open(name);
            }
            15 => {
                let place = somewhere();
                let button = [MouseButton::Left, MouseButton::Right][pick(2)];
                println!("click {place:?} {button:?}");
                bench.click(place, button, 1 + pick(3));
            }
            16 => {
                let find =
                    |workspace: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {
                        let strip = &workspace.tab_scroll;
                        let count = workspace.tabs.len();
                        let tab = (count > 0).then(|| strip.bounds_for_item(pick(count)))??;
                        // In the middle, or on the button that closes it.
                        let button = tab.right_center() - point(px(20.0), px(0.0));
                        let place = [tab.center(), button][pick(2)] + strip.offset();
                        strip.bounds().contains(&place).then_some(place)
                    };
                if let Some(place) = bench.window.update(&mut bench.cx, find).unwrap() {
                    let buttons = [MouseButton::Left, MouseButton::Right, MouseButton::Middle];
                    let button = buttons[pick(3)];
                    println!("click tab {place:?} {button:?}");
                    bench.click(place, button, 1);
                }
            }
            17 => {
                let name = names[pick(names.len())];
                println!("another program changes {name}");
                let path = bench.files.path().join(name);
                match pick(6) {
                    0 => drop(fs::remove_file(path)),
                    _ => fs::write(path, format!("{}\n{CODE}", pick(1000))).unwrap(),
                }
            }
            18 => {
                let (width, height) = (400 + pick(1000), 300 + pick(700));
                println!("resize to {width} x {height}");
                let size = size(px(width as f32), px(height as f32));
                bench.cx.simulate_window_resize(window, size);
            }
            19 => {
                let (from, to) = (somewhere(), somewhere());
                println!("drag from {from:?} to {to:?}");
                let (left, none) = (MouseButton::Left, Modifiers::none());
                let mut cx = gpui::VisualTestContext::from_window(window, &bench.cx);
                cx.simulate_mouse_move(from, None, none);
                cx.simulate_mouse_down(from, left, none);
                cx.simulate_mouse_move(from + (to - from) * 0.5, left, none);
                cx.simulate_mouse_move(to, left, none);
                bench.wait(100);
                cx.simulate_mouse_up(to, left, none);
            }
            20 => {
                let place = somewhere();
                let delta = point(px(pick(200) as f32 - 100.0), px(pick(900) as f32 - 450.0));
                println!("scroll {place:?} by {delta:?}");
                let mut cx = gpui::VisualTestContext::from_window(window, &bench.cx);
                cx.simulate_event(gpui::ScrollEvent {
                    position: place,
                    delta: gpui::ScrollDelta::Pixels(delta),
                    ..Default::default()
                });
            }
            _ => {
                println!("wait");
                bench.wait(100 + 100 * pick(20) as u64);
                let windows = bench.cx.update(|cx| open_windows(cx));
                if !windows.is_empty() {
                    bench.window = windows[pick(windows.len())];
                }
            }
        }
        bench.answer(pick);
        bench.find_window();
        bench.check();
    }
    // What others have changed has to be noticed first.
    bench.wait(5000);
    bench.decline();
    check_files(&mut bench);
    // Whatever it has come to, all of it is there again next time.
    let mut lost: Vec<_> = everything_open(&bench.cx).into_iter().flatten().collect();
    println!("restart");
    let mut bench = bench.restart();
    bench.wait(500);
    let mut gained: Vec<_> = everything_open(&bench.cx).into_iter().flatten().collect();
    lost.retain(|page| {
        let same = gained.iter().position(|other| other == page);
        same.map(|index| gained.remove(index)).is_none()
    });
    // A window that had nothing in it has an empty note now.
    gained.retain(|(name, text)| !(name.starts_with("Note ") && text.is_empty()));
    assert!(
        lost.is_empty() && gained.is_empty(),
        "lost {lost:#?}\ngained {gained:#?}"
    );
    bench.check();
    check_files(&mut bench);
}

#[gpui::test(iterations = 12)]
fn wandering_about(cx: &mut TestAppContext) {
    let rng = cx.executor().rng();
    wander(cx, 150, &move |count| rng.random_range(0..count));
}
