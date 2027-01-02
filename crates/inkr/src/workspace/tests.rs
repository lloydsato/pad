//! The whole app, used the way a person would, but without a screen. What runs
//! in the background is put in another order each time, which is how races show.

use std::{collections::HashMap, fs, time::Duration};

use gpui::{
    Action, AnyWindowHandle, Bounds, Decorations, Modifiers, MouseButton, TestAppContext, Tiling,
    WindowButtonLayout, WindowHandle, point, px, size,
};
use inkr_core::{command::Motion, document::Document, editor::Times, storage, syntax::Highlighter};
use tempfile::TempDir;

use super::{AppCommand as A, files::open_buffer, *};
use crate::{
    commands::{self, What},
    instance::Done,
    preferences::{Preferences, Section},
    question,
};

mod bars;
mod buttons;
mod everyday;
mod keyboard;
mod sizes;
mod spoken;

const CODE: &str = "use std::io;\n\n/// Says hello.\nfn main() {\n\tlet name = \"Zoë 👋🏽\";\n\tif name.is_empty() {\n\t\treturn;\n\t}\n\tprintln!(\"{name} {}\", 1 + 2);\n}\n\nstruct Note {\n    title: String,\n}\n";
const TABLE: &str = "name,count,price\r\napples,3,1.50\r\n\"pears, ripe\",12,0.75\r\n";
const DATA: &str = "{\"notes\": [{\"title\": \"One\", \"done\": false}, {\"title\": \"Two\"}]}";
const PROSE: &str = "# A list\n\n- one\n- two\n  - three\n\n1. first\n2. second\n\nSome *words*, and   more words.\nشكرا and 漢字 and e\u{301}.\n";

/// What another file is made of in the walks: much that code tends to forget.
const ODD: &[&str] = &[
    "def a():\n",
    "    b = (\"c\",\n",
    "  if d:\n",
    "\telse:\n",
    "# e\n",
    "- f\n",
    "1. g\n",
    "h",
    " ",
    "\n",
    "\r\n",
    "\r",
    "\u{3000}",
    "\u{a0}",
    "\u{200b}",
    "\u{feff}",
    "\u{2028}",
    "\u{7}",
    "日本、",
    "한글",
    "é",
    "e\u{301}",
    "ﬁ",
    "👨‍👩‍👧",
    "🇯🇵",
    "שלום ",
    "مرحبا",
    "https://example.com/?a=b",
    "#ff8800",
    "ijklmnopqrstuvwxyz_0123456789",
];

/// The app with one window, on folders of its own.
struct Bench {
    cx: TestAppContext,
    window: WindowHandle<Workspace>,
    files: Rc<TempDir>,
    home: Rc<TempDir>,
    /// What the strip of tabs in each window looked like when it was last
    /// looked at, how far it was scrolled, and whether that was done by hand.
    strips: HashMap<AnyWindowHandle, (u64, Pixels, bool)>,
    /// The edges that touch something, where windows have a frame of the app's
    /// own.
    frame: Option<Tiling>,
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
        crate::ui::names::forget();
        let folder = home.path().to_owned();
        cx.update(|cx| {
            crate::start(folder, cx);
            // The tests answer for the system.
            cx.reset_prompt_builder();
            restore(Vec::new(), cx);
        });
        cx.run_until_parked();
        let window = cx.update(|cx| open_windows(cx)[0]);
        let mut bench = Self {
            cx: cx.clone(),
            window,
            files,
            home,
            strips: HashMap::new(),
            frame: None,
        };
        bench.bring_to_front(window.into());
        bench
    }

    /// Goes on as on one desktop or another.
    fn pick_desktop(&mut self, pick: &dyn Fn(usize) -> usize) {
        use gpui::WindowButton::{Close, Maximize, Minimize};
        let (all, none) = ([Minimize, Maximize, Close].map(Some), [None; 3]);
        let one = [Some(Close), None, None];
        let layouts = [(none, all), (all, none), (none, one), (one, none)];
        let (left, right) = layouts[pick(layouts.len())];
        crate::frame::tests::LAYOUT.set(Some(WindowButtonLayout { left, right }));
        let beside_another = Tiling {
            right: true,
            ..Tiling::default()
        };
        let frames = [
            None,
            Some(Tiling::default()),
            Some(Tiling::tiled()),
            Some(beside_another),
        ];
        self.frame = frames[pick(frames.len())];
        println!("frame {:?} {left:?} {right:?}", self.frame);
    }

    /// Gives every window its frame, which the system does when it opens one.
    fn dress(&mut self) {
        let Some(tiling) = self.frame else {
            return;
        };
        for window in self.cx.windows() {
            let frame = |_: gpui::AnyView, window: &mut Window, _: &mut App| {
                let decorations = window.window_decorations();
                matches!(decorations, Decorations::Client { tiling: now } if now == tiling)
            };
            if !self.cx.update_window(window, frame).unwrap() {
                let frame = Decorations::Client { tiling };
                self.cx.simulate_window_decorations_change(window, frame);
                self.settle();
            }
        }
    }

    fn somewhere(
        &mut self,
        window: AnyWindowHandle,
        size: (usize, usize),
        pick: &dyn Fn(usize) -> usize,
    ) -> Point<Pixels> {
        let inset = self
            .cx
            .update_window(window, |_, window, _| crate::frame::inset(window))
            .unwrap();
        let (width, height) = size;
        inset + point(px(pick(width) as f32), px(pick(height) as f32))
    }

    /// The system does it for a new window and for one that is clicked, but the
    /// test platform does not.
    fn bring_to_front(&mut self, window: AnyWindowHandle) {
        let activate = |_: gpui::AnyView, window: &mut Window, _: &mut App| {
            let is_behind = !window.is_window_active();
            if is_behind {
                window.activate_window();
            }
            is_behind
        };
        if self.cx.update_window(window, activate).unwrap() {
            self.settle();
        }
    }

    fn open_settings(&mut self, section: Section) -> AnyWindowHandle {
        self.cx.update(|cx| crate::preferences::open(section, cx));
        self.settle();
        let window = self.settings_window().expect("no settings window").into();
        self.bring_to_front(window);
        window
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
        self.click_in(self.window.into(), position, button, count);
    }

    fn click_in(
        &mut self,
        window: AnyWindowHandle,
        position: Point<Pixels>,
        button: MouseButton,
        count: usize,
    ) {
        let modifiers = Modifiers::none();
        for click_count in 1..=count {
            // The click before may have closed the window.
            if !self.cx.windows().contains(&window) {
                return;
            }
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
            if self.cx.windows().contains(&window) {
                cx.simulate_event(release);
            }
        }
    }

    fn edit(&mut self, command: Command) {
        self.act(Box::new(Run(command)));
    }

    fn is_modified(&mut self) -> bool {
        let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
            let buffer = workspace.active_buffer().expect("nothing is open");
            buffer.read(cx).document.is_modified()
        };
        self.window.update(&mut self.cx, look).unwrap()
    }

    /// Where something is, by what screen readers call it.
    fn place_of(&self, name: &str, window: AnyWindowHandle) -> Option<Bounds<Pixels>> {
        let mut cx = gpui::VisualTestContext::from_window(window, &self.cx);
        cx.debug_bounds(name.to_owned().leak())
    }

    fn press(&mut self, button: &str) {
        let place = self.place_of(button, self.window.into());
        let place = place.unwrap_or_else(|| panic!("there is no “{button}”"));
        self.click(place.center(), MouseButton::Left, 1);
        self.settle();
    }

    /// Presses anything that has a name.
    fn press_any(&mut self, window: AnyWindowHandle, pick: &dyn Fn(usize) -> usize) {
        // From somewhere in the list to the next one that is on the screen.
        let mut names = crate::ui::names::all();
        let first = pick(names.len().max(1));
        names.rotate_left(first);
        names.retain(|name| name != "Quit Inkr");
        let shown = |name: &String| Some((self.place_of(name, window)?, name.clone()));
        if let Some((place, name)) = names.iter().find_map(shown) {
            println!("press {name}");
            self.click_in(window, place.center(), MouseButton::Left, 1);
            self.settle();
        }
    }

    fn keys(&mut self, keys: &str) {
        self.keys_in(self.window.into(), keys);
    }

    /// Presses keys one after the other, and lets go of each.
    fn keys_in(&mut self, window: AnyWindowHandle, keys: &str) {
        for key in keys.split(' ') {
            self.cx.simulate_keystrokes(window, key);
            // It may have closed the window.
            if self.cx.windows().contains(&window) {
                let keystroke = gpui::Keystroke::parse(key.to_owned().leak()).unwrap();
                let mut cx = gpui::VisualTestContext::from_window(window, &self.cx);
                cx.simulate_event(gpui::KeyUpEvent { keystroke });
            }
            self.settle();
        }
    }

    fn type_in(&mut self, text: &str) {
        self.cx.simulate_input(self.window.into(), text);
        self.settle();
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
        let check =
            |workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
                let has_keyboard = workspace.focus.contains_focused(window, cx);
                assert!(
                    has_keyboard || question::is_open(window, cx),
                    "the keyboard is nowhere"
                );
                let ids: Vec<usize> = workspace.tabs.iter().map(|tab| tab.id).collect();
                let paths = workspace.tabs.iter().filter_map(|tab| {
                    let buffer = tab.buffer()?.read(cx);
                    buffer.path.clone()
                });
                let paths: Vec<PathBuf> = paths.collect();
                for (index, path) in paths.iter().enumerate() {
                    let is_twice = paths[index + 1..].contains(path);
                    assert!(!is_twice, "{path:?} is open twice in one window");
                }
                for tab in &workspace.tabs {
                    if let Content::Compare(view) = &tab.content {
                        view.read(cx).check(cx);
                    }
                    if let Some(buffer) = tab.buffer() {
                        buffer.update(cx, |buffer, _| check_highlighting(&mut buffer.document));
                    }
                }
                let pinned = workspace.tabs.iter().filter(|tab| tab.is_pinned).count();
                assert!(workspace.tabs[..pinned].iter().all(|tab| tab.is_pinned));
                assert!(workspace.tabs.iter().filter(|tab| tab.is_preview).count() <= 1);
                assert!((1..=2).contains(&workspace.panes.len()));
                assert!(workspace.active_pane < workspace.panes.len());
                if let [first, second] = workspace.panes.as_slice()
                    && first.tab == second.tab
                {
                    let tab = first.tab.and_then(|id| workspace.tab(id));
                    let is_text = tab.is_some_and(|tab| tab.buffer().is_some());
                    assert!(is_text, "a comparison on both sides");
                }
                for pane in &workspace.panes {
                    assert_eq!(pane.tab.is_none(), ids.is_empty(), "an empty side");
                    assert!(pane.tab.is_none_or(|tab| ids.contains(&tab)));
                    for (tab, view, _) in &pane.views {
                        assert!(ids.contains(tab), "a view of a closed tab");
                        let view = view.read(cx);
                        let text = view.text(cx);
                        for selection in view.selections().iter() {
                            for offset in [selection.anchor, selection.head] {
                                assert_eq!(text.clip(offset, inkr_core::text::Bias::Left), offset);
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
    let all: [(&str, &[&str]); 9] = [
        ("save the note", &["Save…", "Delete Note", "Cancel"]),
        ("save the changes", &["Save", "Don’t Save", "Cancel"]),
        ("unsaved changes.", &["Save All", "Don’t Save", "Cancel"]),
        ("could not be saved", &["Save Somewhere Else", "OK"]),
        ("is open already", &["Choose Another Name", "Cancel"]),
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
fn closing_a_window_waits_for_the_answer(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.run(A::NewWindow);
    let windows = |bench: &Bench| bench.cx.windows().len();
    assert_eq!(windows(&bench), 2);
    bench.open("main.rs");
    bench.open("prose.md");
    bench.edit(Command::Insert("changed".into()));
    bench.run(A::CloseWindow);
    bench.cx.simulate_prompt_answer("Cancel");
    bench.settle();
    // Who stays can close every tab, and has the window still.
    bench.run(A::CloseTab);
    bench.cx.simulate_prompt_answer("Don’t Save");
    bench.settle();
    bench.run(A::CloseTab);
    bench.wait(70_000);
    assert_eq!((windows(&bench), bench.names().len()), (2, 0));
    // There is no hurry to answer.
    bench.open("data.json");
    bench.edit(Command::Insert("changed".into()));
    bench.run(A::CloseWindow);
    bench.wait(70_000);
    bench.cx.simulate_prompt_answer("Save");
    bench.settle();
    assert_eq!(windows(&bench), 1);
    let saved = fs::read_to_string(bench.files.path().join("data.json")).unwrap();
    assert!(saved.starts_with("changed"));
}

/// A task can hold on to a document for longer than it is open.
#[gpui::test]
fn what_was_open_is_not_found_again(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let held = |bench: &mut Bench| {
        let look = |workspace: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {
            workspace.active_buffer().expect("no text is open")
        };
        bench.window.update(&mut bench.cx, look).unwrap()
    };
    bench.open("prose.md");
    bench.edit(Command::Insert("unsaved ".into()));
    let first = held(&mut bench);
    // The last window takes nothing with it.
    bench.run(A::CloseWindow);
    bench.find_window();
    assert!(bench.text().starts_with("unsaved "));
    let second = held(&mut bench);
    assert_ne!(first, second);
    bench.open("prose.md");
    assert_eq!(bench.names(), ["prose.md"]);
    assert_eq!(held(&mut bench), second);
    // What becomes of the one from before is of no interest.
    bench.edit(Command::Insert("more ".into()));
    bench.wait(3000);
    first.update(&mut bench.cx, |first, cx| {
        first.change_by(vec![inkr_core::Edit::new(0..0, "gone ")], cx);
        first.back_up_now(cx);
    });
    bench.wait(3000);
    let mut bench = bench.restart();
    assert!(bench.text().starts_with("unsaved more "));
}

#[gpui::test]
fn who_waits_for_a_file_goes_on_when_it_is_closed(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let path = bench.files.path().join("message.txt");
    fs::write(&path, "one").unwrap();
    for command in [A::CloseTab, A::CloseWindow] {
        let done = Rc::new(Done::to_nobody());
        let waiting = Rc::downgrade(&done);
        let wish = Wish {
            waiting: Some(done),
            ..Wish::from(path.clone())
        };
        bench.cx.update(|cx| open_files(vec![wish], cx));
        bench.settle();
        let buffer = bench.cx.update(|cx| open_buffer(&path, cx));
        assert!(buffer.is_some() && waiting.strong_count() > 0);
        bench.run(command);
        // Even if something still holds on to it.
        assert_eq!(waiting.strong_count(), 0);
        drop(buffer);
        bench.find_window();
    }
}

/// Git reads the message as soon as nobody works on it any more.
#[gpui::test(iterations = 20)]
fn who_waits_for_a_file_finds_what_was_saved(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let path = bench.files.path().join("message.txt");
    for asks in [true, false] {
        let change = |cx: &mut App| update_settings(cx, |settings| settings.confirm_close = asks);
        bench.cx.update(change);
        fs::write(&path, "one").unwrap();
        let done = Rc::new(Done::to_nobody());
        let waiting = Rc::downgrade(&done);
        let wish = Wish {
            waiting: Some(done),
            ..Wish::from(path.clone())
        };
        bench.cx.update(|cx| open_files(vec![wish], cx));
        bench.settle();
        bench.edit(Command::Insert("two ".into()));
        let in_a_hurry = |_: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            window.dispatch_action(Box::new(Do(A::Save)), cx);
            window.dispatch_action(Box::new(Do(A::CloseTab)), cx);
        };
        bench.window.update(&mut bench.cx, in_a_hurry).unwrap();
        while waiting.strong_count() > 0 {
            assert!(bench.cx.executor().tick(), "it waits for ever");
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "two one");
        bench.settle();
        assert!(!bench.cx.has_pending_prompt());
    }
}

/// Like `inkr new.txt new.txt`, or a script that is in a hurry.
#[gpui::test(iterations = 10)]
fn a_file_that_is_asked_for_twice_at_once(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    for name in ["new.txt", "prose.md"] {
        let path = bench.files.path().join(name);
        let wishes = vec![Wish::from(path.clone()), Wish::from(path)];
        bench.cx.update(|cx| open_files(wishes, cx));
        bench.settle();
    }
    assert_eq!(bench.names(), ["new.txt", "prose.md"]);
}

/// Somebody goes on writing while a slow disk is busy.
#[gpui::test(iterations = 20)]
fn what_is_written_while_saving_is_not_closed(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("prose.md");
    bench.open("main.rs");
    bench.edit(Command::Insert("one ".into()));
    bench.run(A::CloseAllTabs);
    bench.cx.simulate_prompt_answer("Save All");
    let buffer = bench.cx.update(|cx| {
        let workspace = bench.window.read(cx).unwrap();
        workspace.active_buffer().unwrap()
    });
    let is_saving = |bench: &mut Bench| bench.cx.read(|cx| buffer.read(cx).is_saving());
    while !is_saving(&mut bench) {
        assert!(bench.cx.executor().tick(), "it is never saved");
    }
    bench.cx.update(|cx| {
        buffer.update(cx, |buffer, cx| {
            let edit = inkr_core::Edit::insert(0, "two ");
            buffer.change_by(vec![edit], cx);
        });
    });
    bench.settle();
    assert_eq!(bench.names(), ["main.rs"]);
    assert!(bench.text().starts_with("two one "));
    let saved = fs::read_to_string(bench.files.path().join("main.rs")).unwrap();
    assert!(saved.starts_with("one "));
    bench.check();
}

#[gpui::test]
fn questions_come_before_everything_else(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    bench.edit(Command::Insert("x".into()));
    let text = bench.text();
    bench.run(A::CloseTab);
    assert!(bench.cx.has_pending_prompt());
    // On a Mac the menu bar can be used while a window asks something.
    bench.edit(Command::Insert("y".into()));
    bench.run(A::NewNote);
    bench.run(A::CloseTab);
    bench.cx.simulate_prompt_answer("Cancel");
    bench.settle();
    assert!(!bench.cx.has_pending_prompt(), "it asked twice");
    assert_eq!(bench.names(), ["main.rs"]);
    assert_eq!(bench.text(), text);
    bench.edit(Command::Insert("y".into()));
    assert_ne!(bench.text(), text);
}

#[gpui::test]
fn one_question_after_the_other(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let ask = |message: &'static str, bench: &mut Bench| {
        let ask = |_: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            let level = gpui::PromptLevel::Info;
            question::ask(level, message, "", &["Yes", "No"], window, cx)
        };
        bench.window.update(&mut bench.cx, ask).unwrap()
    };
    let (first, second) = (ask("First?", &mut bench), ask("Second?", &mut bench));
    bench.settle();
    for question in ["First?", "Second?"] {
        let (message, _) = bench.cx.pending_prompt().unwrap();
        assert_eq!(message, question);
        bench
            .cx
            .simulate_prompt_answer(if question == "First?" { "Yes" } else { "No" });
        bench.settle();
    }
    let executor = bench.cx.foreground_executor().clone();
    assert_eq!(executor.block_test(first), Some(0));
    assert_eq!(executor.block_test(second), Some(1));
    // Nobody waits for the answer to a question that went away.
    drop(ask("Third?", &mut bench));
    bench.run(A::NewNote);
    assert_eq!(bench.names(), ["Note 1"]);
}

#[gpui::test]
fn questions_by_keyboard(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.cx.update(question::draw_here);
    bench.open("main.rs");
    bench.edit(Command::Insert("x".into()));
    let is_asking = |bench: &mut Bench| {
        let look = |_: &mut Workspace, window: &mut Window, _: &mut Context<Workspace>| {
            window.has_active_prompt()
        };
        bench.window.update(&mut bench.cx, look).unwrap()
    };
    // To cancel, from the answer most people want: that one is at the right,
    // but on Windows at the left.
    let ways = match cfg!(windows) {
        true => [
            "escape",
            "shift-tab enter",
            "right right space",
            "right right right enter",
        ],
        false => [
            "escape",
            "tab enter",
            "left left space",
            "left left left enter",
        ],
    };
    for keys in ways {
        bench.run(A::CloseTab);
        assert!(is_asking(&mut bench), "{keys}");
        bench.keys(keys);
        assert!(!is_asking(&mut bench), "{keys}");
        assert_eq!(bench.names(), ["main.rs"], "{keys}");
        assert!(bench.is_modified(), "{keys}");
        // The text has the keyboard again.
        bench.type_in("y");
        assert!(bench.text().contains('y'));
        bench.keys("backspace");
    }
    // All the way around is the first answer again, which is to save.
    bench.run(A::CloseTab);
    bench.keys("shift-tab shift-tab shift-tab enter");
    bench.wait(500);
    assert!(bench.names().is_empty());
    let saved = std::fs::read_to_string(bench.files.path().join("main.rs")).unwrap();
    assert!(saved.starts_with('x'));
}

impl Bench {
    /// Records what is done meanwhile.
    fn record(&mut self, act: impl FnOnce(&mut Bench)) -> Vec<macros::Step> {
        self.run(A::RecordMacro);
        act(self);
        self.run(A::RecordMacro);
        self.cx
            .update(|cx| macros::last(cx))
            .expect("nothing was recorded")
    }

    fn play(&mut self, times: Times) {
        let play = |workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            workspace.play_macro(times, window, cx);
        };
        self.window.update(&mut self.cx, play).unwrap();
        self.settle();
    }

    fn note(&mut self, text: &str) {
        self.run(A::NewNote);
        self.edit(Command::Insert(text.into()));
        self.edit(Command::Move(Motion::DocumentStart));
    }

    fn find_next(&mut self, text: &'static str) {
        let look =
            move |workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
                workspace
                    .find
                    .update(cx, |find, cx| find.look_for(text, window, cx));
            };
        self.window.update(&mut self.cx, look).unwrap();
        self.run(A::FindNext);
    }
}

/// Whatever was done to a text, its colors are those it has when it is opened.
fn check_highlighting(document: &mut Document) {
    let (highlighter, text) = document.syntax();
    if !highlighter.is_done() {
        return;
    }
    let (registry, language) = (highlighter.registry(), highlighter.language());
    let mut fresh = Highlighter::new(registry.clone(), language.clone(), text);
    fresh.advance(text, usize::MAX, usize::MAX);
    for line in 0..text.line_count() {
        let (is, expected) = (highlighter.info(line), fresh.info(line));
        let ends = |info: inkr_core::syntax::LineInfo| (info.closes, info.opens);
        assert_eq!(ends(is), ends(expected), "line {line} of {text:?}");
        let (is, expected) = (highlighter.tokens(text, line), fresh.tokens(text, line));
        assert_eq!(is, expected, "line {line} of {text:?}");
    }
}

/// What the status bar says.
fn said(bench: &mut Bench) -> Option<String> {
    let look = |workspace: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {
        Some(workspace.message.as_ref()?.text.to_string())
    };
    bench.window.update(&mut bench.cx, look).unwrap()
}

#[cfg(unix)]
impl Bench {
    fn script(&mut self, name: &str, source: &str) {
        use std::os::unix::fs::PermissionsExt;
        let folder = self.cx.update(|cx| crate::scripts::folder(cx));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(name);
        std::fs::write(&path, source).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Scripts are processes of their own, so this takes real time.
    fn wait_until(&mut self, what: &str, is_so: impl Fn(&mut Self) -> bool) {
        let start = std::time::Instant::now();
        loop {
            self.cx.run_until_parked();
            if is_so(self) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// How many scripts run in a window, and how many of them it tells about.
#[cfg(unix)]
fn running(bench: &mut Bench) -> (usize, usize) {
    let look = |workspace: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {
        let shown = workspace.scripts.iter().filter(|script| script.is_shown);
        (workspace.scripts.len(), shown.count())
    };
    bench.window.update(&mut bench.cx, look).unwrap()
}

#[cfg(unix)]
#[gpui::test]
fn scripts_run_beside_everything_else(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.cx.executor().allow_parking();
    bench.script("Upper.sh", "#!/bin/sh\ntr a-z A-Z\n");
    // It goes on once there is a file called go.
    let slow = "#!/bin/sh\nuntil [ -e \"$(dirname \"$0\")/go\" ]; do sleep 0.01; done\necho slow\n";
    bench.script("Slow.sh", slow);
    let go = bench.cx.update(|cx| crate::scripts::folder(cx)).join("go");

    bench.edit(Command::Type("one".into()));
    bench.run(A::RunScript("Upper.sh".into()));
    bench.wait_until("done", |bench| running(bench).0 == 0);
    assert_eq!(bench.text(), "ONE");
    assert_eq!(said(&mut bench).unwrap(), "Upper is done");

    // One that takes its time says so, and can be stopped.
    bench.run(A::RunScript("Slow.sh".into()));
    assert_eq!(running(&mut bench), (1, 0));
    bench.cx.executor().advance_clock(Duration::from_secs(1));
    bench.cx.run_until_parked();
    assert_eq!(running(&mut bench), (1, 1));
    bench.run(A::StopScripts);
    assert_eq!(running(&mut bench), (0, 0));
    assert_eq!(said(&mut bench).unwrap(), "Slow was stopped");
    bench.run(A::StopScripts);
    assert_eq!(said(&mut bench).unwrap(), "No script is running");

    // What was written meanwhile is not lost.
    bench.run(A::RunScript("Slow.sh".into()));
    bench.edit(Command::Type("!".into()));
    std::fs::write(&go, "").unwrap();
    bench.wait_until("refused", |bench| running(bench).0 == 0);
    assert_eq!(bench.text(), "ONE!");
    assert!(said(&mut bench).unwrap().contains("nothing was replaced"));
    bench.run(A::RunScript("Slow.sh".into()));
    bench.wait_until("done", |bench| running(bench).0 == 0);
    assert_eq!(bench.text(), "slow");
    bench.edit(Command::Undo);
    assert_eq!(bench.text(), "ONE!");

    // Closing the tab stops what worked on it.
    std::fs::remove_file(&go).unwrap();
    bench.run(A::NewNote);
    bench.run(A::RunScript("Slow.sh".into()));
    bench.run(A::CloseTab);
    assert_eq!(running(&mut bench), (0, 0));
    assert_eq!(bench.text(), "ONE!");
}

/// Millions of characters along, everything is still where it belongs.
#[gpui::test]
fn very_long_lines(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let source = "{\"key\":\"vä\"},".repeat(300_000);
    bench.edit(Command::Insert(source.clone()));
    let end = source.len();
    let look = |bench: &mut Bench, offsets: &[usize]| {
        bench.cx.run_until_parked();
        bench.with_view(|view, window, cx| {
            let frame = view.frame().unwrap();
            for &offset in offsets {
                let place = frame.place_of(offset).unwrap();
                let middle = point(place.left(), place.center().y);
                assert!(frame.text_bounds.contains(&middle), "{offset}: {place:?}");
                assert_eq!(view.offset_at(middle, cx), offset);
            }
            let _ = window;
        });
    };
    look(&mut bench, &[end, end - 1, end - 9, end - 20]);
    bench.edit(Command::Move(Motion::DocumentStart));
    look(&mut bench, &[0, 1, 9]);
    bench.edit(Command::Move(Motion::DocumentEnd));
    bench.edit(Command::Type("!".into()));
    look(&mut bench, &[end + 1, end, end - 9]);
    bench.edit(Command::Move(Motion::WordLeft));
    bench.edit(Command::Move(Motion::WordLeft));
    let caret = bench.with_view(|view, _, _| view.selections().primary().head);
    look(&mut bench, &[caret, end]);
}

#[gpui::test]
fn messages_stay_until_something_else_is_done(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.note("a b a b");
    bench.find_next("b");
    assert_eq!(said(&mut bench), None);
    bench.run(A::FindNext);
    bench.run(A::FindNext);
    assert_eq!(said(&mut bench).unwrap(), "Continued from the top");
    bench.edit(Command::Move(Motion::Right));
    assert_eq!(said(&mut bench), None);

    bench.record(|bench| {
        bench.edit(Command::Move(Motion::WordRight));
        bench.edit(Command::Type(".".into()));
    });
    bench.edit(Command::Move(Motion::DocumentStart));
    bench.play(Times::ToTheEnd);
    // The dot from recording it is a stop as well.
    assert_eq!(said(&mut bench).unwrap(), "Played 5 times");
    bench.wait(9000);
    assert_eq!(said(&mut bench), None);
    let query = inkr_core::search::Query::text("b");
    bench.edit(Command::ReplaceAll {
        query,
        with: "c".into(),
        preserve_case: false,
        in_selection: false,
    });
    assert_eq!(said(&mut bench).unwrap(), "Replaced 2 matches");
}

fn step(command: Command) -> macros::Step {
    macros::Step::Edit(command)
}

#[gpui::test]
fn a_macro_finds_and_changes(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.note("one two one two one");
    let steps = bench.record(|bench| {
        bench.find_next("two");
        bench.edit(Command::Type("2".into()));
    });
    let query = inkr_core::search::Query::text("two");
    assert_eq!(
        steps,
        [
            step(Command::FindNext(query)),
            step(Command::Type("2".into()))
        ]
    );
    assert_eq!(bench.text(), "one 2 one two one");
    bench.play(Times::ToTheEnd);
    assert_eq!(bench.text(), "one 2 one 2 one");
    bench.edit(Command::Undo);
    assert_eq!(bench.text(), "one 2 one two one");
}

#[gpui::test]
fn what_was_undone_is_not_recorded(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.note("abc");
    let typed = |text: &str| step(Command::Type(text.into()));
    let right = || step(Command::Move(Motion::Right));
    let steps = bench.record(|bench| {
        bench.edit(Command::Undo);
        bench.edit(Command::Redo);
        bench.edit(Command::Move(Motion::DocumentStart));
        bench.type_in("x");
        bench.edit(Command::Move(Motion::Right));
        bench.type_in("slip");
        bench.edit(Command::Undo);
        bench.type_in("y");
        // Undone, something else done, and then it is back after all.
        bench.edit(Command::Undo);
        bench.edit(Command::Move(Motion::Left));
        bench.edit(Command::Redo);
        bench.edit(Command::Move(Motion::Right));
    });
    let start = step(Command::Move(Motion::DocumentStart));
    assert_eq!(bench.text(), "xaybc");
    assert_eq!(steps, [start, typed("x"), right(), typed("y"), right()]);
    bench.note("123");
    bench.play(Times::Once);
    assert_eq!(bench.text(), "x1y23");
}

#[gpui::test]
fn composed_letters_are_recorded_once(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let mut bench = Bench::new(cx);
    bench.note("");
    let steps = bench.record(|bench| {
        bench.type_in("caf");
        bench.with_view(|view, window, cx| {
            view.replace_and_mark_text_in_range(None, "´", None, window, cx);
            view.replace_text_in_range(None, "é", window, cx);
            // Some are just left the way they are.
            view.replace_and_mark_text_in_range(None, "に", None, window, cx);
            view.replace_and_mark_text_in_range(None, "日本", None, window, cx);
            view.unmark_text(window, cx);
        });
        bench.settle();
        bench.type_in("!");
    });
    assert_eq!(bench.text(), "café日本!");
    let insert = |text: &str| step(Command::Insert(text.into()));
    let typed = |text: &str| step(Command::Type(text.into()));
    assert_eq!(
        steps,
        [typed("caf"), insert("é"), insert("日本"), typed("!")]
    );
}

#[gpui::test]
fn a_macro_goes_through_all_tabs(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    for text in ["a b", "b b", "none", "b"] {
        bench.note(text);
    }
    // The first one is the empty note there is at the start.
    bench.run(A::Tab(2));
    bench.record(|bench| {
        bench.find_next("b");
        bench.edit(Command::Type("x".into()));
        bench.run(A::NextTab);
    });
    bench.run(A::Tab(2));
    bench.edit(Command::Undo);
    bench.edit(Command::Move(Motion::DocumentStart));
    bench.play(Times::ToTheEnd);
    let mut texts = Vec::new();
    for tab in 1..=5 {
        bench.run(A::Tab(tab));
        texts.push(bench.text());
    }
    // Where nothing is found, nothing is typed.
    assert_eq!(texts, ["", "a x", "x b", "none", "x"]);
}

#[gpui::test]
fn macros_with_dates_and_snippets(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.note("");
    let steps = bench.record(|bench| bench.run(A::InsertDate));
    assert_eq!(steps, [macros::Step::App("insert-date".into())]);
    let steps = bench.record(|bench| {
        bench.edit(Command::SelectAll);
        bench.type_in("no");
        bench.with_view(|view, window, cx| view.insert_snippet("<$1>$2;", 1, window, cx));
        bench.type_in("b");
        bench.edit(Command::Tab);
        bench.type_in("text");
    });
    assert_eq!(bench.text(), "n<b>text;");
    assert_eq!(steps.len(), 6);
    bench.note("");
    bench.play(Times::Many(1));
    assert_eq!(bench.text(), "n<b>text;");
    bench.edit(Command::Undo);
    assert_eq!(bench.text(), "");
}

/// How far the tabs are scrolled, and how far they could be.
fn tabs_scrolled(bench: &mut Bench) -> (f32, f32) {
    let look = |workspace: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {
        let strip = &workspace.tab_scroll;
        (strip.offset().x.into(), strip.max_offset().x.into())
    };
    bench.window.update(&mut bench.cx, look).unwrap()
}

#[gpui::test]
fn tabs_that_fit_do_not_scroll(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    for name in ["main.rs", "table.csv", "data.json", "prose.md"] {
        bench.open(name);
        for has_sidebar in [true, false] {
            assert_eq!(
                tabs_scrolled(&mut bench),
                (0.0, 0.0),
                "{name} {has_sidebar}"
            );
            bench.run(A::ToggleSidebar);
        }
    }
    let size = size(px(420.0), px(500.0));
    bench.cx.simulate_window_resize(bench.window.into(), size);
    bench.settle();
    let (offset, furthest) = tabs_scrolled(&mut bench);
    assert!(furthest > 100.0);
    assert_eq!(offset, -furthest, "the last tab is the one that is shown");
    bench.run(A::Tab(1));
    assert_eq!(tabs_scrolled(&mut bench).0, 0.0);
}

#[gpui::test]
fn the_keyboard_goes_back_to_the_text(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    let resize = |bench: &mut Bench, width: f32| {
        let size = size(px(width), px(500.0));
        bench.cx.simulate_window_resize(bench.window.into(), size);
        bench.settle();
    };
    // The sidebar has it, and then the window gets too narrow for that.
    for command in [A::ShowFiles, A::ShowSymbols, A::FindInFiles] {
        resize(&mut bench, 1000.0);
        bench.run(command.clone());
        bench.type_in("x");
        assert!(
            !bench.text().starts_with('x'),
            "{command:?} does not take it"
        );
        resize(&mut bench, 420.0);
        bench.type_in("x");
        assert!(bench.text().starts_with('x'), "after {command:?}");
        bench.edit(Command::Undo);
    }
}

#[gpui::test]
fn buttons_leave_the_keyboard_to_the_text(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    for button in [
        "Document Map",
        "Split Side by Side",
        "Close Split",
        "Symbols",
        "Bookmarks and Highlights",
        "Files",
        "Sidebar",
        "Sidebar",
    ] {
        bench.press(button);
        bench.type_in("x");
        assert!(bench.text().starts_with('x'), "after {button}");
        bench.edit(Command::Undo);
    }
    // The field that had the focus is gone with its part of the sidebar.
    bench.run(A::FindInFiles);
    bench.type_in("name");
    bench.press("Symbols");
    bench.type_in("x");
    assert!(bench.text().starts_with('x'));
}

#[gpui::test]
fn the_find_bar_says_what_it_found(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("prose.md");
    bench.run(A::Find);
    let status = |bench: &mut Bench, what: &str, says: &str| {
        bench.keys("ctrl-a cmd-a");
        bench.type_in(what);
        bench.wait(500);
        let found = bench.place_of(says, bench.window.into());
        let all: Vec<String> = crate::ui::names::all();
        assert!(
            found.is_some(),
            "looking for {what:?} does not say {says:?} but one of {all:?}"
        );
    };
    status(&mut bench, "words", "1 of 2");
    bench.keys("enter");
    status(&mut bench, "qqq", "No matches");
    status(&mut bench, "(", "No matches");
    bench.press("Regular Expression");
    // Taken as it is typed, in place of what was selected. Enter has moved on,
    // and the search goes on from there.
    status(&mut bench, "[a-c]", "4 of 5");
    status(
        &mut bench,
        "[c-a]",
        "Invalid character class range, the start must be <= the end",
    );
    // The text goes on being what it was.
    bench.keys("escape");
    assert_eq!(bench.text(), PROSE);
}

#[gpui::test]
fn the_sidebar_by_keyboard(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let folder = bench.files.path().to_owned();
    bench.run(A::OpenPath(folder));
    bench.open("main.rs");
    bench.wait(500);
    // From the file that is open to the next that starts with a letter.
    bench.run(A::ShowFiles);
    bench.keys("p enter");
    bench.wait(500);
    assert_eq!(bench.names(), ["main.rs", "prose.md"]);
    bench.type_in("x");
    assert!(bench.text().starts_with("x# A list"));
    bench.run(A::ShowFiles);
    bench.keys("up escape");
    bench.type_in("y");
    assert!(bench.text().starts_with("xy# A list"));
    // Symbols, by the filter above them.
    bench.open("main.rs");
    bench.run(A::ShowSymbols);
    bench.keys("end enter");
    let caret = bench.with_view(|view, _, _| view.selections().primary().head);
    assert_eq!(caret, CODE.find("Note {").unwrap());
    // Files that go to the trash leave their tab, with what was in them.
    bench.run(A::ShowFiles);
    let trash = match cfg!(target_os = "macos") {
        true => "cmd-backspace",
        false => "delete",
    };
    bench.keys(&format!("t {trash}"));
    bench.wait(500);
    assert!(!bench.files.path().join("table.csv").exists());
    assert!(bench.files.path().join("main.rs").exists());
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

/// Whatever the settings are, Inkr looks before it writes.
#[gpui::test(iterations = 10)]
fn saving_does_not_undo_what_others_did(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    // Versions go by the real place of a file, and folders can be links.
    let path = storage::real_path(&bench.files.path().join("main.rs")).unwrap();
    let on_disk = || fs::read_to_string(&path).unwrap();
    bench.cx.update(|cx| {
        update_settings(cx, |settings| settings.check_for_changes = false);
    });
    bench.open("main.rs");
    fs::write(&path, "theirs").unwrap();
    // Nothing was changed here, so there is nothing to keep.
    bench.run(A::Save);
    bench.wait(500);
    assert_eq!(
        (bench.text().as_str(), on_disk().as_str()),
        ("theirs", "theirs")
    );

    bench.edit(Command::Insert("mine, ".into()));
    fs::write(&path, "theirs again").unwrap();
    bench.run(A::Save);
    bench.wait(500);
    assert_eq!(on_disk(), "theirs again");
    assert!(bench.is_modified());
    // Once it was said, saving again means it. What was there is kept.
    bench.run(A::Save);
    bench.wait(500);
    assert_eq!(on_disk(), "mine, theirs");
    assert!(!bench.is_modified());
    let versions = bench.cx.update(|cx| cx.state().versions.list(&path));
    let versions = versions
        .iter()
        .map(|it| fs::read_to_string(&it.path).unwrap());
    let versions: Vec<String> = versions.collect();
    assert_eq!(versions, ["mine, theirs", "theirs again"]);

    // Faster than the disk.
    let burst = |_: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
        let insert = |letter: &str| Box::new(Run(Command::Insert(letter.into())));
        for letter in ["a", "b", "c", "d"] {
            window.dispatch_action(insert(letter), cx);
            window.dispatch_action(Box::new(Do(A::Save)), cx);
        }
        window.dispatch_action(insert("e"), cx);
    };
    bench.window.update(&mut bench.cx, burst).unwrap();
    bench.wait(500);
    assert_eq!(on_disk(), "mine, abcdtheirs");
    assert!(bench.is_modified());
    bench.edit(Command::Undo);
    assert!(!bench.is_modified());
}

/// Two documents for one file would take turns writing over each other.
#[gpui::test(iterations = 5)]
fn a_file_has_one_document(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let folder = storage::real_path(bench.files.path()).unwrap();
    bench.open("prose.md");
    bench.open("main.rs");
    let taken = folder.join("prose.md");
    let another = folder.join("another.rs");
    bench.run(A::SaveAs);
    bench
        .cx
        .simulate_new_path_selection(|_| Some(taken.clone()));
    bench.settle();
    let (question, _) = bench.cx.pending_prompt().expect("nothing is asked");
    assert_eq!(question, "“prose.md” is open already.");
    bench.cx.simulate_prompt_answer("Choose Another Name");
    bench.settle();
    bench
        .cx
        .simulate_new_path_selection(|_| Some(another.clone()));
    bench.wait(500);
    assert_eq!(bench.names(), ["prose.md", "another.rs"]);
    assert_eq!(fs::read_to_string(&taken).unwrap(), PROSE);
    assert_eq!(fs::read_to_string(&another).unwrap(), CODE);

    // The file is gone, but its document is not.
    fs::remove_file(&taken).unwrap();
    let rename = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
        workspace.rename_to(&another, "prose.md", cx);
    };
    bench.window.update(&mut bench.cx, rename).unwrap();
    bench.settle();
    assert_eq!(
        said(&mut bench).as_deref(),
        Some("“prose.md” is still open. Close it first")
    );
    assert!(another.exists() && !taken.exists());

    // It is opened while another document is on its way there.
    let new = folder.join("new.txt");
    bench.run(A::NewNote);
    bench.type_in("a note");
    bench.run(A::SaveAs);
    bench.cx.simulate_new_path_selection(|_| Some(new.clone()));
    bench.run(A::OpenPath(new));
    bench.wait(500);
    assert_eq!(bench.names(), ["prose.md", "another.rs", "new.txt"]);
    assert_eq!(bench.text(), "a note");
}

/// Nothing may still be on its way when the app is gone.
#[gpui::test(iterations = 10)]
fn saving_and_quitting_at_once(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("prose.md");
    bench.edit(Command::Insert("closed, ".into()));
    bench.open("main.rs");
    let file = |name: &str| bench.files.path().join(name);
    let (code, data) = (file("main.rs"), file("data.json"));
    let quit = |workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
        let insert = |text: &str| Box::new(Run(Command::Insert(text.into())));
        // Without answering the question whether to save it.
        let prose = workspace.tabs.iter().find(|tab| tab.name(cx) == "prose.md");
        let prose = prose.map(|tab| tab.id).unwrap();
        workspace.forget_tab(prose, window, cx);
        window.dispatch_action(insert("saved, "), cx);
        window.dispatch_action(Box::new(Do(A::Save)), cx);
        window.dispatch_action(insert("saved too, "), cx);
        window.dispatch_action(Box::new(Do(A::Save)), cx);
        window.dispatch_action(insert("not saved, "), cx);
    };
    bench.window.update(&mut bench.cx, quit).unwrap();
    let mut next = bench.cx.new_app();
    bench.cx.quit();
    // As it is when the process ends, not when everything has come to rest.
    let written = fs::read_to_string(&code).unwrap();
    assert!(written.starts_with("saved, saved too, use"), "{written}");
    let mut bench = Bench::start(&mut next, bench.home, bench.files);
    bench.wait(500);
    assert_eq!(bench.names(), ["main.rs"]);
    assert!(bench.text().starts_with("saved, saved too, not saved, use"));
    assert!(bench.is_modified());
    let conflicts = |cx: &mut App| {
        let all = cx.state().buffers.iter().filter_map(|it| it.upgrade());
        all.filter(|buffer| buffer.read(cx).conflict.is_some())
            .count()
    };
    assert_eq!(bench.cx.update(conflicts), 0);
    assert_eq!(fs::read_to_string(&data).unwrap(), DATA);
}

#[gpui::test]
fn mistakes_in_own_files_are_told(cx: &mut TestAppContext) {
    let bench = Bench::new(cx);
    let settings = bench.home.path().join("settings.toml");
    fs::write(&settings, "# Mine\ntab-width = 3\nfont = \n").unwrap();
    let theme = bench.home.path().join("themes/night.toml");
    fs::create_dir_all(theme.parent().unwrap()).unwrap();
    fs::write(&theme, "name = ").unwrap();
    let mut bench = bench.restart();
    let told = |bench: &Bench| bench.cx.update(|cx| cx.state().problems.len());
    assert_eq!(told(&bench), 2);
    bench.press("Open File");
    bench.wait(500);
    assert!(bench.text().starts_with("# Mine"));
    // Put right, it is not mentioned any more.
    bench.edit(Command::SelectAll);
    bench.edit(Command::Insert("# Mine\ntab-width = 3\n".into()));
    bench.run(A::Save);
    bench.wait(2000);
    assert_eq!(told(&bench), 1);
    bench.press("OK");
    assert_eq!(told(&bench), 0);
    assert_eq!(bench.cx.update(|cx| cx.settings().tab_width), 3);
    // Changed by hand a moment before it is changed in the window.
    fs::write(&settings, "# Mine\ntab-width = 3\nwrap-column = 90\nna\n").unwrap();
    bench
        .cx
        .update(|cx| update_settings(cx, |settings| settings.tab_width = 5));
    let source = fs::read_to_string(&settings).unwrap();
    assert_eq!(source, "# Mine\ntab-width = 5\nwrap-column = 90\n# na\n");
    assert_eq!(bench.cx.update(|cx| cx.settings().wrap_column), 90);
    assert_eq!(told(&bench), 1);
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

impl Bench {
    fn settings_window(&self) -> Option<WindowHandle<Preferences>> {
        let windows = self.cx.windows();
        windows.into_iter().find_map(|window| window.downcast())
    }
}

#[gpui::test]
fn the_settings_window_shows_everything(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    for section in Section::ALL {
        bench.open_settings(section);
    }
    let settings = bench.open_settings(Section::General);
    for text in ["tab", "line end", "nothing like this", ""] {
        bench.keys_in(settings, "ctrl-a cmd-a backspace");
        bench.cx.simulate_input(settings, text);
    }
    for _ in 0..40 {
        // One of the buttons closes the window where the app draws it itself.
        let settings = match bench.settings_window() {
            Some(window) => window.into(),
            None => bench.open_settings(Section::Editor),
        };
        bench.keys_in(settings, "tab");
        bench.keys_in(settings, "space");
        if bench.cx.windows().contains(&settings) {
            bench.keys_in(settings, "escape");
        }
    }
}

/// The same in the settings, where everything that is changed takes effect at
/// once.
fn wander_in_settings(bench: &mut Bench, steps: usize, pick: &dyn Fn(usize) -> usize) {
    const KEYS: &str = "escape enter tab tab shift-tab up down left right space backspace delete \
        home end pagedown ctrl-a cmd-a ctrl-shift-j cmd-shift-j ctrl-k f6 shift-f6 menu ctrl-enter";
    const TYPED: [&str; 8] = ["a", "tab", "line", "80, 100", "*.log", "é", "3", ","];
    let keys: Vec<&str> = KEYS.split_whitespace().collect();
    let is_heard = pick(2) == 0;
    for _ in 0..steps {
        let Some(settings) = bench.settings_window() else {
            bench.run(A::Settings);
            bench.find_window();
            continue;
        };
        let window = settings.into();
        bench.dress();
        let position = bench.somewhere(window, (880, 680), pick);
        match pick(12) {
            0..=3 => bench.press_any(window, pick),
            4 => {
                println!("click {position:?}");
                bench.click_in(window, position, MouseButton::Left, 1);
            }
            5 | 6 => {
                let key = keys[pick(keys.len())];
                println!("key {key}");
                bench.keys_in(window, key);
            }
            7 => {
                let text = TYPED[pick(TYPED.len())];
                println!("type {text:?}");
                bench.cx.simulate_input(window, text);
            }
            8 => {
                let section = Section::ALL[pick(Section::ALL.len())];
                println!("go to {section:?}");
                bench.cx.update(|cx| crate::preferences::open(section, cx));
            }
            9 => {
                let delta = point(px(0.0), px(pick(900) as f32 - 450.0));
                println!("scroll by {delta:?}");
                let mut cx = gpui::VisualTestContext::from_window(window, &bench.cx);
                cx.simulate_event(gpui::ScrollEvent {
                    position,
                    delta: gpui::ScrollDelta::Pixels(delta),
                    ..Default::default()
                });
            }
            10 if pick(2) == 0 => {
                let (width, height) = (740 + pick(700), 440 + pick(500));
                println!("resize to {width} x {height}");
                let size = size(px(width as f32), px(height as f32));
                bench.cx.simulate_window_resize(window, size);
            }
            10 => bench.run(A::NewNote),
            _ => bench.wait(100 + 100 * pick(8) as u64),
        }
        bench.answer(pick);
        bench.find_window();
        bench.check();
        if let Some(settings) = bench.settings_window() {
            let look = |this: &mut Preferences, window: &mut Window, cx: &mut Context<_>| {
                this.has_keyboard(window, cx) || question::is_open(window, cx)
            };
            let has_keyboard = settings.update(&mut bench.cx, look).unwrap();
            assert!(has_keyboard, "the keyboard is nowhere in the settings");
            let (mut faults, _) = bench.look_at(settings.into());
            if is_heard {
                faults.extend(bench.listen_to(settings.into()));
            }
            assert!(faults.is_empty(), "{faults:#?}");
        }
    }
}

/// What was set is what the file says.
fn check_settings(bench: &mut Bench) {
    bench.wait(3000);
    let settings = bench.cx.update(|cx| cx.settings());
    let file = bench.home.path().join("settings.toml");
    println!("{}", fs::read_to_string(&file).unwrap_or_default());
    let (read, problems) = inkr_core::settings::Settings::load(&file);
    // It may have been open in a tab, where anything can be written into it.
    // What makes no sense at all changes nothing.
    if problems.is_empty() || read != Default::default() {
        assert_eq!(*settings, read);
    }
}

#[gpui::test(iterations = 8)]
fn wandering_about_in_the_settings(cx: &mut TestAppContext) {
    let rng = cx.executor().rng();
    let mut bench = Bench::new(cx);
    let pick = move |count| rng.random_range(0..count);
    bench.pick_desktop(&pick);
    bench.open("main.rs");
    bench.run(A::SplitRight);
    wander_in_settings(&mut bench, 120, &pick);
    check_settings(&mut bench);
    assert_eq!(bench.cx.update(|cx| cx.state().problems.clone()), []);
    let settings = bench.cx.update(|cx| cx.settings());
    let bench = bench.restart();
    let restored = bench.cx.update(|cx| cx.settings());
    assert_eq!(*settings, *restored);
}

/// What a text is once it has been in a file: at its start this sign says how
/// the file is written.
fn as_read(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// What Inkr calls saved has to be in the file.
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
            let file = storage::load(path, Some(encoding)).unwrap();
            let text = buffer.document.text().to_string();
            assert_eq!(file.text.to_string(), as_read(&text), "{path:?}");
        }
    };
    bench.cx.update(check);
}

/// Someone who does not know what they are doing.
fn wander(bench: &mut Bench, steps: usize, pick: &dyn Fn(usize) -> usize) {
    const KEYS: &str = "escape enter tab shift-tab up down left right backspace delete home end \
        pageup pagedown shift-down shift-right shift-end alt-up alt-down space f3 \
        ctrl-d ctrl-z ctrl-a ctrl-x ctrl-v ctrl-s ctrl-f ctrl-p \
        cmd-d cmd-z cmd-a cmd-x cmd-v cmd-s cmd-f cmd-p \
        f6 f6 f6 shift-f6 menu ctrl-enter ctrl-shift-pageup ctrl-shift-pagedown";
    const TYPED: [&str; 14] = [
        "a", "fn ", "{", "}", "\"", "1,2", "é", " ", "- ", "na", "(", "漢", "\u{3000}", "👋🏽",
    ];
    let keys: Vec<&str> = KEYS.split_whitespace().collect();
    let odd = || -> String { (0..pick(60)).map(|_| ODD[pick(ODD.len())]).collect() };
    fs::write(bench.files.path().join("odd.py"), odd()).unwrap();
    // Whether somebody listens to the window.
    let is_heard = pick(2) == 0;
    let names = [
        "main.rs",
        "table.csv",
        "data.json",
        "prose.md",
        "empty.txt",
        "odd.py",
    ];
    let all: Vec<_> = commands().collect();
    for _ in 0..steps {
        let window = bench.window.into();
        // Some commands open the settings in front of it.
        bench.bring_to_front(window);
        bench.dress();
        bench.tabs();
        match pick(25) {
            0..=8 => {
                let entry = all[pick(all.len())];
                println!("command {}", entry.id);
                bench.act(entry.what.action());
            }
            22..=24 => bench.press_any(window, pick),
            9 | 10 => {
                let key = keys[pick(keys.len())];
                println!("key {key}");
                bench.keys_in(window, key);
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
                let place = bench.somewhere(window, (1200, 800), pick);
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
                    1 | 2 => fs::write(path, odd()).unwrap(),
                    _ => fs::write(path, format!("{}\n{CODE}", pick(1000))).unwrap(),
                }
            }
            18 => {
                let (width, height) = (420 + pick(1000), 300 + pick(700));
                println!("resize to {width} x {height}");
                let size = size(px(width as f32), px(height as f32));
                bench.cx.simulate_window_resize(window, size);
            }
            19 => {
                let from = bench.somewhere(window, (1200, 800), pick);
                let to = bench.somewhere(window, (1200, 800), pick);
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
                let place = bench.somewhere(window, (1200, 800), pick);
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
        let window = bench.window.into();
        let (mut faults, _) = bench.look_at(window);
        if is_heard {
            faults.extend(bench.listen_to(window));
        }
        assert!(faults.is_empty(), "{faults:#?}");
    }
}

/// Whatever it has come to, all of it is there again next time.
fn check_restart(mut bench: Bench) {
    // What others have changed has to be noticed first.
    bench.cx.update(|cx| {
        update_settings(cx, |settings| settings.check_for_changes = true);
    });
    bench.wait(5000);
    bench.decline();
    check_files(&mut bench);
    let comes_back = bench.cx.update(|cx| cx.settings().restore_windows);
    let unsaved = |cx: &mut App| -> Vec<(String, String)> {
        let all = cx.state().buffers.iter().filter_map(|it| it.upgrade());
        let all = all.filter(|buffer| buffer.read(cx).needs_saving());
        all.map(|buffer| {
            let buffer = buffer.read(cx);
            (
                buffer.name().to_string(),
                buffer.document.text().to_string(),
            )
        })
        .collect()
    };
    let unsaved = bench.cx.update(unsaved);
    let mut lost: Vec<_> = everything_open(&bench.cx).into_iter().flatten().collect();
    if !comes_back {
        // Then it is what is in no file yet, all in one window.
        lost = unsaved;
    }
    println!("restart");
    let mut bench = bench.restart();
    bench.wait(500);
    let mut gained: Vec<_> = everything_open(&bench.cx).into_iter().flatten().collect();
    lost.retain(|(name, text)| {
        // What was in no file comes back exactly as it was.
        let is_same = |other: &(String, String)| {
            other.0 == *name && (other.1 == *text || other.1 == as_read(text))
        };
        let same = gained.iter().position(is_same);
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
    let mut bench = Bench::new(cx);
    let folder = bench.files.path().to_owned();
    bench.run(A::OpenPath(folder));
    let pick = move |count| rng.random_range(0..count);
    bench.pick_desktop(&pick);
    wander(&mut bench, 150, &pick);
    check_restart(bench);
}

/// The same with settings that nobody would think of.
#[gpui::test(iterations = 12)]
fn wandering_about_with_other_settings(cx: &mut TestAppContext) {
    let rng = cx.executor().rng();
    let pick = move |count| rng.random_range(0..count);
    let mut bench = Bench::new(cx);
    bench.pick_desktop(&pick);
    bench.open("main.rs");
    for _ in 0..3 {
        wander_in_settings(&mut bench, 40, &pick);
        wander(&mut bench, 50, &pick);
    }
    check_settings(&mut bench);
    check_restart(bench);
}
