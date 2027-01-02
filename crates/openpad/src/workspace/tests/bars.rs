//! Scroll bars: those beside lists, and those of the text.

use gpui::{Pixels, Point};
use openpad_core::settings::ScrollBars;

use super::*;
use crate::{state::update_settings, ui::names::Place};

/// Wide lines, and more of them than there is room for.
fn wide_text() -> String {
    let line = |number: usize| format!("{number} {}\n", "wide ".repeat(60));
    (1..=200).map(line).collect()
}

impl Bench {
    fn show_bars(&mut self, how: ScrollBars) {
        let change = |cx: &mut App| update_settings(cx, |settings| settings.scroll_bars = how);
        self.cx.update(change);
        self.settle();
    }

    /// The room that is for a bar alone, from left to right.
    fn rooms(&mut self, window: AnyWindowHandle) -> Vec<Bounds<Pixels>> {
        let is_room = |place: &Place| place.name == "the room for a bar";
        let places = self.places(window).into_iter().filter(is_room);
        let mut rooms: Vec<_> = places.map(|place| place.bounds).collect();
        rooms.sort_by(|a, b| a.left().partial_cmp(&b.left()).unwrap());
        rooms
    }

    /// Whether all of something with a name is in view.
    fn can_see(&mut self, window: AnyWindowHandle, name: &str) -> bool {
        let is_shown = |place: &Place| {
            place.name == name && place.bounds.intersect(&place.opening) == place.bounds
        };
        self.places(window).iter().any(is_shown)
    }

    /// Takes hold of something, and moves it to other places.
    fn drag(&mut self, window: AnyWindowHandle, from: Point<Pixels>, to: &[Point<Pixels>]) {
        let (left, none) = (MouseButton::Left, Modifiers::none());
        let mut cx = gpui::VisualTestContext::from_window(window, &self.cx);
        cx.simulate_mouse_move(from, None, none);
        cx.simulate_mouse_down(from, left, none);
        for place in to {
            cx.simulate_mouse_move(*place, left, none);
        }
        cx.simulate_mouse_up(*to.last().unwrap_or(&from), left, none);
        self.settle();
    }

    fn strength_of_bars(&mut self) -> [f32; 2] {
        self.with_view(|view, _, cx| view.strength_of_bars(cx))
    }
}

#[gpui::test]
fn a_bar_beside_a_list(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.type_in("text");
    let folder = bench.files.path().join("many");
    fs::create_dir(&folder).unwrap();
    for number in 0..100 {
        fs::write(folder.join(format!("{number:02}.txt")), "").unwrap();
    }
    bench.run(A::OpenPath(folder));
    bench.wait(1000);
    let window = bench.window.into();
    let (first, last) = ("00.txt", "99.txt");
    for how in [ScrollBars::Always, ScrollBars::Scrolling] {
        bench.show_bars(how);
        let room = bench.rooms(window)[0];
        assert!(bench.can_see(window, first) && !bench.can_see(window, last));
        // Held near its top end, it goes where the pointer goes, and no further
        // than there is something to see.
        let at = |y: Pixels| point(room.center().x, y);
        let (top, bottom) = (at(room.top() + px(6.0)), at(room.bottom() - px(6.0)));
        bench.drag(window, top, &[at(room.center().y), bottom]);
        assert!(bench.can_see(window, last) && !bench.can_see(window, first));
        // Once it is let go of, it stays where it is.
        let mut view = gpui::VisualTestContext::from_window(window, &bench.cx);
        view.simulate_mouse_move(top, None, Modifiers::none());
        assert!(bench.can_see(window, last));
        // A click beside it brings it there.
        bench.click(top, MouseButton::Left, 1);
        assert!(bench.can_see(window, first) && !bench.can_see(window, last));
    }
    // It is no row that was clicked, and the keyboard is where it was.
    bench.type_in("!");
    assert_eq!(bench.text(), "text!");
}

#[gpui::test]
fn bars_of_lists_cover_nothing(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window = bench.window.into();
    // Something to find, to jump to, to mark and to open.
    let code: String = (0..120)
        .map(|number| format!("fn needle_{number}() {{}}\n"))
        .collect();
    for number in 0..40 {
        fs::write(bench.files.path().join(format!("{number}.rs")), &code).unwrap();
    }
    let files = bench.files.path().to_owned();
    bench.run(A::OpenPath(files));
    bench.open("1.rs");
    bench.edit(Command::SelectAll);
    bench.edit(Command::SplitIntoLines);
    bench.edit(Command::ToggleBookmark);
    bench.keys("escape");
    bench.run(A::Find);
    bench.type_in("needle");
    bench.press("Find All");
    for how in [ScrollBars::Always, ScrollBars::Scrolling] {
        bench.show_bars(how);
        let look = |bench: &mut Bench, what: &str, bars: usize| {
            bench.wait(1000);
            assert_eq!(bench.rooms(window).len(), bars, "{what}, {how:?}");
            let (faults, _) = bench.look_at(window);
            assert!(faults.is_empty(), "{what}, {how:?}: {faults:#?}");
        };
        // One more beside the list of results.
        for (page, name) in [
            (A::ShowFiles, "files"),
            (A::ShowSymbols, "symbols"),
            (A::ShowBookmarks, "bookmarks"),
        ] {
            bench.run(page);
            look(&mut bench, name, 2);
        }
        // The form has no need of one.
        bench.run(A::FindInFiles);
        bench.type_in("needle");
        bench.keys("enter");
        look(&mut bench, "what was found in files", 1);
        bench.run(A::Palette);
        look(&mut bench, "the palette", 2);
        bench.keys("escape escape");
    }
}

#[gpui::test]
fn bars_of_the_text_cover_nothing(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.show_bars(ScrollBars::Always);
    bench.cx.update(|cx| {
        update_settings(cx, |settings| settings.document_map = false);
    });
    fs::write(bench.files.path().join("wide.txt"), wide_text()).unwrap();
    bench.open("wide.txt");
    let window = bench.window.into();
    let text_bounds = |bench: &mut Bench| {
        bench.with_view(|view, _, _| view.frame().expect("nothing is drawn").text_bounds)
    };
    let rooms = bench.rooms(window);
    let [below, beside] = rooms[..] else {
        panic!("there should be two bars: {rooms:?}");
    };
    let text = text_bounds(&mut bench);
    assert_eq!(text.bottom(), below.top());
    assert_eq!(text.right(), beside.left());
    assert_eq!(below.right(), beside.left());

    // The caret never goes behind one of them, wherever it is.
    for keys in ["pagedown", "down", "end", "pagedown", "left", "home", "up"] {
        bench.keys(keys);
        let text = text_bounds(&mut bench);
        let caret = bench.with_view(|view, _, _| {
            let caret = view.selections().primary().head;
            view.frame().unwrap().place_of(caret)
        });
        let caret = caret.expect("the caret is not on the screen");
        assert!(
            caret.bottom() <= text.bottom(),
            "{keys}: {caret:?} {text:?}"
        );
        assert!(caret.right() <= text.right(), "{keys}: {caret:?} {text:?}");
        assert!(caret.left() >= text.left(), "{keys}: {caret:?} {text:?}");
    }

    // To the far end, and back with a click.
    let position = |bench: &mut Bench| bench.with_view(|view, _, _| view.position());
    let far = |bench: &mut Bench| {
        bench.with_view(|view, _, _| {
            let frame = view.frame().unwrap();
            (frame.last_position, frame.widest_scroll)
        })
    };
    bench.edit(Command::Move(Motion::DocumentStart));
    let start = point(beside.center().x, beside.top() + px(6.0));
    bench.drag(window, start, &[point(start.x, beside.bottom())]);
    assert_eq!(position(&mut bench).row, far(&mut bench).0);
    let start = point(
        below.left() + gutter(&mut bench) + px(8.0),
        below.center().y,
    );
    bench.drag(window, start, &[point(below.right(), start.y)]);
    assert_eq!(position(&mut bench).x, far(&mut bench).1);
    let caret = bench.with_view(|view, _, _| view.selections().primary().head);
    assert_eq!(caret, 0, "a drag on a bar is none in the text");

    // It goes with the last line that is too wide.
    bench.edit(Command::SelectAll);
    bench.type_in("short");
    assert_eq!(bench.rooms(window), []);
    assert_eq!(position(&mut bench).x, 0.0);
}

fn gutter(bench: &mut Bench) -> Pixels {
    bench.with_view(|view, _, _| view.frame().expect("nothing is drawn").gutter)
}

#[gpui::test]
fn bars_go_when_nobody_needs_them(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.show_bars(ScrollBars::Scrolling);
    fs::write(bench.files.path().join("wide.txt"), wide_text()).unwrap();
    bench.open("wide.txt");
    let scroll = |bench: &mut Bench, x: f32, y: f32| {
        bench.with_view(|view, _, cx| view.scroll_by(x, y, cx));
        bench.settle();
    };
    // Both tell for a moment that there is more.
    assert_eq!(bench.strength_of_bars(), [1.0, 1.0]);
    bench.wait(1200);
    assert_eq!(bench.strength_of_bars(), [0.0, 0.0]);
    // Each of them belongs to one direction.
    scroll(&mut bench, 0.0, 300.0);
    assert_eq!(bench.strength_of_bars(), [1.0, 0.0]);
    bench.wait(1200);
    scroll(&mut bench, 50.0, 0.0);
    assert_eq!(bench.strength_of_bars(), [0.0, 1.0]);
    bench.wait(500);
    scroll(&mut bench, 0.0, 300.0);
    bench.wait(600);
    assert_eq!(bench.strength_of_bars(), [1.0, 0.0]);
    bench.wait(600);
    assert_eq!(bench.strength_of_bars(), [0.0, 0.0]);
    // The keyboard scrolls as well.
    scroll(&mut bench, -50.0, 0.0);
    bench.wait(1200);
    bench.keys("pagedown");
    assert_eq!(bench.strength_of_bars(), [1.0, 0.0]);
    bench.wait(1200);
    // Typing does not, as long as everything stays where it is.
    bench.type_in("a");
    assert_eq!(bench.strength_of_bars(), [0.0, 0.0]);
    bench.show_bars(ScrollBars::Always);
    assert_eq!(bench.strength_of_bars(), [1.0, 1.0]);
}

fn both_sides(workspace: &Workspace, cx: &App) -> [Entity<EditorView>; 2] {
    let tab = workspace.active_tab().expect("nothing is open");
    let Content::Compare(view) = &tab.content else {
        panic!("nothing is compared");
    };
    view.read(cx).sides().clone()
}

#[gpui::test]
fn both_sides_of_a_comparison_stay_together(cx: &mut TestAppContext) {
    for how in [ScrollBars::Always, ScrollBars::Scrolling] {
        for wide_side in [0, 1] {
            let mut bench = Bench::new(cx);
            bench.show_bars(how);
            let narrow: String = (1..=100).map(|number| format!("{number}\n")).collect();
            let wide = narrow.replacen("50\n", &format!("50 {}\n", "wide ".repeat(100)), 1);
            let texts = match wide_side {
                0 => [&wide, &narrow],
                _ => [&narrow, &wide],
            };
            fs::write(bench.files.path().join("right.txt"), texts[1]).unwrap();
            bench.open("right.txt");
            let clipboard = gpui::ClipboardItem::new_string(texts[0].clone());
            bench.cx.write_to_clipboard(clipboard);
            bench.run(A::CompareWithClipboard);
            bench.wait(1000);
            let positions = |bench: &mut Bench| {
                let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<_>| {
                    both_sides(workspace, cx).map(|side| {
                        let side = side.read(cx);
                        let frame = side.frame().expect("nothing is drawn");
                        (side.position(), frame.top, frame.last_position)
                    })
                };
                bench.window.update(&mut bench.cx, look).unwrap()
            };
            let scroll = |bench: &mut Bench, side: usize, x: f32, y: f32| {
                let act = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<_>| {
                    let side = &both_sides(workspace, cx)[side];
                    side.update(cx, |side, cx| side.scroll_by(x, y, cx));
                };
                bench.window.update(&mut bench.cx, act).unwrap();
                bench.settle();
            };
            // What only one side has can be scrolled to.
            scroll(&mut bench, wide_side, 120.0, 0.0);
            let now = positions(&mut bench);
            println!("{how:?} {wide_side}: {now:?}");
            assert_eq!(now[wide_side].0.x, 120.0);
            // At the end, the same rows are beside each other.
            for side in [0, 1] {
                scroll(&mut bench, side, 0.0, -1e6);
                scroll(&mut bench, side, 0.0, 1e6);
                let now = positions(&mut bench);
                println!("{how:?} {wide_side} {side}: {now:?}");
                assert_eq!(now[0].1, now[1].1);
                assert!(now.iter().all(|side| side.0.row == side.2));
            }
        }
    }
}
