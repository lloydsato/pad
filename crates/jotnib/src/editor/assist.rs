//! Help while writing: words that are offered, snippets with places to fill in,
//! and tables that line up. Also what others want shown in the text, such as
//! where a search looks and what a comparison found.

use std::{ops::Range, sync::Arc};

use gpui::{
    AnyElement, AppContext, Bounds, Context, FontWeight, HighlightStyle, IntoElement, Role,
    ScrollStrategy, SharedString, StyledText, UniformListScrollHandle, Window, deferred, div,
    point, prelude::*, px, uniform_list,
};
use jotnib_core::{
    Bias, Edit, Selection, Selections, Text,
    change::ChangeSet,
    command::{Command, Motion},
    document::Document,
    editor::Scroll,
    snippets, table, words,
};

use super::{EditorView, ViewEvent};
use crate::{
    macros::{self, Step},
    scroll,
    skin::ActiveSkin,
    state::AppState,
    ui::{self, Named, Shortened, Spoken, Watched},
};

/// Something to write, offered below the caret.
#[derive(Clone)]
struct Offer {
    text: SharedString,
    /// What matches what was typed.
    ranges: Vec<Range<usize>>,
    /// The name and the text of a snippet, for which `text` is what to type.
    snippet: Option<(SharedString, String)>,
}

impl Offer {
    fn spoken(&self) -> String {
        match &self.snippet {
            Some((name, _)) => format!("{}, {name}", self.text),
            None => self.text.to_string(),
        }
    }
}

pub struct Offers {
    /// What was typed of the word so far.
    word: Range<usize>,
    list: Vec<Offer>,
    chosen: usize,
    /// Someone asked for it or went through it. Only then Enter takes what is
    /// chosen: ending a line must stay possible while words are offered.
    is_wanted: bool,
    scroll: UniformListScrollHandle,
}

/// The places to go through in a snippet, with all spots of each.
pub struct Stops {
    list: Vec<Vec<Range<usize>>>,
    at: usize,
}

/// The side of a comparison a text is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tint {
    Removed,
    Added,
}

/// Where a text differs from the one next to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Differences {
    pub tint: Tint,
    /// Lines, sorted.
    pub lines: Vec<Range<usize>>,
    /// Text within those lines, sorted.
    pub words: Vec<Range<usize>>,
}

impl Differences {
    pub(super) fn has_line(&self, line: usize) -> bool {
        let index = self.lines.partition_point(|lines| lines.end <= line);
        self.lines
            .get(index)
            .is_some_and(|lines| lines.contains(&line))
    }
}

impl Stops {
    fn current(&self) -> &[Range<usize>] {
        &self.list[self.at]
    }

    /// The places that are not being filled in right now.
    pub(super) fn others(&self) -> impl Iterator<Item = &Range<usize>> {
        let others = self.list.iter().enumerate();
        others
            .filter(|(index, _)| *index != self.at)
            .flat_map(|(_, spots)| spots)
            .filter(|spot| !spot.is_empty())
    }

    fn follow(&mut self, changes: &ChangeSet) {
        for (index, spots) in self.list.iter_mut().enumerate() {
            // What is typed belongs to the place that is being filled in, not
            // to the ones next to it.
            let (start, end) = match index.cmp(&self.at) {
                std::cmp::Ordering::Less => (Bias::Left, Bias::Left),
                std::cmp::Ordering::Equal => (Bias::Left, Bias::Right),
                std::cmp::Ordering::Greater => (Bias::Right, Bias::Right),
            };
            for spot in spots {
                let from = changes.map(spot.start, start);
                *spot = from..changes.map(spot.end, end).max(from);
            }
        }
    }

    fn holds(&self, selections: &Selections) -> bool {
        selections.iter().all(|selection| {
            self.current()
                .iter()
                .any(|spot| spot.start <= selection.start() && selection.end() <= spot.end)
        })
    }
}

/// Moves ranges along with a change. What was changed itself is no longer what
/// it was and is left out.
fn follow(ranges: &mut Arc<[Range<usize>]>, changes: &ChangeSet) {
    if ranges.is_empty() {
        return;
    }
    let list = changes.changes();
    *ranges = ranges
        .iter()
        .filter(|range| {
            let index = list.partition_point(|change| change.old.end <= range.start);
            list.get(index)
                .is_none_or(|change| change.old.start >= range.end)
        })
        .map(|range| changes.map_range(range))
        .collect();
}

impl EditorView {
    /// Moves everything that belongs to a place in the text along with the
    /// text.
    pub(super) fn follow_changes(&mut self, cx: &mut Context<Self>) {
        let buffer = self.buffer.clone();
        let document = &buffer.read(cx).document;
        let revision = document.revision();
        if self.seen == revision {
            return;
        }
        self.over = super::mouse::Over::Text;
        match document.changes_since(self.seen) {
            Some(list) => {
                for applied in list {
                    let changes = &applied.changes;
                    follow(&mut self.matches, changes);
                    if let Some(scope) = &mut self.scope {
                        *scope = scope.mapped(changes);
                    }
                    if let Some(stops) = &mut self.stops {
                        stops.follow(changes);
                    }
                    // The lines come from who compares the texts.
                    if let Some(differences) = &mut self.differences {
                        let mut words: Arc<[Range<usize>]> =
                            std::mem::take(&mut differences.words).into();
                        follow(&mut words, changes);
                        differences.words = words.to_vec();
                    }
                }
            }
            None => {
                self.matches = Arc::new([]);
                self.scope = None;
                self.stops = None;
                self.differences = None;
            }
        }
        self.seen = revision;
        if self.table.is_some() {
            self.line_up(cx);
        }
    }

    // ----- what others want shown --------------------------------------------------

    /// Where a search looks, if not everywhere.
    pub fn scope(&self) -> Option<&Selections> {
        self.scope.as_ref()
    }

    /// The parts of the text that are, if there are any.
    pub fn scope_ranges(&self) -> Option<Vec<Range<usize>>> {
        let ranges = self.scope.iter().flat_map(Selections::iter);
        let ranges = ranges.map(|selection| selection.range());
        let ranges: Vec<_> = ranges.filter(|range| !range.is_empty()).collect();
        (!ranges.is_empty()).then_some(ranges)
    }

    pub fn set_scope(&mut self, scope: Option<Selections>, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            cx.notify();
        }
    }

    pub fn set_differences(&mut self, differences: Option<Differences>, cx: &mut Context<Self>) {
        if self.differences != differences {
            self.differences = differences;
            cx.notify();
        }
    }

    /// The lines that differ after an edit, and the words in those places that
    /// were compared again.
    pub fn update_differences(
        &mut self,
        lines: Vec<Range<usize>>,
        again: impl IntoIterator<Item = (Range<usize>, Vec<Range<usize>>)>,
        cx: &mut Context<Self>,
    ) {
        if let Some(differences) = &mut self.differences {
            differences.lines = lines;
            let words = &mut differences.words;
            for (place, found) in again {
                let first = words.partition_point(|word| word.start < place.start);
                let last = words.partition_point(|word| word.end <= place.end);
                words.splice(first..last.max(first), found);
            }
            cx.notify();
        }
    }

    /// Selects a range and shows it to someone who is busy elsewhere, such as
    /// with what to search for.
    pub fn look_at(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.stop_composing(cx);
        self.buffer.clone().update(cx, |buffer, _| {
            self.editor.go_to(&mut buffer.document, range);
            buffer.selections = self.editor.selections().clone();
        });
        self.follow = Scroll::Jump;
        self.close_offers(cx);
        cx.emit(ViewEvent::Selected);
        cx.notify();
    }

    // ----- tables ---------------------------------------------------------------------

    /// Lines up the columns of a table, or stops doing so. Gives the number of
    /// columns, zero for not any more, or nothing if this is no table.
    pub fn toggle_columns(&mut self, cx: &mut Context<Self>) -> Option<usize> {
        if self.table.take().is_some() {
            self.lining_up = None;
            self.editor.display_mut().set_columns(None);
            cx.notify();
            return Some(0);
        }
        let text = self.text(cx);
        let delimiter = table::delimiter(&text)?;
        let first = text.lines().find(|line| !line.trim().is_empty())?;
        let count = table::cells(&first, delimiter).len();
        self.table = Some(delimiter);
        self.line_up(cx);
        cx.notify();
        Some(count)
    }

    /// Measures every cell again, in the background.
    pub(super) fn line_up(&mut self, cx: &mut Context<Self>) {
        let (Some(delimiter), Some(metrics)) = (self.table, self.metrics.clone()) else {
            return;
        };
        let text = self.text(cx);
        let work = cx.background_spawn(async move { table::columns(&text, delimiter, &*metrics) });
        self.lining_up = Some(cx.spawn(async move |this, cx| {
            let columns = work.await;
            let _ = this.update(cx, |this, cx| {
                this.editor.display_mut().set_columns(Some(columns));
                this.longest = None;
                cx.notify();
            });
        }));
    }

    // ----- words -----------------------------------------------------------------------

    /// Whether words are offered without asking: in code, outside comments and
    /// strings, where words are names.
    fn offers_by_itself(&self, head: usize, cx: &mut Context<Self>) -> bool {
        if !cx.settings().suggest_words || !self.selections().is_single() {
            return false;
        }
        self.buffer.update(cx, |buffer, _| {
            use jotnib_core::syntax::Style;
            if buffer.document.language().vocabulary.is_empty() {
                return false;
            }
            let (highlighter, text) = buffer.document.syntax();
            let style = highlighter.style_when_typed(text, head);
            !matches!(style, Style::Comment | Style::String)
        })
    }

    /// Opens the list of words that could be meant, as the keys for it do.
    pub fn open_suggestions(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.look_for_words(true, cx);
    }

    fn look_for_words(&mut self, is_wanted: bool, cx: &mut Context<Self>) {
        let selection = self.selections().primary();
        let head = selection.head;
        let (text, language, revision) = {
            let document = &self.buffer.read(cx).document;
            let language = document.language().clone();
            (document.text().clone(), language, document.revision())
        };
        let word = words::prefix(&text, head, &language.word_chars);
        let typed = text.slice(word.clone()).into_owned();
        let goes_on = text
            .char_at(head)
            .is_some_and(|c| language.word_chars.is_word(c));
        let is_enough = is_wanted || (typed.chars().count() >= 3 && !goes_on);
        if !selection.is_empty() || !is_enough {
            self.close_offers(cx);
            return;
        }
        let snippets: Vec<Offer> = cx
            .state()
            .snippets
            .iter()
            .filter(|snippet| snippet.fits(&language.id))
            .filter_map(|snippet| {
                let trigger = snippet.trigger.as_ref()?;
                let fits = trigger.starts_with(&typed) && (is_wanted || *trigger == typed);
                fits.then(|| Offer {
                    text: trigger.clone().into(),
                    ranges: vec![0..typed.len()],
                    snippet: Some((snippet.name.clone().into(), snippet.text.clone())),
                })
            })
            .collect();
        let work = cx.background_spawn(async move {
            words::suggest(&text, head, &language.word_chars, &language.vocabulary)
        });
        self.looking_for_words = Some(cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                let is_old = this.buffer.read(cx).document.revision() != revision
                    || this.selections().primary().head != head;
                if is_old {
                    return;
                }
                let mut list = snippets;
                list.extend(found.into_iter().map(|found| Offer {
                    text: found.text.into(),
                    ranges: found.ranges,
                    snippet: None,
                }));
                if list.is_empty() {
                    this.close_offers(cx);
                    if is_wanted {
                        cx.emit(ViewEvent::Said {
                            message: "No other word starts like that".into(),
                            failed: true,
                        });
                    }
                    return;
                }
                let is_wanted =
                    is_wanted || this.offers.as_ref().is_some_and(|offers| offers.is_wanted);
                this.offers = Some(Offers {
                    word,
                    list,
                    chosen: 0,
                    is_wanted,
                    scroll: UniformListScrollHandle::new(),
                });
                cx.notify();
            });
        }));
    }

    pub(super) fn close_offers(&mut self, cx: &mut Context<Self>) {
        self.looking_for_words = None;
        if self.offers.take().is_some() {
            cx.notify();
        }
    }

    /// Goes on offering words after a command, or stops.
    pub(super) fn offer_after(&mut self, command: &Command, cx: &mut Context<Self>) {
        if self.is_field() {
            return;
        }
        let is_open = self.offers.is_some();
        let head = self.selections().primary().head;
        let goes_on = match command {
            Command::Type(text) => {
                let is_word = {
                    let words = &self.buffer.read(cx).document.language().word_chars;
                    text.chars().next_back().is_some_and(|c| words.is_word(c))
                };
                is_word && (is_open || self.offers_by_itself(head, cx))
            }
            Command::Delete(Motion::Left) => is_open,
            _ => false,
        };
        if goes_on {
            let is_wanted = self.offers.as_ref().is_some_and(|offers| offers.is_wanted);
            self.look_for_words(is_wanted, cx);
        } else {
            self.close_offers(cx);
        }
    }

    /// What keys do while words are offered or a snippet is being filled in.
    /// Returns whether there was anything to do.
    pub(super) fn steer(
        &mut self,
        command: &Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(offers) = &mut self.offers {
            let count = offers.list.len();
            let step = match command {
                Command::Move(Motion::Down) => Some(1),
                Command::Move(Motion::Up) => Some(count - 1),
                _ => None,
            };
            if let Some(step) = step {
                offers.chosen = (offers.chosen + step) % count;
                offers.is_wanted = true;
                offers
                    .scroll
                    .scroll_to_item(offers.chosen, ScrollStrategy::Nearest);
                cx.notify();
                return true;
            }
            let takes = match command {
                Command::Tab => true,
                Command::NewLine => offers.is_wanted,
                _ => false,
            };
            if takes {
                let chosen = offers.chosen;
                self.take_offer(chosen, window, cx);
                return true;
            }
            if *command == Command::Cancel {
                self.close_offers(cx);
                return true;
            }
        }
        if self.stops.is_some() {
            match command {
                Command::Tab => return self.go_to_stop(false, window, cx),
                Command::Outdent => return self.go_to_stop(true, window, cx),
                Command::Cancel => {
                    self.stops = None;
                    cx.notify();
                    return true;
                }
                _ => {}
            }
        }
        *command == Command::Tab && self.expand_trigger(window, cx)
    }

    /// Selects the next place to fill in of a snippet, or the one before.
    /// Returns whether there is a snippet.
    pub fn go_to_stop(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(stops) = &mut self.stops else {
            return false;
        };
        stops.at = if back {
            stops.at.saturating_sub(1)
        } else {
            stops.at + 1
        };
        let spots = stops.current().iter();
        let selections = spots.map(|spot| Selection::new(spot.start, spot.end));
        let selections = Selections::new(selections, 0);
        let is_last = stops.at + 1 == stops.list.len();
        macros::note_step(Step::Stop { back }, None, cx);
        self.select(selections, window, cx);
        self.follow = Scroll::Caret;
        if is_last {
            self.stops = None;
        }
        true
    }

    /// Leaves a snippet once the caret is somewhere else.
    pub(super) fn check_stops(&mut self) {
        let selections = self.editor.selections();
        if self
            .stops
            .as_ref()
            .is_some_and(|stops| !stops.holds(selections))
        {
            self.stops = None;
        }
    }

    fn take_offer(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(offer) = self
            .offers
            .take()
            .and_then(|offers| offers.list.get(index).cloned())
        else {
            return;
        };
        self.looking_for_words = None;
        let typed = {
            let text = self.text(cx);
            let words = &self.buffer.read(cx).document.language().word_chars;
            let head = self.selections().primary().head;
            text.slice(words::prefix(&text, head, words)).into_owned()
        };
        if let Some((_, text)) = offer.snippet {
            self.insert_snippet(&text, typed.len(), window, cx);
            return;
        }
        // Told as commands, a macro can do the same again.
        match offer.text.strip_prefix(typed.as_str()) {
            Some(rest) => {
                self.run(&Command::Insert(rest.to_owned()), window, cx);
            }
            None => {
                for _ in typed.chars() {
                    self.run(&Command::Delete(Motion::Left), window, cx);
                }
                self.run(&Command::Insert(offer.text.to_string()), window, cx);
            }
        }
    }

    // ----- snippets ----------------------------------------------------------------------

    /// Tab after the short name of a snippet. Only for those made for a
    /// language: "date" and a tab may well be what someone wants to write.
    fn expand_trigger(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let selection = self.selections().primary();
        if !selection.is_empty() || !self.selections().is_single() {
            return false;
        }
        let found = {
            let document = &self.buffer.read(cx).document;
            let (text, language) = (document.text(), document.language());
            let words = &language.word_chars;
            let word = words::prefix(text, selection.head, words);
            let goes_on = text
                .char_at(selection.head)
                .is_some_and(|c| words.is_word(c));
            if word.is_empty() || goes_on || document.read_only {
                return false;
            }
            let typed = text.slice(word.clone());
            cx.state()
                .snippets
                .iter()
                .filter(|snippet| !snippet.languages.is_empty() && snippet.fits(&language.id))
                .find(|snippet| snippet.trigger.as_deref() == Some(&*typed))
                .map(|snippet| (snippet.text.clone(), word.len()))
        };
        let Some((text, length)) = found else {
            return false;
        };
        self.insert_snippet(&text, length, window, cx);
        true
    }

    /// Inserts a snippet at every caret, in place of what is selected and of
    /// `before` bytes in front of it.
    pub fn insert_snippet(
        &mut self,
        template: &str,
        before: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.buffer.read(cx).document.read_only {
            cx.emit(ViewEvent::Said {
                message: "This document is read-only".into(),
                failed: true,
            });
            return;
        }
        let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
        let (edits, places) = {
            let buffer = self.buffer.read(cx);
            let name = buffer.name().to_string();
            expanded_everywhere(
                &buffer.document,
                self.selections(),
                template,
                before,
                &|wanted| value_of(wanted, &name, clipboard.as_deref()),
            )
        };
        let depth = self.depth(cx);
        self.edit(edits, window, cx);
        let entry = (self.depth(cx) > depth).then_some((self.buffer.entity_id(), depth));
        let text = template.to_owned();
        macros::note_step(Step::Snippet { text, before }, entry, cx);
        let first = places[0].iter();
        let selections = first.map(|spot| Selection::new(spot.start, spot.end));
        self.select(Selections::new(selections, 0), window, cx);
        self.follow = Scroll::Caret;
        self.stops = (places.len() > 1).then_some(Stops {
            list: places,
            at: 0,
        });
        cx.notify();
    }

    // ----- the list ----------------------------------------------------------------------------

    pub(super) fn offers_list(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        const ROW: f32 = 26.0;
        let offers = self.offers.as_ref()?;
        let place = self.frame.as_ref()?.place_of(offers.word.start)?;
        let skin = cx.skin();
        let (font, _, _) = self.font(window, cx);
        let longest = offers
            .list
            .iter()
            .map(|offer| {
                let name = offer.snippet.as_ref().map_or(0, |(name, _)| name.len() + 3);
                offer.text.chars().count() + name
            })
            .max()
            .unwrap_or(0);
        let width = (longest as f32 * 8.0 + 44.0).clamp(180.0, 440.0);
        let count = offers.list.len();
        let rows = count.min(8) as f32;
        let chosen = offers.list.get(offers.chosen).map(Offer::spoken);
        let list = uniform_list(
            "words",
            count,
            cx.processor(move |this: &mut Self, range: Range<usize>, _, cx| {
                let skin = cx.skin();
                let Some(offers) = &this.offers else {
                    return Vec::new();
                };
                range
                    .map(|index| {
                        let offer = &offers.list[index];
                        let is_chosen = index == offers.chosen;
                        let found = HighlightStyle {
                            color: (!is_chosen).then_some(skin.accent),
                            font_weight: Some(FontWeight::SEMIBOLD),
                            ..HighlightStyle::default()
                        };
                        let highlights: Vec<_> = offer
                            .ranges
                            .iter()
                            .map(|range| (range.clone(), found))
                            .collect();
                        let text = StyledText::new(offer.text.clone()).with_highlights(highlights);
                        div()
                            .id(index)
                            .role(Role::ListBoxOption)
                            .named(offer.spoken())
                            .aria_selected(is_chosen)
                            .aria_position_in_set(index)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .h(px(ROW))
                            .px(px(9.0))
                            .rounded(px(6.0))
                            .when(is_chosen, |this| {
                                this.bg(skin.accent).text_color(skin.on_accent)
                            })
                            .when(!is_chosen, |this| this.hover(|style| style.bg(skin.hover)))
                            .child(div().flex_none().child(text))
                            .children(offer.snippet.as_ref().map(|(name, _)| {
                                div()
                                    .shortened()
                                    .text_size(px(12.0))
                                    .opacity(0.75)
                                    .child(name.clone())
                            }))
                            .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
                                // The caret stays where it is.
                                window.prevent_default();
                                cx.stop_propagation();
                            })
                            .on_press(cx.listener(move |this, _, window, cx| {
                                this.take_offer(index, window, cx);
                            }))
                            .into_any_element()
                    })
                    .collect()
            }),
        )
        .track_scroll(&offers.scroll)
        .h(px(rows * ROW));
        let bar = scroll::bar_of_rows("bar", &offers.scroll).in_popup();
        let popup = div()
            .id("offers")
            .above_the_rest()
            .role(Role::ListBox)
            .named("Suggestions")
            .aria_size_of_set(count)
            .occlude()
            .w(px(width))
            .p(px(5.0))
            .rounded(px(10.0))
            .bg(skin.sheet)
            .text_color(skin.ink)
            .font(font)
            .text_size(px(13.0))
            .shadow(ui::floating_low(&skin))
            // The keyboard stays in the text, so this has to be said.
            .children(chosen.map(|chosen| {
                div()
                    .id("chosen")
                    .absolute()
                    .announces(format!("Suggestion: {chosen}"))
            }))
            .child(div().relative().child(list).child(bar));
        let (view, start) = (cx.entity(), offers.word.start);
        let popup = ui::placed(popup, move |_, needed, room, cx| {
            // By now the text has its new place.
            let frame = view.read(cx).frame.as_ref();
            let word = frame.and_then(|frame| frame.place_of(start));
            let word = word.unwrap_or(place);
            let below = word.bottom() + px(5.0);
            let above = word.top() - px(5.0) - needed.height;
            let is_low = below + needed.height > room.bottom();
            let y = if is_low && above >= room.top() {
                above
            } else {
                below
            };
            let origin = point(word.left() - px(14.0), y);
            ui::within(Bounds::new(origin, needed), room)
        });
        let popup = popup.absolute().inset_0().size_full();
        Some(deferred(popup).with_priority(1).into_any_element())
    }
}

/// Fills in a snippet for every selection. Gives the edits, and the places to
/// go through as they will be once the edits are made.
fn expanded_everywhere(
    document: &Document,
    selections: &Selections,
    template: &str,
    before: usize,
    value: &dyn Fn(&str) -> Option<String>,
) -> (Vec<Edit>, Vec<Vec<Range<usize>>>) {
    let text = document.text();
    let unit = document.indent().unit();
    let ending = document.line_ending().as_str();
    let (mut edits, mut places): (Vec<Edit>, Vec<Vec<Range<usize>>>) = Default::default();
    let (mut shift, mut done) = (0isize, 0);
    for selection in selections.iter() {
        let start = text.clip(selection.start().saturating_sub(before), Bias::Left);
        let range = start.max(done)..selection.end().max(done);
        done = range.end;
        let selected = text.slice(selection.range()).into_owned();
        let fill = |name: &str| match name {
            "SELECTION" => Some(selected.clone()),
            name => value(name),
        };
        let expanded = snippets::expand(
            template,
            &indentation(text, range.start),
            &unit,
            ending,
            &fill,
        );
        let at = range.start.strict_add_signed(shift);
        places.resize_with(expanded.stops.len().max(places.len()), Vec::new);
        for (place, spots) in places.iter_mut().zip(&expanded.stops) {
            place.extend(spots.iter().map(|spot| at + spot.start..at + spot.end));
        }
        shift += expanded.text.len() as isize - range.len() as isize;
        edits.push(Edit::new(range, expanded.text));
    }
    (edits, places)
}

/// The blanks at the start of a line, as far as they are in front of a place.
fn indentation(text: &Text, offset: usize) -> String {
    let start = text.line_start(text.line_of(offset));
    text.slice(start..offset)
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .collect()
}

/// What a name in a snippet stands for.
fn value_of(name: &str, file: &str, clipboard: Option<&str>) -> Option<String> {
    let now = jiff::ZonedDateTime::now;
    let value = match name {
        "DATE" => now().strftime("%Y-%m-%d").to_string(),
        "TIME" => now().strftime("%H:%M").to_string(),
        "YEAR" => now().strftime("%Y").to_string(),
        "MONTH" => now().strftime("%m").to_string(),
        "DAY" => now().strftime("%d").to_string(),
        "UUID" => random_id(),
        "FILE" => file.to_owned(),
        "CLIPBOARD" => clipboard.unwrap_or_default().to_owned(),
        _ => return None,
    };
    Some(value)
}

/// A random identifier: a UUID, version 4.
fn random_id() -> String {
    use std::hash::{BuildHasher, RandomState};
    // The standard library asks the system for randomness to keep hash tables
    // safe, which is as good a source as any.
    let random = || u128::from(RandomState::new().hash_one(std::time::Instant::now()));
    let mut bits = (random() << 64) | random();
    bits = bits & !(0xf << 76) | (0x4 << 76);
    bits = bits & !(0x3 << 62) | (0x2 << 62);
    let digits = format!("{bits:032x}");
    [0..8, 8..12, 12..16, 16..20, 20..32]
        .map(|part| &digits[part])
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_ids_look_like_uuids() {
        let (one, other) = (random_id(), random_id());
        assert_ne!(one, other);
        for id in [one, other] {
            let parts: Vec<usize> = id.split('-').map(str::len).collect();
            assert_eq!(parts, [8, 4, 4, 4, 12]);
            assert_eq!(&id[14..15], "4");
            assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"), "{id}");
        }
    }

    #[test]
    fn a_snippet_at_every_caret() {
        // Indented with two spaces, which the snippet takes over.
        let document = Document::plain("  fn\nfn");
        let selections = Selections::new([Selection::caret(4), Selection::caret(7)], 0);
        let (edits, places) = expanded_everywhere(
            &document,
            &selections,
            "fn ${1:name}() {\n\t$0\n}",
            2,
            &|_| None,
        );
        let mut text = document.text().clone();
        jotnib_core::Transaction::new(edits).apply(&mut text);
        assert_eq!(text, "  fn name() {\n    \n  }\nfn name() {\n  \n}");
        let shown = |spots: &[Range<usize>]| -> Vec<String> {
            spots
                .iter()
                .map(|spot| text.slice(spot.clone()).into_owned())
                .collect()
        };
        assert_eq!(places.len(), 2);
        assert_eq!(shown(&places[0]), ["name", "name"]);
        for spot in &places[1] {
            assert!(spot.is_empty());
            assert_eq!(text.line(text.line_of(spot.start)).trim(), "");
        }
    }

    #[test]
    fn filling_in_grows_only_the_place_it_is_in() {
        // `$1$2` with nothing between them: typing into the first one must not
        // end up in the second.
        let mut stops = Stops {
            list: vec![vec![3..3], vec![3..3], vec![5..5]],
            at: 0,
        };
        let mut text = Text::from("abcdefg");
        let type_in = jotnib_core::Transaction::new(vec![Edit::insert(3, "xy")]);
        let (_, changes) = type_in.apply(&mut text);
        stops.follow(&changes);
        assert_eq!(stops.list, [vec![3..5], vec![5..5], vec![7..7]]);
        stops.at = 1;
        let type_in = jotnib_core::Transaction::new(vec![Edit::insert(5, "z")]);
        let (_, changes) = type_in.apply(&mut text);
        stops.follow(&changes);
        assert_eq!(stops.list, [vec![3..5], vec![5..6], vec![8..8]]);
    }

    #[test]
    fn matches_follow_edits_and_leave_when_changed() {
        let mut ranges: Arc<[Range<usize>]> = Arc::new([2..4, 6..8, 10..12]);
        let mut text = Text::from("0123456789abcdef");
        let edit = jotnib_core::Transaction::new(vec![Edit::insert(0, "__"), Edit::new(7..9, "")]);
        let (_, changes) = edit.apply(&mut text);
        follow(&mut ranges, &changes);
        assert_eq!(*ranges, [4..6, 10..12]);
        // Typing right before or after one leaves it alone.
        let edit = jotnib_core::Transaction::new(vec![Edit::insert(4, "!"), Edit::insert(6, "!")]);
        let (_, changes) = edit.apply(&mut text);
        follow(&mut ranges, &changes);
        assert_eq!(*ranges, [5..7, 12..14]);
    }
}
