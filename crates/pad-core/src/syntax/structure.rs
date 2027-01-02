//! What the brackets, indentation and headings of a document say about its
//! shape: matching pairs, foldable regions, the list of symbols.

use std::ops::Range;

use super::{
    Folding, Highlighter, Language, Style,
    lexer::{Lexer, StateId, StateTable, brackets, is_bracket},
    registry::Registry,
};
use crate::{
    display::Fold,
    text::{Bias, Text},
};

/// A bracket and its partner, by offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BracketPair {
    pub open: usize,
    pub close: usize,
    /// False for `( ]`.
    pub is_match: bool,
}

impl BracketPair {
    pub fn inside(&self) -> Range<usize> {
        self.open + 1..self.close
    }

    pub fn around(&self) -> Range<usize> {
        self.open..self.close + 1
    }
}

fn partner(bracket: u8) -> u8 {
    match bracket {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        b')' => b'(',
        b']' => b'[',
        _ => b'{',
    }
}

fn is_open(bracket: u8) -> bool {
    matches!(bracket, b'(' | b'[' | b'{')
}

/// How many lines to lex in search of a bracket before giving up. Lines that
/// have been highlighted already are skipped without lexing and do not count.
const SEARCH_LIMIT: usize = 2_000;

/// Very long lines are searched in parts of this many bytes.
const PART: usize = if cfg!(test) { 16 } else { 8192 };

impl Highlighter {
    /// Goes through the brackets within a range of a line until `visit` has
    /// found what it is looking for.
    fn look_for_bracket<T>(
        &mut self,
        text: &Text,
        line: usize,
        range: Range<usize>,
        is_backwards: bool,
        mut visit: impl FnMut(usize, u8) -> Option<T>,
    ) -> Option<T> {
        let tokens = self.tokens(text, line);
        let start = text.line_start(line);
        let Range {
            start: mut from,
            end: mut to,
        } = range;
        while from < to {
            let part = if is_backwards {
                text.clip(to.saturating_sub(PART).max(from), Bias::Left)..to
            } else {
                from..text.clip(to.min(from + PART), Bias::Right)
            };
            let content = text.slice(part.clone());
            let mut found = brackets(&content, &tokens, part.start - start);
            let next = || match is_backwards {
                true => found.next_back(),
                false => found.next(),
            };
            let mut visit = |(column, bracket)| visit(start + column, bracket);
            if let Some(found) = std::iter::from_fn(next).find_map(&mut visit) {
                return Some(found);
            }
            if is_backwards {
                to = part.start;
            } else {
                from = part.end;
            }
        }
        None
    }

    /// Whether a bracket opened within the first `upto` bytes of a line is still
    /// open there.
    pub fn has_open_bracket(&mut self, text: &Text, line: usize, upto: usize) -> bool {
        let mut depth = 0usize;
        let start = text.line_start(line);
        let range = start..text.line_end(line).min(start + upto);
        self.look_for_bracket(text, line, range, false, |_, bracket| {
            depth = if is_open(bracket) {
                depth + 1
            } else {
                depth.saturating_sub(1)
            };
            None::<()>
        });
        depth > 0
    }

    /// Finds the next bracket after `from` that closes more than is opened in
    /// between.
    fn find_close(&mut self, text: &Text, from: usize) -> Option<(usize, u8)> {
        let first = text.line_of(from);
        let mut depth = 0usize;
        let mut lexed = 0;
        for line in first..text.line_count() {
            if line > first && line < self.frontier() {
                let info = self.info(line);
                if (info.closes as usize) <= depth {
                    depth = depth - info.closes as usize + info.opens as usize;
                    continue;
                }
            }
            lexed += 1;
            if lexed > SEARCH_LIMIT {
                return None;
            }
            let range = text.line_start(line).max(from)..text.line_end(line);
            let found = self.look_for_bracket(text, line, range, false, |at, bracket| {
                if is_open(bracket) {
                    depth += 1;
                } else if depth == 0 {
                    return Some((at, bracket));
                } else {
                    depth -= 1;
                }
                None
            });
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// Finds the last bracket before `from` that opens more than is closed in
    /// between.
    fn find_open(&mut self, text: &Text, from: usize) -> Option<(usize, u8)> {
        let last = text.line_of(from);
        let mut depth = 0usize;
        let mut lexed = 0;
        for line in (0..=last).rev() {
            if line < last && line < self.frontier() {
                let info = self.info(line);
                if (info.opens as usize) <= depth {
                    depth = depth - info.opens as usize + info.closes as usize;
                    continue;
                }
            }
            lexed += 1;
            if lexed > SEARCH_LIMIT {
                return None;
            }
            let range = text.line_start(line)..text.line_end(line).min(from);
            let found = self.look_for_bracket(text, line, range, true, |at, bracket| {
                if !is_open(bracket) {
                    depth += 1;
                } else if depth == 0 {
                    return Some((at, bracket));
                } else {
                    depth -= 1;
                }
                None
            });
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// The pair belonging to a bracket next to a caret, trying the one before
    /// it first. The second value is the bracket the caret is at.
    pub fn matching_bracket(&mut self, text: &Text, offset: usize) -> Option<(BracketPair, usize)> {
        let mut at = |position: usize| {
            text.byte(position).filter(|byte| is_bracket(*byte))?;
            let (line, here) = (text.line_of(position), position..position + 1);
            self.look_for_bracket(text, line, here, false, |at, bracket| Some((at, bracket)))
        };
        let before = offset.checked_sub(1).and_then(&mut at);
        let (position, bracket) = before.or_else(|| at(offset))?;
        let (open, close, other) = if is_open(bracket) {
            let (close, other) = self.find_close(text, position + 1)?;
            (position, close, other)
        } else {
            let (open, other) = self.find_open(text, position)?;
            (open, position, other)
        };
        Some((
            BracketPair {
                open,
                close,
                is_match: other == partner(bracket),
            },
            position,
        ))
    }

    /// The innermost brackets with `range` between them.
    pub fn enclosing_brackets(&mut self, text: &Text, range: Range<usize>) -> Option<BracketPair> {
        let (open, bracket) = self.find_open(text, range.start)?;
        let (close, other) = self.find_close(text, range.end.max(open + 1))?;
        Some(BracketPair {
            open,
            close,
            is_match: other == partner(bracket),
        })
    }

    // ----- folding -----------------------------------------------------------

    /// A quick answer to "should this line have a folding arrow?".
    pub fn is_foldable(&mut self, text: &Text, line: usize) -> bool {
        if line + 1 >= text.line_count() {
            return false;
        }
        match self.language().folding {
            Folding::Brackets => {
                let (info, next) = (self.info(line), self.info(line + 1));
                (info.opens > 0 && (next.closes == 0 || next.opens > 0))
                    || self.starts_comment(text, line)
                    || region_marker(&text.line_head(line, 400)) == Some(true)
            }
            Folding::Indent => {
                indent_width(&text.line(line)).is_some_and(|indent| {
                    next_indent(text, line + 1).is_some_and(|(_, next)| next > indent)
                }) || region_marker(&text.line_head(line, 400)) == Some(true)
            }
            Folding::Headings => {
                self.heading_level(text, line).is_some() || self.starts_fence(text, line)
            }
        }
    }

    /// The region that folds away at `line`.
    pub fn fold_at(&mut self, text: &Text, line: usize) -> Option<Fold> {
        if line + 1 >= text.line_count() {
            return None;
        }
        if region_marker(&text.line_head(line, 400)) == Some(true)
            && let Some(last) = region_end(text, line)
        {
            return Some(Fold { first: line, last });
        }
        let last = match self.language().folding {
            Folding::Brackets => {
                if self.starts_comment(text, line) {
                    self.comment_end(text, line)
                } else if self.info(line).opens > 0 {
                    // The outermost bracket left open on this line.
                    let mut open = Vec::new();
                    let range = text.line_range(line);
                    self.look_for_bracket(text, line, range, false, |at, bracket| {
                        if is_open(bracket) {
                            open.push(at);
                        } else {
                            open.pop();
                        }
                        None::<()>
                    });
                    let (close, _) = self.find_close(text, open.first()? + 1)?;
                    let close = text.line_of(close);
                    // `}` stays visible unless it is followed by nothing worth
                    // seeing, in which case it still does: it is the anchor.
                    close - 1
                } else {
                    return None;
                }
            }
            Folding::Indent => indent_end(text, line)?,
            Folding::Headings => {
                if let Some(level) = self.heading_level(text, line) {
                    let mut last = text.last_line();
                    for next in line + 1..text.line_count() {
                        if self
                            .heading_level(text, next)
                            .is_some_and(|other| other <= level)
                        {
                            last = next - 1;
                            break;
                        }
                    }
                    while last > line && text.line(last).trim().is_empty() {
                        last -= 1;
                    }
                    last
                } else if self.starts_fence(text, line) {
                    let state = self.info(line).state;
                    let mut last = line;
                    for next in line + 1..text.line_count() {
                        last = next;
                        if self.info(next + 1).state == state {
                            break;
                        }
                    }
                    last
                } else {
                    return None;
                }
            }
        };
        (last > line).then_some(Fold { first: line, last })
    }

    /// Every region that can fold, in order.
    pub fn folds(&mut self, text: &Text) -> Vec<Fold> {
        let mut folds = match self.language().folding {
            Folding::Brackets => self.bracket_folds(text),
            Folding::Indent => indent_folds(text),
            Folding::Headings => (0..text.line_count())
                .filter_map(|line| self.fold_at(text, line))
                .collect(),
        };
        let mut regions = Vec::new();
        for (line, content) in text.lines().enumerate() {
            match region_marker(&content) {
                Some(true) => regions.push(line),
                Some(false) => {
                    if let Some(first) = regions.pop() {
                        folds.push(Fold { first, last: line });
                    }
                }
                None => {}
            }
        }
        folds.sort_unstable_by_key(|fold| (fold.first, std::cmp::Reverse(fold.last)));
        folds.dedup_by_key(|fold| fold.first);
        folds
    }

    fn bracket_folds(&mut self, text: &Text) -> Vec<Fold> {
        let mut folds = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let mut line = 0;
        while line < text.line_count() {
            let info = self.info(line);
            let mut outermost = None;
            for _ in 0..info.closes {
                outermost = open.pop();
                if let Some(first) = outermost
                    && open.last() != Some(&first)
                    && line > first + 1
                {
                    folds.push(Fold {
                        first,
                        last: line - 1,
                    });
                }
            }
            let _ = outermost;
            open.extend(std::iter::repeat_n(line, info.opens as usize));
            if self.starts_comment(text, line)
                && let last = self.comment_end(text, line)
                && last > line
            {
                folds.push(Fold { first: line, last });
                line = last;
            }
            line += 1;
        }
        folds
    }

    fn in_comment(&self, line: usize) -> bool {
        line < self.frontier() && self.style_of(self.info(line).state) == Style::Comment
    }

    /// Whether a comment opens on this line and runs past it.
    fn starts_comment(&mut self, text: &Text, line: usize) -> bool {
        line + 1 < text.line_count() && !self.in_comment(line) && self.in_comment(line + 1)
    }

    fn comment_end(&self, text: &Text, line: usize) -> usize {
        (line + 1..text.line_count())
            .take_while(|&next| self.in_comment(next))
            .last()
            .unwrap_or(line)
    }

    fn heading_level(&mut self, text: &Text, line: usize) -> Option<usize> {
        let content = text.line(line);
        let language = self.language().clone();
        let level = language.symbols.iter().find_map(|symbol| {
            let captures = symbol.pattern.captures(content.as_bytes())?;
            let group = symbol.level_group?;
            Some(captures.get(group)?.len())
        })?;
        // `# like this` inside a code block is not a heading.
        self.tokens(text, line)
            .iter()
            .any(|token| matches!(token.style, Style::Heading | Style::Marker))
            .then_some(level)
    }

    fn starts_fence(&self, text: &Text, line: usize) -> bool {
        line + 1 < text.line_count()
            && line < self.frontier()
            && self.info(line).state == StateId::default()
            && self.info(line + 1).state != StateId::default()
    }
}

/// Columns of leading blank space, or `None` for a blank line.
fn indent_width(line: &str) -> Option<usize> {
    let mut width = 0;
    for byte in line.bytes() {
        match byte {
            b' ' => width += 1,
            b'\t' => width = (width / 4 + 1) * 4,
            _ => return Some(width),
        }
    }
    None
}

fn next_indent(text: &Text, from: usize) -> Option<(usize, usize)> {
    text.lines_from(from)
        .take(1000)
        .enumerate()
        .find_map(|(offset, line)| Some((from + offset, indent_width(&line)?)))
}

/// The last line indented further than `line`, before one that is not.
fn indent_end(text: &Text, line: usize) -> Option<usize> {
    let indent = indent_width(&text.line(line))?;
    let mut last = line;
    for (offset, content) in text.lines_from(line + 1).enumerate() {
        match indent_width(&content) {
            Some(width) if width <= indent => break,
            Some(_) => last = line + 1 + offset,
            None => {}
        }
    }
    (last > line).then_some(last)
}

fn indent_folds(text: &Text) -> Vec<Fold> {
    let mut folds = Vec::new();
    // Lines whose region is still open, with their indentation.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut last_content = 0;
    for (line, content) in text.lines().enumerate() {
        let Some(indent) = indent_width(&content) else {
            continue;
        };
        while let Some(&(first, width)) = open.last()
            && width >= indent
        {
            open.pop();
            if last_content > first {
                folds.push(Fold {
                    first,
                    last: last_content,
                });
            }
        }
        open.push((line, indent));
        last_content = line;
    }
    for (first, _) in open {
        if last_content > first {
            folds.push(Fold {
                first,
                last: last_content,
            });
        }
    }
    folds
}

/// `Some(true)` for a line like `// #region Name`, `Some(false)` for its end.
fn region_marker(line: &str) -> Option<bool> {
    let line = line.trim_start();
    if !line.contains("region") {
        return None;
    }
    let rest = ["//", "#", "--", "/*", "<!--", ";", "%", "'"]
        .iter()
        .find_map(|comment| line.strip_prefix(comment))?;
    let rest = rest.trim_start().trim_start_matches('#');
    let word = |word: &str| {
        rest.strip_prefix(word)
            .is_some_and(|after| !after.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    if word("region") {
        Some(true)
    } else if word("endregion") {
        Some(false)
    } else {
        None
    }
}

fn region_end(text: &Text, line: usize) -> Option<usize> {
    let mut depth = 0;
    for (offset, content) in text.lines_from(line + 1).enumerate() {
        match region_marker(&content) {
            Some(true) => depth += 1,
            Some(false) if depth == 0 => return Some(line + 1 + offset),
            Some(false) => depth -= 1,
            None => {}
        }
    }
    None
}

// ----- symbols -----------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Heading,
    Module,
    Class,
    Interface,
    Enum,
    Type,
    Function,
    Method,
    Property,
    Constant,
    Variable,
    Macro,
    Test,
    Section,
    Tag,
}

impl SymbolKind {
    pub const ALL: [Self; 15] = [
        Self::Heading,
        Self::Module,
        Self::Class,
        Self::Interface,
        Self::Enum,
        Self::Type,
        Self::Function,
        Self::Method,
        Self::Property,
        Self::Constant,
        Self::Variable,
        Self::Macro,
        Self::Test,
        Self::Section,
        Self::Tag,
    ];

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// What it is called in the files of languages.
    pub fn name(self) -> &'static str {
        match self {
            Self::Heading => "heading",
            Self::Module => "module",
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Enum => "enum",
            Self::Type => "type",
            Self::Function => "function",
            Self::Method => "method",
            Self::Property => "property",
            Self::Constant => "constant",
            Self::Variable => "variable",
            Self::Macro => "macro",
            Self::Test => "test",
            Self::Section => "section",
            Self::Tag => "tag",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Heading => "Heading",
            Self::Module => "Module",
            Self::Class => "Type",
            Self::Interface => "Interface",
            Self::Enum => "Enum",
            Self::Type => "Type",
            Self::Function => "Function",
            Self::Method => "Method",
            Self::Property => "Property",
            Self::Constant => "Constant",
            Self::Variable => "Variable",
            Self::Macro => "Macro",
            Self::Test => "Test",
            Self::Section => "Section",
            Self::Tag => "Tag",
        }
    }
}

/// Something worth jumping to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub kind: SymbolKind,
    pub name: String,
    pub line: usize,
    /// Where the name is.
    pub offset: usize,
    /// How deep it is nested, starting at 0.
    pub depth: usize,
}

/// Lists a document's symbols. Goes over the whole text, so call it on a
/// snapshot, away from the main thread.
pub fn symbols(
    registry: &Registry,
    language: &std::sync::Arc<Language>,
    text: &Text,
    mut cancelled: impl FnMut() -> bool,
) -> Vec<Symbol> {
    let mut found = Vec::new();
    if language.symbols.is_empty() && !language.embedded_symbols {
        return found;
    }
    let mut table = StateTable::new(language.clone());
    let mut lexer = Lexer::default();
    let mut tokens = Vec::new();
    let mut state = StateId::default();
    // Nesting follows indentation, or heading levels where there are any.
    let mut parents: Vec<usize> = Vec::new();
    let mut offset = 0;
    for (line, content) in text.lines().enumerate() {
        if line % 512 == 0 && cancelled() {
            return Vec::new();
        }
        let before = state;
        state = lexer.line(&mut table, registry, &content, state, &mut tokens);
        let start = offset;
        offset = if line + 1 < text.line_count() {
            text.line_start(line + 1)
        } else {
            text.len()
        };
        let here = table.language(before).clone();
        let embedded = !std::sync::Arc::ptr_eq(&here, language);
        if content.len() > 2_000 || (embedded && !language.embedded_symbols) {
            continue;
        }
        for rule in &here.symbols {
            let Some(captures) = rule.pattern.captures(content.as_bytes()) else {
                continue;
            };
            let Some(name) = captures.name("name") else {
                continue;
            };
            let in_text = tokens.iter().any(|token| {
                token.start as usize <= name.start()
                    && name.start() < token.end as usize
                    && matches!(
                        token.style,
                        Style::Comment | Style::Doc | Style::String | Style::Code
                    )
            });
            if in_text {
                continue;
            }
            let level = match rule.level_group.and_then(|group| captures.get(group)) {
                Some(group) => group.len(),
                None => indent_width(&content).unwrap_or(0),
            };
            while parents.last().is_some_and(|&parent| parent >= level) {
                parents.pop();
            }
            found.push(Symbol {
                kind: rule.kind,
                name: String::from_utf8_lossy(name.as_bytes()).trim().to_owned(),
                line,
                offset: start + name.start(),
                depth: parents.len(),
            });
            parents.push(level);
            break;
        }
        if found.len() >= 50_000 {
            break;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(language: &str, source: &str) -> (Highlighter, Text) {
        let text = Text::from(source);
        let registry = Registry::builtin();
        let language = registry.by_name(language).unwrap();
        let mut highlighter = Highlighter::new(registry, language, &text);
        highlighter.advance(&text, usize::MAX, usize::MAX);
        (highlighter, text)
    }

    fn fold(first: usize, last: usize) -> Fold {
        Fold { first, last }
    }

    #[test]
    fn brackets_match_across_lines_and_ignore_strings_and_comments() {
        let source = "fn f() {\n  // }\n  g(\")\");\n}\n";
        let (mut highlighter, text) = open("rust", source);
        let brace = source.find('{').unwrap();
        let (pair, at) = highlighter.matching_bracket(&text, brace + 1).unwrap();
        assert_eq!(at, brace);
        assert_eq!(pair.close, source.rfind('}').unwrap());
        assert!(pair.is_match);
        let (back, _) = highlighter.matching_bracket(&text, pair.close).unwrap();
        assert_eq!(back.open, brace);
        // Between the brackets of `g(")")`.
        let inside = source.find("\")").unwrap();
        let pair = highlighter
            .enclosing_brackets(&text, inside..inside)
            .unwrap();
        assert_eq!(&source[pair.around()], "(\")\")");
    }

    #[test]
    fn a_mismatch_is_reported_as_one() {
        let (mut highlighter, text) = open("rust", "f(a]");
        let (pair, _) = highlighter.matching_bracket(&text, 2).unwrap();
        assert!(!pair.is_match);
        let (mut highlighter, text) = open("rust", "f(a");
        assert!(highlighter.matching_bracket(&text, 2).is_none());
    }

    /// Lines are searched in parts, which has to come out the same as following
    /// every bracket from the start.
    #[test]
    fn brackets_match_in_long_lines() {
        let mut rng = crate::testing::Rng::new(3);
        let words = [
            "(", ")", "[", "]", "{", "}", "a", "é漢", " \")\" ", "word ", ", ",
        ];
        for _ in 0..200 {
            let source: String = (0..rng.below(80)).map(|_| *rng.pick(&words)).collect();
            let (mut highlighter, text) = open("json", &source);
            // What is in quotes is not a bracket.
            let is_code = |at: usize| !source[..at].ends_with('"');
            let all: Vec<(usize, u8)> = source
                .bytes()
                .enumerate()
                .filter(|&(at, byte)| is_bracket(byte) && is_code(at))
                .collect();
            for (index, &(at, bracket)) in all.iter().enumerate() {
                let mut depth = 0;
                let mut ends = |&&(_, other): &&(usize, u8)| {
                    depth += if is_open(other) == is_open(bracket) {
                        1
                    } else {
                        -1
                    };
                    depth == 0
                };
                let expected = if is_open(bracket) {
                    all[index..]
                        .iter()
                        .find(&mut ends)
                        .map(|other| (at, other.0))
                } else {
                    let before = all[..=index].iter();
                    before.rev().find(&mut ends).map(|other| (other.0, at))
                };
                let found = highlighter.matching_bracket(&text, at + 1);
                let found = found.map(|(pair, _)| (pair.open, pair.close));
                assert_eq!(found, expected, "{source} at {at}");
            }
        }
    }

    #[test]
    fn bracket_folds_keep_the_closing_line() {
        let source = "fn f() {\n  if x {\n    a\n  } else {\n    b\n  }\n}\n/*\n * c\n */\n";
        let (mut highlighter, text) = open("rust", source);
        let all = highlighter.folds(&text);
        assert_eq!(all, [fold(0, 5), fold(1, 2), fold(3, 4), fold(7, 9)]);
        for expected in all {
            assert!(highlighter.is_foldable(&text, expected.first));
            assert_eq!(highlighter.fold_at(&text, expected.first), Some(expected));
        }
        assert!(!highlighter.is_foldable(&text, 2));
        assert_eq!(highlighter.fold_at(&text, 2), None);
    }

    #[test]
    fn indent_folds_leave_trailing_blank_lines_out() {
        let source = "def f():\n    if x:\n        a\n\n    b\n\n\nc = 1\n";
        let (mut highlighter, text) = open("python", source);
        let all = highlighter.folds(&text);
        assert_eq!(all, [fold(0, 4), fold(1, 2)]);
        for expected in all {
            assert_eq!(highlighter.fold_at(&text, expected.first), Some(expected));
        }
    }

    #[test]
    fn headings_fold_their_sections() {
        let source = "# A\n\ntext\n\n## B\n\n```sh\n# not a heading\n```\n\n# C\nend\n";
        let (mut highlighter, text) = open("markdown", source);
        let all = highlighter.folds(&text);
        assert_eq!(all, [fold(0, 8), fold(4, 8), fold(6, 8), fold(10, 11)]);
    }

    #[test]
    fn region_markers_fold_in_any_language() {
        let source = "// #region One\nlet a = 1;\n// #endregion\n";
        let (mut highlighter, text) = open("rust", source);
        assert_eq!(highlighter.folds(&text), [fold(0, 2)]);
        assert_eq!(highlighter.fold_at(&text, 0), Some(fold(0, 2)));
    }

    #[test]
    fn symbols_nest_by_indentation_and_skip_comments() {
        let registry = Registry::builtin();
        let rust = registry.by_name("rust").unwrap();
        let text = Text::from(
            "struct A;\n/*\nfn no() {}\n*/\nimpl A {\n    pub fn new() -> A { A }\n}\nfn main() {}\n",
        );
        let found: Vec<_> = symbols(&registry, &rust, &text, || false)
            .into_iter()
            .map(|symbol| (symbol.name, symbol.line, symbol.depth))
            .collect();
        assert_eq!(
            found,
            [
                ("A".to_owned(), 0, 0),
                ("A".to_owned(), 4, 0),
                ("new".to_owned(), 5, 1),
                ("main".to_owned(), 7, 0)
            ]
        );
    }
}
