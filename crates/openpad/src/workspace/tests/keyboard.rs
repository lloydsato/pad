//! Getting around without a mouse.

use super::*;

impl Bench {
    /// What a screen reader calls the place where the keyboard is.
    fn here(&mut self, window: AnyWindowHandle) -> String {
        let nodes = self.spoken(window);
        let here = nodes.iter().find(|node| node.has_focus());
        here.map_or_else(String::new, |node| node.name().to_owned())
    }

    /// Presses keys, and tells where the keyboard is after each of them.
    fn way(&mut self, window: AnyWindowHandle, keys: &str) -> Vec<String> {
        let keys = keys.split(' ').map(|key| {
            self.keys_in(window, key);
            self.here(window)
        });
        keys.collect()
    }

    /// Goes on with Tab until the keyboard is at something.
    fn tab_to(&mut self, window: AnyWindowHandle, name: &str) {
        for _ in 0..60 {
            if self.here(window) == name {
                return;
            }
            self.keys_in(window, "tab");
        }
        panic!("the keyboard does not get to “{name}”");
    }

    fn menu_lines(&mut self) -> Vec<String> {
        let nodes = self.spoken(self.window.into());
        let lines = nodes
            .iter()
            .filter(|node| node.is_one_of(&["MenuItem", "MenuItemCheckBox"]));
        lines.map(|node| node.name().to_owned()).collect()
    }
}

#[gpui::test]
fn from_part_to_part(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window: AnyWindowHandle = bench.window.into();
    bench.open("main.rs");
    bench.open("prose.md");
    assert_eq!(bench.here(window), "prose.md");
    // The places are the chosen ones of lists, and the first ones of the rest.
    let around = ["Line 1, column 1", "prose.md", "prose.md", "prose.md"];
    assert_eq!(bench.way(window, "f6 f6 f6 f6"), around);
    let back = ["prose.md", "prose.md", "Line 1, column 1", "prose.md"];
    let keys = "shift-f6 shift-f6 shift-f6 shift-f6";
    assert_eq!(bench.way(window, keys), back);
    // What was typed there shows that this is the text again.
    bench.type_in("x");
    assert!(bench.text().starts_with("x# A list"));
    bench.run(A::SplitRight);
    bench.run(A::Find);
    bench.type_in("words");
    bench.wait(300);
    bench.press("Find All");
    bench.wait(300);
    // From the find bar to both sides, the results, the status bar, the tabs,
    // the sidebar and back.
    let way = bench.way(window, "f6 f6 f6 f6 f6 f6 f6");
    let (tab, status) = ("prose.md, unsaved changes", "5 characters selected");
    let parts = [
        "prose.md",
        "prose.md",
        "prose.md, 2",
        status,
        tab,
        tab,
        "Find",
    ];
    for (part, place) in parts.iter().zip(&way) {
        assert!(place.starts_with(part), "{way:#?}");
    }
    // An open box keeps the keyboard.
    bench.run(A::Palette);
    let field = bench.here(window);
    bench.keys("f6");
    assert_eq!(bench.here(window), field);
}

/// Wherever the keyboard is, Escape brings it back to the text.
#[gpui::test]
fn escape_leads_to_the_text(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window: AnyWindowHandle = bench.window.into();
    bench.open("main.rs");
    bench.run(A::SplitRight);
    bench.run(A::Find);
    bench.keys("escape");
    let (mut text, mut places) = (bench.text(), Vec::new());
    // Status bar, title bar and sidebar, and the third and fifth stop in them.
    for parts in 1..4 {
        for stops in [0, 2, 4] {
            bench.keys(&vec!["f6"; parts].join(" "));
            if stops > 0 {
                bench.keys(&vec!["tab"; stops].join(" "));
            }
            places.push(bench.here(window));
            bench.keys("escape");
            bench.type_in("x");
            assert_eq!(bench.text().len(), text.len() + 1, "{places:#?}");
            text = bench.text();
        }
    }
    places.sort_unstable();
    places.dedup();
    assert!(places.len() > 5, "{places:#?}");
}

#[gpui::test]
fn menus_without_a_mouse(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window: AnyWindowHandle = bench.window.into();
    let folder = bench.files.path().to_owned();
    bench.run(A::OpenPath(folder));
    bench.wait(300);
    bench.open("main.rs");
    let keys: &[&str] = match cfg!(target_os = "macos") {
        true => &["ctrl-enter"],
        false => &["menu", "shift-f10"],
    };
    for key in keys {
        bench.keys(key);
        let lines = bench.menu_lines();
        assert!(lines.iter().any(|line| line.starts_with("Cut, ")));
        bench.keys("escape");
        assert_eq!(bench.menu_lines(), [""; 0]);
        assert_eq!(bench.here(window), "main.rs");
    }
    // The menu of a tab.
    bench.keys("f6 f6");
    bench.run(A::OpenMenu);
    assert!(bench.menu_lines().contains(&"Pin Tab".to_owned()));
    bench.keys("escape");
    // Of a folder, and of a file in it.
    bench.keys("f6 home");
    bench.keys("down");
    assert!(bench.here(window).ends_with(", folder"));
    bench.keys("enter");
    assert!(bench.menu_lines().contains(&"New Folder…".to_owned()));
    bench.keys("escape end");
    assert_eq!(bench.here(window), "table.csv");
    bench.run(A::OpenMenu);
    assert!(bench.menu_lines().contains(&"Rename…".to_owned()));
    bench.keys("escape");
    assert_eq!(bench.here(window), "table.csv");
}

#[gpui::test]
fn tabs_without_a_mouse(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window: AnyWindowHandle = bench.window.into();
    for name in ["main.rs", "prose.md", "table.csv"] {
        bench.open(name);
    }
    bench.keys("f6 f6");
    let way = ["prose.md", "main.rs", "main.rs", "table.csv", "table.csv"];
    assert_eq!(bench.way(window, "left left left end right"), way);
    bench.keys("home enter");
    bench.type_in("x");
    assert!(bench.text().starts_with("xuse"));
    // Tabs are moved by one place, as far as it goes.
    bench.run(A::MoveTabRight);
    assert_eq!(bench.names(), ["prose.md", "main.rs", "table.csv"]);
    bench.run(A::MoveTabRight);
    bench.run(A::MoveTabRight);
    assert_eq!(bench.names(), ["prose.md", "table.csv", "main.rs"]);
    bench.keys("ctrl-shift-pageup ctrl-shift-pageup ctrl-shift-pageup");
    assert_eq!(bench.names(), ["main.rs", "prose.md", "table.csv"]);
    // A pinned one stays with the others that are.
    bench.run(A::PinTab);
    bench.run(A::MoveTabRight);
    assert_eq!(bench.names(), ["main.rs", "prose.md", "table.csv"]);
    bench.check();
}

#[gpui::test]
fn edges_without_a_mouse(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window: AnyWindowHandle = bench.window.into();
    bench.open("main.rs");
    bench.keys("f6");
    bench.tab_to(window, "Width of the sidebar");
    let width = |bench: &mut Bench| {
        let look = |workspace: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {
            workspace.sidebar_width
        };
        bench.window.update(&mut bench.cx, look).unwrap()
    };
    bench.keys("right right left right");
    assert_eq!(width(&mut bench), 248.0 + 32.0);
    bench.keys("enter");
    assert_eq!(width(&mut bench), 248.0);
}

#[gpui::test]
fn settings_without_a_mouse(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window = bench.open_settings(Section::General);
    assert_eq!(bench.here(window), "General");
    let way = bench.way(window, "down down up enter right");
    let places = ["Appearance", "Editor", "Appearance", "Paper", "Ink"];
    assert_eq!(way, places);
    let settings = |bench: &Bench| bench.cx.read(|cx| cx.settings());
    // Numbers change with the arrow keys.
    bench.tab_to(window, "Font size");
    bench.keys_in(window, "up up down right");
    assert_eq!(settings(&bench).font_size, 13.5 + 1.0);
    // What is gone once it was pressed leaves the keyboard where it was.
    bench.keys_in(window, "shift-tab");
    assert_eq!(bench.here(window), "Font size: back to the usual setting");
    bench.keys_in(window, "enter");
    assert_eq!(settings(&bench).font_size, 13.5);
    assert_eq!(bench.here(window), "Font size");
    // So does a choice between a few things.
    bench.tab_to(window, "On");
    assert_eq!(
        bench.way(window, "right right right left").last().unwrap(),
        "Relative"
    );
    // Wherever the keyboard gets to can be seen.
    for _ in 0..60 {
        bench.keys_in(window, "tab");
        let here = bench.here(window);
        if here.starts_with("Rulers") {
            let place = bench.place_of(&here, window).expect("it is not drawn");
            let size = bench
                .cx
                .update_window(window, |_, window, _| window.viewport_size());
            assert!(place.bottom() < size.unwrap().height, "{place:?}");
            return;
        }
    }
    panic!("there are no rulers");
}

/// A page of the settings starts at its top, wherever the keyboard was on the
/// one before.
#[gpui::test]
fn another_page_of_the_settings(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window = bench.open_settings(Section::General);
    bench
        .cx
        .simulate_window_resize(window, size(px(740.0), px(440.0)));
    bench.keys_in(window, "shift-tab");
    assert_eq!(bench.here(window), "Edit the settings file");
    bench.open_settings(Section::Files);
    assert_eq!(bench.here(window), "Files and Backup");
    let first = bench.place_of("Keep older versions", window);
    assert!(
        first.is_some_and(|place| place.top() > px(72.0)),
        "{first:?}"
    );
}

#[gpui::test]
fn shortcuts_without_a_mouse(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window = bench.open_settings(Section::Shortcuts);
    bench.keys_in(window, "enter");
    assert!(bench.here(window).starts_with("New Note, "));
    let way = bench.way(window, "down end up home pagedown pageup");
    assert!(way[0].starts_with("New Window, "), "{way:#?}");
    assert!(way[3].starts_with("New Note, "), "{way:#?}");
    assert_ne!(way[4], way[3]);
    assert_eq!(way[5], way[3]);
    // The first line of the menu: another shortcut for it.
    bench.keys_in(window, "enter enter");
    bench.keys_in(window, "ctrl-alt-shift-j");
    let keys = |bench: &Bench| {
        let settings = bench.cx.read(|cx| cx.settings());
        crate::commands::keys_of("new-note", &settings)
    };
    assert_eq!(keys(&bench).len(), 1);
    let here = bench.here(window);
    assert!(
        here.starts_with("New Note, ") && here.ends_with(", changed"),
        "{here}"
    );
    assert!(here.contains(" Shift J"), "{here}");
}

#[gpui::test]
fn one_side_like_the_other(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("prose.md");
    let before = bench.text();
    bench.edit(Command::Insert("new\n".into()));
    let end = bench.text().len();
    bench.select(&[end..end]);
    bench.edit(Command::Insert("last\n".into()));
    bench.run(A::CompareWithSaved);
    bench.wait(300);
    // Nothing to take over where the sides are the same, but the first
    // difference is the chosen one.
    bench.run(A::UseLeftSide);
    bench.wait(300);
    assert_eq!(bench.text(), format!("{before}last\n"));
    bench.edit(Command::Move(openpad_core::command::Motion::DocumentEnd));
    bench.run(A::UseLeftSide);
    bench.wait(300);
    assert_eq!(bench.text(), before);
    // The saved file is only there to be looked at.
    bench.edit(Command::Insert("z".into()));
    bench.wait(300);
    bench.run(A::UseRightSide);
    bench.run(A::OtherSide);
    assert_eq!(bench.text(), before);
}

/// A menu gives the keyboard back to what had it, which may be gone by then. On
/// a Mac the main menu is not in the window.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn what_had_the_keyboard_is_gone(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window: AnyWindowHandle = bench.window.into();
    for is_open in [true, false] {
        while !bench.names().is_empty() {
            bench.run(A::CloseTab);
        }
        if is_open {
            bench.open("main.rs");
        }
        bench.press("Open Menu");
        bench.open("table.csv");
        bench.click(point(px(600.0), px(300.0)), MouseButton::Left, 1);
        assert_eq!(bench.here(window), "table.csv");
        bench.type_in("x");
        assert!(bench.text().contains('x'), "{:?}", bench.text());
        bench.edit(Command::Undo);
    }
}

/// The key that it has in most apps goes straight into it, and out again.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn the_menu_has_a_key(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window: AnyWindowHandle = bench.window.into();
    bench.open("main.rs");
    bench.keys("f10");
    assert!(bench.here(window).starts_with("File"));
    bench.keys("right");
    assert!(bench.here(window).starts_with("New Note"));
    bench.keys("f10");
    assert_eq!(bench.menu_lines(), [""; 0]);
    assert_eq!(bench.here(window), "main.rs");
    // It is for the window, whatever is in it.
    bench.keys("ctrl-f f10");
    assert!(bench.here(window).starts_with("File"));
    bench.keys("escape");
    assert!(bench.here(window).starts_with("Find"));
}

/// Several letters, one right after the other, are the beginning of a name.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn names_are_typed_in_menus(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window: AnyWindowHandle = bench.window.into();
    bench.open("main.rs");
    bench.keys("f10 right o p e n");
    assert!(bench.here(window).starts_with("Open…"));
    bench.keys("space");
    assert!(bench.here(window).starts_with("Open Folder…"));
    bench.keys("r");
    assert!(bench.here(window).starts_with("Open Recent"));
    bench.keys("right");
    let first = bench.here(window);
    assert!(first.contains("main.rs"), "{first}");
    // A blank on its own chooses.
    bench.wait(1500);
    bench.keys("left");
    assert!(bench.here(window).starts_with("Open Recent"));
    bench.keys("s");
    assert!(bench.here(window).starts_with("Save"));
    bench.wait(1500);
    bench.keys("escape f10 right n");
    assert!(bench.here(window).starts_with("New"));
    bench.keys("home space");
    assert_eq!(bench.names(), ["main.rs", "Note 2"]);
}

#[gpui::test]
fn names_are_typed_in_the_sidebar(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window: AnyWindowHandle = bench.window.into();
    let folder = bench.files.path().to_owned();
    std::fs::write(folder.join("Two words.txt"), "").unwrap();
    std::fs::write(folder.join("Две воды.txt"), "").unwrap();
    bench.run(A::OpenPath(folder));
    bench.wait(500);
    bench.run(A::ShowFiles);
    for (keys, name) in [
        ("t", "table.csv"),
        ("shift-w o space", "Two words.txt"),
        ("w", "Two words.txt"),
    ] {
        bench.keys(keys);
        let here = bench.here(window);
        assert!(here.starts_with(name), "{keys}: {here}");
    }
    // What is typed counts, and not what is printed on the key.
    bench.wait(1500);
    let mut key = gpui::Keystroke::parse("l").unwrap();
    key.key_char = Some("д".to_owned());
    let mut cx = gpui::VisualTestContext::from_window(window, &bench.cx);
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: key,
        is_held: false,
        prefer_character_input: false,
    });
    assert!(bench.here(window).starts_with("Две воды.txt"));
}

/// Keyboard and mouse can be used in turn in an open menu.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn a_menu_keeps_the_keyboard(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window: AnyWindowHandle = bench.window.into();
    bench.open("main.rs");
    bench.press("Open Menu");
    bench.keys("down right");
    assert!(bench.here(window).starts_with("New Note"));
    // Another line takes the submenu away that had it.
    let edit = bench.place_of("Edit", window).unwrap().center();
    let mut cx = gpui::VisualTestContext::from_window(window, &bench.cx);
    cx.simulate_mouse_move(edit - point(px(40.0), px(0.0)), None, Modifiers::none());
    cx.simulate_mouse_move(edit, None, Modifiers::none());
    bench.wait(1000);
    assert!(
        bench
            .menu_lines()
            .iter()
            .any(|line| line.starts_with("Undo"))
    );
    bench.keys("right");
    assert!(
        bench.here(window).starts_with("Undo"),
        "{}",
        bench.here(window)
    );
    bench.keys("escape");
    assert_eq!(bench.here(window), "main.rs");
    assert_eq!(bench.text(), CODE);
}

/// In a low window a menu is scrolled, and its submenu stays inside.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn a_menu_in_a_low_window(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window: AnyWindowHandle = bench.window.into();
    bench.open("main.rs");
    bench
        .cx
        .simulate_window_resize(window, size(px(420.0), px(300.0)));
    bench.press("Open Menu");
    let (first, _) = bench.look_at(window);
    assert!(first.is_empty(), "{first:#?}");
    let menu = bench.place_of("File", window).unwrap().center();
    let mut cx = gpui::VisualTestContext::from_window(window, &bench.cx);
    for by in [-30.0, -60.0, -200.0, -200.0, 90.0, 400.0] {
        cx.simulate_mouse_move(menu, None, Modifiers::none());
        cx.simulate_event(gpui::ScrollEvent {
            position: menu,
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(by))),
            ..Default::default()
        });
        for _ in 0..2 {
            let (faults, _) = bench.look_at(window);
            assert!(faults.is_empty(), "scrolled by {by}: {faults:#?}");
            bench.wait(1000);
        }
    }
}
