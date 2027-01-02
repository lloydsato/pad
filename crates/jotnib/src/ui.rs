//! The parts every window is made of.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use accesskit::{HasPopup, Live};
use gpui::{
    AccessibleAction, Anchor, AnyElement, App, AppContext, AvailableSpace, Bounds, BoxShadow,
    ClickEvent, Context, Div, ElementId, Entity, FocusHandle, Font, FontWeight, Hsla, IntoElement,
    KeyContext, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent, PathBuilder, Pixels, Point,
    Render, Role, ScrollHandle, SharedString, Size, Stateful, TextRun, UniformListScrollHandle,
    Window, anchored, canvas, deferred, div, font, point, prelude::*, px, size,
};

use crate::{
    assets::Icon,
    commands,
    editor::EditorView,
    frame,
    skin::{ActiveSkin, Skin},
    state::AppState,
};

/// The font of the system, for everything but the text itself.
pub const FONT: &str = ".SystemUIFont";

/// How wide a line of [`FONT`] is.
pub fn text_width(text: &str, size: f32, window: &Window) -> f32 {
    width_of(text, font(FONT), size, window)
}

/// The same for bolder letters, which are wider.
pub fn semibold_width(text: &str, size: f32, window: &Window) -> f32 {
    let mut font = font(FONT);
    font.weight = FontWeight::SEMIBOLD;
    width_of(text, font, size, window)
}

fn width_of(text: &str, font: Font, size: f32, window: &Window) -> f32 {
    // The name of a file can have a line break in it.
    let text = SharedString::from(text.replace(['\n', '\r'], " "));
    let run = TextRun {
        len: text.len(),
        font,
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text, px(size), &[run], None);
    f32::from(line.width()).ceil()
}

// ----- names --------------------------------------------------------------------

/// What screen readers call an element. Tests find it by that name as well.
pub trait Named: StatefulInteractiveElement + ParentElement {
    fn named(self, name: impl Into<SharedString>) -> Self {
        let name = name.into();
        self.known_as(name.clone()).aria_label(name)
    }

    /// For tests alone, as something inside of it has the name already.
    fn known_as(self, name: SharedString) -> Self {
        #[cfg(test)]
        names::note(&name);
        let selector = name.clone();
        self.debug_selector(move || selector.to_string())
            .watched(|| name.to_string(), 16.0)
    }
}

impl<E: StatefulInteractiveElement + ParentElement> Named for E {}

/// What people are told who listen to a window instead of looking at it. What
/// has no role is not there for them. Nothing of this is worked out unless
/// somebody listens.
pub trait Spoken: StatefulInteractiveElement + Styled + FluentBuilder {
    /// A text that is only there to be read.
    fn says(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        match text.is_empty() {
            true => self,
            // That is where the name of a text comes from.
            false => self.role(Role::Label).aria_value(text),
        }
    }

    /// The same, read out as soon as it appears or changes, wherever the
    /// keyboard is.
    fn announces(self, text: impl Into<SharedString>) -> Self {
        self.says(text).fact(|node| node.set_live(Live::Polite))
    }

    /// The title of what follows.
    fn heads(self, title: impl Into<SharedString>) -> Self {
        self.role(Role::Heading).aria_label(title)
    }

    /// Something that is of no use at the moment. It keeps its place, but the
    /// keyboard passes it by.
    fn in_use(self, is_in_use: bool) -> Self {
        self.when(!is_in_use, |this| {
            this.opacity(0.45)
                .tab_stop(false)
                .fact(|node| node.set_disabled())
        })
    }

    /// What the toolkit has no words for. There can be only one of these.
    fn fact(self, tell: impl FnOnce(&mut accesskit::Node) + 'static) -> Self {
        self.a11y_synthetic_children(move |tree| {
            let node = tree.parent_node();
            tell(node);
            #[cfg(test)]
            names::note_fact(node);
        })
    }

    /// A click, the keyboard, or a press by a screen reader. The toolkit turns
    /// that one into a click at the middle of the element, which is something
    /// else if the element is covered or scrolled out of sight.
    fn on_press(self, act: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        let act = Rc::new(act);
        let pressed = act.clone();
        self.on_click(move |event, window, cx| act(event, window, cx))
            .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                pressed(&ClickEvent::default(), window, cx);
            })
    }

    /// The same for what opens something beside it. It is told where the
    /// element is.
    fn on_open(
        self,
        open: impl Fn(Bounds<Pixels>, &ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self
    where
        Self: ParentElement,
    {
        let place = Rc::new(Cell::new(Bounds::default()));
        let placed = place.clone();
        self.child(
            canvas(move |bounds, _, _| placed.set(bounds), |_, (), _, _| {})
                .absolute()
                .inset_0()
                .size_full(),
        )
        .on_press(move |event, window, cx| open(place.get(), event, window, cx))
    }
}

impl<E: StatefulInteractiveElement + Styled + FluentBuilder> Spoken for E {}

/// A name with more that belongs to it, which cannot be told in another way.
pub fn spoken_with(name: impl Into<String>, more: &[&str]) -> String {
    let mut name = name.into();
    for more in more.iter().filter(|more| !more.is_empty()) {
        name.push_str(", ");
        name.push_str(more);
    }
    name
}

/// The number that a helper wants something to be.
pub fn number_in(data: Option<&accesskit::ActionData>) -> Option<f32> {
    match data {
        Some(accesskit::ActionData::NumericValue(value)) => Some(*value as f32),
        Some(accesskit::ActionData::Value(text)) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|value| value.is_finite())
}

/// Whether something is open, or opens something. What is between us and the
/// screen readers passes that on to none but those on Windows.
pub fn open_state(state: &str) -> &str {
    if cfg!(target_os = "windows") {
        ""
    } else {
        state
    }
}

/// What a check mark says. Only on a Mac it is not passed on.
pub fn checked_state(is_checked: bool) -> &'static str {
    match is_checked && cfg!(target_os = "macos") {
        true => "checked",
        false => "",
    }
}

/// How far a letter may reach out of its place, as the tail of a J does.
pub const TAIL: f32 = 3.0;

pub trait Shortened: Styled + Sized {
    /// Hides what has no room, but the first letter keeps what reaches out to
    /// the left. Not for something with padding or margins of its own.
    fn within(self) -> Self {
        self.overflow_hidden().px(px(TAIL)).mx(px(-TAIL))
    }

    /// For one line of text that ends with “…” if there is no room for all of it.
    fn shortened(self) -> Self {
        self.within().whitespace_nowrap().text_ellipsis()
    }
}

impl<E: Styled> Shortened for E {}

/// Lets tests see where something is drawn, and how much of it is visible.
pub trait Watched: ParentElement + Sized {
    /// For what lies over everything else, and has to be looked at alone.
    fn above_the_rest(self) -> Self {
        self.watched(|| "above the rest".to_owned(), 0.0)
    }

    /// For where something fades out, which has to be cut off there.
    fn a_fade(self) -> Self {
        self.watched(|| "a fade".to_owned(), 0.0)
    }

    /// For a text that makes room for others, but only as long as it can be
    /// read. Shorter ones are there as a whole.
    fn readable(self, text: &str) -> Self {
        self.readable_from(64.0, text)
    }

    fn readable_from(self, least: f32, text: &str) -> Self {
        // No letter is narrower than this in tests.
        let whole = text.chars().count() as f32 * 7.0;
        self.watched(|| format!("the text {text}"), whole.min(least))
    }

    #[cfg(test)]
    fn watched(self, name: impl FnOnce() -> String, least: f32) -> Self {
        self.child(names::watch(name(), least))
    }

    #[cfg(not(test))]
    fn watched(self, _: impl FnOnce() -> String, _: f32) -> Self {
        self
    }
}

impl<E: ParentElement> Watched for E {}

/// Every name there was, for tests that try whatever they find.
#[cfg(test)]
pub mod names {
    use std::{cell::RefCell, collections::BTreeSet};

    use gpui::{Bounds, IntoElement, Pixels, canvas, prelude::*};

    thread_local! {
        static ALL: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
        static PLACES: RefCell<Vec<Place>> = const { RefCell::new(Vec::new()) };
        static UNUSABLE: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
    }

    /// Where something was drawn, and through which opening it can be seen.
    #[derive(Clone, Debug, PartialEq)]
    pub struct Place {
        pub name: String,
        /// How narrow it may get.
        pub least: f32,
        pub bounds: Bounds<Pixels>,
        pub opening: Bounds<Pixels>,
    }

    /// Notes where something is that has no element of its own.
    pub fn note_place(name: String, least: f32, bounds: Bounds<Pixels>, window: &gpui::Window) {
        let opening = window.content_mask().bounds;
        let place = Place {
            name,
            least,
            bounds,
            opening,
        };
        PLACES.with(|places| places.borrow_mut().push(place));
    }

    pub fn watch(name: String, least: f32) -> impl IntoElement {
        let note = move |bounds, window: &mut gpui::Window, _: &mut gpui::App| {
            note_place(name, least, bounds, window);
        };
        canvas(note, |_, (), _, _| {})
            .absolute()
            .inset_0()
            .size_full()
    }

    /// Everything that was drawn since the last time, in that order.
    pub fn take_places() -> Vec<Place> {
        PLACES.with(|places| places.take())
    }

    /// The toolkit does not show tests everything that it tells.
    pub fn note_fact(node: &accesskit::Node) {
        if let Some(name) = node.label().filter(|_| node.is_disabled()) {
            UNUSABLE.with(|all| all.borrow_mut().insert(name.to_owned()));
        }
    }

    /// The names of what was told to be of no use since the last time.
    pub fn take_unusable() -> BTreeSet<String> {
        UNUSABLE.with(|all| all.take())
    }

    pub fn note(name: &str) {
        ALL.with(|all| {
            if !all.borrow().contains(name) {
                all.borrow_mut().insert(name.to_owned());
            }
        });
    }

    pub fn all() -> Vec<String> {
        ALL.with(|all| all.borrow().iter().cloned().collect())
    }

    pub fn forget() {
        ALL.with(|all| all.borrow_mut().clear());
        take_places();
        take_unusable();
    }
}

/// Something that depends on where everything before it was placed, such as what
/// was scrolled. It is made once that is known, so it is never behind.
pub fn once_placed<T: 'static>(
    cx: &mut Context<T>,
    make: impl FnOnce(&mut T, Bounds<Pixels>, &mut Context<T>) -> AnyElement + 'static,
) -> gpui::Canvas<Option<AnyElement>> {
    let this = cx.weak_entity();
    let make = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let mut made = this.update(cx, |this, cx| make(this, bounds, cx)).ok()?;
        let room = bounds.size.map(AvailableSpace::Definite);
        made.prepaint_as_root(bounds.origin, room, window, cx);
        Some(made)
    };
    canvas(make, |_, made, window, cx| {
        if let Some(mut made) = made {
            made.paint(window, cx);
        }
    })
}

// ----- shortcuts ---------------------------------------------------------------

/// A shortcut the way the platform writes it: `⌘⇧P` or `Ctrl+Shift+P`, one
/// entry for each key press.
pub fn readable_keys(keys: &str) -> Vec<String> {
    keys.split_whitespace().map(readable_stroke).collect()
}

/// A shortcut in words, for those who hear it: `Command Shift P`.
pub fn spoken_keys(keys: &str) -> String {
    let is_mac = cfg!(target_os = "macos");
    let word = |part: &str| {
        let word = match part {
            "cmd" if is_mac => "Command",
            "cmd" if cfg!(windows) => "Windows",
            "cmd" => "Super",
            "ctrl" if is_mac => "Control",
            "alt" if is_mac => "Option",
            "enter" if is_mac => "Return",
            "pageup" => "Page Up",
            "pagedown" => "Page Down",
            "up" => "Up Arrow",
            "down" => "Down Arrow",
            "left" => "Left Arrow",
            "right" => "Right Arrow",
            part => return capitalized(part),
        };
        word.to_owned()
    };
    let strokes = keys.split_whitespace().map(|stroke| {
        let (modifiers, key) = split_stroke(stroke);
        let modifiers = modifiers.split('-').filter(|name| !name.is_empty());
        let words: Vec<String> = modifiers.chain([key]).map(word).collect();
        words.join(" ")
    });
    strokes.collect::<Vec<_>>().join(", ")
}

/// The modifiers, and the key.
fn split_stroke(stroke: &str) -> (&str, &str) {
    match stroke.strip_suffix('-') {
        // The key itself is a minus.
        Some(rest) => (rest.trim_end_matches('-'), "-"),
        None => stroke.rsplit_once('-').unwrap_or(("", stroke)),
    }
}

pub fn capitalized(word: &str) -> String {
    let mut letters = word.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

fn readable_stroke(stroke: &str) -> String {
    let (modifiers, key) = split_stroke(stroke);
    let has = |name: &str| modifiers.split('-').any(|modifier| modifier == name);
    let is_mac = cfg!(target_os = "macos");
    let key = match key {
        "up" => "↑".to_owned(),
        "down" => "↓".to_owned(),
        "left" => "←".to_owned(),
        "right" => "→".to_owned(),
        "enter" if is_mac => "↩".to_owned(),
        "tab" if is_mac => "⇥".to_owned(),
        "escape" if is_mac => "⎋".to_owned(),
        "backspace" if is_mac => "⌫".to_owned(),
        "delete" if is_mac => "⌦".to_owned(),
        "escape" => "Esc".to_owned(),
        "pageup" => "Page Up".to_owned(),
        "pagedown" => "Page Down".to_owned(),
        "space" => "Space".to_owned(),
        "backspace" => "Backspace".to_owned(),
        key => capitalized(key),
    };
    if is_mac {
        let signs = [
            ("fn", "fn "),
            ("ctrl", "⌃"),
            ("alt", "⌥"),
            ("shift", "⇧"),
            ("cmd", "⌘"),
        ];
        let mut text: String = signs
            .iter()
            .filter(|(name, _)| has(name))
            .map(|(_, sign)| *sign)
            .collect();
        text.push_str(&key);
        text
    } else {
        let system = if cfg!(windows) { "Win" } else { "Super" };
        let names = [
            ("cmd", system),
            ("ctrl", "Ctrl"),
            ("alt", "Alt"),
            ("shift", "Shift"),
        ];
        let mut parts: Vec<&str> = names
            .iter()
            .filter(|(name, _)| has(name))
            .map(|(_, title)| *title)
            .collect();
        parts.push(&key);
        parts.join("+")
    }
}

/// The first shortcut of a command, ready to show.
pub fn keys_for(id: &str, cx: &App) -> Option<String> {
    let keys = commands::find(id)?.keys(&cx.settings());
    Some(readable_keys(keys.first()?).join(" "))
}

/// A shortcut as small key caps.
pub fn key_caps(keys: &str, skin: &Skin) -> Div {
    div()
        .flex()
        .gap(px(3.0))
        .children(readable_keys(keys).into_iter().map(|stroke| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(20.0))
                .h(px(20.0))
                .px(px(5.0))
                .rounded(px(5.0))
                .bg(skin.hover)
                .text_color(skin.ink_soft)
                .text_size(px(12.0))
                .child(stroke)
        }))
}

// ----- getting around with the keyboard --------------------------------------------

/// Tab goes to the next thing that can be used, Shift+Tab to the one before.
pub fn move_focus(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    let held = event.keystroke.modifiers;
    if event.keystroke.key != "tab" || held.control || held.alt || held.platform {
        return;
    }
    if held.shift {
        window.focus_prev(cx);
    } else {
        window.focus_next(cx);
    }
    cx.stop_propagation();
}

/// Where the arrow keys go to from one of several that are one stop for the
/// keyboard, such as tabs.
pub fn arrow_key(event: &KeyDownEvent, from: Option<usize>, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    if event.keystroke.modifiers.modified() {
        return None;
    }
    match event.keystroke.key.as_str() {
        "left" | "up" => Some(from.map_or(last, |from| from.saturating_sub(1))),
        "right" | "down" => Some(from.map_or(0, |from| (from + 1).min(last))),
        "home" => Some(0),
        "end" => Some(last),
        _ => None,
    }
}

/// What a key types, if that is one letter or sign. It is not always what is
/// printed on the key.
pub fn letter_of(key: &Keystroke) -> Option<String> {
    let held = key.modifiers;
    if held.control || held.alt || held.platform {
        return None;
    }
    let typed = match key.key.as_str() {
        "space" => " ",
        name => key.key_char.as_deref().unwrap_or(name),
    };
    let mut letters = typed.chars();
    let is_letter = letters.next().is_some_and(|c| !c.is_control()) && letters.next().is_none();
    is_letter.then(|| typed.to_lowercase())
}

/// The beginning of a name, typed in a list to go there.
#[derive(Default)]
pub struct Typed {
    name: String,
    last: Option<Instant>,
}

impl Typed {
    /// How long a letter waits for the next one.
    const PATIENCE: Duration = Duration::from_millis(1000);

    /// Where a key leads from the line `at`. A letter goes to the next one that
    /// starts with it or, soon after others, to one that starts with all of them.
    /// Pressed again and again it goes through everything that starts with it.
    /// What cannot be chosen has no name.
    pub fn find(
        &mut self,
        key: &Keystroke,
        at: Option<usize>,
        names: &[Option<String>],
        now: Instant,
    ) -> Option<usize> {
        let found = letter_of(key).and_then(|letter| self.follow(&letter, at, names, now));
        // Any other key is the end of it, and so is a blank that leads nowhere.
        if found.is_none() && letter_of(key).is_none_or(|letter| letter == " ") {
            self.last = None;
        }
        found
    }

    fn follow(
        &mut self,
        letter: &str,
        at: Option<usize>,
        names: &[Option<String>],
        now: Instant,
    ) -> Option<usize> {
        let goes_on = |last| now.saturating_duration_since(last) < Self::PATIENCE;
        if !self.last.is_some_and(goes_on) {
            self.name.clear();
        }
        // No name starts with a blank, which does something else then.
        if self.name.is_empty() && letter == " " {
            return None;
        }
        self.last = Some(now);
        let find = |beginning: &str, from: usize| {
            let starts = |name: &String| name.to_lowercase().starts_with(beginning);
            let all = (0..names.len()).map(|step| (from + step) % names.len());
            all.into_iter()
                .find(|index| names[*index].as_ref().is_some_and(starts))
        };
        let (here, next) = (at.unwrap_or(0), at.map_or(0, |at| at + 1));
        let longer = format!("{}{letter}", self.name);
        let from = if self.name.is_empty() { next } else { here };
        if let Some(found) = find(&longer, from) {
            self.name = longer;
            return Some(found);
        }
        if self.name != letter && self.name != letter.repeat(2) {
            return None;
        }
        self.name = letter.to_owned();
        find(letter, next)
    }
}

/// Which of several parts is the next one, or the one before. After the last
/// one comes the first.
pub fn next_part(here: Option<usize>, back: bool, count: usize) -> usize {
    match (here, back) {
        (Some(here), false) => (here + 1) % count,
        (Some(here), true) => (here + count - 1) % count,
        (None, false) => 0,
        (None, true) => count - 1,
    }
}

/// Lets an element know whether the keyboard is somewhere in it. It never goes
/// to the element itself, and a press there leaves it where it is.
pub fn watches<E: InteractiveElement>(element: E, focus: &FocusHandle) -> E {
    element
        .track_focus(focus)
        .on_any_mouse_down(|_, window, _| window.prevent_default())
}

/// Goes to the first thing that can be used in such an element.
pub fn enter(focus: &FocusHandle, window: &mut Window, cx: &mut App) {
    window.focus(focus, cx);
    window.focus_next(cx);
}

/// Whether what has the keyboard is to be shown. Someone who works with the
/// mouse knows where they are.
pub fn shows_focus(focus: &FocusHandle, window: &Window) -> bool {
    focus.is_focused(window) && window.last_input_was_keyboard()
}

/// The parts of a page that can be scrolled. The one that the keyboard goes to
/// comes into view.
#[derive(Default)]
pub struct Parts {
    all: Vec<FocusHandle>,
    last: Option<FocusHandle>,
    /// The part that had the keyboard last.
    at: Option<usize>,
}

impl Parts {
    /// They have to be children of what is scrolled, in this order.
    pub fn of(
        &mut self,
        parts: impl IntoIterator<Item = AnyElement>,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let parts = parts.into_iter().enumerate().map(|(index, part)| {
            if index == self.all.len() {
                self.all.push(cx.focus_handle());
            }
            watches(div(), &self.all[index])
                .flex_none()
                .w_full()
                .child(part)
                .into_any_element()
        });
        parts.collect()
    }

    /// Has to be called each time before the page is made.
    pub fn follow(&mut self, scroll: &ScrollHandle, window: &Window, cx: &App) {
        let focus = window.focused(cx);
        if focus == self.last {
            return;
        }
        self.last = focus;
        let has_focus = |part: &FocusHandle| part.contains_focused(window, cx);
        self.at = self.all.iter().position(has_focus);
        // What was pressed with the mouse is in view.
        let is_by_key = window.last_input_was_keyboard() || window.is_a11y_active();
        if let Some(index) = self.at.filter(|_| is_by_key) {
            scroll.scroll_to_item(index);
        }
    }

    /// Goes back to the part where the keyboard was, when what had it is gone.
    /// Says whether there is one.
    pub fn stay(&self, window: &mut Window, cx: &mut App) -> bool {
        let part = self.at.and_then(|at| self.all.get(at));
        if let Some(part) = part {
            enter(part, window, cx);
        }
        part.is_some()
    }
}

// ----- tooltips ------------------------------------------------------------------

pub struct Tooltip {
    text: SharedString,
    keys: Option<String>,
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI does not notice that the button under the pointer is covered.
        let is_covered = |context: &KeyContext| context.contains(IN_POPUP);
        if window.context_stack().iter().any(is_covered) {
            return div();
        }
        #[cfg(test)]
        tests::TOOLTIPS.set(tests::TOOLTIPS.get() + 1);
        let skin = cx.skin();
        // A path can be longer than the window is wide.
        let room = frame::size(window).width - px(2.0 * 8.0);
        // Away from the pointer, on whatever side of it there is room.
        div().px(px(8.0)).py(px(12.0)).child(
            div()
                .flex()
                .max_w(px(480.0).min(room))
                .gap(px(8.0))
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .bg(skin.ink)
                .text_color(skin.sheet)
                .text_size(px(12.0))
                .child(div().min_w_0().child(self.text.clone()))
                .children((self.keys.clone()).map(|keys| {
                    // The name gets another line before they do.
                    div().flex_none().opacity(0.7).child(keys)
                })),
        )
    }
}

pub fn tooltip(
    text: impl Into<SharedString>,
    keys: Option<String>,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        let (text, keys) = (text.clone(), keys.clone());
        cx.new(|_| Tooltip { text, keys }).into()
    }
}

// ----- buttons --------------------------------------------------------------------

fn ring(color: Hsla, width: f32, inset: bool) -> BoxShadow {
    BoxShadow {
        color,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(width),
        inset,
    }
}

/// What shows where the keyboard is, without moving anything. It is inside of
/// the edge: a shadow outside is also painted under the whole element, and
/// would fill everything that has no ground of its own.
pub fn focus_ring(skin: &Skin) -> Vec<BoxShadow> {
    vec![ring(skin.accent, 2.0, true)]
}

/// The same around something with a ground of its own. What is filled with the
/// colour of the ring needs a gap in between.
pub fn outer_focus_ring(skin: &Skin, has_gap: bool) -> Vec<BoxShadow> {
    if has_gap {
        vec![ring(skin.accent, 4.0, false), ring(skin.sheet, 2.0, false)]
    } else {
        vec![ring(skin.accent, 2.0, false)]
    }
}

/// Anything smaller than this is hard to hit, unless there is room around it. It
/// is what the accessibility guidelines ask for (WCAG 2.2, 2.5.8).
pub const TARGET: f32 = 24.0;

/// A button that looks smaller than what can be pressed, with a patch of a colour
/// under its icon while the pointer is over it.
pub fn small_button(
    id: impl Into<ElementId>,
    icon: impl IntoElement,
    patch: Hsla,
    skin: &Skin,
) -> Stateful<Div> {
    let (id, ink) = (id.into(), skin.ink);
    let group = SharedString::from(id.to_string());
    let face = div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(16.0))
        .rounded(px(5.0))
        .group_hover(group.clone(), move |style| style.bg(patch).text_color(ink))
        .child(icon);
    div()
        .id(id)
        .group(group)
        .role(Role::Button)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(TARGET))
        .text_color(skin.ink_soft)
        .child(face)
}

/// How a button with an icon looks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Only the icon, which turns darker when something is on.
    Quiet { is_on: bool },
    /// A patch of paper under it, for the chosen one of several.
    Raised,
    /// Filled with the accent colour, for something that is switched on.
    Filled,
}

/// A square button with nothing but an icon. The label is what the tooltip and
/// screen readers say.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: Icon,
    label: impl Into<SharedString>,
    size: f32,
    is_on: bool,
    cx: &App,
) -> Stateful<Div> {
    shaped_button(id, icon, label, size, Look::Quiet { is_on }, cx)
}

pub fn shaped_button(
    id: impl Into<ElementId>,
    icon: Icon,
    label: impl Into<SharedString>,
    size: f32,
    look: Look,
    cx: &App,
) -> Stateful<Div> {
    let label = label.into();
    plain_button(id, icon, label.clone(), size, look, cx).tooltip(tooltip(label, None))
}

/// The same without the tooltip, for where the label stands beside it.
pub fn plain_button(
    id: impl Into<ElementId>,
    icon: Icon,
    label: SharedString,
    size: f32,
    look: Look,
    cx: &App,
) -> Stateful<Div> {
    let skin = cx.skin();
    let ring = match look {
        Look::Filled => outer_focus_ring(&skin, true),
        _ => focus_ring(&skin),
    };
    as_button(icon_face(id, icon, size, look, cx), label, ring)
}

/// What such a button looks like, for one that is part of something else.
pub fn icon_face(
    id: impl Into<ElementId>,
    icon: Icon,
    size: f32,
    look: Look,
    cx: &App,
) -> Stateful<Div> {
    let skin = cx.skin();
    let (ground, ink) = match look {
        Look::Quiet { is_on: true } => (None, skin.ink),
        Look::Quiet { is_on: false } => (None, skin.ink_soft),
        Look::Raised => (Some(skin.sheet), skin.ink),
        Look::Filled => (Some(skin.accent), skin.on_accent),
    };
    let (hover, hover_ink) = match ground {
        Some(ground) => (ground, ink),
        None => (skin.hover, skin.ink),
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(7.0))
        .text_color(ink)
        .when_some(ground, |this, ground| this.bg(ground))
        .when(look == Look::Raised, |this| {
            this.shadow(vec![small_shadow(&skin)])
        })
        .hover(move |style| style.bg(hover).text_color(hover_ink))
        .active(|style| style.opacity(0.7))
        .child(icon.show())
}

/// Makes something a button: for screen readers, for the keyboard, and for the
/// mouse.
pub fn as_button(
    element: Stateful<Div>,
    label: impl Into<SharedString>,
    ring: Vec<BoxShadow>,
) -> Stateful<Div> {
    element
        .role(Role::Button)
        .named(label)
        .tab_index(0)
        .focus_visible(move |style| style.shadow(ring.clone()))
        .on_mouse_down(MouseButton::Left, keep_press)
}

/// A press on a button is for nothing behind it, and the focus stays where it
/// is, mostly in the text.
pub fn keep_press(_: &MouseDownEvent, window: &mut Window, cx: &mut App) {
    window.prevent_default();
    cx.stop_propagation();
}

/// The same for a command: its name, shortcut and effect come from the table.
pub fn command_button(
    id: &'static str,
    icon: Icon,
    size: f32,
    is_on: bool,
    cx: &App,
) -> Stateful<Div> {
    let entry = commands::find(id).expect("the command exists");
    let title = entry.title.trim_end_matches('…');
    let what = entry.what.clone();
    plain_button(id, icon, title.into(), size, Look::Quiet { is_on }, cx)
        .tooltip(tooltip(title, keys_for(id, cx)))
        .on_press(move |_, window, cx| window.dispatch_action(what.action(), cx))
}

/// A button with words on it.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    is_primary: bool,
    cx: &App,
) -> Stateful<Div> {
    let skin = cx.skin();
    let label = label.into();
    let ring = outer_focus_ring(&skin, is_primary);
    let hover = if is_primary {
        skin.accent.opacity(0.88)
    } else {
        skin.hover
    };
    as_button(div().id(id), label.clone(), ring)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(FIELD))
        .px(px(13.0))
        .rounded(px(9.0))
        .border_1()
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .map(|this| {
            if is_primary {
                this.bg(skin.accent)
                    .border_color(skin.accent)
                    .text_color(skin.on_accent)
            } else {
                this.bg(skin.field)
                    .border_color(skin.line)
                    .text_color(skin.ink)
            }
        })
        .hover(move |style| style.bg(hover))
        .active(|style| style.opacity(0.75))
        .child(label)
}

/// What lifts a small piece of paper off the desk.
pub fn small_shadow(skin: &Skin) -> BoxShadow {
    BoxShadow {
        color: gpui::black().opacity(if skin.is_dark { 0.4 } else { 0.13 }),
        offset: point(px(0.0), px(1.0)),
        blur_radius: px(2.0),
        spread_radius: px(0.0),
        inset: false,
    }
}

/// A switch. What it is for stands next to it; `label` is for screen readers.
pub fn switch(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    is_on: bool,
    cx: &App,
) -> Stateful<Div> {
    let skin = cx.skin();
    let ring = outer_focus_ring(&skin, true);
    div()
        .id(id)
        .role(Role::Switch)
        .named(label)
        .aria_toggled(is_on.into())
        .tab_index(0)
        .flex()
        .flex_none()
        .items_center()
        .w(px(38.0))
        .h(px(22.0))
        .p(px(2.0))
        .rounded(px(11.0))
        .bg(if is_on {
            skin.accent
        } else {
            // Enough of it for the knob to stand out.
            skin.ink_faint.opacity(0.7)
        })
        .when(is_on, |this| this.justify_end())
        .focus_visible(move |style| style.shadow(ring.clone()))
        .child(div().size(px(18.0)).rounded(px(9.0)).bg(if is_on {
            skin.on_accent
        } else {
            gpui::white()
        }))
}

/// A choice between a few things, all of them visible. It is one stop for the
/// keyboard, where the arrow keys choose something else.
pub fn choices<T: Clone + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    options: &[(T, &'static str)],
    chosen: &T,
    cx: &App,
    choose: impl Fn(&T, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let skin = cx.skin();
    let ring = outer_focus_ring(&skin, false);
    let at = options.iter().position(|(value, _)| value == chosen);
    let values: Rc<[T]> = options.iter().map(|(value, _)| value.clone()).collect();
    let choose = Rc::new(move |index: usize, window: &mut Window, cx: &mut App| {
        choose(&values[index], window, cx);
    });
    let (by_key, count) = (choose.clone(), options.len());
    div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(label)
        .aria_size_of_set(count)
        .tab_index(0)
        .focus_visible(move |style| style.shadow(ring.clone()))
        .on_mouse_down(MouseButton::Left, keep_press)
        .on_key_down(move |event, window, cx| {
            if let Some(next) = arrow_key(event, at, count) {
                cx.stop_propagation();
                if Some(next) != at {
                    by_key(next, window, cx);
                }
            }
        })
        .flex()
        .flex_none()
        .p(px(3.0))
        .gap(px(2.0))
        .rounded(px(9.0))
        .bg(skin.hover)
        .children(options.iter().enumerate().map(|(index, (_, title))| {
            let is_on = Some(index) == at;
            let choose = choose.clone();
            div()
                .id(index)
                .role(Role::RadioButton)
                .known_as(format!("{label}: {title}").into())
                .aria_label(*title)
                .aria_toggled(is_on.into())
                .aria_position_in_set(index)
                .when(is_on, |this| this.aria_active_descendant())
                .flex()
                .items_center()
                .h(px(26.0))
                .px(px(12.0))
                .rounded(px(6.0))
                .text_size(px(13.0))
                .text_color(if is_on { skin.ink } else { skin.ink_soft })
                .when(is_on, |this| {
                    this.bg(skin.sheet).shadow(vec![small_shadow(&skin)])
                })
                .on_press(move |_, window, cx| choose(index, window, cx))
                .child(*title)
        }))
}

/// Shows what is chosen, and opens a list to choose something else from. `value`
/// is what is told, and `shown` how that is written. `open` is told where it is.
pub fn drop_down(
    id: &'static str,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    shown: impl IntoElement,
    icon: Option<Icon>,
    cx: &App,
    open: impl Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let skin = cx.skin();
    let ring = outer_focus_ring(&skin, false);
    let hover = skin.hover;
    div()
        .id(id)
        .role(Role::ComboBox)
        .named(label)
        .aria_value(value)
        .tab_index(0)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .h(px(32.0))
        .pl(px(12.0))
        .pr(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(skin.line)
        .bg(skin.field)
        .text_size(px(13.0))
        .hover(move |style| style.bg(hover))
        .focus_visible(move |style| style.shadow(ring.clone()))
        .on_mouse_down(MouseButton::Left, keep_press)
        .fact(|node| node.set_has_popup(HasPopup::Listbox))
        .on_open(move |place, _, window, cx| open(&place, window, cx))
        .children(icon.map(|icon| {
            div()
                .flex_none()
                .text_color(skin.ink_soft)
                .child(icon.sized(14.0))
        }))
        .child(div().flex_1().min_w_0().shortened().child(shown))
        .child(
            div()
                .flex_none()
                .text_color(skin.ink_soft)
                .child(Icon::ChevronDown.sized(14.0)),
        )
}

/// The box around a text field, with something in front of it and after it.
pub fn field_box(
    view: &Entity<EditorView>,
    before: Option<AnyElement>,
    after: Option<AnyElement>,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    let skin = cx.skin();
    let focus = gpui::Focusable::focus_handle(view, cx);
    let has_focus = focus.is_focused(window) && window.is_window_active();
    div()
        .id(("field", view.entity_id()))
        .known_as(view.read(cx).name(cx))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(9.0))
        .h(px(FIELD))
        .px(px(10.0))
        .rounded(px(9.0))
        .border_1()
        .border_color(if has_focus { skin.accent } else { skin.line })
        .bg(skin.field)
        .when(has_focus, |this| {
            this.shadow(vec![ring(skin.accent, 1.0, false)])
        })
        .cursor_text()
        .on_mouse_down(gpui::MouseButton::Left, {
            let focus = focus.clone();
            move |_, window, cx| window.focus(&focus, cx)
        })
        .children(before)
        .child(div().flex_1().min_w_0().h(px(22.0)).child(view.clone()))
        .children(after)
}

// ----- surfaces ---------------------------------------------------------------------

/// Which corners are round, and how much.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rounding {
    pub top_left: f32,
    pub top_right: f32,
    pub bottom_left: f32,
    pub bottom_right: f32,
}

impl Rounding {
    pub fn all(radius: f32) -> Self {
        Self {
            top_left: radius,
            top_right: radius,
            bottom_left: radius,
            bottom_right: radius,
        }
    }
}

/// Where a row of a list was drawn the last time, as far as it can be seen.
pub fn row_bounds(
    scroll: &UniformListScrollHandle,
    index: usize,
    height: f32,
) -> Option<Bounds<Pixels>> {
    let list = scroll.0.borrow().base_handle.clone();
    let bounds = list.bounds();
    if bounds.is_empty() {
        return None;
    }
    let height = px(height).min(bounds.size.height);
    let top = bounds.top() + list.offset().y + height * index as f32;
    let top = top.max(bounds.top()).min(bounds.bottom() - height);
    let origin = point(bounds.left(), top);
    Some(Bounds::new(origin, size(bounds.size.width, height)))
}

/// A strip that says something and has buttons for what can be done about it.
/// Where it is narrow they go below the text.
pub fn notice(
    icon: Icon,
    text: &str,
    buttons: impl IntoIterator<Item = Stateful<Div>>,
    skin: &Skin,
) -> Div {
    let buttons = buttons
        .into_iter()
        .map(|button| button.h(px(28.0)).rounded(px(7.0)));
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap_x(px(14.0))
        .gap_y(px(7.0))
        .w_full()
        .min_h(px(44.0))
        .py(px(7.0))
        .px(px(18.0))
        .border_color(skin.line)
        .bg(skin.pens[0].opacity(if skin.is_dark { 0.3 } else { 0.28 }))
        .text_size(px(13.0))
        .child(
            div()
                .flex()
                .flex_1()
                // Less is not worth a place beside the buttons.
                .flex_basis(px(210.0))
                .min_w_0()
                .items_center()
                .gap(px(10.0))
                .child(div().flex_none().child(icon.show()))
                .child(
                    div()
                        .id("what")
                        .announces(text.to_owned())
                        .flex_1()
                        .min_w_0()
                        .readable(text)
                        .child(text.to_owned()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_initial()
                .flex_wrap()
                .min_w_0()
                .ml_auto()
                .justify_end()
                .gap(px(8.0))
                .children(buttons),
        )
}

/// Makes corners round by painting what is outside of them over whatever the
/// box contains. The toolkit clips to rectangles only, so without this a
/// highlighted line or a scrollbar would stick out of a round corner. Has to be
/// the last child of a box that is itself not rounded.
pub fn corner_covers(rounding: Rounding, outside: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, (), window, _| {
            let corners = [
                (bounds.origin, rounding.top_left, 1.0, 1.0),
                (bounds.top_right(), rounding.top_right, -1.0, 1.0),
                (bounds.bottom_right(), rounding.bottom_right, -1.0, -1.0),
                (bounds.bottom_left(), rounding.bottom_left, 1.0, -1.0),
            ];
            for (corner, radius, right, down) in corners {
                if radius > 0.0 {
                    paint_corner(corner, radius, right, down, outside, window);
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// Fills the space between a corner and the quarter circle that rounds it.
/// `right` and `down` say which way the inside is.
pub fn paint_corner(
    corner: gpui::Point<Pixels>,
    radius: f32,
    right: f32,
    down: f32,
    color: Hsla,
    window: &mut Window,
) {
    // How far the handles of a curve are from its ends to look like a circle.
    let handle = radius * (1.0 - 0.552_284_8);
    let at = |x: f32, y: f32| corner + point(px(x * right), px(y * down));
    let mut path = PathBuilder::fill();
    path.move_to(at(0.0, 0.0));
    path.line_to(at(radius, 0.0));
    path.cubic_bezier_to(at(0.0, radius), at(handle, 0.0), at(0.0, handle));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// How far up menus and lists are.
pub const POPUP: usize = 3;

/// How high a field for text is.
pub const FIELD: f32 = 34.0;
/// Beside the page, everything with a ground of its own starts and ends so far
/// from the edge: buttons, rows, fields. What is written starts at twice as much.
pub const EDGE: f32 = 8.0;

/// The key context of what has the focus while it is open, and covers the rest.
pub const IN_POPUP: &str = "Popup";

/// A menu or a list that stays until something is chosen or something else is
/// pressed. Meanwhile nothing behind it reacts to the mouse.
pub fn popup(
    panel: impl IntoElement,
    position: Point<Pixels>,
    anchor: Anchor,
    close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    window: &Window,
) -> impl IntoElement {
    let panel = placed(panel, move |_, needed, room, _| {
        within(Bounds::from_anchor_and_size(anchor, position, needed), room)
    });
    let whole = window.viewport_size();
    let everything = div()
        .w(whole.width)
        .h(whole.height)
        .above_the_rest()
        .occlude()
        .on_any_mouse_down(close)
        .child(panel);
    let origin = point(px(0.0), px(0.0));
    deferred(anchored().position(origin).child(everything)).with_priority(POPUP)
}

/// Something that floats, and is put in its place once its size is known. The
/// place can depend on where the canvas itself is, and on how much room there
/// is, which is what is inside of the frame without a margin along the edges.
pub fn placed(
    element: impl IntoElement,
    place: impl FnOnce(Bounds<Pixels>, Size<Pixels>, Bounds<Pixels>, &App) -> Point<Pixels> + 'static,
) -> gpui::Canvas<AnyElement> {
    let mut element = element.into_any_element();
    let put = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let any = AvailableSpace::MaxContent;
        let needed = element.layout_as_root(gpui::size(any, any), window, cx);
        let origin = place(bounds, needed, room_to_float(window), cx);
        element.prepaint_at(origin, window, cx);
        element
    };
    canvas(put, |_, mut element, window, cx| element.paint(window, cx))
}

/// Where things can float: inside of the frame, but not right at its edges.
pub fn room_to_float(window: &Window) -> Bounds<Pixels> {
    Bounds::new(frame::inset(window), frame::size(window)).inset(px(8.0))
}

/// The place nearest to where something should be that is all in the room.
pub fn within(wished: Bounds<Pixels>, room: Bounds<Pixels>) -> Point<Pixels> {
    let most = room.bottom_right() - point(wished.size.width, wished.size.height);
    wished.origin.min(&most).max(&room.origin)
}

/// Opens a submenu for the line of a menu that it is put into.
pub fn submenu(menu: impl IntoElement) -> impl IntoElement {
    let menu = placed(menu, |line, needed, room, _| beside(line, needed, room));
    // Above the lines that come after this one.
    deferred(menu.absolute().inset_0().size_full()).with_priority(POPUP)
}

/// Where a submenu goes: to the right of its line, or to the left if there is
/// no room for it. If there is none there either, it lies over its menu, but not
/// over the line that the pointer is on.
fn beside(line: Bounds<Pixels>, needed: Size<Pixels>, room: Bounds<Pixels>) -> Point<Pixels> {
    let (lowest, highest) = (room.bottom() - needed.height, room.top());
    let level = (line.top() - px(5.0)).min(lowest).max(highest);
    let (right, left) = (line.right() + px(3.0), line.left() - px(3.0) - needed.width);
    if right + needed.width <= room.right() {
        return point(right, level);
    }
    if left >= room.left() {
        return point(left, level);
    }
    let is_right = room.right() - line.right() >= line.left() - room.left();
    let x = match is_right {
        true => (room.right() - needed.width).max(room.left()),
        false => room.left(),
    };
    let (below, above) = (
        line.bottom() + px(2.0),
        line.top() - px(2.0) - needed.height,
    );
    let y = match (below <= lowest, above >= highest) {
        (true, _) => below,
        (_, true) => above,
        _ => level,
    };
    // The line itself may be scrolled out of its menu.
    point(x, y.min(lowest).max(highest))
}

/// The shadow under what floats high above everything else: the palette, dialogs.
pub fn floating(skin: &Skin) -> Vec<BoxShadow> {
    lifted(skin, 14.0, 40.0, -4.0)
}

/// The shadow under what is close to the thing it belongs to: menus and lists. It
/// hardly reaches the line that a submenu is beside of.
pub fn floating_low(skin: &Skin) -> Vec<BoxShadow> {
    lifted(skin, 6.0, 10.0, -2.0)
}

/// The blur is the distance within which most of it fades, in both directions.
fn lifted(skin: &Skin, down: f32, blur: f32, spread: f32) -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: skin.shadow,
            offset: point(px(0.0), px(down)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: false,
        },
        BoxShadow {
            color: if skin.is_dark {
                gpui::white().opacity(0.14)
            } else {
                gpui::black().opacity(0.14)
            },
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(0.0),
            spread_radius: px(1.0),
            inset: false,
        },
    ]
}

// ----- lists --------------------------------------------------------------------------

/// A list that makes only the rows that can be seen, however many there are.
/// Rows may differ in height, as long as it is known beforehand. There is some
/// room below the last one.
pub fn long_list(
    id: &'static str,
    scroll: &gpui::ScrollHandle,
    heights: &[f32],
    window: &Window,
    mut row: impl FnMut(usize) -> AnyElement,
) -> Stateful<Div> {
    let total = heights.iter().sum::<f32>() + EDGE;
    let bounds = f32::from(scroll.bounds().size.height);
    let shown = if bounds > 0.0 {
        bounds
    } else {
        f32::from(window.viewport_size().height)
    };
    // The handle may still be where a longer list was scrolled to.
    let top = f32::from(-scroll.offset().y).clamp(0.0, (total - shown).max(0.0));
    // A little more than what is visible, so that fast scrolling shows no gaps.
    let (from, to) = (top - 200.0, top + shown + 200.0);
    let mut y = 0.0;
    let mut rows = Vec::new();
    for (index, height) in heights.iter().enumerate() {
        if y > to {
            break;
        }
        if y + height >= from {
            rows.push(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(y))
                    .h(px(*height))
                    .child(row(index)),
            );
        }
        y += height;
    }
    div()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .child(div().relative().w_full().h(px(total)).children(rows))
}

/// Scrolls such a list as little as possible to show one of its rows.
pub fn reveal_row(scroll: &gpui::ScrollHandle, heights: &[f32], index: usize) {
    let shown = f32::from(scroll.bounds().size.height);
    let top: f32 = heights.iter().take(index).sum();
    let end = if index + 1 == heights.len() {
        EDGE
    } else {
        0.0
    };
    let bottom = top + heights.get(index).copied().unwrap_or_default() + end;
    let offset = scroll.offset();
    let at = f32::from(-offset.y);
    let wanted = if top < at {
        top
    } else if bottom > at + shown {
        bottom - shown
    } else {
        return;
    };
    scroll.set_offset(point(offset.x, px(-wanted.max(0.0))));
}

/// A small dot, for unsaved changes.
pub fn dot(color: Hsla, size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size / 2.0))
        .bg(color)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        /// How many tooltips were drawn.
        pub static TOOLTIPS: Cell<usize> = const { Cell::new(0) };
    }

    #[test]
    fn keys_read_well() {
        if cfg!(target_os = "macos") {
            assert_eq!(readable_keys("cmd-shift-p"), ["⇧⌘P"]);
            assert_eq!(readable_keys("cmd-k cmd-u"), ["⌘K", "⌘U"]);
            assert_eq!(readable_keys("cmd--"), ["⌘-"]);
        } else {
            assert_eq!(readable_keys("ctrl-shift-p"), ["Ctrl+Shift+P"]);
            assert_eq!(readable_keys("ctrl--"), ["Ctrl+-"]);
            assert_eq!(readable_keys("f2"), ["F2"]);
            assert_eq!(readable_keys("alt-left"), ["Alt+←"]);
        }
    }

    #[test]
    fn typing_leads_to_names() {
        let names = [
            "New",
            "Open…",
            "Open Folder…",
            "",
            "Open Recent",
            "Print…",
            "Oops",
        ];
        let names = names.map(|name| (!name.is_empty()).then(|| name.to_owned()));
        let start = Instant::now();
        // What is typed, each after so many milliseconds, and where that leads.
        let walk = |mut at: Option<usize>, steps: &[(&str, u64)]| {
            let (mut typed, mut now) = (Typed::default(), start);
            let mut way = Vec::new();
            for (letter, pause) in steps {
                now += Duration::from_millis(*pause);
                let found = typed.follow(letter, at, &names, now);
                at = found.or(at);
                way.push(found);
            }
            way
        };
        // One name, letter by letter, with a blank in it.
        let steps = "open r".split("").filter(|letter| !letter.is_empty());
        let steps: Vec<(&str, u64)> = steps.map(|letter| (letter, 150)).collect();
        let way = [Some(1), Some(1), Some(1), Some(1), Some(2), Some(4)];
        assert_eq!(walk(Some(0), &steps), way);
        // The same letter goes through all that start with it, slowly or not.
        let slowly = [("o", 0), ("o", 1500), ("o", 1500), ("o", 1500), ("o", 1500)];
        let way = [Some(1), Some(2), Some(4), Some(6), Some(1)];
        assert_eq!(walk(Some(0), &slowly), way);
        // A name that starts with the same two letters goes before.
        let quickly = [("o", 0), ("o", 150), ("o", 150), ("p", 150), ("e", 150)];
        let way = [Some(1), Some(6), Some(1), Some(1), Some(1)];
        assert_eq!(walk(None, &quickly), way);
        // After a while another name begins, and a slip does no harm.
        assert_eq!(walk(Some(0), &[("o", 0), ("p", 1500)]), [Some(1), Some(5)]);
        let slip = [("o", 0), ("x", 150), ("p", 150)];
        assert_eq!(walk(Some(0), &slip), [Some(1), None, Some(1)]);
        // No name starts with a blank.
        assert_eq!(walk(Some(0), &[(" ", 0), ("x", 0)]), [None, None]);
        assert_eq!(Typed::default().follow("a", None, &[], start), None);
        // After any other key a name begins anew.
        let mut typed = Typed::default();
        let mut press = |key: &'static str, at: usize| {
            let key = Keystroke::parse(key).unwrap();
            typed.find(&key, Some(at), &names, start)
        };
        assert_eq!((press("o", 0), press("p", 1)), (Some(1), Some(1)));
        assert_eq!((press("down", 1), press("p", 2)), (None, Some(5)));
        assert_eq!((press("r", 5), press("space", 5)), (Some(5), None));
        assert_eq!(press("o", 5), Some(6));
    }

    #[test]
    fn letters_are_what_is_typed() {
        let typed = |keys: &'static str, typed: Option<&str>| {
            let mut key = Keystroke::parse(keys).unwrap();
            key.key_char = typed.map(str::to_owned);
            letter_of(&key)
        };
        assert_eq!(typed("a", Some("a")).as_deref(), Some("a"));
        assert_eq!(typed("shift-a", Some("A")).as_deref(), Some("a"));
        // On a keyboard with other letters on it.
        assert_eq!(typed("g", Some("п")).as_deref(), Some("п"));
        assert_eq!(typed("space", Some(" ")).as_deref(), Some(" "));
        for key in ["enter", "tab", "escape", "f5", "ctrl-a", "alt-a", "cmd-a"] {
            assert_eq!(typed(key, None), None, "{key}");
        }
        assert_eq!(typed("enter", Some("\n")), None);
    }

    #[test]
    fn submenus_go_where_there_is_room() {
        let bounds = |x: f32, y: f32, width: f32, height: f32| {
            Bounds::new(point(px(x), px(y)), gpui::size(px(width), px(height)))
        };
        let needed = gpui::size(px(200.0), px(140.0));
        let at = |line, room| {
            let origin = beside(line, needed, room);
            (f32::from(origin.x), f32::from(origin.y))
        };
        let wide = bounds(8.0, 8.0, 984.0, 484.0);
        // At the right, level with its line.
        assert_eq!(at(bounds(100.0, 100.0, 240.0, 26.0), wide), (343.0, 95.0));
        // At the left, and never below the window.
        assert_eq!(at(bounds(600.0, 400.0, 240.0, 26.0), wide), (397.0, 352.0));
        // Over the menu, where there is more room, but not over the line.
        let narrow = bounds(8.0, 8.0, 404.0, 284.0);
        assert_eq!(at(bounds(20.0, 50.0, 240.0, 26.0), narrow), (212.0, 78.0));
        assert_eq!(at(bounds(160.0, 50.0, 240.0, 26.0), narrow), (8.0, 78.0));
        assert_eq!(at(bounds(20.0, 200.0, 240.0, 26.0), narrow), (212.0, 58.0));
        // With no room anywhere it stays in the window.
        let low = bounds(8.0, 8.0, 404.0, 160.0);
        assert_eq!(at(bounds(20.0, 80.0, 240.0, 26.0), low), (212.0, 28.0));
    }
}
