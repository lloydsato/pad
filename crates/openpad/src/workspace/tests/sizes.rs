//! The windows at every size, from the smallest to the largest: nothing is cut
//! off, squeezed or on top of something else, and what does not fit can be
//! scrolled to.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{Decorations, Size, Tiling};
use openpad_core::settings::ScrollBars;

use super::*;
use crate::{
    state::update_settings,
    ui::names::{self, Place},
};

/// Less than this is a matter of rounding.
const SLACK: Pixels = px(1.0);

/// Sizes from the largest to `least`, close together where little fits.
/// `EVERY_WIDTH=1` tries all of them, which takes a while.
fn sizes((width, height): (usize, usize)) -> Vec<(f32, f32)> {
    let step = match std::env::var_os("EVERY_WIDTH") {
        Some(_) => 1,
        None => 17,
    };
    let narrow = (width..1120).step_by(step);
    let widths = narrow.chain([1120, 1280, 1440, 1920, 2560, 3440]);
    let heights = [height, 420.max(height), 560, 800, 1300];
    let mut sizes: Vec<(f32, f32)> = widths
        .enumerate()
        .map(|(index, width)| (width as f32, heights[index % heights.len()] as f32))
        .chain(heights.map(|height| (width as f32, height as f32)))
        .chain([(3440.0, 1300.0)])
        .collect();
    sizes.reverse();
    sizes
}

fn visible(place: &Place) -> Bounds<Pixels> {
    place.bounds.intersect(&place.opening)
}

fn is_inside(inner: &Bounds<Pixels>, outer: &Bounds<Pixels>) -> bool {
    inner.left() >= outer.left() - SLACK
        && inner.right() <= outer.right() + SLACK
        && inner.top() >= outer.top() - SLACK
        && inner.bottom() <= outer.bottom() + SLACK
}

fn is_cut_at_a_side(place: &Place) -> bool {
    visible(place).size.width < place.bounds.size.width - SLACK
}

fn is_cut_above_or_below(place: &Place) -> bool {
    visible(place).size.height < place.bounds.size.height - SLACK
}

/// What a control says, and not a control of its own.
fn is_text(place: &Place) -> bool {
    place.name.starts_with("the text ")
}

/// Whether one of two things is so small and the other so close that they are
/// easily mixed up. A circle with a diameter of 24 points around the middle of
/// something small has to be free (WCAG 2.2, 2.5.8). It says nothing about what
/// is inside of something else, which may be no more than a part of the window.
fn is_hard_to_hit(one: &Place, other: &Place) -> bool {
    let radius = px(crate::ui::TARGET / 2.0);
    let is_small = |place: &Place| {
        let size = place.bounds.size;
        size.width < radius * 2.0 - SLACK || size.height < radius * 2.0 - SLACK
    };
    // How far it is from the middle of one to the edge of the other.
    let distance = |from: &Place, to: &Place| {
        let (from, to) = (from.bounds.center(), visible(to));
        let x = (to.left() - from.x).max(from.x - to.right()).max(px(0.0));
        let y = (to.top() - from.y).max(from.y - to.bottom()).max(px(0.0));
        point(x, y).magnitude()
    };
    let radius = f64::from(radius - SLACK);
    let cannot_be_hit = |place: &Place| is_text(place) || is_cut_above_or_below(place);
    let (a, b) = (&one.bounds, &other.bounds);
    if cannot_be_hit(one) || cannot_be_hit(other) || is_inside(a, b) || is_inside(b, a) {
        return false;
    }
    match (is_small(one), is_small(other)) {
        (false, false) => false,
        (true, false) => distance(one, other) < radius,
        (false, true) => distance(other, one) < radius,
        (true, true) => {
            let apart = one.bounds.center() - other.bounds.center();
            apart.magnitude() < radius * 2.0
                || distance(one, other) < radius
                || distance(other, one) < radius
        }
    }
}

impl Bench {
    /// Draws a window, and tells where everything is.
    pub(super) fn places(&mut self, window: AnyWindowHandle) -> Vec<Place> {
        let draw = |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
            names::take_places();
            window.draw(cx).clear(cx);
            // Nothing can be seen outside of the frame.
            let (origin, size) = (crate::frame::inset(window), crate::frame::size(window));
            let mut places = names::take_places();
            // The field of a short list has no height: it only takes the keys.
            places.retain(|place| place.opening.size.height > px(0.0));
            for place in &mut places {
                place.opening = place.opening.intersect(&Bounds::new(origin, size));
            }
            places
        };
        self.cx.update_window(window, draw).unwrap()
    }

    fn scroll(&mut self, window: AnyWindowHandle, position: Point<Pixels>, by: Pixels) {
        let mut cx = gpui::VisualTestContext::from_window(window, &self.cx);
        cx.simulate_mouse_move(position, None, Modifiers::none());
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), by)),
            ..Default::default()
        });
    }

    /// Whether scrolling brings something into view that is cut off.
    fn can_be_reached(&mut self, window: AnyWindowHandle, place: &Place) -> bool {
        let opening = place.opening;
        let by = match place.bounds.bottom() > opening.bottom() {
            true => opening.bottom() - place.bounds.bottom(),
            false => opening.top() - place.bounds.top(),
        };
        // In a narrow window a menu covers most of the one that it is from.
        let pointer = opening.center() - point(opening.size.width * 0.3, px(0.0));
        self.scroll(window, pointer, by);
        let places = self.places(window);
        self.scroll(window, pointer, -by);
        // A list can have the same name as what it is in.
        let is_same = |found: &&Place| {
            let other = found.bounds.size - place.bounds.size;
            found.name == place.name && other.width.abs() <= SLACK && other.height.abs() <= SLACK
        };
        let found: Vec<&Place> = places.iter().filter(is_same).collect();
        let is_shown = found.iter().any(|place| !is_cut_above_or_below(place));
        if !is_shown {
            println!("scrolled by {by:?}, it goes from {place:?} to {found:?}");
        }
        is_shown
    }

    /// The names of all tabs, and where the active one is. After scrolling by
    /// hand it may be anywhere, until the app brings it into view again.
    pub(super) fn tabs(&mut self) -> (BTreeSet<String>, Option<Bounds<Pixels>>) {
        let look = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
            let tabs = workspace.tabs.iter();
            let names = tabs.clone().flat_map(|tab| {
                let close = format!("Close {}", tab.name(cx));
                [tab.spoken_name(cx), close]
            });
            let names = names.collect();
            let active = workspace.active_tab().map(|tab| tab.id);
            let index = tabs.clone().position(|tab| Some(tab.id) == active);
            let strip = &workspace.tab_scroll;
            let place = index.and_then(|index| strip.bounds_for_item(index));
            // Without what reaches over its neighbours.
            let reach = px(crate::ui::TARGET);
            let place = place.map(|place| {
                let place = place + strip.offset();
                let corner = place.origin + point(reach, px(0.0));
                Bounds::new(corner, place.size - size(reach * 2.0, px(0.0)))
            });
            (names, place, workspace.tabs_look, strip.offset().x)
        };
        let (names, active, look, offset) = self.window.update(&mut self.cx, look).unwrap();
        let window = self.window.into();
        let is_scrolled = match self.strips.get(&window) {
            Some(&(before, was_at, was_scrolled)) if before == look => {
                was_scrolled || was_at != offset
            }
            _ => false,
        };
        self.strips.insert(window, (look, offset, is_scrolled));
        (names, active.filter(|_| !is_scrolled))
    }

    /// What is wrong with how a window looks, and everything that was looked at.
    pub(super) fn look_at(&mut self, window: AnyWindowHandle) -> (BTreeSet<String>, Vec<Place>) {
        let mut places = self.places(window);
        let mut faults = BTreeSet::new();
        let again = self.places(window);
        if again != places {
            let gone = places.iter().filter(|place| !again.contains(place));
            let new = again.iter().filter(|place| !places.contains(place));
            let (gone, new) = (gone.take(4), new.take(4));
            println!("gone: {:?}", gone.collect::<Vec<_>>());
            println!("new: {:?}", new.collect::<Vec<_>>());
            faults.insert("The window looks different when it is drawn again".to_owned());
        }
        let (tabs, active) = self.tabs();
        let inset =
            |_: gpui::AnyView, window: &mut Window, _: &mut App| crate::frame::inset(window);
        let strip = self.cx.update_window(window, inset).unwrap().y + px(44.0);
        let is_main = window == self.window.into();
        let is_tab =
            |place: &Place| is_main && place.bounds.top() < strip && tabs.contains(&*place.name);
        // Tabs may be scrolled away, unless they are the active one.
        let is_active =
            |place: &Place| active.is_some_and(|active| active.contains(&place.bounds.center()));
        let may_be_cut = |place: &Place| is_tab(place) && !is_active(place);
        let is_end = |place: &Place| ["Earlier Tabs", "Later Tabs"].contains(&&*place.name);
        let (fades, others): (Vec<Place>, Vec<Place>) =
            places.into_iter().partition(|place| place.name == "a fade");
        places = others;
        if let Some(active) = active.filter(|_| is_main) {
            for fade in fades {
                let both = fade.bounds.intersect(&active).size;
                if both.width > SLACK && both.height > SLACK {
                    println!("{fade:?} is over the active tab at {active:?}");
                    faults.insert("The active tab fades out".to_owned());
                }
            }
        }
        // What lies over everything else is looked at alone.
        let is_above = |place: &Place| place.name == "above the rest";
        if let Some(above) = places.iter().rposition(is_above) {
            places.drain(..=above);
        }
        // What is written in a field is in the middle of it.
        let is_line = |place: &Place| place.name == "the line of a field";
        let (lines, others): (Vec<Place>, Vec<Place>) = places.into_iter().partition(is_line);
        places = others;
        for line in lines {
            let middle = line.bounds.center();
            // Neither is looked at where it is scrolled away.
            let is_there = |place: &&Place| visible(place).contains(&middle);
            if !is_there(&&line) {
                continue;
            }
            let around = places.iter().filter(is_there);
            let around = around.min_by_key(|place| place.bounds.size.height);
            let Some(around) = around else {
                faults.insert("There is a field without a name".to_owned());
                continue;
            };
            if (around.bounds.center().y - middle.y).abs() > px(1.0) {
                println!("not in the middle: {line:?} in {around:?}");
                faults.insert(format!("“{}” is not in the middle", around.name));
            }
        }
        // Nothing that can be seen is below a scroll bar.
        let is_room = |place: &Place| place.name == "the room for a bar";
        let (rooms, others): (Vec<Place>, Vec<Place>) = places.into_iter().partition(is_room);
        places = others;
        for (room, place) in rooms
            .iter()
            .flat_map(|room| places.iter().map(move |place| (room, place)))
        {
            let (a, b) = (visible(room), visible(place));
            let both = a.intersect(&b).size;
            let is_below = both.width > SLACK && both.height > SLACK && !is_inside(&a, &b);
            if is_below {
                println!("below {room:?}: {place:?}");
                faults.insert(format!("“{}” is below a scroll bar", place.name));
            }
        }
        for place in &places {
            let (name, size) = (&place.name, place.bounds.size);
            if is_cut_at_a_side(place) && !may_be_cut(place) {
                println!("cut off: {place:?}");
                faults.insert(format!("“{name}” is cut off at a side"));
            }
            if size.width < px(place.least) - SLACK || size.height < px(14.0) {
                faults.insert(format!("“{name}” is squeezed"));
            }
        }
        for (index, one) in places.iter().enumerate() {
            for other in &places[index + 1..] {
                let is_meant = may_be_cut(one) && is_end(other);
                if is_hard_to_hit(one, other) && !is_meant {
                    println!("too close: {one:?} {other:?}");
                    let (one, other) = (&one.name, &other.name);
                    faults.insert(format!("“{one}” and “{other}” are easily mixed up"));
                }
                let (a, b) = (visible(one), visible(other));
                let both = a.intersect(&b).size;
                let is_over = both.width > SLACK && both.height > SLACK;
                if is_over && !is_meant && !is_inside(&a, &b) && !is_inside(&b, &a) {
                    println!("on top of each other: {one:?} {other:?}");
                    let (one, other) = (&one.name, &other.name);
                    faults.insert(format!("“{one}” and “{other}” are on top of each other"));
                }
            }
        }
        // The first and the last of what is cut off in each place that scrolls.
        let cut: Vec<&Place> = places
            .iter()
            .filter(|place| !is_text(place) && !is_tab(place))
            .filter(|place| is_cut_above_or_below(place))
            .collect();
        let mut ends: Vec<[&Place; 2]> = Vec::new();
        for place in cut {
            let known = ends
                .iter_mut()
                .find(|[first, _]| first.opening == place.opening);
            let Some([first, last]) = known else {
                ends.push([place, place]);
                continue;
            };
            if place.bounds.top() < first.bounds.top() {
                *first = place;
            }
            if place.bounds.bottom() > last.bounds.bottom() {
                *last = place;
            }
        }
        for place in ends.iter().flatten() {
            // Something else may have come in just now.
            let found = (0..2).any(|_| {
                let now = self.places(window);
                let is_same = |now: &&Place| now.name == place.name;
                let now = now.iter().rfind(is_same).unwrap_or(place);
                !is_cut_above_or_below(now) || self.can_be_reached(window, now)
            });
            if !found {
                faults.insert(format!("“{}” cannot be reached", place.name));
            }
        }
        if !faults.is_empty() && std::env::var("SHOW").is_ok() {
            for place in &places {
                println!("    {place:?}");
            }
        }
        (faults, places)
    }
}

/// One window, to be looked at in many sizes.
struct Gallery {
    bench: Bench,
    window: AnyWindowHandle,
    least: (usize, usize),
    /// How large everything with a name is where there is room enough. Nothing
    /// for what contains something else, which can grow.
    usual: BTreeMap<String, Vec<Option<Size<Pixels>>>>,
    faults: BTreeMap<String, Vec<(f32, f32)>>,
}

impl Gallery {
    fn new(bench: Bench) -> Self {
        Self {
            window: bench.window.into(),
            bench,
            least: (420, 300),
            usual: BTreeMap::new(),
            faults: BTreeMap::new(),
        }
    }

    fn resize(&mut self, (width, height): (f32, f32)) {
        let margins = self.bench.cx.update_window(self.window, |_, window, _| {
            window.viewport_size() - crate::frame::size(window)
        });
        let size = size(px(width), px(height)) + margins.unwrap();
        self.bench.cx.simulate_window_resize(self.window, size);
        self.bench.settle();
    }

    fn look(&mut self, size: (f32, f32)) {
        self.resize(size);
        let (mut faults, places) = self.bench.look_at(self.window);
        for place in &places {
            let (name, size) = (&place.name, place.bounds.size);
            let usual = self.usual.entry(name.clone()).or_insert_with(|| {
                let same = places.iter().filter(|other| other.name == *name);
                let size = |place: &Place| {
                    let is_in = |other: &&Place| is_inside(&other.bounds, &place.bounds);
                    let is_alone = places.iter().filter(is_in).count() == 1;
                    is_alone.then_some(place.bounds.size)
                };
                same.map(size).collect()
            });
            let is_usual = |usual: &Option<Size<Pixels>>| {
                usual.is_none_or(|usual| {
                    let (lower, narrower) = (usual.height - size.height, usual.width - size.width);
                    // A picture is smaller in both directions.
                    lower.abs() <= SLACK || (lower > px(0.0) && lower <= narrower)
                })
            };
            // Only a text can take more lines where it is narrow.
            if !is_text(place) && !usual.iter().any(is_usual) {
                faults.insert(format!("“{name}” is not always as high"));
            }
        }
        for fault in faults {
            self.faults.entry(fault).or_default().push(size);
        }
    }

    /// Looks at everything there is at all sizes.
    fn walk(&mut self, what: &str) {
        self.walk_through(sizes(self.least), what);
    }

    fn walk_through(&mut self, sizes: impl IntoIterator<Item = (f32, f32)>, what: &str) {
        self.usual.clear();
        for size in sizes {
            self.look(size);
        }
        let faults = std::mem::take(&mut self.faults);
        for (fault, sizes) in &faults {
            let (widest, narrowest) = (sizes[0], sizes[sizes.len() - 1]);
            println!(
                "{what}: {fault}, {} times from {widest:?} to {narrowest:?}",
                sizes.len()
            );
        }
        assert!(faults.is_empty(), "{what}");
    }
}

const LONG: &str = "a-component-with-a-very-long-name.integration.test.tsx";
const REPORT: &str = "Quarterly Report (final) (really final) 2026-12-31.md";
const DEEP: &str = "deep/down/in/many/folders/inside of/each other";
const JAPANESE: &str = "とても長い名前のファイルがここにあります.txt";

impl Bench {
    /// A project with names as people really have them.
    fn with_long_names(cx: &mut TestAppContext) -> Self {
        let mut bench = Self::new(cx);
        // They take the most room that way.
        bench.cx.update(|cx| {
            update_settings(cx, |settings| settings.scroll_bars = ScrollBars::Always);
        });
        let folder = bench
            .files
            .path()
            .join("a folder with a rather long name as well");
        let deep = folder.join(DEEP);
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("found.rs"), CODE).unwrap();
        for name in [LONG, REPORT, JAPANESE] {
            fs::write(bench.files.path().join(name), CODE).unwrap();
            fs::write(folder.join(name), PROSE).unwrap();
        }
        let files = bench.files.path().to_owned();
        bench.run(A::OpenPath(files));
        bench
    }
}

/// Changes what a document was read from, as another app would.
fn write_over(bench: &mut Bench, name: &str) {
    bench.wait(1000);
    fs::write(bench.files.path().join(name), "something else\n").unwrap();
    bench.wait(5000);
}

#[gpui::test]
fn nothing_open(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    Gallery::new(bench).walk("nothing open yet");
    bench = Bench::with_long_names(cx);
    for name in [LONG, REPORT, JAPANESE, "main.rs", "data.json", "prose.md"] {
        bench.open(name);
        bench.run(A::CloseTab);
    }
    let mut gallery = Gallery::new(bench);
    gallery.walk("files that were open before");
    let sizes = (300..480).map(|height| (900.0, height as f32));
    gallery.walk_through(sizes, "files that were open before, in low windows");
    gallery.bench.run(A::ToggleSidebar);
    gallery.walk("files that were open before, without the sidebar");
}

#[gpui::test]
fn one_text(cx: &mut TestAppContext) {
    let mut bench = Bench::new(cx);
    bench.open("main.rs");
    let mut gallery = Gallery::new(bench);
    gallery.walk("one text");
    gallery.bench.run(A::ToggleSidebar);
    gallery.walk("one text without the sidebar");
}

#[gpui::test]
fn folders_in_folders(cx: &mut TestAppContext) {
    let bench = Bench::with_long_names(cx);
    let mut gallery = Gallery::new(bench);
    gallery.resize((1000.0, 1300.0));
    gallery
        .bench
        .press("a folder with a rather long name as well");
    for name in DEEP.split('/') {
        gallery.bench.press(name);
    }
    let places = gallery.bench.places(gallery.window);
    assert!(places.iter().any(|place| place.name == "found.rs"));
    gallery.walk("folders in folders");
}

#[gpui::test]
fn many_tabs_with_long_names(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    for name in ["main.rs", REPORT, "data.json", JAPANESE, "table.csv", LONG] {
        bench.open(name);
    }
    bench.type_in("changed");
    let mut gallery = Gallery::new(bench);
    gallery.walk("the last of many tabs");
    gallery.bench.run(A::Tab(2));
    gallery.walk("one of many tabs");
    gallery.bench.run(A::SplitRight);
    gallery.walk("many tabs and two sides");
    gallery.bench.run(A::CloseSplit);
    gallery.bench.run(A::SplitDown);
    gallery.walk("many tabs and one side below the other");
}

#[gpui::test]
fn finding_and_replacing(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    bench.open(LONG);
    bench.run(A::Find);
    bench.type_in("name");
    let mut gallery = Gallery::new(bench);
    gallery.walk("finding");
    gallery.bench.run(A::Replace);
    gallery.walk("replacing");
    gallery.bench.run(A::SplitRight);
    gallery.walk("replacing in one of two sides");
    gallery.bench.run(A::CloseSplit);
    gallery.bench.press("Regular Expression");
    gallery.bench.type_in("(");
    gallery.walk("replacing with a mistake in the pattern");
}

#[gpui::test]
fn finding_in_files(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    bench.open(LONG);
    bench.run(A::FindInFiles);
    bench.type_in("name");
    bench.keys("enter");
    bench.wait(500);
    let mut gallery = Gallery::new(bench);
    for width in [180.0, 248.0, 520.0] {
        let set = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
            workspace.sidebar_width = width;
            cx.notify();
        };
        let window = gallery.bench.window;
        window.update(&mut gallery.bench.cx, set).unwrap();
        gallery.walk(&format!("matches in files, and {width} for the sidebar"));
    }
}

#[gpui::test]
fn two_texts_compared(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    bench.open(LONG);
    bench.type_in("changed\n");
    bench.run(A::CompareWithSaved);
    bench.wait(500);
    Gallery::new(bench).walk("a comparison");
}

#[gpui::test]
fn changes_by_another_app(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    bench.open(LONG);
    bench.type_in("changed");
    write_over(&mut bench, LONG);
    assert!(bench.place_of("Keep Mine", bench.window.into()).is_some());
    let mut gallery = Gallery::new(bench);
    gallery.walk("changed by another app");
    gallery.bench.run(A::SplitRight);
    gallery.walk("changed by another app, on two sides");
    gallery.bench.run(A::CloseSplit);
    gallery.bench.run(A::SplitDown);
    gallery.walk("changed by another app, above and below");
    gallery.bench.run(A::CloseSplit);
    gallery.bench.run(A::Replace);
    gallery.walk("changed by another app while replacing");
    gallery.bench.run(A::FindInFiles);
    gallery.bench.type_in("name");
    gallery.bench.keys("enter");
    gallery.bench.wait(500);
    gallery.walk("changed by another app while searching in files");
}

/// With everything open that takes height from the texts.
#[gpui::test]
fn low_windows(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    bench.open(LONG);
    bench.type_in("changed");
    write_over(&mut bench, LONG);
    bench.run(A::Replace);
    bench.keys("shift-tab");
    bench.type_in("name");
    bench.press("Find All");
    let heights = || (300..=700).rev().step_by(23).map(|height| height as f32);
    let widths = [1400.0, 900.0, 640.0, 420.0];
    let all = || widths.map(|width| heights().map(move |height| (width, height)));
    let mut gallery = Gallery::new(bench);
    gallery.walk_through(all().into_iter().flatten(), "a list below a text");
    gallery.bench.run(A::SplitDown);
    gallery.walk_through(all().into_iter().flatten(), "a list below two texts");
    gallery.bench.run(A::CompareWithSaved);
    gallery.walk_through(all().into_iter().flatten(), "a list below a comparison");
}

#[gpui::test]
fn messages_and_mistakes(cx: &mut TestAppContext) {
    let bench = Bench::with_long_names(cx);
    let settings = bench.home.path().join("settings.toml");
    fs::write(&settings, "# Mine\ntab-width = 3\nfont = \n").unwrap();
    let mut bench = bench.restart();
    bench.open(LONG);
    let mut gallery = Gallery::new(bench);
    gallery.walk("a mistake in the settings");
    gallery.bench.press("OK");
    gallery.bench.run(A::RecordMacro);
    for _ in 0..12 {
        gallery.bench.type_in("x");
        gallery.bench.edit(Command::Move(Motion::Left));
    }
    gallery.walk("recording");
    let say = |workspace: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
        let text = "“a-component-with-a-very-long-name.integration.test.tsx” could not be saved: \
            there is no space left on the disk";
        workspace.say(text.to_owned(), true, cx);
    };
    let window = gallery.bench.window;
    window.update(&mut gallery.bench.cx, say).unwrap();
    gallery.walk("a long message while recording");
}

#[gpui::test]
fn the_other_parts_of_the_sidebar(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    bench.open(LONG);
    bench.edit(Command::ToggleBookmark);
    bench.run(A::ShowSymbols);
    let mut gallery = Gallery::new(bench);
    gallery.walk("symbols");
    gallery.bench.run(A::ShowBookmarks);
    gallery.walk("bookmarks");
}

/// What opens above everything else.
#[gpui::test]
fn lists_and_menus(cx: &mut TestAppContext) {
    for (command, text, what) in [
        (A::Palette, "", "the palette"),
        (A::Palette, "line", "commands with a word"),
        (A::Palette, "nothing like this", "nothing found"),
        (A::GoToFile, "a", "files"),
        (A::GoToSymbol, "", "symbols of a text"),
        (A::ChooseEncoding, "", "encodings"),
        (A::ChooseLanguage, "", "languages"),
        (A::ChooseTheme, "", "themes"),
        (A::Versions, "", "older versions"),
    ] {
        let mut bench = Bench::with_long_names(cx);
        bench.open(LONG);
        bench.type_in("changed");
        bench.run(A::Save);
        bench.wait(1000);
        let mut gallery = Gallery::new(bench);
        gallery.bench.run(command);
        gallery.bench.type_in(text);
        gallery.walk(what);
    }
}

impl Gallery {
    fn click_at(&mut self, x: f32, y: f32, button: MouseButton) {
        let window = self.window;
        self.bench.click_in(window, point(px(x), px(y)), button, 1);
        self.bench.settle();
    }
}

#[gpui::test]
fn menus(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    for name in ["main.rs", REPORT, LONG] {
        bench.open(name);
    }
    let mut gallery = Gallery::new(bench);
    gallery.resize((900.0, 600.0));
    gallery.click_at(600.0, 200.0, MouseButton::Right);
    gallery.walk("the menu of a text");
    gallery.bench.keys("escape");
    gallery.bench.open(LONG);
    gallery.resize((900.0, 600.0));
    let tab = gallery
        .bench
        .places(gallery.window)
        .into_iter()
        .find(|place| place.name == LONG);
    let tab = tab.unwrap().bounds.center();
    gallery.click_at(tab.x.into(), tab.y.into(), MouseButton::Right);
    gallery.walk("the menu of a tab");
    gallery.bench.keys("escape");
    if !cfg!(target_os = "macos") {
        gallery.resize((900.0, 600.0));
        gallery.bench.press("Open Menu");
        gallery.walk("the menu of the window");
        for _ in 0..8 {
            gallery.bench.keys("down right");
            gallery.walk("a menu in the menu of the window");
            gallery.bench.keys("left");
        }
    }
}

#[gpui::test]
fn questions(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    bench.cx.update(question::draw_here);
    bench.open(LONG);
    bench.type_in("changed");
    bench.run(A::CloseTab);
    Gallery::new(bench).walk("a question");
}

#[gpui::test]
fn suggestions(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    bench.open("main.rs");
    bench.type_in("na");
    bench.wait(500);
    Gallery::new(bench).walk("suggestions");
}

#[gpui::test]
fn settings(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    bench.run(A::Settings);
    let window = bench.settings_window().expect("no settings window");
    let mut gallery = Gallery::new(bench);
    (gallery.window, gallery.least) = (window.into(), (740, 440));
    for section in Section::ALL {
        gallery
            .bench
            .cx
            .update(|cx| crate::preferences::open(section, cx));
        gallery.walk(&format!("the settings, {section:?}"));
    }
    gallery.bench.cx.simulate_input(window.into(), "line");
    gallery.walk("found in the settings");
}

/// Where the desktop leaves it to the app to draw the borders of its windows.
#[gpui::test]
fn with_borders_of_its_own(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    bench.cx.update(question::draw_here);
    bench.open("main.rs");
    bench.open(LONG);
    bench.type_in("changed");
    let borders = Decorations::Client {
        tiling: Tiling::default(),
    };
    let window = bench.window.into();
    bench.cx.simulate_window_decorations_change(window, borders);
    bench.settle();
    let mut gallery = Gallery::new(bench);
    gallery.walk("one text");
    gallery.bench.run(A::Palette);
    gallery.walk("the palette");
    gallery.bench.keys("escape");
    gallery.bench.run(A::CloseTab);
    gallery.walk("a question");
}

/// The desktop also says which buttons a window has, and on which side.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn buttons_where_the_desktop_has_them(cx: &mut TestAppContext) {
    use gpui::{WindowButton::*, WindowButtonLayout};

    let mut bench = Bench::with_long_names(cx);
    bench.open("main.rs");
    bench.open(LONG);
    let borders = Decorations::Client {
        tiling: Tiling::default(),
    };
    let window = bench.window.into();
    bench.cx.simulate_window_decorations_change(window, borders);
    bench.run(A::Settings);
    let settings: AnyWindowHandle = bench.settings_window().unwrap().into();
    bench
        .cx
        .simulate_window_decorations_change(settings, borders);
    let mut gallery = Gallery::new(bench);
    let all = [Close, Minimize, Maximize].map(Some);
    let none = [None; 3];
    let layouts = [
        (all, none),
        (none, [Some(Close), None, None]),
        ([Some(Close), None, None], [Some(Maximize), None, None]),
    ];
    for (left, right) in layouts {
        crate::frame::tests::LAYOUT.set(Some(WindowButtonLayout { left, right }));
        for (window, least) in [(window, (420, 300)), (settings, (740, 440))] {
            (gallery.window, gallery.least) = (window, least);
            gallery.walk(&format!("buttons at {left:?} and {right:?}"));
            let bench = &mut gallery.bench;
            let middle = bench
                .cx
                .update_window(window, |_, window, _| window.viewport_size().width / 2.0);
            let close = bench.place_of("Close", window).expect("it can be closed");
            assert_eq!(close.right() < middle.unwrap(), left[0] == Some(Close));
        }
        // The menu is right below its button, wherever that is.
        (gallery.window, gallery.least) = (window, (420, 300));
        gallery.resize((900.0, 700.0));
        let bench = &mut gallery.bench;
        bench.press("Open Menu");
        let button = bench.place_of("Open Menu", window).unwrap();
        let menu = bench.place_of("File", window).unwrap();
        assert!((button.left() - menu.left()).abs() < px(20.0));
        assert!(menu.top() >= button.bottom());
        bench.keys("escape");
    }
    crate::frame::tests::LAYOUT.set(None);
}

/// The same is true for tabs at the upper edge, but only there: otherwise it is
/// where windows are moved.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn tabs_reach_the_upper_edge(cx: &mut TestAppContext) {
    for tiling in [Tiling::default(), Tiling::tiled()] {
        let mut bench = Bench::new(cx);
        bench.open("main.rs");
        bench.open("prose.md");
        let window: AnyWindowHandle = bench.window.into();
        let borders = Decorations::Client { tiling };
        bench.cx.simulate_window_decorations_change(window, borders);
        bench.settle();
        let top = bench
            .cx
            .update_window(window, |_, window, _| crate::frame::inset(window).y)
            .unwrap();
        // The file is in the sidebar as well.
        let is_tab = |place: &Place| {
            place.name == "main.rs" && place.bounds.top() < top + px(crate::ui::TARGET)
        };
        let tab = bench.places(window).into_iter().find(is_tab);
        let tab = tab.expect("there is a tab").bounds;
        let above = point(tab.center().x, top + px(1.0));
        bench.click_in(window, above, MouseButton::Left, 1);
        bench.settle();
        let name = bench.with_view(|view, _, cx| view.buffer.read(cx).name().to_string());
        let expected = if tiling.top { "main.rs" } else { "prose.md" };
        assert_eq!(name, expected, "{tiling:?}");
    }
}

/// Where a window ends at the corner of the screen, the mouse stops there.
#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn buttons_reach_the_corners(cx: &mut TestAppContext) {
    use gpui::{WindowButton::*, WindowButtonLayout};
    let (one, none) = ([Some(Close), None, None], [None; 3]);
    let three = [Some(Minimize), Some(Maximize), Some(Close)];
    let free = Tiling::default();
    let at_left = Tiling {
        top: true,
        left: true,
        bottom: true,
        right: false,
    };
    for (left, right) in [(none, three), (one, none)] {
        crate::frame::tests::LAYOUT.set(Some(WindowButtonLayout { left, right }));
        for (tiling, is_settings) in [free, at_left, Tiling::tiled()]
            .into_iter()
            .flat_map(|tiling| [(tiling, false), (tiling, true)])
        {
            let mut bench = Bench::new(cx);
            bench.open("main.rs");
            bench.run(A::Settings);
            let window: AnyWindowHandle = match is_settings {
                true => bench.settings_window().unwrap().into(),
                false => bench.window.into(),
            };
            let borders = Decorations::Client { tiling };
            bench.cx.simulate_window_decorations_change(window, borders);
            bench.settle();
            let close = bench.place_of("Close", window).expect("it can be closed");
            let size = bench
                .cx
                .update_window(window, |_, window, _| crate::frame::size(window));
            let origin = bench
                .cx
                .update_window(window, |_, window, _| crate::frame::inset(window));
            let (is_at_right, size) = (left == none, size.unwrap());
            let corner = match is_at_right {
                true => point(size.width - px(1.0), px(0.0)),
                false => point(px(0.0), px(0.0)),
            };
            let corner = origin.unwrap() + corner;
            assert!(!close.contains(&corner));
            bench.click_in(window, corner, MouseButton::Left, 1);
            bench.settle();
            let is_open = bench.cx.windows().contains(&window);
            let ends = tiling.top
                && if is_at_right {
                    tiling.right
                } else {
                    tiling.left
                };
            assert_eq!(is_open, !ends, "{tiling:?} {is_settings} {is_at_right}");
            // The next one is alone again.
            for window in bench.cx.windows() {
                let close =
                    |_, window: &mut gpui::Window, _: &mut gpui::App| window.remove_window();
                let _ = bench.cx.update_window(window, close);
            }
        }
    }
    crate::frame::tests::LAYOUT.set(None);
}

/// A window is moved by its title bar, but not by what is in it. Windows decides
/// that on its own: a tab could not be dragged, and no text be selected.
#[gpui::test]
fn only_the_title_bar_is_the_title_bar(cx: &mut TestAppContext) {
    use crate::frame::tests::BAR_HEARD;
    let mut bench = Bench::new(cx);
    for name in ["main.rs", "prose.md", "data.json"] {
        bench.open(name);
    }
    bench.run(A::Settings);
    let settings = bench.settings_window().unwrap().into();
    for (window, height, least) in [(bench.window.into(), 44.0, 9), (settings, 64.0, 2)] {
        let borders = Decorations::Client {
            tiling: Tiling::tiled(),
        };
        bench.cx.simulate_window_decorations_change(window, borders);
        bench.settle();
        let places = bench.places(window);
        let bar = places.iter().filter(|place| {
            place.bounds.bottom() <= px(height) && place.bounds.size.width < px(300.0)
        });
        let mut pressed = Vec::new();
        for place in bar {
            BAR_HEARD.set(false);
            bench.scroll(window, place.bounds.center(), px(0.0));
            assert!(!BAR_HEARD.get(), "{window:?}: {place:?}");
            pressed.push(place.name.clone());
        }
        assert!(pressed.len() >= least, "{pressed:?}");
        // Between the tabs and the buttons at the end.
        let (plus, next) = match least {
            9 => ("New Note", "Split Side by Side"),
            _ => ("Search settings", "Close"),
        };
        let right = |name| bench.place_of(name, window).unwrap();
        let (plus, next) = (right(plus), right(next));
        let free = point((plus.right() + next.left()) / 2.0, px(20.0));
        BAR_HEARD.set(false);
        bench.scroll(window, free, px(0.0));
        assert!(BAR_HEARD.get(), "{free:?} of {window:?}");
    }
}

/// The wheel works over the tabs themselves, and over the buttons that lie on
/// them at the ends.
#[gpui::test]
fn the_wheel_scrolls_the_tabs(cx: &mut TestAppContext) {
    let mut bench = Bench::with_long_names(cx);
    for name in ["main.rs", REPORT, "data.json", JAPANESE, "table.csv", LONG] {
        bench.open(name);
    }
    let window: AnyWindowHandle = bench.window.into();
    bench
        .cx
        .simulate_window_resize(window, size(px(700.0), px(500.0)));
    bench.settle();
    let offset = |bench: &mut Bench| {
        let look = |workspace: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {
            workspace.tab_scroll.offset().x
        };
        bench.window.update(&mut bench.cx, look).unwrap()
    };
    let at_end = offset(&mut bench);
    assert!(at_end < px(-100.0), "{at_end:?}");
    let more = bench.place_of("Earlier Tabs", window).unwrap();
    bench.scroll(window, more.center(), px(30.0));
    assert_eq!(offset(&mut bench), at_end + px(30.0));
    bench.scroll(window, more.center() + point(px(90.0), px(0.0)), px(40.0));
    assert_eq!(offset(&mut bench), at_end + px(70.0));
    // Not farther than there are tabs.
    bench.scroll(window, more.center() + point(px(90.0), px(0.0)), px(9000.0));
    assert_eq!(offset(&mut bench), px(0.0));
    bench.scroll(
        window,
        more.center() + point(px(90.0), px(0.0)),
        px(-9000.0),
    );
    assert_eq!(offset(&mut bench), at_end);
}

/// Lists that open at the bottom of a window with borders of its own. The
/// system says that there is room where the shadow of the window is.
#[gpui::test]
fn lists_at_the_bottom(cx: &mut TestAppContext) {
    const LIST: &str = "Show as";
    let mut bench = Bench::with_long_names(cx);
    let borders = Decorations::Client {
        tiling: Tiling::default(),
    };
    bench.run(A::Settings);
    let window: AnyWindowHandle = bench.settings_window().unwrap().into();
    bench.cx.simulate_window_decorations_change(window, borders);
    bench
        .cx
        .update(|cx| crate::preferences::open(Section::Languages, cx));
    let mut gallery = Gallery::new(bench);
    (gallery.window, gallery.least) = (window, (740, 440));
    for height in (440..900).step_by(20) {
        gallery.resize((880.0, height as f32));
        let bench = &mut gallery.bench;
        bench.scroll(window, point(px(500.0), px(300.0)), px(-900.0));
        bench.settle();
        let list = bench.place_of(LIST, window).expect("there is no list");
        bench.click_in(window, list.center(), MouseButton::Left, 1);
        bench.settle();
        let place = bench.place_of(LIST, window).unwrap();
        let (faults, _) = bench.look_at(window);
        assert!(faults.is_empty(), "{height}: {faults:#?}");
        // Nothing moves while typing leaves fewer choices.
        bench.cx.simulate_input(window, "ini");
        bench.settle();
        let (faults, _) = bench.look_at(window);
        assert!(faults.is_empty(), "{height}: {faults:#?}");
        assert_eq!(bench.place_of(LIST, window).unwrap().origin, place.origin);
        bench.cx.simulate_keystrokes(window, "escape escape");
        bench.settle();
    }
}
