//! What is used every day: links, what was copied before, where to search, both
//! sides together, check marks in the menus, and recent files.

use std::ops::Range;

use gpui::{Hsla, Pixels, Point};
use jotnib_core::{selection::Selection, settings::Appearance};

use super::{super::results::Source, *};
use crate::{skin::ActiveSkin, state, ui::names::Place};

impl Bench {
    /// Where something in the text is on the screen.
    fn place_of_text(&mut self, text: &str) -> Point<Pixels> {
        let offset = self.text().find(text).expect("it is not in the text");
        let look = |view: &mut EditorView, _: &mut Window, _: &mut Context<EditorView>| {
            let frame = view.frame().expect("nothing is drawn").clone();
            let place = frame.place_of(offset).expect("it is not on the screen");
            place.center() + point(px(3.0), px(0.0))
        };
        self.with_view(look)
    }

    fn click_with(&mut self, position: Point<Pixels>, modifiers: Modifiers) {
        let mut cx = gpui::VisualTestContext::from_window(self.window.into(), &self.cx);
        cx.simulate_mouse_move(position, None, modifiers);
        cx.simulate_click(position, modifiers);
        self.settle();
    }

    fn carets(&mut self) -> Vec<Range<usize>> {
        self.with_view(|view, _, _| view.selections().iter().map(Selection::range).collect())
    }

    /// Counted from one.
    fn line_of_caret(&mut self) -> usize {
        self.with_view(|view, _, cx| {
            let caret = view.selections().primary().head;
            view.text(cx).line_of(caret) + 1
        })
    }

    fn path_of(&self, name: &str) -> PathBuf {
        self.files.path().join(name)
    }
}

#[gpui::test]
fn links_open_with_a_click(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.type_in("See https://example.com/a_(b)?c=1, or www.example.org.");
    bench.select(&[0..0]);
    let link = bench.place_of_text("example.com");
    bench.click_with(link, Modifiers::none());
    assert_eq!(bench.cx.opened_url(), None);
    let before = bench.carets();
    assert_ne!(before, [0..0], "a plain click only moves the caret");
    let secondary = bench.cx.update(|cx| Modifiers::secondary_key(cx));
    bench.click_with(link, secondary);
    let opened = bench.cx.opened_url();
    assert_eq!(opened.as_deref(), Some("https://example.com/a_(b)?c=1"));
    assert_eq!(bench.carets(), before);
    // Anywhere else it adds a caret, as ever.
    let word = bench.place_of_text("See");
    bench.click_with(word, secondary);
    assert_eq!(bench.carets().len(), 2);
    // By keyboard it is the one at the caret.
    let end = bench.text().len() - 1;
    bench.select(&[end..end]);
    bench.run(A::OpenLink);
    let opened = bench.cx.opened_url();
    assert_eq!(opened.as_deref(), Some("https://www.example.org"));
    bench.select(&[0..0]);
    bench.run(A::OpenLink);
    let message = said(&mut bench);
    let none = "There is no web address at the cursor";
    assert_eq!(message.as_deref(), Some(none));
}

#[gpui::test]
fn what_was_copied_before(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.type_in("one two three");
    for range in [0..3, 4..7, 8..13, 4..7] {
        bench.select(&[range]);
        bench.edit(Command::Copy);
    }
    bench.select(&[13..13]);
    bench.run(A::PasteFromHistory);
    // The newest is first, and nothing is there twice.
    bench.keys("down enter");
    assert_eq!(bench.text(), "one two threethree");
    // What was chosen is what is pasted from now on.
    bench.edit(Command::Paste);
    assert_eq!(bench.text(), "one two threethreethree");
    bench.run(A::PasteFromHistory);
    bench.type_in("on");
    bench.keys("enter");
    assert_eq!(bench.text(), "one two threethreethreeone");
}

impl Bench {
    fn active_name(&mut self) -> String {
        let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
            workspace.active_tab().unwrap().name(cx).to_string()
        };
        self.window.update(&mut self.cx, look).unwrap()
    }
}

/// What other apps and shortcuts of the system ask for.
#[gpui::test]
fn notes_from_outside(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let ask = |bench: &mut Bench, text: &str| {
        let text = text.to_owned();
        bench.cx.update(|cx| open_text(text, None, cx));
        bench.settle();
    };
    let count = |bench: &mut Bench| everything_open(&bench.cx).into_iter().flatten().count();
    // The empty note that is there is enough, however often it is asked for.
    ask(&mut bench, "");
    ask(&mut bench, "");
    assert_eq!(count(&mut bench), 1);
    ask(&mut bench, "from elsewhere");
    assert_eq!(count(&mut bench), 1);
    assert_eq!(bench.text(), "from elsewhere");
    // It is ready to write, wherever the keyboard was before.
    bench.run(A::ShowFiles);
    ask(&mut bench, "");
    bench.type_in("quick");
    assert_eq!(bench.text(), "quick");
    assert_eq!(count(&mut bench), 2);
    // One that something was written in and taken out of again is still someone's.
    bench.keys("backspace backspace backspace backspace backspace");
    ask(&mut bench, "");
    assert_eq!(count(&mut bench), 3);
}

/// The names of the documents that something was found in.
pub(super) fn found(bench: &mut Bench) -> Vec<String> {
    let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
        let groups = workspace.results.read(cx).groups.iter();
        groups.map(|group| group.name.to_string()).collect()
    };
    let mut names: Vec<String> = bench.window.update(&mut bench.cx, look).unwrap();
    names.sort();
    names
}

#[gpui::test]
fn places_to_search_in(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let folder = bench.files.path().join("inner");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("deep.txt"), "a needle here\n").unwrap();
    fs::write(bench.files.path().join("flat.txt"), "a needle there\n").unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("outside.txt"), "a needle outside\n").unwrap();
    bench.type_in("a needle in a note");
    // Without a folder it is about what is open.
    bench.run(A::FindInFiles);
    bench.type_in("needle");
    bench.keys("enter");
    bench.wait(300);
    assert_eq!(found(&mut bench), ["a needle in a note"]);
    // With one it is about the files in it, and not about notes.
    let files = bench.files.path().to_owned();
    bench.run(A::OpenPath(files));
    bench.press("Find All");
    bench.wait(300);
    assert_eq!(found(&mut bench), ["deep.txt", "flat.txt"]);
    bench.press("Search in");
    bench.press("Open Documents");
    bench.press("Find All");
    bench.wait(300);
    assert_eq!(found(&mut bench), ["a needle in a note"]);
    // Any other folder can be chosen, without opening it.
    bench.press("Search in");
    bench.press("Choose Folder…");
    let chosen = outside.path().to_owned();
    bench
        .cx
        .simulate_path_prompt_response(|_| Some(vec![chosen]));
    bench.settle();
    bench.press("Find All");
    bench.wait(300);
    assert_eq!(found(&mut bench), ["outside.txt"]);
}

/// The row at the top of each side.
fn tops(bench: &mut Bench) -> [f64; 2] {
    let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
        let views = workspace.both_views(cx).expect("it is not split");
        views.map(|view| view.read(cx).position().row)
    };
    bench.window.update(&mut bench.cx, look).unwrap()
}

#[gpui::test]
fn both_sides_together(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let lines = |count: usize| {
        (0..count)
            .map(|n| format!("line {n}\n"))
            .collect::<String>()
    };
    fs::write(bench.files.path().join("long.txt"), lines(900)).unwrap();
    fs::write(bench.files.path().join("short.txt"), lines(300)).unwrap();
    bench.run(A::ScrollTogether);
    assert_eq!(said(&mut bench).as_deref(), Some("The page is not split"));
    bench.open("long.txt");
    bench.run(A::SplitRight);
    bench.open("short.txt");
    let go_to = |bench: &mut Bench, row: f64| {
        let scroll = |view: &mut EditorView, _: &mut Window, cx: &mut Context<EditorView>| {
            let line = f32::from(view.frame().unwrap().line_height);
            let by = (row - view.position().row) as f32 * line;
            view.scroll_by(0.0, by, cx);
        };
        bench.with_view(scroll);
        bench.settle();
    };
    // The right side is ten rows further down.
    go_to(&mut bench, 10.0);
    assert_eq!(tops(&mut bench), [0.0, 10.0]);
    bench.run(A::ScrollTogether);
    go_to(&mut bench, 50.0);
    assert_eq!(tops(&mut bench), [40.0, 50.0]);
    // The longer one goes on alone, and they meet again on the way back.
    bench.run(A::OtherSide);
    go_to(&mut bench, 700.0);
    let [left, right] = tops(&mut bench);
    assert!(left == 700.0 && (200.0..300.0).contains(&right), "{right}");
    go_to(&mut bench, 100.0);
    assert_eq!(tops(&mut bench), [100.0, 110.0]);
    go_to(&mut bench, 0.0);
    assert_eq!(tops(&mut bench), [0.0, 10.0]);
    bench.run(A::ScrollTogether);
    go_to(&mut bench, 30.0);
    assert_eq!(tops(&mut bench), [30.0, 10.0]);
}

#[gpui::test]
fn check_marks_say_what_is_on(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    let front = |_: &mut Workspace, window: &mut Window, _: &mut Context<Workspace>| {
        window.activate_window();
    };
    bench.window.update(&mut bench.cx, front).unwrap();
    bench.settle();
    let is_on =
        |bench: &mut Bench, id: &str| bench.cx.update(|cx| cx.state().switched_on.contains(&id));
    for (command, id) in [
        (A::ToggleWrap, "toggle-wrap"),
        (A::ToggleInvisibles, "toggle-invisibles"),
        (A::ToggleReadOnly, "toggle-read-only"),
        (A::ToggleSidebar, "toggle-sidebar"),
    ] {
        let before = is_on(&mut bench, id);
        bench.run(command.clone());
        assert_eq!(is_on(&mut bench, id), !before, "{id} was {before}");
        bench.run(command);
        assert_eq!(is_on(&mut bench, id), before, "{id}");
    }
    // They are about the document in front.
    bench.run(A::ToggleReadOnly);
    bench.open("prose.md");
    assert!(!is_on(&mut bench, "toggle-read-only"));
    bench.open("main.rs");
    assert!(is_on(&mut bench, "toggle-read-only"));
}

#[gpui::test]
fn recent_files(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    for number in 0..15 {
        let name = format!("file {number}.txt");
        fs::write(bench.files.path().join(&name), "text").unwrap();
        bench.open(&name);
    }
    bench.open("file 9.txt");
    let recent = |bench: &mut Bench| -> Vec<String> {
        let name = |line: MenuLine| match line {
            MenuLine::Item { title, .. } => title.rsplit(['/', '\\']).next().unwrap().to_owned(),
            _ => "-".to_owned(),
        };
        let lines = bench.cx.update(|cx| recent_lines(cx));
        lines.into_iter().map(name).collect()
    };
    let names = recent(&mut bench);
    assert_eq!(names.len(), 12);
    assert_eq!(names[..3], ["file 9.txt", "file 14.txt", "file 13.txt"]);
    // One that is gone leaves the list when it is asked for.
    bench.run(A::CloseAllTabs);
    fs::remove_file(bench.files.path().join("file 13.txt")).unwrap();
    bench.open("file 13.txt");
    bench.settle();
    assert!(!recent(&mut bench).contains(&"file 13.txt".to_owned()));
}

#[gpui::test]
fn more_tabs_than_fit(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    for number in 0..12 {
        let name = format!("file {number}.txt");
        fs::write(bench.files.path().join(&name), "text").unwrap();
        bench.open(&name);
    }
    bench
        .cx
        .simulate_window_resize(bench.window.into(), size(px(700.0), px(500.0)));
    bench.settle();
    let window = bench.window.into();
    let is_there = |bench: &mut Bench, name: &str| bench.place_of(name, window).is_some();
    // The last one is active, so there are more before it, and none after it.
    assert!(is_there(&mut bench, "Earlier Tabs"));
    assert!(!is_there(&mut bench, "Later Tabs"));
    for _ in 0..12 {
        if is_there(&mut bench, "Earlier Tabs") {
            bench.press("Earlier Tabs");
        }
    }
    assert!(!is_there(&mut bench, "Earlier Tabs"));
    assert!(is_there(&mut bench, "Later Tabs"));
    assert!(is_there(&mut bench, "Close file 0.txt"));
    // Looking at the others is all it does.
    assert_eq!(bench.active_name(), "file 11.txt");
    bench.press("Later Tabs");
    assert!(is_there(&mut bench, "Earlier Tabs"));
    assert_eq!(bench.active_name(), "file 11.txt");
    // Whichever way they are gone through, all of the active one is in view.
    for command in [A::PreviousTab, A::NextTab] {
        for _ in 0..12 {
            bench.run(command.clone());
            let (faults, _) = bench.look_at(window);
            assert!(faults.is_empty(), "{}: {faults:?}", bench.active_name());
        }
    }
}

#[gpui::test]
fn a_filter_without_a_match(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    bench.run(A::Find);
    bench.type_in("nothing like this");
    bench.press("Show Only Matching Lines");
    let rows = |bench: &mut Bench| bench.with_view(|view, _, _| view.frame().unwrap().rows.len());
    assert_eq!(rows(&mut bench), 0);
    assert_eq!(bench.text(), CODE);
    bench.press("Show Only Matching Lines");
    assert!(rows(&mut bench) > 5);
}

/// Where a filter leaves nothing, there is nothing to scroll either.
#[gpui::test]
fn a_filter_that_hides_everything(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    bench.edit(Command::Insert("wide ".repeat(200)));
    let scrolls = |bench: &mut Bench| {
        bench.wait(500);
        bench.with_view(|view, _, _| view.frame().unwrap().widest_scroll > 0.0)
    };
    assert!(scrolls(&mut bench));
    bench.run(A::FilterLines);
    bench.type_in("nowhere to be found");
    assert!(!scrolls(&mut bench));
    bench.keys("escape");
    assert!(scrolls(&mut bench));
}

/// The sides of a comparison stay line by line next to each other, whatever was
/// filtered before.
#[gpui::test]
fn no_filter_in_a_comparison(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("prose.md");
    bench.edit(Command::Insert("one more word\n".into()));
    let rows = |bench: &mut Bench| {
        bench.wait(500);
        bench.with_view(|view, _, _| view.frame().unwrap().rows.len())
    };
    let all = rows(&mut bench);
    bench.run(A::Find);
    bench.type_in("word");
    bench.press("Show Only Matching Lines");
    let some = rows(&mut bench);
    assert!(some < all, "{some} of {all}");
    bench.run(A::CompareWithSaved);
    let compared = rows(&mut bench);
    assert!(compared >= all, "{compared} of {all}");
    bench.run(A::FilterLines);
    assert_eq!(rows(&mut bench), compared);
    assert_eq!(
        said(&mut bench).as_deref(),
        Some("Lines cannot be hidden in a comparison")
    );
    bench.run(A::CloseTab);
    assert_eq!(rows(&mut bench), some);
}

/// What the bar counts is what its commands work with, whatever is selected at
/// the moment: everywhere, or only where the search was narrowed down to.
#[gpui::test]
fn the_find_bar_means_what_it_counts(cx: &mut TestAppContext) {
    const TEXT: &str = "level 1\nlevel 2\nother 3\nlevel 4\nother 5\nlevel 6\n";
    let mut bench = Bench::new(cx);
    std::fs::write(bench.path_of("levels.txt"), TEXT).unwrap();
    bench.open("levels.txt");
    bench.run(A::Find);
    bench.type_in("level");
    bench.wait(300);
    // The first one that was found is selected by now.
    assert_eq!(bench.carets(), [0..5]);
    bench.keys("alt-enter");
    assert_eq!(bench.carets(), [0..5, 8..13, 24..29, 40..45]);

    let middle = 8..32;
    let mut menu = |name: &str| {
        // Several lines are where to look rather than what to look for.
        bench.select(std::slice::from_ref(&middle));
        bench.run(A::Find);
        bench.type_in("level");
        bench.wait(300);
        assert_eq!(bench.carets(), [8..13]);
        match name {
            "enter" => bench.keys("alt-enter"),
            name => {
                bench.press("More");
                bench.press(name);
            }
        }
        bench.settle();
        let now = (bench.text(), bench.carets());
        bench.run(A::Find);
        bench.keys("escape");
        bench.edit(Command::Undo);
        assert_eq!(bench.text(), TEXT);
        now
    };
    assert_eq!(menu("enter").1, [8..13, 24..29]);
    let (left, _) = menu("Delete Matching Lines");
    assert_eq!(left, "level 1\nother 3\nother 5\nlevel 6\n");
    let (left, _) = menu("Keep Only Matching Lines");
    assert_eq!(left, "level 1\nlevel 2\nlevel 4\nother 5\nlevel 6\n");
    // What only looks at the text leaves the match that was found selected.
    assert_eq!(menu("Bookmark Matching Lines").1, [8..13]);
    let bookmarks = bench.with_view(|view, _, cx| {
        let document = &view.buffer.read(cx).document;
        document.bookmarks().collect::<Vec<_>>()
    });
    assert_eq!(bookmarks, [1, 3]);

    // A pen marks all of them, and takes off what it has marked.
    let marks = |bench: &mut Bench| {
        bench.with_view(|view, _, cx| {
            let document = &view.buffer.read(cx).document;
            let starts = document.marks().iter().map(|mark| mark.range.start);
            starts.collect::<Vec<_>>()
        })
    };
    let (yellow, name) = (Command::ToggleMark(0), "Highlight all matches in yellow");
    bench.select(&[16..21]);
    bench.edit(yellow);
    bench.select(&[0..0]);
    // There is only room for the pens in a wide window.
    let size = gpui::size(px(1500.0), px(800.0));
    bench.cx.simulate_window_resize(bench.window.into(), size);
    bench.settle();
    bench.run(A::Find);
    bench.type_in("level");
    bench.wait(300);
    bench.press(name);
    assert_eq!(marks(&mut bench), [0, 8, 16, 24, 40]);
    bench.press(name);
    assert_eq!(marks(&mut bench), [16]);
    bench.keys("escape");
}

/// A quick hand leaves the window from the middle of it. What was under the
/// pointer must not stay lit up then, with its tooltip.
#[gpui::test]
fn nothing_stays_under_a_pointer_that_left(cx: &mut TestAppContext) {
    use crate::ui::tests::TOOLTIPS;
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    let window = bench.window.into();
    let settings = bench.open_settings(Section::Appearance);
    let tooltips = |bench: &mut Bench| {
        TOOLTIPS.take();
        bench.places(window);
        TOOLTIPS.take()
    };
    let leave = |bench: &mut Bench, window, pressed_button| {
        let mut cx = gpui::VisualTestContext::from_window(window, &bench.cx);
        cx.simulate_event(gpui::MouseExitEvent {
            position: point(px(-3.0), px(20.0)),
            pressed_button,
            modifiers: Modifiers::none(),
        });
        bench.settle();
    };
    let button = bench.place_of("Split Side by Side", window).unwrap();
    let mut main = gpui::VisualTestContext::from_window(window, &bench.cx);
    main.simulate_mouse_move(button.center(), None, Modifiers::none());
    bench.wait(700);
    assert_eq!(tooltips(&mut bench), 1);
    // While something is dragged, the movements go on outside.
    leave(&mut bench, window, Some(MouseButton::Left));
    assert_eq!(tooltips(&mut bench), 1);
    leave(&mut bench, window, None);
    assert_eq!(tooltips(&mut bench), 0);

    let mut other = gpui::VisualTestContext::from_window(settings, &bench.cx);
    other.simulate_mouse_move(point(px(300.0), px(300.0)), None, Modifiers::none());
    leave(&mut bench, settings, None);
    let pointer = |_: gpui::AnyView, window: &mut Window, _: &mut App| window.mouse_position();
    let pointer = bench.cx.update_window(settings, pointer).unwrap();
    assert!(pointer.x < px(0.0), "{pointer:?}");
}

/// Going somewhere must not leave half a row at the top.
#[gpui::test]
fn a_jump_ends_with_a_whole_row(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let lines: String = (1..=400).map(|line| format!("line {line}\n")).collect();
    std::fs::write(bench.path_of("long.txt"), lines).unwrap();
    bench.open("long.txt");
    let top = |bench: &mut Bench, place: &str| {
        bench.run(A::GoToLine);
        bench.type_in(place);
        bench.keys("enter");
        bench.with_view(|view, _, _| {
            let frame = view.frame().expect("nothing is drawn").clone();
            let top = frame.text_bounds.top() - px(0.5);
            let whole = frame.rows.iter().find(|row| row.y >= top);
            let whole = whole.expect("there are rows");
            (whole.row.line, whole.y - frame.text_bounds.top())
        })
    };
    for past_end in [true, false] {
        bench.cx.update(|cx| {
            state::update_settings(cx, |settings| settings.scroll_past_end = past_end);
        });
        for line in [200, 100, 90, 390, 40, 398, 50] {
            let (first, above) = top(&mut bench, &line.to_string());
            assert!(above < px(1.0), "{above:?} above line {first} after {line}");
            assert!(first < line && line <= first + 50, "{first} for {line}");
        }
        // At the end it is the last row that has to be a whole one.
        top(&mut bench, "401");
        bench.with_view(|view, _, _| {
            let frame = view.frame().expect("nothing is drawn").clone();
            let last = frame.rows.last().expect("there are rows");
            let bottom = last.y + frame.line_height;
            assert_eq!(last.row.line, 400);
            assert!(bottom <= frame.text_bounds.bottom() + px(0.5), "{bottom:?}");
        });
        for line in 2..60 {
            // At the start there is a little room above the text.
            let (first, above) = top(&mut bench, "1");
            assert!(first == 0 && above > px(2.0), "{first} {above:?}");
            let (first, above) = top(&mut bench, &line.to_string());
            assert!(first < line, "{first} for {line}");
            let is_whole = (first == 0) == (above > px(2.0)) || above < px(1.0);
            assert!(is_whole, "{above:?} above line {first} after {line}");
        }
    }
}

#[gpui::test]
fn tabs_go_where_they_are_dropped(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    for name in ["main.rs", "prose.md", "data.json"] {
        bench.open(name);
    }
    let mut drag = |name: &str, to: &str, along: f32| {
        let window = bench.window.into();
        // The sidebar has the same names.
        let places = bench.places(window);
        let place = |name: &str| {
            let is_it = |place: &&Place| place.name == name && place.bounds.bottom() <= px(44.0);
            places.iter().find(is_it).expect("there is a tab").bounds
        };
        let from = place(name);
        let from = point(from.left() + px(20.0), from.center().y);
        let to = place(to);
        let to = point(to.left() + to.size.width * along, to.center().y);
        let (left, none) = (MouseButton::Left, Modifiers::none());
        let mut cx = gpui::VisualTestContext::from_window(window, &bench.cx);
        cx.simulate_mouse_move(from, None, none);
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(from + (to - from) * 0.5, left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.simulate_mouse_up(to, left, none);
        bench.settle();
        let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
            let names = workspace.tabs.iter().map(|tab| tab.name(cx).to_string());
            names.collect::<Vec<_>>().join(" ")
        };
        bench.window.update(&mut bench.cx, look).unwrap()
    };
    // Neighbours change places, wherever on the other one it is dropped.
    assert_eq!(
        drag("main.rs", "prose.md", 0.2),
        "prose.md main.rs data.json"
    );
    assert_eq!(
        drag("main.rs", "prose.md", 0.8),
        "main.rs prose.md data.json"
    );
    assert_eq!(
        drag("main.rs", "data.json", 0.5),
        "prose.md data.json main.rs"
    );
    assert_eq!(
        drag("main.rs", "prose.md", 0.5),
        "main.rs prose.md data.json"
    );
    // Nothing happens where it is already.
    assert_eq!(
        drag("main.rs", "main.rs", 0.6),
        "main.rs prose.md data.json"
    );
    assert_eq!(
        drag("main.rs", "New Note", 2.5),
        "prose.md data.json main.rs"
    );
}

/// A submenu must not open right under the pointer.
#[gpui::test]
fn submenus_open_beside_their_menu(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    let window = bench.window.into();
    for width in [420.0, 500.0, 640.0, 822.0, 1200.0] {
        let size = size(px(width), px(500.0));
        bench.cx.simulate_window_resize(window, size);
        bench.settle();
        bench.run(A::Find);
        bench.press("More");
        let line = bench.place_of("Highlight Matches", window).unwrap();
        let mut cx = gpui::VisualTestContext::from_window(window, &bench.cx);
        cx.simulate_mouse_move(line.center(), None, Modifiers::none());
        bench.settle();
        let yellow = bench.place_of("Yellow", window).expect("it is not open");
        let orange = bench.place_of("Orange", window).unwrap();
        let list = yellow.union(&orange);
        assert!(!list.contains(&line.center()), "{width}: {list:?}");
        assert!(
            list.left() >= px(8.0) && list.right() <= px(width - 8.0),
            "{width}"
        );
        // There is room at one side of the menu from here on.
        if width > 600.0 {
            assert!(
                list.intersect(&line).is_empty(),
                "{width}: {list:?} {line:?}"
            );
        }
        bench.keys("escape escape escape");
    }
}

/// What each side of the page shows.
fn sides(bench: &mut Bench) -> Vec<String> {
    let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
        let name = |pane: &super::super::Pane| {
            let tab = workspace.tab(pane.tab.expect("an empty side")).unwrap();
            tab.spoken_name(cx)
        };
        workspace.panes.iter().map(name).collect()
    };
    bench.window.update(&mut bench.cx, look).unwrap()
}

#[gpui::test]
fn a_comparison_has_one_place(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let comparison = "Saved file compared with main.rs";
    bench.open("main.rs");
    bench.run(A::CompareWithSaved);
    bench.open("prose.md");
    // Next to it comes the text it is about, and not the same once more.
    bench.run(A::Tab(2));
    assert_eq!(sides(&mut bench), [comparison]);
    bench.run(A::SplitRight);
    assert_eq!(sides(&mut bench), [comparison, "main.rs"]);
    assert_eq!(bench.active_name(), "main.rs");
    // Stepping through the tabs leaves it where it is.
    let way: Vec<String> = (0..3)
        .map(|_| {
            bench.run(A::NextTab);
            bench.active_name()
        })
        .collect();
    assert_eq!(way, ["prose.md", "main.rs", "prose.md"]);
    // Choosing its tab goes there.
    bench.run(A::Tab(2));
    assert_eq!(sides(&mut bench), [comparison, "prose.md"]);
    bench.type_in("x");
    assert!(bench.text().contains("xuse std::io"), "{}", bench.text());
    bench.edit(Command::Undo);
    // A side whose text is closed does not show it as well.
    bench.run(A::OtherSide);
    assert_eq!(bench.active_name(), "prose.md");
    bench.run(A::CloseTab);
    assert_eq!(sides(&mut bench), [comparison, "main.rs"]);
    // Without the text there is nothing to compare, and nothing left at all.
    bench.run(A::CloseTab);
    assert_eq!(bench.names(), [""; 0]);
}

/// Both texts of the comparison in front.
fn compared(bench: &mut Bench) -> [String; 2] {
    let texts = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
        let tab = workspace.active_tab().expect("nothing is open");
        let Content::Compare(view) = &tab.content else {
            panic!("it is no comparison");
        };
        let sides = view.read(cx).sides();
        sides
            .each_ref()
            .map(|side| side.read(cx).text(cx).to_string())
    };
    bench.window.update(&mut bench.cx, texts).unwrap()
}

/// Whatever is done to one side or the other, and however quickly: lines that
/// are the same are next to each other, and a difference that is carried over
/// is the one that is there.
#[gpui::test(iterations = 30)]
fn differences_follow_every_edit(cx: &mut TestAppContext) {
    const LINES: [&str; 6] = ["a\n", "b\n", "\n", "  c\n", "C\n", "d"];
    let rng = cx.executor().rng();
    let pick = move |count: usize| rng.random_range(0..count);
    let mut bench = Bench::new(cx);
    let folder = bench.files.path().to_owned();
    for name in ["left.txt", "right.txt"] {
        let text: String = (0..pick(30)).map(|_| LINES[pick(6)]).collect();
        fs::write(folder.join(name), text).unwrap();
        bench.open(name);
    }
    bench.run(A::CompareWithFile);
    let left = folder.join("left.txt");
    bench
        .cx
        .simulate_path_prompt_response(|_| Some(vec![left.clone()]));
    bench.settle();
    for _ in 0..60 {
        match pick(10) {
            0 => bench.run(A::OtherSide),
            1 => bench.run(A::UseLeftSide),
            2 => bench.run(A::UseRightSide),
            3 => bench.wait(100 * pick(5) as u64),
            4 => bench.edit(Command::Undo),
            5 | 6 => {
                let length = bench.text().len();
                let (start, end) = (pick(length + 1), pick(length + 1));
                bench.select(&[start.min(end)..start.max(end).min(start.min(end) + 9)]);
            }
            _ => bench.edit(Command::Insert(LINES[pick(6)].into())),
        }
        bench.check();
    }
    // One after the other, as quickly as a key can be pressed.
    let before = compared(&mut bench);
    for _ in 0..100 {
        bench.edit(Command::Move(Motion::NextChange));
        bench.run(A::UseLeftSide);
        bench.check();
    }
    let [left, right] = compared(&mut bench);
    assert_eq!(left, before[0]);
    assert_eq!(right, left);
}

/// What the form for searching in files asks before it replaces.
fn asked(bench: &mut Bench) -> (String, String) {
    bench.wait(300);
    bench.cx.pending_prompt().expect("there is no question")
}

/// How many matches are listed, and whether there are still more to come.
pub(super) fn listed(bench: &mut Bench) -> (usize, bool) {
    let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
        let results = workspace.results.read(cx);
        (results.matches(), results.is_running)
    };
    bench.window.update(&mut bench.cx, look).unwrap()
}

/// Nothing is replaced but what the form asks for, even if more is listed, or
/// something else.
#[gpui::test]
fn replacing_in_files(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let files = bench.files.path().to_owned();
    for name in ["a.txt", "b.md", "c.md"] {
        fs::write(files.join(name), "a needle\nand a needle\n").unwrap();
    }
    let read = |name: &str| fs::read_to_string(files.join(name)).unwrap();
    let (before, after) = ("a needle\nand a needle\n", "a pin\nand a pin\n");
    bench.run(A::OpenPath(files.clone()));
    bench.run(A::FindInFiles);
    bench.type_in("needle");
    bench.press("Find All");
    bench.wait(300);
    assert_eq!(found(&mut bench), ["a.txt", "b.md", "c.md"]);
    // From now on it is only about some of them, and not looked for again. The
    // switches come after the first field.
    bench.keys("tab tab tab tab");
    bench.type_in("pin");
    bench.keys("tab");
    bench.type_in("*.md");
    bench.press("Replace All…");
    let (title, about) = asked(&mut bench);
    assert_eq!(title, "Replace 4 matches in 2 documents?");
    assert!(about.starts_with("“needle” becomes “pin”. "), "{about}");
    assert_eq!(found(&mut bench), ["b.md", "c.md"]);
    bench.cx.simulate_prompt_answer("Cancel");
    bench.wait(300);
    assert_eq!(read("b.md"), before);

    // Another list does not count, whatever is in it.
    bench.open("c.md");
    bench.run(A::Find);
    bench.type_in("and");
    bench.run(A::FindAll);
    bench.wait(300);
    assert_eq!(found(&mut bench), ["c.md"]);
    bench.press("Replace All…");
    assert_eq!(asked(&mut bench).0, "Replace 4 matches in 2 documents?");
    // A folder can have more than one name.
    let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
        let groups = &workspace.results.read(cx).groups;
        let group = groups.iter().find(|group| group.name == "b.md").unwrap();
        match &group.source {
            Source::File(path) => path.clone(),
            Source::Note(_) => panic!("it is a file"),
        }
    };
    let listed_as = bench.window.update(&mut bench.cx, look).unwrap();
    bench.cx.simulate_prompt_answer("Replace All");
    bench.wait(300);
    assert_eq!(said(&mut bench).as_deref(), Some("Replaced 4 matches"));
    // What is open can still be undone, and for the other there is a copy.
    assert_eq!(bench.text(), after);
    assert_eq!(
        [read("a.txt"), read("b.md"), read("c.md")],
        [before, after, before]
    );
    let older = |cx: &mut gpui::App| cx.state().versions.list(&listed_as);
    let older = bench.cx.update(older);
    assert_eq!(older.len(), 1);
    assert_eq!(fs::read_to_string(&older[0].path).unwrap(), before);
    bench.with_view(|view, window, cx| view.run(&Command::Undo, window, cx));
    assert_eq!(bench.text(), before);
}

/// Only the last search fills the list, however many are going on.
#[gpui::test(iterations = 20)]
fn one_list_for_every_search(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let files = bench.files.path().to_owned();
    for index in 0..8 {
        fs::write(files.join(format!("{index}.txt")), "needle needle").unwrap();
    }
    bench.run(A::OpenPath(files));
    bench.note("one needle");
    bench.run(A::Find);
    bench.type_in("needle");
    let steps = bench.cx.executor().rng().random_range(0..12);
    bench.run(A::FindInFiles);
    bench.type_in("needle");
    let (window, cx) = (bench.window, &mut bench.cx);
    let act = |cx: &mut TestAppContext, command: A| {
        let action = Box::new(Do(command));
        let act = |_: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            window.dispatch_action(action, cx);
        };
        window.update(cx, act).unwrap();
    };
    // Each is asked for before the one before it is done.
    cx.simulate_keystrokes(*window, "enter");
    (0..steps).for_each(|_| {
        cx.executor().tick();
    });
    act(cx, A::FindAll);
    act(cx, A::FindAll);
    bench.wait(500);
    assert_eq!(listed(&mut bench), (1, false));
    // The form is ready for the next one.
    bench.run(A::FindInFiles);
    bench.keys("enter");
    bench.wait(300);
    assert_eq!(listed(&mut bench), (16, false));
}

fn wish(path: PathBuf, line: Option<usize>) -> Wish {
    Wish {
        then: line.map(|line| GoTo::Line(line, 1)),
        ..Wish::from(path)
    }
}

/// Reading several files takes as long as it takes, in any order.
#[gpui::test(iterations = 30)]
fn files_come_in_the_order_of_asking(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let paths = ["main.rs", "data.json", "prose.md", "table.csv", "empty.txt"];
    let [main, data, prose, table, empty] = paths.map(|name| bench.path_of(name));
    // Into a window with an empty note, which makes room for them.
    let wishes = vec![
        wish(main, Some(3)),
        wish(data, None),
        wish(prose.clone(), Some(2)),
    ];
    bench.cx.update(|cx| open_from_outside(wishes, cx));
    bench.settle();
    assert_eq!(bench.names(), ["main.rs", "data.json", "prose.md"]);
    assert_eq!(bench.active_name(), "prose.md");
    assert_eq!(bench.line_of_caret(), 2);
    // One that was overtaken knows where to go as well.
    bench.run(A::Tab(1));
    assert_eq!(bench.active_name(), "main.rs");
    assert_eq!(bench.line_of_caret(), 3);

    // The new ones stay together behind the active one. Another is open already,
    // and may have been asked for by way of a link.
    let prose = other_name_of(prose);
    let wishes = [table, prose, empty].map(|path| wish(path, None));
    bench.cx.update(|cx| open_from_outside(wishes.into(), cx));
    bench.settle();
    let order = ["main.rs", "table.csv", "empty.txt", "data.json", "prose.md"];
    assert_eq!(bench.names(), order);
    assert_eq!(bench.active_name(), "empty.txt");
}

/// The same file through a link to its folder.
#[cfg(unix)]
fn other_name_of(path: PathBuf) -> PathBuf {
    let folder = path.parent().unwrap();
    let link = folder.join("link");
    std::os::unix::fs::symlink(folder, &link).unwrap();
    link.join(path.file_name().unwrap())
}

#[cfg(not(unix))]
fn other_name_of(path: PathBuf) -> PathBuf {
    path
}

/// Files that are only looked at, one after the other, faster than they can be
/// read.
#[gpui::test(iterations = 30)]
fn the_last_one_looked_at_is_shown(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.type_in("something");
    let look = |bench: &mut Bench, name: &str, line: usize| {
        let path = bench.path_of(name);
        let then = Some(GoTo::Line(line, 1));
        let look = |workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            workspace.open_path_as(path, then, true, window, cx);
        };
        bench.window.update(&mut bench.cx, look).unwrap();
    };
    look(&mut bench, "main.rs", 2);
    look(&mut bench, "data.json", 1);
    look(&mut bench, "prose.md", 1);
    look(&mut bench, "prose.md", 3);
    bench.settle();
    assert_eq!(bench.names().len(), 2, "{:?}", bench.names());
    assert_eq!(bench.active_name(), "prose.md");
    assert_eq!(bench.line_of_caret(), 3);
}

/// Someone who goes on meanwhile is not pulled back.
#[gpui::test(iterations = 30)]
fn a_slow_file_does_not_get_in_the_way(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    bench.open("prose.md");
    let path = bench.path_of("data.json");
    let open = |workspace: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
        workspace.open_path(path, None, window, cx);
        workspace.activate(workspace.tabs[0].id, window, cx);
    };
    bench.window.update(&mut bench.cx, open).unwrap();
    bench.settle();
    assert_eq!(bench.names(), ["main.rs", "prose.md", "data.json"]);
    assert_eq!(bench.active_name(), "main.rs");
}

/// What is told at the bottom of the window, one thing after the other.
fn told(bench: &Bench) -> Vec<String> {
    let problems = bench.cx.update(|cx| cx.state().problems.clone());
    let all = problems.iter().flat_map(|problem| &problem.what);
    all.map(ToString::to_string).collect()
}

#[gpui::test]
fn wrong_names_in_the_settings_are_told(cx: &mut TestAppContext) {
    let bench = Bench::new(cx);
    let settings = bench.home.path().join("settings.toml");
    let source = "# Mine\n\
        dark-theme = 'Inkk'\n\
        light-theme = 'legal pad'\n\
        encoding = 'UTF-9'\n\
        line-ending = 'LFCR'\n\
        font-size = 'big'\n\
        [languages.pyhton]\n\
        tab-width = 2\n\
        [languages.js]\n\
        tab-width = 2\n\
        [file-types]\n\
        '*.conf' = 'nginks'\n\
        '*.cfg' = 'ini'\n\
        [shortcuts]\n\
        sort-line = 'cmd-alt-s'\n\
        'macro:Tidy' = 'ctrl-alt-t'\n\
        undo = 'hello-world'\n";
    fs::write(&settings, source).unwrap();
    let mut bench = bench.restart();
    let expected = [
        "Line 2: There is no theme called “Inkk”. Did you mean “Ink”?",
        "Line 4: There is no encoding called “UTF-9”",
        "Line 5: “line-ending” can be “LF”, “CRLF” or “CR”",
        "Line 6: “font-size” has to be a number",
        "Line 7: There is no language called “pyhton”. Did you mean “python”?",
        "Line 9: There is no language called “js”. Did you mean “javascript”?",
        "Line 12: There is no language called “nginks”. Did you mean “nginx”?",
        "Line 15: There is no command called “sort-line”. Did you mean “sort-lines”?",
        "Line 17: “hello-world” is not a shortcut, so “Undo” has none",
    ];
    assert_eq!(told(&bench), expected);

    // The file opens where the first of them is.
    bench.press("Open File");
    bench.wait(500);
    let start = source.find("dark-theme").unwrap();
    assert_eq!(bench.carets(), [start..start]);
}

#[gpui::test(iterations = 10)]
fn a_language_that_was_chosen_comes_back(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let text = "/* one\n  {two\n*/\nfn main() {\n  \"x\n  /* y\"\n}\n";
    fs::write(bench.files.path().join("notes.txt"), text).unwrap();
    bench.open("notes.txt");
    bench.run(A::ChooseLanguage);
    bench.type_in("Rust");
    bench.keys("enter");
    bench.wait(3000);
    bench.check();
    // While another one is in front, nobody asks for its colors.
    bench.open("prose.md");
    bench.wait(3000);
    let mut bench = bench.restart();
    bench.wait(500);
    bench.check();
    bench.open("notes.txt");
    let language = bench.with_view(|view, _, cx| {
        let document = &view.buffer.read(cx).document;
        document.language().id.clone()
    });
    assert_eq!(language, "rust");
    bench.check();
}

impl Bench {
    /// Writes a file into the folder for settings.
    fn write_own(&self, name: &str, source: &str) {
        let path = self.home.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }

    fn language(&mut self) -> String {
        self.with_view(|view, _, cx| {
            let document = &view.buffer.read(cx).document;
            document.language().id.clone()
        })
    }

    /// The colors of a word on a page and of the page.
    fn colors(&self) -> (Hsla, Hsla) {
        self.cx.update(|cx| {
            let skin = cx.skin();
            (
                skin.look(jotnib_core::syntax::Style::Keyword).color,
                skin.sheet,
            )
        })
    }
}

#[gpui::test]
fn a_theme_follows_its_file(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.cx.update(|cx| {
        state::update_settings(cx, |settings| {
            settings.appearance = Appearance::Dark;
            settings.dark_theme = "Evening".into();
        });
    });
    bench.open("main.rs");
    bench.wait(1500);
    let ink = bench.colors();
    let theme = "There is no theme called “Evening”";
    assert_eq!(told(&bench), [format!("Line 2: {theme}")]);

    // It is there as soon as it is written, and nothing is wrong any more.
    let source = "name = 'Evening'\nbased-on = 'Ink'\n[colors]\nsheet = '#102030'\n";
    bench.write_own("themes/evening.toml", source);
    bench.wait(1500);
    assert_eq!(told(&bench), [""; 0]);
    assert_eq!(bench.colors().0, ink.0);
    assert_eq!(
        bench.colors().1,
        crate::skin::hsla("#102030".parse().unwrap())
    );

    // With a mistake in it, it stays as it was.
    bench.write_own("themes/evening.toml", &source.replace("#102030", "#10203"));
    bench.wait(1500);
    let mistake = "Line 4: “#10203” is not a color. Write it like #1F4FD8";
    assert_eq!(told(&bench), [mistake]);
    assert_eq!(
        bench.colors().1,
        crate::skin::hsla("#102030".parse().unwrap())
    );
    // What someone has seen does not come back with the next change elsewhere.
    bench.press("OK");
    bench.write_own("snippets/mine.toml", "[a]\ntext = 'b'\n");
    bench.wait(1500);
    assert_eq!(told(&bench), [""; 0]);
    bench.write_own("snippets/mine.toml", "[a]\nbody = 'b'\n");
    bench.wait(1500);
    let mistake = "Line 2: There is nothing called “body” here, \
        only “name”, “trigger”, “languages” and “text”";
    assert_eq!(told(&bench), [mistake]);
    bench.write_own("snippets/mine.toml", "[a]\ntext = 'b'\n");

    // Put right, it has the new colors, and so has another one based on it.
    bench.write_own("themes/evening.toml", &source.replace("#102030", "#203040"));
    bench.write_own("themes/a.toml", "name = 'Late'\nbased-on = 'evening'\n");
    bench.wait(1500);
    assert_eq!(told(&bench), [""; 0]);
    assert_eq!(
        bench.colors().1,
        crate::skin::hsla("#203040".parse().unwrap())
    );
    let names = bench.cx.update(|cx| {
        let names = cx.state().themes.iter().map(|theme| theme.name.clone());
        names.collect::<Vec<_>>()
    });
    assert_eq!(names[6..], ["Evening", "Late"]);

    // Without its file it is gone.
    fs::remove_file(bench.home.path().join("themes/evening.toml")).unwrap();
    bench.wait(1500);
    assert_eq!(bench.colors(), ink);
    let late = "Line 2: There is no theme “evening” to start from".to_owned();
    assert_eq!(told(&bench), [late]);
    fs::remove_file(bench.home.path().join("themes/a.toml")).unwrap();
    bench.wait(1500);
    assert_eq!(told(&bench), [format!("Line 2: {theme}")]);
    bench.cx.update(|cx| {
        state::update_settings(cx, |settings| settings.dark_theme = "Graphite".into());
    });
    assert_eq!(told(&bench), [""; 0]);
}

#[gpui::test]
fn a_language_follows_its_file(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    fs::write(bench.path_of("cake.recipe"), "mix 200 g of flour\nbake\n").unwrap();
    bench.open("main.rs");
    bench.open("cake.recipe");
    assert_eq!(bench.language(), "text");
    let source = "name = 'Recipe'\nextensions = ['recipe']\n[words]\nkeyword = 'mix bake'\n";
    bench.write_own("languages/recipe.toml", source);
    bench.wait(1500);
    assert_eq!(bench.language(), "recipe");
    bench.check();
    let words = |bench: &mut Bench| {
        bench.with_view(|view, _, cx| {
            view.buffer.update(cx, |buffer, _| {
                let (highlighter, text) = buffer.document.syntax();
                let tokens = highlighter.tokens(text, 0);
                let words = tokens
                    .iter()
                    .filter(|token| token.style == jotnib_core::syntax::Style::Keyword);
                words
                    .map(|word| {
                        text.slice(word.start as usize..word.end as usize)
                            .into_owned()
                    })
                    .collect::<Vec<_>>()
            })
        })
    };
    assert_eq!(words(&mut bench), ["mix"]);

    // Changed, with a mistake, and right again.
    bench.write_own(
        "languages/recipe.toml",
        &source.replace("mix bake", "flour"),
    );
    bench.wait(1500);
    assert_eq!(words(&mut bench), ["flour"]);
    bench.write_own(
        "languages/recipe.toml",
        &source.replace("keyword", "keywrod"),
    );
    bench.wait(1500);
    let mistake = "Line 4: There is no kind of text called “keywrod”. Did you mean “keyword”?";
    assert_eq!(told(&bench), [mistake]);
    assert_eq!(words(&mut bench), ["flour"]);
    bench.write_own("languages/recipe.toml", source);
    bench.wait(1500);
    assert_eq!(told(&bench), [""; 0]);
    assert_eq!(words(&mut bench), ["mix"]);

    // What someone picked stays, and so does the language of other files.
    bench.run(A::ChooseLanguage);
    bench.type_in("Markdown");
    bench.keys("enter");
    bench.write_own("languages/recipe.toml", &source.replace("bake", "stir"));
    bench.wait(1500);
    assert_eq!(bench.language(), "markdown");
    bench.open("main.rs");
    assert_eq!(bench.language(), "rust");
    bench.check();

    // The settings can say which files are in it, too.
    bench.cx.update(|cx| {
        state::update_settings(cx, |settings| {
            settings.file_types.insert("*.rs".into(), "recipe".into());
        });
    });
    bench.settle();
    assert_eq!(bench.language(), "recipe");
}

#[gpui::test]
fn the_map_keeps_up(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    bench.wait(500);
    let drawn = |bench: &mut Bench| {
        bench.cx.update(|cx| cx.refresh_windows());
        bench.settle();
        bench.with_view(|view, _, _| view.drawn_in_the_map())
    };
    let before = drawn(&mut bench);
    assert!(!before.is_empty());
    assert_eq!(drawn(&mut bench), before);
    // Tabs are as wide as they are set to be.
    bench.with_view(|view, _, cx| {
        let indent = jotnib_core::document::Indent {
            width: 8,
            tabs: true,
        };
        view.buffer.update(cx, |buffer, cx| {
            buffer.document.set_indent(indent);
            cx.notify();
        });
    });
    let wide = drawn(&mut bench);
    assert_ne!(wide, before);
    // The same theme with other colors, and the same text in another language.
    bench.cx.update(|cx| {
        state::update_settings(cx, |settings| settings.appearance = Appearance::Dark);
    });
    let dark = drawn(&mut bench);
    assert_ne!(dark, wide);
    bench.run(A::ChooseLanguage);
    bench.type_in("Plain Text");
    bench.keys("enter");
    assert_ne!(drawn(&mut bench), dark);
}

#[gpui::test]
fn a_search_is_kept_when_its_match_is_selected(cx: &mut TestAppContext) {
    fn bar(bench: &mut Bench) -> String {
        let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
            workspace.find.read(cx).query(cx).find
        };
        bench.window.update(&mut bench.cx, look).unwrap()
    }
    fn files(bench: &mut Bench) -> String {
        let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
            workspace.sidebar.read(cx).search.read(cx).query(cx).find
        };
        bench.window.update(&mut bench.cx, look).unwrap()
    }
    let mut bench = Bench::new(cx);
    let text = "a WARN\nb (x)\nc ERROR\n";
    bench.edit(Command::Insert(text.into()));
    bench.run(A::Find);
    bench.press("Regular Expression");
    bench.type_in("WARN|ERROR");
    bench.wait(300);
    // The bar has selected a match itself by now.
    for command in [
        A::FindAll,
        A::FilterLines,
        A::FilterLines,
        A::Find,
        A::Replace,
    ] {
        bench.run(command.clone());
        bench.wait(300);
        assert_eq!(bar(&mut bench), "WARN|ERROR", "{command:?}");
    }
    // Something else is what someone wants to look for, just as it is.
    let at = text.find("(x)").unwrap();
    bench.select(&[at..at + 3]);
    bench.run(A::Find);
    bench.wait(300);
    assert_eq!(bar(&mut bench), r"\(x\)");
    bench.keys("escape");

    // And so it is in the sidebar.
    bench.select(&[0..0]);
    bench.run(A::FindInFiles);
    bench.press("Regular Expression");
    bench.type_in("WARN|ERROR");
    bench.select(&[2..6]);
    bench.run(A::FindInFiles);
    assert_eq!(files(&mut bench), "WARN|ERROR");
    bench.select(&[at..at + 3]);
    bench.run(A::FindInFiles);
    assert_eq!(files(&mut bench), r"\(x\)");
}
