//! What a screen reader is told, and whether everything can be done without
//! seeing the screen or touching a mouse.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::*;
use crate::ui::names;

/// What can be used. The keyboard has to get to each of them.
const CONTROLS: [&str; 10] = [
    "Button",
    "ComboBox",
    "List",
    "MultilineTextInput",
    "RadioGroup",
    "SpinButton",
    "Splitter",
    "Switch",
    "TabList",
    "TextInput",
];
/// What the arrow keys go through. All of them together are one stop, and what
/// is in them can be done in another way.
const ITEMS: [&str; 6] = [
    "ListBoxOption",
    "ListItem",
    "MenuItem",
    "MenuItemCheckBox",
    "RadioButton",
    "Tab",
];
/// As long as one of these is open, nothing else can be used.
const DIALOGS: [&str; 3] = ["AlertDialog", "Dialog", "Menu"];

/// Something a screen reader can go to.
#[derive(Clone, Debug)]
pub struct Node {
    /// What it is and what it is in. The same one has the same path the next
    /// time, unless it is called something else by then.
    path: String,
    /// What it is in, as places in the list.
    inside: Vec<usize>,
    role: String,
    /// For a text, that is what it says.
    name: String,
    /// Everything else that is told about it.
    more: BTreeMap<String, Value>,
    has_focus: bool,
    is_usable: bool,
}

impl Node {
    pub fn is_one_of(&self, roles: &[&str]) -> bool {
        roles.contains(&&*self.role)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn has_focus(&self) -> bool {
        self.has_focus
    }
}

impl std::fmt::Display for Node {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} “{}”", self.role, self.name)?;
        for (key, value) in &self.more {
            write!(f, " {key}={value}")?;
        }
        if !self.is_usable {
            write!(f, " (of no use now)")?;
        }
        if self.has_focus {
            write!(f, " ← here")?;
        }
        Ok(())
    }
}

impl Bench {
    /// What is told about a window, from the top to the bottom.
    pub(super) fn spoken(&mut self, window: AnyWindowHandle) -> Vec<Node> {
        let mut cx = gpui::VisualTestContext::from_window(window, &self.cx);
        cx.simulate_accessibility_activation();
        names::take_unusable();
        let tree = cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.debug_a11y_tree_json().unwrap()
        });
        let unusable = names::take_unusable();
        let tree: Value = serde_json::from_str(&tree).unwrap();
        let focus = match &tree["active_descendant_focus"] {
            Value::Null => &tree["gpui_focus"],
            item => item,
        };
        let mut nodes: Vec<Node> = Vec::new();
        let mut left: Vec<(Value, Vec<usize>)> = vec![(tree["root"].clone(), Vec::new())];
        while let Some((id, inside)) = left.pop() {
            let node = &tree["nodes"][id.as_str().unwrap()];
            let mut more: BTreeMap<String, Value> = node["aria"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let mut text = |key: &str| {
                let text = more.remove(key)?;
                Some(text.as_str().unwrap().to_owned())
            };
            let role = text("role").unwrap();
            let name = match &*role {
                "Label" => text("value"),
                _ => text("label"),
            };
            let name = name.unwrap_or_default();
            let path = match inside.last() {
                Some(&parent) => format!("{}/{role} {name}", nodes[parent].path),
                None => String::new(),
            };
            let children = node["children"].as_array().cloned().unwrap_or_default();
            let within = [&inside[..], &[nodes.len()]].concat();
            left.extend(children.into_iter().rev().map(|it| (it, within.clone())));
            nodes.push(Node {
                is_usable: !unusable.contains(&name),
                has_focus: *focus == id,
                path,
                inside,
                role,
                name,
                more,
            });
        }
        nodes
    }

    /// What is wrong with what is told about a window.
    pub(super) fn listen_to(&mut self, window: AnyWindowHandle) -> BTreeSet<String> {
        let nodes = self.spoken(window);
        let mut faults = BTreeSet::new();
        let mut known = BTreeSet::new();
        for node in nodes.iter().filter(|node| node.role != "TextRun") {
            if node.name.trim() != node.name || node.name.is_empty() {
                faults.insert(format!("{node} has no good name"));
            }
            let about = [&node.more.get("description"), &node.more.get("value")];
            for text in about.into_iter().flatten().filter_map(|it| it.as_str()) {
                if text.trim() != text {
                    faults.insert(format!("{node} has blanks around a text"));
                }
            }
            let place = (node.inside.last(), &node.role, &node.name);
            if node.is_one_of(&CONTROLS) && !known.insert(place) {
                faults.insert(format!("There are two of {node}"));
            }
            // “3 of 20”. How many there are is asked of what they are in.
            if node.is_one_of(&ITEMS) {
                let number = |node: &Node, key: &str| node.more.get(key)?.as_u64();
                let mut around = node.inside.iter().rev().map(|&at| &nodes[at]);
                let count = around.find_map(|node| number(node, "size_of_set"));
                let place = number(node, "position_in_set");
                if place.is_none() || place >= count || number(node, "size_of_set").is_some() {
                    faults.insert(format!("{node} is at {place:?} of {count:?}"));
                }
            }
        }
        let here = nodes.iter().filter(|node| node.has_focus);
        let is_open = nodes.iter().any(|node| node.role == "MultilineTextInput");
        match here.count() {
            1 => {}
            // The window itself has it then.
            0 if !is_open => {}
            count => {
                faults.insert(format!("The keyboard is in {count} places"));
                for node in &nodes {
                    println!("{}{node}", "  ".repeat(node.inside.len()));
                }
            }
        }
        faults
    }

    /// Goes wherever the keyboard gets to: from part to part, and with Tab in
    /// each of them.
    fn tour(&mut self, window: AnyWindowHandle) -> Vec<Node> {
        let mut seen: Vec<Node> = Vec::new();
        for _ in 0..12 {
            loop {
                let here = self.spoken(window).into_iter().find(|node| node.has_focus);
                let Some(here) = here else {
                    break;
                };
                // What is chosen in a list stands for all of it.
                let is_known = seen.iter().any(|node| node.path == here.path);
                let is_text = here.role == "MultilineTextInput";
                if !is_known {
                    seen.push(here);
                }
                if is_known || is_text {
                    break;
                }
                self.keys_in(window, "tab");
            }
            self.keys_in(window, "f6");
        }
        seen
    }

    /// What cannot be done without a mouse.
    fn out_of_reach(&mut self, window: AnyWindowHandle) -> BTreeSet<String> {
        let mut faults = BTreeSet::new();
        let before = self.spoken(window);
        let dialog = before.iter().rposition(|node| node.is_one_of(&DIALOGS));
        // Some things are only there while the keyboard is in a certain place.
        let mut seen = self.tour(window);
        seen.extend(self.tour(window));
        println!("the way of the keyboard:");
        for node in &seen {
            println!("  {node}");
        }
        let nodes = self.spoken(window);
        let reached = |node: &Node| {
            let inside = format!("{}/", node.path);
            let is_it = |it: &Node| it.path == node.path || it.path.starts_with(&inside);
            seen.iter().any(is_it)
        };
        for (index, node) in nodes.iter().enumerate() {
            let is_item = node.inside.iter().any(|&at| nodes[at].is_one_of(&ITEMS));
            let is_covered =
                dialog.is_some_and(|dialog| index != dialog && !node.inside.contains(&dialog));
            // The arrows between two texts. There are commands for them.
            let has_command = node.name.starts_with("Use the ");
            let is_needed = !is_item && !is_covered && !has_command;
            let should = node.is_one_of(&CONTROLS) && node.is_usable && is_needed;
            if should && !reached(node) {
                faults.insert(format!("The keyboard does not get to {node}"));
            }
            if (is_covered || !node.is_usable) && seen.iter().any(|it| it.path == node.path) {
                faults.insert(format!("The keyboard should not get to {node}"));
            }
        }
        faults
    }

    /// Everything that has to be right about a window for people who cannot see
    /// it, or cannot use a mouse.
    fn examine(&mut self, window: AnyWindowHandle, what: &str) {
        let mut faults = self.listen_to(window);
        faults.extend(self.out_of_reach(window));
        if !faults.is_empty() {
            for node in self.spoken(window) {
                println!("{}{node}", "  ".repeat(node.inside.len()));
            }
        }
        assert!(faults.is_empty(), "{what}: {faults:#?}");
    }
}

#[gpui::test]
fn everything_is_told_and_in_reach(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.cx.update(question::draw_here);
    let window: AnyWindowHandle = bench.window.into();
    while !bench.names().is_empty() {
        bench.run(A::CloseTab);
    }
    bench.examine(window, "nothing open");
    bench.open("main.rs");
    bench.examine(window, "a file");
    bench.open("prose.md");
    let folder = bench.files.path().to_owned();
    bench.run(A::OpenPath(folder));
    bench.wait(300);
    bench.examine(window, "a folder");
    bench.run(A::SplitRight);
    bench.examine(window, "a split page");
    bench.run(A::CloseSplit);
    bench.run(A::FindInFiles);
    bench.examine(window, "the form for finding in files");
    bench.type_in("name");
    bench.keys("enter");
    bench.wait(500);
    bench.examine(window, "results");
    bench.run(A::ShowFiles);
    bench.run(A::Replace);
    bench.examine(window, "the find bar without a text");
    bench.type_in("name");
    bench.wait(300);
    bench.examine(window, "the find bar");
    bench.keys("escape escape");
    for button in ["Symbols", "Bookmarks and Highlights"] {
        bench.press(button);
        bench.examine(window, button);
    }
    bench.edit(Command::ToggleBookmark);
    let text = bench.text();
    for (pen, word) in text.split_whitespace().take(2).enumerate() {
        let start = text.find(word).unwrap();
        bench.select(&[start..start + word.len()]);
        bench.edit(Command::ToggleMark(pen as u8));
    }
    bench.examine(window, "bookmarks and highlights");
    // Which highlighter it was is not told by its color alone.
    let nodes = bench.spoken(window);
    for name in ["Line 1: ", "Line 1, yellow: ", ", green: "] {
        let is_told = nodes.iter().any(|node| node.name().contains(name));
        assert!(is_told, "nothing says “{name}”: {nodes:#?}");
    }
    bench.run(A::GoToSymbol);
    bench.examine(window, "the palette");
    bench.keys("escape");
    bench.run(A::ChooseEncoding);
    bench.examine(window, "text encodings");
    bench.keys("escape");
    if !cfg!(target_os = "macos") {
        bench.press("Open Menu");
        bench.examine(window, "the menu");
        bench.keys("down right down");
        bench.examine(window, "a menu in the menu");
        bench.keys("escape escape escape");
    }
    bench.open("main.rs");
    bench.edit(Command::Insert("x".into()));
    bench.run(A::CompareWithSaved);
    bench.wait(300);
    bench.examine(window, "a comparison");
    bench.run(A::CloseTab);
    bench.run(A::CloseTab);
    bench.examine(window, "a question");
}

#[gpui::test]
fn settings_are_told_and_in_reach(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.cx.update(question::draw_here);
    bench.cx.update(|cx| {
        update_settings(cx, |settings| {
            settings.tab_width = 3;
            settings
                .file_types
                .insert("*.conf".to_owned(), "ini".to_owned());
        });
    });
    for section in Section::ALL {
        bench.cx.update(|cx| crate::preferences::open(section, cx));
        bench.settle();
        let settings = bench.settings_window().expect("no settings window").into();
        bench.examine(settings, &format!("{section:?}"));
    }
    let settings: AnyWindowHandle = bench.settings_window().unwrap().into();
    for text in ["tab", "nothing like this"] {
        bench
            .cx
            .update(|cx| crate::preferences::open(Section::General, cx));
        bench.settle();
        bench.keys_in(settings, "f6 f6 f6 f6");
        bench.cx.simulate_keystrokes(settings, "ctrl-f");
        bench.cx.simulate_input(settings, text);
        bench.settle();
        bench.examine(settings, text);
    }
}

/// What is told of a text, where that starts, and what is selected.
fn told(bench: &mut Bench) -> (usize, String) {
    bench.spoken(bench.window.into());
    bench.with_view(|view, _, _| view.told())
}

/// Braille displays, dictation and the like read a text, select in it and write.
#[gpui::test]
fn a_helper_works_with_a_text(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    for (name, text) in [("main.rs", CODE), ("table.csv", TABLE), ("empty.txt", "")] {
        bench.open(name);
        assert_eq!(told(&mut bench), (0, text.to_owned()));
    }
    bench.open("main.rs");
    told(&mut bench);
    // Wherever it wants, in both directions, and not in the middle of a letter.
    let word = CODE.find("println").unwrap();
    for places in [[word, word + 7], [word + 7, word], [0, CODE.len()], [3, 3]] {
        bench.with_view(|view, window, cx| view.select_as_helper(places, window, cx));
        let found = bench.with_view(|view, _, _| {
            let selection = view.selections().primary();
            [selection.anchor, selection.head]
        });
        assert_eq!(found, places);
    }
    // What it writes takes the place of everything, and can be undone at once.
    bench.with_view(|view, window, cx| view.write_as_helper("one\ntwo", window, cx));
    assert_eq!(bench.text(), "one\ntwo");
    bench.edit(Command::Undo);
    assert_eq!(bench.text(), CODE);
    bench.run(A::ToggleReadOnly);
    told(&mut bench);
    bench.with_view(|view, window, cx| view.write_as_helper("three", window, cx));
    assert_eq!(bench.text(), CODE);
}

/// Of a large text it gets to know what is around the screen, and it can only
/// work with that.
#[gpui::test]
fn a_helper_and_a_large_text(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let lines: String = (1..=20_000)
        .map(|number| format!("line {number}\n"))
        .collect();
    fs::write(bench.files.path().join("large.txt"), &lines).unwrap();
    bench.open("large.txt");
    for number in [1, 7_777, 20_000] {
        let line = format!("line {number}\n");
        let at = lines.find(&line).unwrap();
        bench.with_view(|view, window, cx| view.go_to(at..at + 4, window, cx));
        let (start, told) = told(&mut bench);
        assert!(told.len() < 20_000, "{} bytes", told.len());
        assert!(lines[start..].starts_with(&told));
        assert!(told.contains(&line), "line {number} is not told");
    }
    bench.with_view(|view, window, cx| view.write_as_helper("short", window, cx));
    assert_eq!(bench.text(), lines);
    // The screen goes along when it reads on.
    let (start, text) = told(&mut bench);
    let tops = [start, start + text.len()].map(|place| {
        bench.with_view(|view, window, cx| view.select_as_helper([place; 2], window, cx));
        bench.settle();
        bench.with_view(|view, _, _| {
            let place = place.min(lines.len() - 2);
            let mut rows = view.frame().unwrap().rows.iter();
            assert!(rows.any(|row| row.row.range.contains(&place)), "{place}");
            view.position().row
        })
    });
    assert!(tops[0] < tops[1], "{tops:?}");
    // The same for a line that never ends.
    let row = "0123456789".repeat(50_000);
    fs::write(bench.files.path().join("row.txt"), &row).unwrap();
    bench.open("row.txt");
    for at in [0, 250_000, row.len()] {
        bench.with_view(|view, window, cx| view.go_to(at..at, window, cx));
        let (start, told) = told(&mut bench);
        assert!((1..10_000).contains(&told.len()), "{} bytes", told.len());
        assert!(
            start <= at && at <= start + told.len(),
            "{at}: from {start}"
        );
    }
}

/// Blanks, and what cannot be seen or needs something to stand on.
#[gpui::test]
fn odd_characters_have_good_names(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    let odd = "a\u{3000}\u{A0}\u{301}\u{FE0F}\u{200D}\u{200B}\u{7}\té";
    bench.edit(Command::Insert(odd.into()));
    bench.edit(Command::SelectAll);
    bench.run(A::InspectCharacters);
    let window = bench.window.into();
    let all = bench.spoken(window);
    let told = |what: &str| all.iter().any(|node| node.name.contains(what));
    for what in ["a   U+0061", "U+3000", "◌\u{301}   U+0301", "ZWSP   U+200B"] {
        assert!(told(what), "{what}");
    }
    assert_eq!(bench.listen_to(window), BTreeSet::new());
}

#[gpui::test]
fn blank_lines_that_were_found_have_good_names(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.edit(Command::Insert("one two \n\t\n".into()));
    bench.run(A::Find);
    bench.type_in("[ \\t]");
    bench.press("Regular Expression");
    bench.run(A::FindAll);
    bench.wait(300);
    let window = bench.window.into();
    let all = bench.spoken(window);
    for what in ["Line 1: one two", "Line 2, only blanks"] {
        assert!(all.iter().any(|node| node.name == what), "{what}");
    }
    assert_eq!(bench.listen_to(window), BTreeSet::new());
}
