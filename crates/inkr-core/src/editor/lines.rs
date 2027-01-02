//! Commands that work on whole lines.

use std::{borrow::Cow, ops::Range};

use rustc_hash::FxHashMap;

use super::{
    Context, Editor, Outcome, Replacement, count,
    typing::{columns, indentation, offset_at_column},
};
use crate::{
    change::Edit,
    command::LineOperation,
    document::Document,
    history::EditKind,
    line_ending::LineEnding,
    selection::{Selection, Selections},
    text::{Bias, Text},
    transform::{
        self, Blanks, convert_indent, remove_blanks, sort_lines, unique_lines, wrap_lines,
    },
};

/// With more lines than this, rearranging them is one edit instead of one for
/// each.
const ONE_EDIT: usize = 20_000;

/// From the start of the first line to the end of the last, without its line
/// ending.
pub(super) fn line_endings_trimmed(text: &Text, lines: Range<usize>) -> Range<usize> {
    text.line_start(lines.start)..text.line_end(lines.end - 1)
}

/// The edits that remove lines, given in order.
pub(super) fn removal(text: &Text, lines: &[usize]) -> Vec<Edit> {
    lines
        .chunk_by(|a, b| a + 1 == *b)
        .map(|run| {
            let (first, last) = (run[0], run[run.len() - 1]);
            if last < text.last_line() {
                Edit::delete(text.line_start(first)..text.line_start(last + 1))
            } else if first > 0 {
                // The last line has no line ending, so the one before goes.
                Edit::delete(text.line_end(first - 1)..text.len())
            } else {
                Edit::delete(0..text.len())
            }
        })
        .collect()
}

impl Editor {
    /// The lines each selection touches, joined where they meet.
    pub(super) fn blocks(&self, text: &Text) -> Vec<Range<usize>> {
        let mut blocks: Vec<Range<usize>> = Vec::new();
        for selection in self.selections.iter() {
            let lines = selection.lines(text);
            match blocks.last_mut() {
                Some(last) if lines.start <= last.end => last.end = last.end.max(lines.end),
                _ => blocks.push(lines),
            }
        }
        blocks
    }

    /// Repeats what is selected right after itself, or whole lines if nothing
    /// is, or more than one line.
    pub(super) fn duplicate(&mut self, document: &mut Document, cx: &Context) -> Outcome {
        let text = document.text();
        let within_line = self.selections.iter().all(|selection| {
            !selection.is_empty()
                && text.line_of(selection.start()) == text.line_of(selection.end())
        });
        if within_line {
            let replacements = self
                .selections
                .iter()
                .map(|selection| {
                    let end = selection.end();
                    Replacement::selected(
                        end..end,
                        text.slice(selection.range()),
                        selection.is_reversed(),
                    )
                })
                .collect();
            self.replace_selections(document, replacements, EditKind::Other, cx);
            return Outcome::caret();
        }
        let ending = document.line_ending().as_str();
        let edits: Vec<Edit> = self
            .blocks(text)
            .into_iter()
            .map(|block| {
                // Inserted above, which leaves the selection on the copy below.
                let range = line_endings_trimmed(text, block.clone());
                let mut copy = text.slice(range.clone()).into_owned();
                copy.push_str(match text.line_ending_str(block.end - 1) {
                    "" => ending,
                    ending => ending,
                });
                Edit::insert(range.start, copy)
            })
            .collect();
        let selections = self.selections.clone();
        self.apply(document, edits, EditKind::Other, cx, |_, changes| {
            selections.map(|selection| Selection {
                anchor: changes.map(selection.anchor, Bias::Right),
                head: changes.map(selection.head, Bias::Right),
                ..*selection
            })
        });
        Outcome::caret()
    }

    pub(super) fn delete_lines(&mut self, document: &mut Document, cx: &Context) -> Outcome {
        let text = document.text();
        let lines = self.touched_lines(text);
        let tab_size = self.display.tab_size();
        let columns: Vec<usize> = self
            .selections
            .iter()
            .map(|selection| self.cells_before(text, selection.head))
            .collect();
        let edits = removal(text, &lines);
        let selections = self.selections.clone();
        // Each caret stays in its column on the line that moved up.
        self.apply(document, edits, EditKind::Other, cx, |text, changes| {
            let moved = selections.iter().zip(columns).map(|(selection, column)| {
                let line = text.line_of(changes.map(selection.start(), Bias::Right));
                Selection::caret(offset_at_column(text, line, column, tab_size))
            });
            Selections::new(moved, selections.primary_index())
        });
        Outcome::caret()
    }

    pub(super) fn move_lines(
        &mut self,
        document: &mut Document,
        up: bool,
        cx: &Context,
    ) -> Outcome {
        let text = document.text();
        let blocks = self.blocks(text);
        let blocked = blocks.iter().any(|block| match up {
            true => block.start == 0,
            false => block.end == text.line_count(),
        });
        if blocked {
            return Outcome::nothing();
        }
        // The neighbour jumps over the block. The block itself is not touched,
        // so everything on it stays put: marks, folds, carets.
        let mut edits: Vec<Edit> = Vec::new();
        for block in blocks {
            if up {
                let line = block.start - 1;
                let neighbour = text.line_range_with_ending(line);
                let mut moved = text.slice(neighbour.clone()).into_owned();
                let end = text.line_range_with_ending(block.end - 1).end;
                if text.line_ending_str(block.end - 1).is_empty() {
                    let ending = text.line_ending_str(line);
                    moved.truncate(moved.len() - ending.len());
                    moved.insert_str(0, ending);
                }
                edits.push(Edit::delete(neighbour));
                edits.push(Edit::insert(end, moved));
            } else {
                let neighbour = text.line_range_with_ending(block.end);
                let mut moved = text.slice(neighbour.clone()).into_owned();
                let mut removed = neighbour;
                if text.line_ending_str(block.end).is_empty() {
                    removed.start = text.line_end(block.end - 1);
                    moved.push_str(text.line_ending_str(block.end - 1));
                }
                edits.push(Edit::insert(text.line_start(block.start), moved));
                edits.push(Edit::delete(removed));
            }
        }
        let selections = self.selections.clone();
        self.apply(document, edits, EditKind::Other, cx, |_, changes| {
            // Away from the edges of the block, where text was put in.
            let bias = if up { Bias::Left } else { Bias::Right };
            selections.map(|selection| Selection {
                anchor: changes.map(selection.anchor, bias),
                head: changes.map(selection.head, bias),
                ..*selection
            })
        });
        Outcome::caret()
    }

    pub(super) fn join_lines(&mut self, document: &mut Document, cx: &Context) -> Outcome {
        let text = document.text();
        let mut edits: Vec<Edit> = Vec::new();
        for block in self.blocks(text) {
            let last = if block.len() == 1 {
                block.end
            } else {
                block.end - 1
            };
            for line in block.start..last.min(text.last_line()) {
                let end = text.line_end(line);
                let current = text.line(line);
                let trailing = current.len() - current.trim_end_matches([' ', '\t']).len();
                let next = text.line(line + 1);
                let content = next.trim_start_matches([' ', '\t']);
                let start = text.line_start(line + 1) + next.len() - content.len();
                let tight = content.is_empty()
                    || trailing == current.len()
                    || content.starts_with([')', ']', ',', ';', '.'])
                    || current.trim_end().ends_with(['(', '[']);
                let range = end - trailing..start;
                // Both ends can reach into a line of nothing but blanks.
                let from = edits
                    .last()
                    .map_or(range.start, |edit| range.start.max(edit.range.end));
                edits.push(Edit::new(from..range.end, if tight { "" } else { " " }));
            }
        }
        if edits.is_empty() {
            return Outcome::nothing();
        }
        self.apply_edits(document, edits, cx);
        Outcome::caret()
    }

    // ----- rearranging and tidying ----------------------------------------------------------

    pub(super) fn line_operation(
        &mut self,
        document: &mut Document,
        operation: &LineOperation,
        cx: &Context,
    ) -> Outcome {
        let text = document.text();
        let list = self.selections.as_slice();
        let spans_lines = list.iter().any(|selection| selection.lines(text).len() > 1);
        let first_line = |selection: &Selection| text.line_of(selection.start());
        // Selected columns say what to sort by: one place in each line.
        let has_columns = self.selections.has_ranges()
            && list.len() > 1
            && !spans_lines
            && list
                .windows(2)
                .all(|pair| first_line(&pair[0]) < first_line(&pair[1]));
        let keys: Option<Vec<Range<usize>>> = has_columns.then(|| {
            list.iter()
                .filter(|selection| !self.display.is_hidden_by_filter(first_line(selection)))
                .map(|selection| {
                    let line = text.line_range(first_line(selection));
                    selection.start() - line.start..selection.end().min(line.end) - line.start
                })
                .collect()
        });
        let lines: Vec<usize> = if spans_lines || has_columns {
            self.touched_lines(text)
        } else {
            // All of it, except for the empty line after the last line ending.
            let end = match text.line_range(text.last_line()).is_empty() {
                true => text.last_line(),
                false => text.line_count(),
            };
            (0..end)
                .filter(|&line| !self.display.is_hidden_by_filter(line))
                .collect()
        };
        if lines.is_empty() {
            return Outcome::nothing();
        }
        let indent = document.indent();
        let contents: Vec<Cow<str>> = lines.iter().map(|&line| text.line(line)).collect();
        let borrowed: Vec<&str> = contents.iter().map(|line| &**line).collect();

        // What each line says afterwards, or which lines are left.
        let mut arranged = borrowed.clone();
        // Where the text that was sorted by ends up, line by line.
        let mut moved_keys: Option<Vec<Range<usize>>> = None;
        let (edits, message) = match operation {
            LineOperation::Sort(sort) => {
                match keys {
                    Some(keys) => {
                        // Equal lines are told apart by where they are.
                        let places: FxHashMap<usize, Range<usize>> = borrowed
                            .iter()
                            .map(|line| line.as_ptr() as usize)
                            .zip(keys)
                            .collect();
                        let key = |line: &str| {
                            let place = places.get(&(line.as_ptr() as usize));
                            place.cloned().unwrap_or(0..line.len())
                        };
                        sort_lines(&mut arranged, *sort, |line| &line[key(line)]);
                        moved_keys = Some(arranged.iter().map(|line| key(line)).collect());
                    }
                    None => sort_lines(&mut arranged, *sort, |line| line),
                }
                (rearrange(text, &lines, &borrowed, &arranged), None)
            }
            LineOperation::Reverse => {
                arranged.reverse();
                (rearrange(text, &lines, &borrowed, &arranged), None)
            }
            LineOperation::Shuffle => {
                shuffle(
                    &mut arranged,
                    document.revision() ^ cx.now.as_nanos() as u64,
                );
                (rearrange(text, &lines, &borrowed, &arranged), None)
            }
            LineOperation::RemoveDuplicates | LineOperation::RemoveConsecutiveDuplicates => {
                let consecutive = *operation == LineOperation::RemoveConsecutiveDuplicates;
                let mut kept = unique_lines(&borrowed, consecutive, false)
                    .into_iter()
                    .peekable();
                let removed: Vec<usize> = lines
                    .iter()
                    .zip(&borrowed)
                    .filter(|(_, line)| kept.next_if(|kept| std::ptr::eq(*kept, **line)).is_none())
                    .map(|(line, _)| *line)
                    .collect();
                (
                    removal(text, &removed),
                    Some((removed.len(), "Removed", "duplicate line")),
                )
            }
            LineOperation::RemoveEmpty | LineOperation::CollapseEmpty => {
                let collapse = *operation == LineOperation::CollapseEmpty;
                let mut after_empty = false;
                let removed: Vec<usize> = lines
                    .iter()
                    .zip(&borrowed)
                    .filter(|(_, line)| {
                        let is_empty = line.trim().is_empty();
                        let remove = is_empty && (!collapse || after_empty);
                        after_empty = is_empty;
                        remove
                    })
                    .map(|(line, _)| *line)
                    .collect();
                (
                    removal(text, &removed),
                    Some((removed.len(), "Removed", "empty line")),
                )
            }
            LineOperation::Trim(blanks) => {
                // The blanks in Markdown that end a line mean something, but
                // whoever asks for them to go wants them gone.
                let edits =
                    rewrite_lines(text, &lines, &borrowed, |line| remove_blanks(line, *blanks));
                let number = edits.len();
                (edits.concat(), Some((number, "Tidied", "line")))
            }
            LineOperation::TabsToSpaces { leading_only } => {
                let edits = rewrite_lines(text, &lines, &borrowed, |line| {
                    convert_indent(line, indent.width, false, *leading_only)
                });
                let number = edits.len();
                (edits.concat(), Some((number, "Changed", "line")))
            }
            LineOperation::SpacesToTabs => {
                let edits = rewrite_lines(text, &lines, &borrowed, |line| {
                    convert_indent(line, indent.width, true, true)
                });
                let number = edits.len();
                (edits.concat(), Some((number, "Changed", "line")))
            }
            LineOperation::Wrap(width) => {
                let width = width.unwrap_or(cx.options.line_length);
                let ending = document.line_ending().as_str();
                let edits = rewrite_lines(text, &lines, &borrowed, |line| {
                    if columns(line, indent.width) <= width {
                        return line.into();
                    }
                    wrap_lines(line, width).join(ending).into()
                });
                let number = edits.len();
                (edits.concat(), Some((number, "Wrapped", "line")))
            }
        };
        match operation {
            LineOperation::TabsToSpaces { .. } | LineOperation::SpacesToTabs => {
                let tabs = *operation == LineOperation::SpacesToTabs;
                let indent = crate::document::Indent { tabs, ..indent };
                document.set_indent(indent);
            }
            _ => {}
        }

        let message = match message {
            Some((0, _, what)) => {
                return Outcome::failed(match what {
                    "duplicate line" => "There are no duplicate lines",
                    "empty line" => "There are no empty lines to remove",
                    _ => "There is nothing to change",
                });
            }
            Some((number, verb, what)) => Some(format!(
                "{verb} {}",
                count(number, what, &format!("{what}s"))
            )),
            None if edits.is_empty() => return Outcome::failed("These are in order already"),
            None => None,
        };
        let text = document.text();
        let bounds = (lines[0], text.line_count() - lines[lines.len() - 1]);
        let whole = spans_lines && lines.len() == lines[lines.len() - 1] - lines[0] + 1;
        let selections = self.selections.clone();
        self.apply(document, edits, EditKind::Other, cx, |text, changes| {
            if let Some(keys) = moved_keys {
                let list = lines.iter().zip(keys).map(|(&line, key)| {
                    let start = text.line_start(line);
                    Selection::new(start + key.start, start + key.end)
                });
                return Selections::new(list, selections.primary_index());
            }
            if !whole {
                return selections.mapped(changes);
            }
            // Keep the same lines selected, however their length changed.
            let lines = bounds.0..(text.line_count() + 1).saturating_sub(bounds.1);
            let range = line_endings_trimmed(text, lines.start..lines.end.max(lines.start + 1));
            Selections::single(Selection::new(range.start, range.end))
        });
        Outcome {
            message,
            ..Outcome::caret()
        }
    }

    pub(super) fn convert_line_endings(
        &mut self,
        document: &mut Document,
        ending: LineEnding,
        cx: &Context,
    ) -> Outcome {
        let text = document.text();
        let wanted = ending.as_str();
        let edits: Vec<Edit> = (0..text.last_line())
            .filter(|&line| text.line_ending_str(line) != wanted)
            .map(|line| Edit::new(text.line_end(line)..text.line_start(line + 1), wanted))
            .collect();
        let number = edits.len();
        document.set_line_ending(ending);
        if number == 0 {
            return Outcome::default();
        }
        let selections = self.selections.clone();
        self.apply(document, edits, EditKind::Other, cx, |_, changes| {
            selections.mapped(changes)
        });
        Outcome::default().say(format!(
            "Changed {} to {}",
            count(number, "line ending", "line endings"),
            ending.name()
        ))
    }

    // ----- comments ------------------------------------------------------------------------

    pub(super) fn toggle_line_comment(&mut self, document: &mut Document, cx: &Context) -> Outcome {
        let text = document.text();
        let mut lines = self.touched_lines(text);
        if lines.len() > 1 {
            lines.retain(|&line| !text.line(line).trim().is_empty());
        }
        let Some(&first) = lines.first() else {
            return Outcome::nothing();
        };
        // A script inside a page is commented the way scripts are.
        let style = document.highlighter().language_at(first).comments.clone();
        let (open, close) = match (&style.line, &style.block) {
            (Some(line), _) => (line.as_str(), ""),
            (None, Some((open, close))) => (open.as_str(), close.as_str()),
            _ => {
                let name = &document.highlighter().language_at(first).name;
                return Outcome::failed(format!("{name} has no comments"));
            }
        };
        let contents: Vec<Cow<str>> = lines.iter().map(|&line| text.line(line)).collect();
        // What is in each comment, if all of them are.
        let commented: Option<Vec<&str>> = contents
            .iter()
            .map(|line| line.trim().strip_prefix(open)?.strip_suffix(close))
            .collect();
        let mut edits = Vec::new();
        if let Some(commented) = commented {
            for ((&line, content), inside) in lines.iter().zip(&contents).zip(commented) {
                let blank = content.len() - content.trim_start().len();
                let start = text.line_start(line) + blank;
                let from = start + open.len();
                let to = from + inside.len();
                // One blank at each end belongs to the signs.
                let first = usize::from(inside.starts_with(' '));
                edits.push(Edit::delete(start..from + first));
                if !close.is_empty() {
                    let last = usize::from(inside[first..].ends_with(' '));
                    edits.push(Edit::delete(to - last..to + close.len()));
                }
            }
        } else {
            // All of them start in the same column, so the code between them
            // keeps its shape.
            let shared = contents
                .iter()
                .map(|line| indentation(line))
                .reduce(|a, b| {
                    let same = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
                    &a[..same]
                })
                .unwrap_or("");
            for (&line, content) in lines.iter().zip(&contents) {
                let at = text.line_start(line) + shared.len();
                edits.push(Edit::insert(at, format!("{open} ")));
                if !close.is_empty() {
                    let end = text.line_start(line) + content.trim_end().len();
                    edits.push(Edit::insert(end.max(at), format!(" {close}")));
                }
            }
        }
        let selections = self.selections.clone();
        self.apply(document, edits, EditKind::Other, cx, |_, changes| {
            selections.map(|selection| {
                if selection.is_empty() {
                    return Selection::caret(changes.map(selection.head, Bias::Right));
                }
                let start = changes.map(selection.start(), Bias::Left);
                let end = changes.map(selection.end(), Bias::Right);
                selection.with_range(start..end.max(start))
            })
        });
        Outcome::caret()
    }

    pub(super) fn toggle_block_comment(
        &mut self,
        document: &mut Document,
        cx: &Context,
    ) -> Outcome {
        let text = document.text();
        let first = text.line_of(self.selections.primary().start());
        let Some((open, close)) = document
            .highlighter()
            .language_at(first)
            .comments
            .block
            .clone()
        else {
            return self.toggle_line_comment(document, cx);
        };
        let replacements = self
            .selections
            .iter()
            .map(|selection| {
                let range = selection.range();
                let inside = text.slice(range.clone());
                let trimmed = inside.trim();
                if let Some(content) = trimmed
                    .strip_prefix(&*open)
                    .and_then(|rest| rest.strip_suffix(&*close))
                {
                    let content = content.strip_prefix(' ').unwrap_or(content);
                    let content = content.strip_suffix(' ').unwrap_or(content);
                    return Replacement::selected(range, content, selection.is_reversed());
                }
                if selection.is_empty() {
                    return Replacement {
                        range,
                        text: format!("{open}  {close}"),
                        anchor: open.len() + 1,
                        head: open.len() + 1,
                    };
                }
                let wrapped = format!("{open} {inside} {close}");
                Replacement::selected(range, wrapped, selection.is_reversed())
            })
            .collect();
        self.replace_selections(document, replacements, EditKind::Other, cx);
        Outcome::caret()
    }
}

/// The edits that give each line new content. Only blanks may differ.
fn rewrite_lines<'a>(
    text: &Text,
    lines: &[usize],
    contents: &[&'a str],
    f: impl Fn(&'a str) -> Cow<'a, str>,
) -> Vec<Vec<Edit>> {
    lines
        .iter()
        .zip(contents)
        .map(|(&line, &content)| blank_edits(text.line_start(line), content, &f(content)))
        .filter(|edits| !edits.is_empty())
        .collect()
}

/// Turns one text into another that differs only in its blanks, one run of them
/// at a time, so that carets and marks beside them stay where they are.
fn blank_edits(start: usize, old: &str, new: &str) -> Vec<Edit> {
    let mut edits = Vec::new();
    let (mut from, mut to) = (0, 0);
    while from < old.len() || to < new.len() {
        let blank = |rest: &str| rest.len() - rest.trim_start().len();
        let (was, is) = (blank(&old[from..]), blank(&new[to..]));
        if old[from..from + was] != new[to..to + is] {
            let range = start + from..start + from + was;
            edits.push(Edit::new(range, &new[to..to + is]));
        }
        from += was;
        to += is;
        let (left, right) = (old[from..].chars().next(), new[to..].chars().next());
        debug_assert_eq!(left, right, "only blanks may differ");
        let length = left.map_or(0, char::len_utf8);
        from += length;
        to += length;
    }
    edits
}

/// The edits that put lines in another order. Line endings stay where they are.
fn rearrange(text: &Text, lines: &[usize], old: &[&str], new: &[&str]) -> Vec<Edit> {
    if old == new {
        return Vec::new();
    }
    let (first, last) = (lines[0], lines[lines.len() - 1]);
    if lines.len() > ONE_EDIT && last - first + 1 == lines.len() {
        let mut block = String::new();
        for (&line, content) in lines.iter().zip(new) {
            block.push_str(content);
            if line < last {
                block.push_str(text.line_ending_str(line));
            }
        }
        return vec![Edit::new(
            line_endings_trimmed(text, first..last + 1),
            block,
        )];
    }
    lines
        .iter()
        .zip(old.iter().zip(new))
        .filter(|(_, (old, new))| old != new)
        .map(|(&line, (_, new))| Edit::new(text.line_range(line), *new))
        .collect()
}

fn shuffle(lines: &mut [&str], seed: u64) {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    for index in (1..lines.len()).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        lines.swap(index, (state % (index as u64 + 1)) as usize);
    }
}

/// Trailing blanks on every line, for tidying up while saving.
pub fn trailing_blanks(text: &Text) -> Vec<Edit> {
    text.lines()
        .enumerate()
        .filter_map(|(line, content)| {
            let kept = transform::remove_blanks(&content, Blanks::Trailing).len();
            (kept < content.len()).then(|| {
                let start = text.line_start(line);
                Edit::delete(start + kept..start + content.len())
            })
        })
        .collect()
}
