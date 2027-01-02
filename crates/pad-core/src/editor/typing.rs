//! Typing, deleting and indenting.

use std::ops::Range;

use super::{Context, Editor, Outcome, Replacement};
use crate::{
    change::Edit,
    command::Motion,
    document::Document,
    history::EditKind,
    selection::{Selection, Selections},
    syntax::{Language, Style},
    text::{Bias, Text},
};

/// Characters that wrap a selection in Markdown although they do not close
/// themselves.
const MARKDOWN_WRAPS: &str = "*_~";

impl Editor {
    pub(super) fn insert(
        &mut self,
        document: &mut Document,
        inserted: &str,
        kind: EditKind,
        cx: &Context,
    ) -> Outcome {
        let replacements = self
            .selections
            .iter()
            .map(|selection| {
                let mut text = " ".repeat(selection.overhang as usize);
                text.push_str(inserted);
                Replacement::typed(selection.range(), text)
            })
            .collect();
        self.replace_selections(document, replacements, kind, cx);
        Outcome::caret()
    }

    pub(super) fn type_text(
        &mut self,
        document: &mut Document,
        typed: &str,
        cx: &Context,
    ) -> Outcome {
        let mut chars = typed.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return self.insert(document, typed, EditKind::Typing, cx);
        };

        let mut replacements = Vec::with_capacity(self.selections.len());
        // Which of them closed themselves, and whether all only step over a
        // closing character that is already there.
        let mut closed = Vec::new();
        let mut steps = 0;
        for (index, selection) in self.selections.clone().iter().enumerate() {
            let text = document.text();
            let head = selection.head;
            let language = document
                .highlighter()
                .language_at(text.line_of(head))
                .clone();
            let pair = language.auto_close.iter().find(|(open, _)| *open == c);
            let wraps = language.id == "markdown" && MARKDOWN_WRAPS.contains(c);
            let next = text.char_at(head);

            if !selection.is_empty() {
                let close = match pair {
                    Some((_, close)) if cx.options.auto_close => Some(*close),
                    _ if wraps && cx.options.auto_close => Some(c),
                    _ => None,
                };
                let Some(close) = close else {
                    replacements.push(Replacement::typed(selection.range(), typed));
                    continue;
                };
                let inside = text.slice(selection.range());
                let (start, end) = (c.len_utf8(), c.len_utf8() + inside.len());
                let (anchor, head) = if selection.is_reversed() {
                    (end, start)
                } else {
                    (start, end)
                };
                replacements.push(Replacement {
                    range: selection.range(),
                    text: format!("{c}{inside}{close}"),
                    anchor,
                    head,
                });
                continue;
            }

            if next == Some(c) && self.closers.contains(&head) {
                steps += 1;
                replacements.push(Replacement::typed(head..head + c.len_utf8(), c));
                continue;
            }

            if let Some(&(open, close)) = pair
                && cx.options.auto_close
                && selection.overhang == 0
                && closes_itself(document, &language, head, open == close, c)
            {
                closed.push(index);
                replacements.push(Replacement {
                    range: head..head,
                    text: format!("{open}{close}"),
                    anchor: open.len_utf8(),
                    head: open.len_utf8(),
                });
                continue;
            }

            let mut text = " ".repeat(selection.overhang as usize);
            text.push(c);
            replacements.push(Replacement::typed(selection.range(), text));
        }

        if steps == replacements.len() {
            self.closers
                .retain(|closer| !self.selections.iter().any(|s| s.head == *closer));
            self.selections = self
                .selections
                .map(|selection| Selection::caret(selection.head + c.len_utf8()));
            return Outcome::caret();
        }
        let count = replacements.len();
        self.replace_selections(document, replacements, EditKind::Typing, cx);
        if self.selections.len() == count {
            let heads = closed
                .iter()
                .map(|&index| self.selections.as_slice()[index].head);
            self.closers.extend(heads);
        }
        if cx.options.auto_indent && !c.is_whitespace() {
            self.outdent_after_typing(document, c, cx);
        }
        Outcome::caret()
    }

    /// Lines up a closing bracket, an `end` or an `else:` with the line that
    /// opened the block, as soon as it is complete.
    fn outdent_after_typing(&mut self, document: &mut Document, typed: char, cx: &Context) {
        let mut edits = Vec::new();
        for selection in self.selections.clone().iter() {
            let indent = document.indent();
            let text = document.text();
            let head = selection.head;
            let line = text.line_of(head);
            let start = text.line_start(line);
            let before = text.slice(start..head).into_owned();
            // What was selected can be between brackets or quotes now.
            let Some(untyped) = before.strip_suffix(typed) else {
                continue;
            };
            let content = before.trim_start_matches([' ', '\t']);
            let blank = before.len() - content.len();
            if blank == 0 || edits.iter().any(|edit: &Edit| edit.range.start == start) {
                continue;
            }
            let wanted = if matches!(typed, ')' | ']' | '}') && content.len() == 1 {
                let (highlighter, text) = document.syntax();
                let Some((pair, _)) = highlighter.matching_bracket(text, head) else {
                    continue;
                };
                if !pair.is_match {
                    continue;
                }
                indentation(&text.line(text.line_of(pair.open))).to_owned()
            } else {
                let language = document.highlighter().language_at(line).clone();
                let Some(outdent) = &language.outdent else {
                    continue;
                };
                let whole = text.line(line);
                let without = format!("{untyped}{}", &whole[before.len()..]);
                if !outdent.is_match(whole.as_bytes()) || outdent.is_match(without.as_bytes()) {
                    continue;
                }
                let Some(previous) = (0..line)
                    .rev()
                    .take(1000)
                    .find(|&line| !text.line(line).trim().is_empty())
                else {
                    continue;
                };
                let columns = |blank: &str| columns(blank, indent.width);
                let mut expected = columns(indentation(&text.line(previous)));
                if opens_block(document, &language, previous, None) {
                    expected += indent.width;
                }
                if columns(&before[..blank]) != expected || expected < indent.width {
                    continue;
                }
                indent.to_column(expected - indent.width)
            };
            if wanted != before[..blank] {
                edits.push(Edit::new(start..start + blank, wanted));
            }
        }
        if !edits.is_empty() {
            // Undone together with the character that caused it.
            let selections = self.selections.clone();
            self.apply(document, edits, EditKind::Typing, cx, |_, changes| {
                selections.mapped(changes)
            });
        }
    }

    // ----- new lines ---------------------------------------------------------------

    pub(super) fn new_line(&mut self, document: &mut Document, cx: &Context) -> Outcome {
        let ending = document.line_ending().as_str();
        let unit = document.indent().unit();
        let mut replacements = Vec::with_capacity(self.selections.len());
        for selection in self.selections.clone().iter() {
            if !cx.options.auto_indent {
                replacements.push(Replacement::typed(selection.range(), ending));
                continue;
            }
            let text = document.text();
            let (start, end) = (selection.start(), selection.end());
            let line = text.line_of(start);
            let line_start = text.line_start(line);
            let before = text.slice(line_start..start).into_owned();
            let blank = indentation(&before);
            let content = &before[blank.len()..];
            let rest = text
                .slice(end..text.line_end(text.line_of(end)))
                .into_owned();
            let skipped = rest.len() - rest.trim_start_matches([' ', '\t']).len();
            let language = document.highlighter().language_at(line).clone();

            if content.is_empty() {
                // Nothing here but indentation: leave an empty line behind and
                // keep the indentation for the new one.
                let range = if rest.trim().is_empty() && !before.is_empty() {
                    line_start..end + rest.len()
                } else {
                    start..end
                };
                replacements.push(Replacement::typed(range, format!("{ending}{blank}")));
                continue;
            }

            if cx.options.continue_lists
                && let Some(item) = Continuation::find(content, &language)
            {
                if item.is_empty(content) && rest.trim().is_empty() {
                    // Return on an empty item ends the list.
                    replacements.push(Replacement::typed(line_start + blank.len()..end, ""));
                } else {
                    let next = format!("{ending}{blank}{}", item.next);
                    let caret = next.len();
                    let is_open = content == "/**"
                        && (line == text.last_line()
                            || !text.line(line + 1).trim_start().starts_with('*'));
                    replacements.push(Replacement {
                        range: start..end + skipped,
                        text: if is_open {
                            format!("{next}{ending}{blank} */")
                        } else {
                            next
                        },
                        anchor: caret,
                        head: caret,
                    });
                }
                continue;
            }

            let opens = opens_block(document, &language, line, Some(before.len()));
            let last = content.trim_end().chars().next_back();
            let first = rest.trim_start().chars().next();
            let between = matches!(
                (last, first),
                (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')'))
            );
            let extra = if opens { &*unit } else { "" };
            let inner = format!("{ending}{blank}{extra}");
            let caret = inner.len();
            let text = if opens && between {
                format!("{inner}{ending}{blank}")
            } else {
                inner
            };
            replacements.push(Replacement {
                range: start..end + skipped,
                text,
                anchor: caret,
                head: caret,
            });
        }
        self.replace_selections(document, replacements, EditKind::Other, cx);
        Outcome::caret()
    }

    /// Starts a new line above or below without splitting the current one.
    pub(super) fn open_line(
        &mut self,
        document: &mut Document,
        above: bool,
        cx: &Context,
    ) -> Outcome {
        let text = document.text();
        let carets = self.selections.map(|selection| {
            let line = text.line_of(selection.head);
            Selection::caret(if above {
                text.line_start(line)
            } else {
                text.line_end(line)
            })
        });
        self.origin = Some(std::mem::replace(&mut self.selections, carets));
        if !above {
            return self.new_line(document, cx);
        }
        let ending = document.line_ending().as_str();
        let text = document.text();
        let replacements = self
            .selections
            .iter()
            .map(|selection| {
                let line = text.line(text.line_of(selection.head));
                let blank = indentation(&line);
                Replacement {
                    range: selection.range(),
                    text: format!("{blank}{ending}"),
                    anchor: blank.len(),
                    head: blank.len(),
                }
            })
            .collect();
        self.replace_selections(document, replacements, EditKind::Other, cx);
        Outcome::caret()
    }

    // ----- indentation ----------------------------------------------------------------

    /// How many cells there are before a position on its line.
    pub(super) fn cells_before(&self, text: &Text, offset: usize) -> usize {
        let start = text.line_start(text.line_of(offset));
        columns(&text.slice(start..offset), self.display.tab_size())
    }

    pub(super) fn tab(&mut self, document: &mut Document, cx: &Context) -> Outcome {
        let text = document.text();
        let spans_lines = self
            .selections
            .iter()
            .any(|selection| text.line_of(selection.start()) != text.line_of(selection.end()));
        if spans_lines {
            return self.indent(document, cx);
        }
        let indent = document.indent();
        let replacements = self
            .selections
            .iter()
            .map(|selection| {
                let mut inserted = " ".repeat(selection.overhang as usize);
                if indent.tabs {
                    inserted.push('\t');
                } else {
                    let column = columns(
                        &text.slice(
                            text.line_start(text.line_of(selection.start()))..selection.start(),
                        ),
                        indent.width,
                    ) + selection.overhang as usize;
                    inserted.push_str(&" ".repeat(indent.width - column % indent.width));
                }
                Replacement::typed(selection.range(), inserted)
            })
            .collect();
        self.replace_selections(document, replacements, EditKind::Typing, cx);
        Outcome::caret()
    }

    /// Every line a selection touches, once each.
    pub(super) fn touched_lines(&self, text: &Text) -> Vec<usize> {
        let mut lines: Vec<usize> = Vec::new();
        for selection in self.selections.iter() {
            for line in selection.lines(text) {
                let is_new = lines.last().is_none_or(|&last| line > last);
                if is_new && !self.display.is_hidden_by_filter(line) {
                    lines.push(line);
                }
            }
        }
        lines
    }

    pub(super) fn indent(&mut self, document: &mut Document, cx: &Context) -> Outcome {
        let text = document.text();
        let unit = document.indent().unit();
        let lines = self.touched_lines(text);
        let several = lines.len() > 1;
        let edits = lines
            .into_iter()
            .filter(|&line| !several || !text.line_range(line).is_empty())
            .map(|line| Edit::insert(text.line_start(line), &*unit))
            .collect();
        self.shift_lines(document, edits, cx);
        Outcome::caret()
    }

    pub(super) fn outdent(&mut self, document: &mut Document, cx: &Context) -> Outcome {
        let text = document.text();
        let width = document.indent().width;
        let edits: Vec<Edit> = self
            .touched_lines(text)
            .into_iter()
            .filter_map(|line| {
                let content = text.line(line);
                let mut column = 0;
                let mut length = 0;
                for c in content.chars() {
                    match c {
                        _ if column >= width => break,
                        ' ' => column += 1,
                        '\t' => column = width,
                        _ => break,
                    }
                    length += 1;
                }
                let start = text.line_start(line);
                (length > 0).then(|| Edit::delete(start..start + length))
            })
            .collect();
        if edits.is_empty() {
            return Outcome::nothing();
        }
        self.shift_lines(document, edits, cx);
        Outcome::caret()
    }

    /// Applies edits at the start of lines. Selections that began at the start
    /// of a line still do.
    fn shift_lines(&mut self, document: &mut Document, edits: Vec<Edit>, cx: &Context) {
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
    }

    // ----- deleting ----------------------------------------------------------------------

    pub(super) fn delete(
        &mut self,
        document: &mut Document,
        motion: Motion,
        cx: &Context,
    ) -> Outcome {
        if self.selections.has_ranges() {
            let text = document.text();
            // What a filter hides is not deleted along with what it shows.
            let edits: Vec<Edit> = self
                .selections
                .iter()
                .flat_map(|selection| self.display.visible_ranges(text, selection.range()))
                .map(Edit::delete)
                .collect();
            let selections = self.selections.clone();
            self.apply(document, edits, EditKind::Other, cx, |_, changes| {
                selections
                    .mapped(changes)
                    .map(|selection| Selection::caret(selection.start()))
            });
            return Outcome::caret();
        }
        if motion == Motion::Left && self.selections.iter().any(|s| s.overhang > 0) {
            // Past the end of a line there is nothing to delete, only space to
            // move back through.
            self.selections = self.selections.map(|selection| Selection {
                overhang: selection.overhang.saturating_sub(1),
                ..*selection
            });
            return Outcome::caret();
        }

        let mut ranges = Vec::with_capacity(self.selections.len());
        for selection in self.selections.clone().iter() {
            let head = selection.head;
            let range = match motion {
                Motion::Left => self.backspace(document, head),
                Motion::LineStart | Motion::RowStart
                    if head == document.text().line_start(document.text().line_of(head)) =>
                {
                    document.text().prev_grapheme(head)..head
                }
                Motion::LineEnd | Motion::RowEnd
                    if head == document.text().line_end(document.text().line_of(head)) =>
                {
                    head..document.text().next_grapheme(head)
                }
                // Deleting goes all the way to the edge, not to the first
                // letter.
                Motion::RowStart => {
                    let text = document.text();
                    let row = self.display.row(text, self.display.row_of(text, head));
                    row.range.start..head
                }
                _ => {
                    let target = self.target(document, head, motion, cx).unwrap_or(head);
                    head.min(target)..head.max(target)
                }
            };
            ranges.push(range);
        }
        if ranges.iter().all(Range::is_empty) {
            return Outcome::nothing();
        }
        let replacements = ranges
            .into_iter()
            .map(|range| Replacement::typed(range, ""))
            .collect();
        self.replace_selections(document, replacements, EditKind::Deleting, cx);
        Outcome::caret()
    }

    /// What ⌫ removes: usually one character, but a whole level of indentation,
    /// or both halves of a pair that closed itself.
    fn backspace(&self, document: &Document, head: usize) -> Range<usize> {
        let text = document.text();
        if let (Some(open), Some(close)) = (text.char_before(head), text.char_at(head))
            && self.closers.contains(&head)
            && document
                .highlighter()
                .language_at(text.line_of(head))
                .auto_close
                .contains(&(open, close))
        {
            return head - open.len_utf8()..head + close.len_utf8();
        }
        let start = text.line_start(text.line_of(head));
        let before = text.slice(start..head);
        let indent = document.indent();
        if !before.is_empty() && !indent.tabs && before.bytes().all(|byte| byte == b' ') {
            let extra = (before.len() - 1) % indent.width + 1;
            return head - extra..head;
        }
        text.prev_grapheme(head)..head
    }

    pub(super) fn transpose(&mut self, document: &mut Document, cx: &Context) -> Outcome {
        let text = document.text();
        let replacements = self
            .selections
            .iter()
            .map(|selection| {
                let head = selection.head;
                let line = text.line_range(text.line_of(head));
                // At the end of a line the two letters before the caret swap.
                let middle = if head == line.end {
                    text.prev_grapheme(head)
                } else {
                    head
                };
                if !selection.is_empty() || middle <= line.start {
                    return Replacement::selected(
                        selection.range(),
                        text.slice(selection.range()),
                        selection.is_reversed(),
                    );
                }
                let (start, end) = (text.prev_grapheme(middle), text.next_grapheme(middle));
                let swapped = format!("{}{}", text.slice(middle..end), text.slice(start..middle));
                Replacement::typed(start..end, swapped)
            })
            .collect();
        self.replace_selections(document, replacements, EditKind::Other, cx);
        Outcome::caret()
    }

    /// Drops the closing characters no caret is in front of any more.
    pub(super) fn forget_closers(&mut self, text: &Text) {
        if self.closers.is_empty() {
            return;
        }
        let selections: &Selections = &self.selections;
        self.closers.retain(|&closer| {
            selections.iter().any(|selection| {
                selection.is_empty()
                    && selection.head <= closer
                    && text.line_of(selection.head) == text.line_of(closer.min(text.len()))
            })
        });
    }
}

/// The blank space a line starts with.
pub(super) fn indentation(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// How many cells a piece of text from the start of a line takes up.
pub(super) fn columns(text: &str, tab_size: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    if text.is_ascii() && !text.contains('\t') {
        return text.len();
    }
    text.graphemes(true).fold(0, |column, cluster| {
        if cluster == "\t" {
            (column / tab_size + 1) * tab_size
        } else {
            column + cluster.width().min(2)
        }
    })
}

/// The offset of a cell on a line, or the end of a line that is too short.
pub(super) fn offset_at_column(text: &Text, line: usize, column: usize, tab_size: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let content = text.line(line);
    let start = text.line_start(line);
    content
        .grapheme_indices(true)
        .find(|(at, _)| columns(&content[..*at], tab_size) >= column)
        .map_or(start + content.len(), |(at, _)| start + at)
}

/// Whether the line after this one should be indented further. Looks only at
/// the first `upto` bytes of the line, if given.
fn opens_block(
    document: &mut Document,
    language: &Language,
    line: usize,
    upto: Option<usize>,
) -> bool {
    if language.is_plain() {
        return false;
    }
    let content = document.text().line(line).into_owned();
    let content = &content[..upto.unwrap_or(content.len())];
    let (highlighter, text) = document.syntax();
    if let Some(pattern) = &language.indent_after
        && pattern.is_match(content.as_bytes())
        && !matches!(
            highlighter.style_when_typed(text, text.line_start(line) + content.len()),
            Style::Comment | Style::Doc | Style::String
        )
    {
        return true;
    }
    highlighter.has_open_bracket(text, line, content.len())
}

/// Whether a bracket or quote typed here should bring its partner.
fn closes_itself(
    document: &mut Document,
    language: &Language,
    head: usize,
    is_quote: bool,
    typed: char,
) -> bool {
    let text = document.text();
    let room = match text.char_at(head) {
        None => true,
        Some(next) => {
            next.is_whitespace()
                || matches!(next, ')' | ']' | '}' | ',' | ';' | ':' | '.' | '>')
                || language.auto_close.iter().any(|(_, close)| *close == next)
        }
    };
    if !room {
        return false;
    }
    if !is_quote {
        return true;
    }
    // An apostrophe is not a quote, and the quote that ends a string does not
    // start another.
    let previous = text.char_before(head);
    if previous.is_some_and(|c| c == typed || c == '\\' || c.is_alphanumeric() || c == '_') {
        // Except for prefixes, as in r"", f"" or b''.
        let prefix: String = text.chars_before(head).take(3).collect();
        let letters = prefix.chars().take_while(|c| c.is_alphabetic()).count();
        let is_prefix = (1..=2).contains(&letters)
            && prefix.chars().take(letters).all(|c| {
                matches!(
                    c.to_ascii_lowercase(),
                    'r' | 'b' | 'f' | 'u' | 'c' | 's' | 'l'
                )
            })
            && matches!(typed, '"' | '\'')
            && language.id != "markdown";
        if !is_prefix {
            return false;
        }
    }
    let (highlighter, text) = document.syntax();
    !matches!(
        highlighter.style_when_typed(text, head),
        Style::String | Style::Comment | Style::Doc | Style::Regex | Style::Escape
    )
}

/// Something a new line picks up from the one before it: a list marker, a quote
/// or the star of a comment.
struct Continuation {
    /// Length of the marker on this line.
    length: usize,
    /// What the next line starts with.
    next: String,
}

impl Continuation {
    fn is_empty(&self, content: &str) -> bool {
        content[self.length..].trim().is_empty()
    }

    fn find(content: &str, language: &Language) -> Option<Self> {
        let prose = language.is_plain() || matches!(&*language.id, "markdown" | "org" | "rst");
        if prose {
            return Self::list_item(content);
        }
        // `///` and `//!` go on. So does a block comment with stars.
        for marker in ["///", "//!", "---", ";;;"] {
            let starts_comment = language
                .comments
                .line
                .as_ref()
                .is_some_and(|line| marker.starts_with(line.as_str()));
            if starts_comment && content.starts_with(marker) {
                let length = marker.len() + usize::from(content[marker.len()..].starts_with(' '));
                return Some(Self {
                    length,
                    next: content[..length].trim_end().to_owned() + " ",
                });
            }
        }
        let has_stars = language
            .comments
            .block
            .as_ref()
            .is_some_and(|(open, _)| open == "/*");
        if has_stars && !content.contains("*/") {
            if content.starts_with("/**") {
                return Some(Self {
                    length: 0,
                    next: " * ".to_owned(),
                });
            }
            if content == "*" || content.starts_with("* ") {
                return Some(Self {
                    // Never counts as empty: an empty comment line is fine.
                    length: 0,
                    next: "* ".to_owned(),
                });
            }
        }
        None
    }

    fn list_item(content: &str) -> Option<Self> {
        let marker_end = content.find(' ')?;
        let marker = &content[..marker_end];
        let spaces = content[marker_end..].len() - content[marker_end..].trim_start().len();
        let mut length = marker_end + spaces;
        let gap = &content[marker_end..length];
        let is_bullet = matches!(marker, "-" | "*" | "+" | "•");
        let mut next = if is_bullet || marker.bytes().all(|byte| byte == b'>') {
            content[..length].to_owned()
        } else {
            let digits = marker.trim_end_matches(['.', ')']);
            let sign = &marker[digits.len()..];
            if sign.len() != 1 || digits.is_empty() || digits.len() > 9 {
                return None;
            }
            let number: u32 = digits.parse().ok()?;
            format!("{}{sign}{gap}", number + 1)
        };
        for checkbox in ["[ ] ", "[x] ", "[X] "] {
            if content[length..].starts_with(checkbox) {
                length += checkbox.len();
                next.push_str("[ ] ");
            }
        }
        Some(Self { length, next })
    }
}
