//! Buttons and lines of menus that belong to no command, which the other tests
//! go through one by one: each of them does what it says.

use std::path::Path;

use super::{everyday::listed, *};

const LEVELS: &str = "Level one\nlevel two\nother\nLEVEL three\n";

impl Bench {
    fn press_in(&mut self, window: AnyWindowHandle, button: &str) {
        let place = self.place_of(button, window);
        let place = place.unwrap_or_else(|| panic!("there is no “{button}”"));
        self.click_in(window, place.center(), MouseButton::Left, 1);
        self.settle();
    }

    /// A line of the menu of something.
    fn press_right(&mut self, what: &str, line: &str) {
        let place = self.place_of(what, self.window.into());
        let place = place.unwrap_or_else(|| panic!("there is no “{what}”"));
        self.click(place.center(), MouseButton::Right, 1);
        self.settle();
        self.press(line);
        self.wait(500);
    }

    fn copied(&self) -> String {
        let item = self.cx.read_from_clipboard().expect("nothing was copied");
        item.text().expect("it is no text")
    }

    /// The lines on the screen, counted from one.
    fn rows(&mut self) -> Vec<usize> {
        self.with_view(|view, _, _| {
            let frame = view.frame().expect("nothing is drawn");
            frame.rows.iter().map(|row| row.row.line + 1).collect()
        })
    }
}

#[gpui::test]
fn the_find_bar(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    fs::write(bench.files.path().join("levels.txt"), LEVELS).unwrap();
    bench.open("levels.txt");
    bench.run(A::Find);
    bench.type_in("level");
    bench.wait(300);
    let more = |bench: &mut Bench, line: &str| {
        bench.press("More");
        bench.press(line);
        bench.wait(300);
    };
    let caret =
        |bench: &mut Bench| bench.with_view(|view, _, _| view.selections().primary().start());
    assert_eq!(caret(&mut bench), 0);
    bench.press("Next Match");
    assert_eq!(caret(&mut bench), 10);
    bench.press("Previous Match");
    assert_eq!(caret(&mut bench), 0);
    bench.press("Previous Match");
    assert_eq!(caret(&mut bench), 26);

    more(&mut bench, "Copy Matching Lines");
    assert_eq!(bench.copied(), "Level one\nlevel two\nLEVEL three\n");
    assert_eq!(bench.text(), LEVELS);
    more(&mut bench, "List All Matches");
    assert_eq!(listed(&mut bench), (3, false));
    bench.press("Close Results");
    assert!(
        bench
            .place_of("Close Results", bench.window.into())
            .is_none()
    );

    more(&mut bench, "Hide Matching Lines Instead");
    assert_eq!(bench.rows(), [3, 5]);
    more(&mut bench, "Hide Matching Lines Instead");
    assert_eq!(bench.rows(), [1, 2, 4]);
    bench.press("Show Only Matching Lines");
    bench.wait(300);
    assert_eq!(bench.rows(), [1, 2, 3, 4, 5]);

    more(&mut bench, "Keep Capitals When Replacing");
    bench.press("Show Replace");
    bench.press("Replace with");
    bench.type_in("stage");
    bench.press("Replace All");
    assert_eq!(bench.text(), "Stage one\nstage two\nother\nSTAGE three\n");
}

/// One step after the other, and one line more or less at a time.
#[gpui::test]
fn replacing_one_by_one(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    fs::write(bench.files.path().join("levels.txt"), LEVELS).unwrap();
    bench.open("levels.txt");
    bench.run(A::Replace);
    bench.press("Find");
    bench.type_in("level");
    bench.wait(300);
    bench.press("Replace with");
    bench.type_in("step");
    bench.press("Replace");
    bench.press("Replace");
    assert_eq!(bench.text(), "step one\nstep two\nother\nLEVEL three\n");
    // A dot is no line break, as long as nobody wants it to be one.
    bench.press("Regular Expression");
    bench.press("Find");
    bench.keys("ctrl-a cmd-a");
    bench.type_in("two.other");
    bench.wait(300);
    let status = |bench: &mut Bench, says: &str| {
        let found = bench.place_of(says, bench.window.into());
        assert!(found.is_some(), "it does not say {says:?}");
    };
    status(&mut bench, "No matches");
    bench.press("More");
    bench.press("Dot Matches Line Breaks");
    bench.wait(300);
    status(&mut bench, "1 of 1");
    // Inside of a selection, and everywhere again.
    bench.keys("escape");
    bench.select(&[0..13]);
    bench.run(A::Find);
    bench.keys("ctrl-a cmd-a");
    bench.type_in("step");
    bench.wait(300);
    status(&mut bench, "1 of 2");
    bench.press("Only in the Selection");
    bench.wait(300);
    bench.press("Find");
    bench.keys("ctrl-a cmd-a");
    bench.type_in("e.");
    bench.wait(300);
    status(&mut bench, "1 of 7");
}

#[gpui::test]
fn the_menus_of_files_and_folders(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let files = bench.files.path().to_owned();
    fs::create_dir_all(files.join("inner")).unwrap();
    fs::write(files.join("inner/deep.txt"), "a needle here\n").unwrap();
    fs::write(files.join("flat.txt"), "a needle there\n").unwrap();
    bench.run(A::OpenPath(files.clone()));
    bench.wait(500);
    bench.press_right("inner", "Copy Path");
    assert!(Path::new(&bench.copied()).ends_with("inner"));
    bench.press_right("inner", "Find in This Folder…");
    bench.type_in("needle");
    bench.keys("enter");
    bench.wait(500);
    assert_eq!(everyday::found(&mut bench), ["deep.txt"]);
    bench.press("Files");
    bench.press_right("flat.txt", "Move to Trash");
    assert!(!files.join("flat.txt").exists());
    assert!(bench.place_of("flat.txt", bench.window.into()).is_none());
    let name = files.file_name().unwrap().to_string_lossy().into_owned();
    bench.press_right(&format!("{name}, folder"), "Remove from Sidebar");
    let folders = |bench: &mut Bench| {
        let look = |workspace: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {
            workspace.folders.len()
        };
        bench.window.update(&mut bench.cx, look).unwrap()
    };
    assert_eq!(folders(&mut bench), 0);
    assert!(files.join("inner").exists());
    // There is a button now to open another one.
    bench.press("Open Folder…");
    bench
        .cx
        .simulate_path_prompt_response(|_| Some(vec![files]));
    bench.wait(500);
    assert_eq!(folders(&mut bench), 1);
}

/// A page of the settings, with room for everything that is on it.
fn page(bench: &mut Bench, section: Section) -> AnyWindowHandle {
    let settings = bench.open_settings(section);
    let size = size(px(880.0), px(3600.0));
    bench.cx.simulate_window_resize(settings, size);
    bench.settle();
    settings
}

#[gpui::test]
fn the_pages_of_the_settings(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("prose.md");
    bench.type_in("x");
    bench.run(A::Save);
    bench.wait(500);
    let kept = |bench: &Bench| bench.cx.update(|cx| cx.state().versions.size());
    assert!(kept(&bench) > 0);
    let settings = page(&mut bench, Section::Files);
    for answer in ["Cancel", "Delete"] {
        assert!(kept(&bench) > 0);
        bench.press_in(settings, "Delete All…");
        bench.cx.simulate_prompt_answer(answer);
        bench.settle();
    }
    assert_eq!(kept(&bench), 0);

    let settings = page(&mut bench, Section::Languages);
    let types = |bench: &Bench| {
        let settings = bench.cx.update(|cx| cx.settings());
        settings.file_types.keys().cloned().collect::<Vec<_>>()
    };
    bench.press_in(settings, "File name or ending");
    bench.cx.simulate_input(settings, "needle");
    bench.press_in(settings, "Add");
    assert_eq!(types(&bench), ["*.needle"]);
    bench.press_in(settings, "Remove *.needle");
    assert!(types(&bench).is_empty());

    let settings = page(&mut bench, Section::About);
    bench.press_in(settings, "Pad on GitHub");
    assert_eq!(bench.cx.opened_url().as_deref(), Some(crate::WEBSITE));
}

/// What can be done with one shortcut, and what happens to the command that has
/// it already.
#[gpui::test]
fn the_menu_of_a_shortcut(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window = page(&mut bench, Section::Shortcuts);
    let keys = |bench: &Bench, id: &str| {
        let settings = bench.cx.update(|cx| cx.settings());
        let keys = crate::commands::keys_of(id, &settings);
        keys.iter()
            .filter_map(|keys| crate::commands::canonical(keys))
            .collect::<Vec<_>>()
    };
    let usual = [keys(&bench, "new-note"), keys(&bench, "save")];
    assert_eq!([usual[0].len(), usual[1].len()], [2, 1]);
    // The first command of the list, whatever its shortcut is at the moment.
    let menu = |bench: &mut Bench, line: &str| {
        let is_it = |name: &String| {
            name.starts_with("New Note, ") && bench.place_of(name, window).is_some()
        };
        let row = crate::ui::names::all().into_iter().find(is_it);
        bench.press_in(window, &row.expect("it is not in the list"));
        bench.press_in(window, line);
    };
    menu(&mut bench, "Remove Shortcuts");
    assert!(keys(&bench, "new-note").is_empty());
    menu(&mut bench, "Back to the Usual Ones");
    assert_eq!(keys(&bench, "new-note"), usual[0]);

    menu(&mut bench, "Change Shortcut…");
    bench.keys_in(window, &usual[1][0]);
    assert_eq!(keys(&bench, "save"), usual[1], "nobody has agreed to it");
    bench.press_in(window, "Use It Here");
    assert_eq!(keys(&bench, "new-note"), usual[1]);
    assert!(keys(&bench, "save").is_empty());
    menu(&mut bench, "Add Another…");
    bench.keys_in(window, "ctrl-alt-shift-j");
    assert_eq!(keys(&bench, "new-note").len(), 2);
    menu(&mut bench, "Back to the Usual Ones");
    assert_eq!(keys(&bench, "new-note"), usual[0]);
    assert_eq!(keys(&bench, "save"), usual[1]);
    // Letters are for writing.
    menu(&mut bench, "Change Shortcut…");
    bench.keys_in(window, "shift-a");
    bench.press_in(window, "Cancel");
    assert_eq!(keys(&bench, "new-note"), usual[0]);
}

#[cfg(unix)]
#[gpui::test]
fn example_scripts(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let window = page(&mut bench, Section::Scripts);
    let scripts = |bench: &Bench| bench.cx.update(|cx| crate::scripts::all(cx).len());
    assert_eq!(scripts(&bench), 0);
    bench.press_in(window, "Add Examples");
    let added = scripts(&bench);
    assert!(added > 0);
    // There is no need for them twice.
    bench.press_in(window, "Add Examples");
    assert_eq!(scripts(&bench), added);
}
