//! Finding and replacing text.
//!
//! Most patterns run on an engine that never backtracks, so no pattern can hang
//! the editor. Look-around and back-references need one that does; it is only
//! used for patterns that ask for them, and gives up after a while.

use std::{borrow::Cow, ops::Range};

use serde::{Deserialize, Serialize};

use crate::{change::Edit, handwritten::pattern_problem, line_ending::LineEnding};

/// How the text in the find field is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Exactly as typed.
    #[default]
    Text,
    /// With `\n`, `\t`, `\x41` and so on.
    Escapes,
    Regex,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Query {
    pub find: String,
    pub mode: Mode,
    pub match_case: bool,
    pub whole_word: bool,
    /// Whether `.` matches line endings too. Only for patterns.
    pub dot_all: bool,
}

impl Query {
    pub fn text(find: impl Into<String>) -> Self {
        Self {
            find: find.into(),
            ..Self::default()
        }
    }

    pub fn regex(find: impl Into<String>) -> Self {
        Self {
            find: find.into(),
            mode: Mode::Regex,
            match_case: true,
            ..Self::default()
        }
    }
}

/// A query that is ready to run.
#[derive(Clone, Debug)]
pub struct Finder {
    engine: Engine,
    query: Query,
}

#[derive(Clone, Debug)]
enum Engine {
    Plain(regex::Regex),
    Backtracking(Box<fancy_regex::Regex>),
}

/// Every match of a search, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub matches: Vec<Range<usize>>,
    /// Whether the search stopped early because there were too many.
    pub is_partial: bool,
}

/// Whether a match of nothing, as `^` gives, is at the start of the line after a
/// part of a text rather than in it.
pub(crate) fn starts_after(text: &str, part: &Range<usize>, hit: &Range<usize>) -> bool {
    hit.is_empty()
        && hit.start == part.end
        && !part.is_empty()
        && *part != (0..text.len())
        && text[..part.end].ends_with(['\n', '\r'])
}

/// Backtracking steps before a pattern is called too slow.
const BACKTRACK_LIMIT: usize = 5_000_000;

impl Finder {
    /// Fails with a message meant for the user.
    pub fn new(query: &Query) -> Result<Self, String> {
        let pattern = match query.mode {
            Mode::Text => literal(&query.find),
            Mode::Escapes => literal(&unescape(&query.find)),
            Mode::Regex => any_line_ending(&query.find),
        };
        let pattern = if query.whole_word {
            // Only asks for a word to end at each side, so that `.foo` and
            // `foo()` can be found as whole words too.
            format!(r"\b{{start-half}}(?:{pattern})\b{{end-half}}")
        } else {
            pattern
        };
        let plain = regex::RegexBuilder::new(&pattern)
            .case_insensitive(!query.match_case)
            .multi_line(true)
            .crlf(true)
            .dot_matches_new_line(query.dot_all)
            .size_limit(50 << 20)
            .build();
        let engine = match plain {
            Ok(regex) => Engine::Plain(regex),
            Err(regex::Error::CompiledTooBig(_)) => {
                return Err("This pattern is too large".to_owned());
            }
            Err(error) => {
                let pattern = if query.whole_word {
                    let pattern = any_line_ending(&query.find);
                    format!(r"(?<!\w)(?:{pattern})(?!\w)")
                } else {
                    pattern
                };
                let regex = fancy_regex::RegexBuilder::new(&pattern)
                    .case_insensitive(!query.match_case)
                    .multi_line(true)
                    .crlf(true)
                    .dot_matches_new_line(query.dot_all)
                    .backtrack_limit(BACKTRACK_LIMIT)
                    .build()
                    .map_err(|_| explain(&error))?;
                Engine::Backtracking(Box::new(regex))
            }
        };
        Ok(Self {
            engine,
            query: query.clone(),
        })
    }

    /// Whether a text on its own is a match from its start to its end.
    pub fn is_all_of(&self, text: &str) -> bool {
        let all = 0..text.len();
        match &self.engine {
            Engine::Plain(regex) => regex.find(text).is_some_and(|hit| hit.range() == all),
            Engine::Backtracking(regex) => {
                matches!(regex.find(text), Ok(Some(hit)) if (hit.start()..hit.end()) == all)
            }
        }
    }

    pub fn query(&self) -> &Query {
        &self.query
    }

    /// The first match at or after `from`.
    pub fn find_at(&self, text: &str, from: usize) -> Result<Option<Range<usize>>, String> {
        match &self.engine {
            Engine::Plain(regex) => Ok(regex.find_at(text, from).map(|found| found.range())),
            Engine::Backtracking(regex) => match regex.find_from_pos(text, from) {
                Ok(found) => Ok(found.map(|found| found.start()..found.end())),
                Err(_) => Err(TOO_SLOW.to_owned()),
            },
        }
    }

    /// Finds every match inside `range`. `cancelled` is asked now and then, and
    /// nothing is returned once it says yes.
    pub fn find_all(
        &self,
        text: &str,
        range: Range<usize>,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Found, String> {
        let text = &text[..range.end];
        let mut found = Found::default();
        let mut steps = Steps::new(range.start);
        while let Some(from) = steps.next(text) {
            let Some(hit) = self.find_at(text, from)? else {
                break;
            };
            if !steps.accept(&hit) {
                continue;
            }
            if found.matches.len() >= limit {
                found.is_partial = true;
                break;
            }
            found.matches.push(hit);
            if found.matches.len() % 4096 == 0 && cancelled() {
                return Ok(Found::default());
            }
        }
        Ok(found)
    }

    /// Finds every match inside some parts of a text, which are given in order.
    pub fn find_within(
        &self,
        text: &str,
        parts: &[Range<usize>],
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Found, String> {
        let mut all = Found::default();
        for part in parts {
            if cancelled() {
                return Ok(Found::default());
            }
            let left = limit - all.matches.len();
            let mut found = self.find_all(text, part.clone(), left, cancelled)?;
            let last = found.matches.last();
            if last.is_some_and(|hit| starts_after(text, part, hit)) {
                found.matches.pop();
            }
            all.matches.append(&mut found.matches);
            all.is_partial = found.is_partial;
            if all.is_partial {
                break;
            }
        }
        Ok(all)
    }

    /// The edits that replace every match inside the ranges.
    pub fn replace_all(
        &self,
        text: &str,
        ranges: &[Range<usize>],
        template: &Template,
    ) -> Result<Vec<Edit>, String> {
        let mut edits = Vec::new();
        for range in ranges {
            let text = &text[..range.end];
            let mut steps = Steps::new(range.start);
            while let Some(from) = steps.next(text) {
                let Some((hit, replacement)) = self.replace_at(text, from, template)? else {
                    break;
                };
                if !steps.accept(&hit) {
                    continue;
                }
                if text[hit.clone()] != replacement {
                    edits.push(Edit::new(hit, replacement));
                }
            }
        }
        Ok(edits)
    }

    /// The first match at or after `from` and what it is replaced with.
    pub fn replace_at(
        &self,
        text: &str,
        from: usize,
        template: &Template,
    ) -> Result<Option<(Range<usize>, String)>, String> {
        if !template.uses_groups {
            return Ok(self.find_at(text, from)?.map(|hit| {
                let found = &text[hit.clone()];
                let replacement = template.expand(found, |_| None, |_| None);
                (hit, replacement)
            }));
        }
        match &self.engine {
            Engine::Plain(regex) => Ok(regex.captures_at(text, from).map(|groups| {
                let hit = groups.get_match();
                let replacement = template.expand(
                    hit.as_str(),
                    |index| groups.get(index).map(|group| group.as_str()),
                    |name| groups.name(name).map(|group| group.as_str()),
                );
                (hit.range(), replacement)
            })),
            Engine::Backtracking(regex) => {
                let groups = regex
                    .captures_from_pos(text, from)
                    .map_err(|_| TOO_SLOW.to_owned())?;
                Ok(groups.map(|groups| {
                    let hit = groups.get(0).expect("group 0 is the whole match");
                    let replacement = template.expand(
                        hit.as_str(),
                        |index| groups.get(index).map(|group| group.as_str()),
                        |name| groups.name(name).map(|group| group.as_str()),
                    );
                    (hit.start()..hit.end(), replacement)
                }))
            }
        }
    }

    pub fn is_match(&self, text: &str) -> bool {
        matches!(self.find_at(text, 0), Ok(Some(_)))
    }
}

/// Said when a pattern would keep the search busy for ages.
pub const TOO_SLOW: &str = "This pattern takes too long here. Try making it more specific";

/// Where to look next. An empty match, such as `^` or `x*` gives, must not be
/// found at the same place forever, nor right at the end of the match before.
struct Steps {
    from: usize,
    last_end: Option<usize>,
}

impl Steps {
    fn new(from: usize) -> Self {
        Self {
            from,
            last_end: None,
        }
    }

    fn next(&mut self, text: &str) -> Option<usize> {
        (self.from <= text.len()).then(|| {
            self.from = text.ceil_char_boundary(self.from);
            self.from
        })
    }

    fn accept(&mut self, hit: &Range<usize>) -> bool {
        if hit.is_empty() && self.last_end == Some(hit.end) {
            self.from = hit.end + 1;
            return false;
        }
        self.last_end = Some(hit.end);
        self.from = if hit.is_empty() { hit.end + 1 } else { hit.end };
        true
    }
}

/// Where a position falls among sorted matches: the first one at or after it.
pub fn match_from(matches: &[Range<usize>], offset: usize) -> usize {
    matches.partition_point(|hit| hit.start < offset)
}

fn literal(text: &str) -> String {
    let mut pattern = String::with_capacity(text.len() + 8);
    let mut rest = text;
    while let Some(at) = rest.find(['\n', '\r']) {
        pattern.push_str(&regex::escape(&rest[..at]));
        pattern.push_str(r"(?:\r\n|\n|\r)");
        let skip = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
        rest = &rest[at + skip..];
    }
    pattern.push_str(&regex::escape(rest));
    pattern
}

/// A pattern that finds just this text, and can still be read.
pub fn as_pattern(text: &str) -> String {
    let mut pattern = String::with_capacity(text.len() + 8);
    for character in text.chars() {
        if r"\.+*?()|[]{}^$".contains(character) {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    pattern
}

/// Lets `\n` in a pattern match whatever ends lines in this file.
fn any_line_ending(pattern: &str) -> String {
    let mut result = String::with_capacity(pattern.len() + 8);
    let mut chars = pattern.chars().peekable();
    let mut in_class = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') if !in_class => {
                    // `\r\n` written out already says what it means.
                    if result.ends_with(r"\r") {
                        result.push_str(r"\n");
                    } else {
                        result.push_str(r"(?:\r\n|\n|\r)");
                    }
                }
                Some(next) => result.extend(['\\', next]),
                None => result.push('\\'),
            },
            '[' => {
                in_class = true;
                result.push(c);
            }
            ']' => {
                in_class = false;
                result.push(c);
            }
            _ => result.push(c),
        }
    }
    result
}

/// Turns an error about a pattern into one short sentence.
fn explain(error: &regex::Error) -> String {
    pattern_problem(&error.to_string())
}

fn hex(chars: &str, digits: Range<usize>) -> Option<(char, usize)> {
    if let Some(rest) = chars.strip_prefix('{') {
        let end = rest.find('}')?;
        let value = u32::from_str_radix(&rest[..end], 16).ok()?;
        return Some((char::from_u32(value)?, end + 2));
    }
    let count = chars
        .bytes()
        .take(digits.end)
        .take_while(u8::is_ascii_hexdigit)
        .count();
    if count < digits.start {
        return None;
    }
    let value = u32::from_str_radix(&chars[..count], 16).ok()?;
    Some((char::from_u32(value)?, count))
}

/// Reads `\n`, `\t`, `\r`, `\0`, `\\`, `\x41` and `\u00e9`. Anything else stays
/// as it is.
pub fn unescape(text: &str) -> Cow<'_, str> {
    if !text.contains('\\') {
        return text.into();
    }
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        result.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (c, used) = match after.as_bytes().first() {
            Some(b'n') => ('\n', 1),
            Some(b't') => ('\t', 1),
            Some(b'r') => ('\r', 1),
            Some(b'0') => ('\0', 1),
            Some(b'\\') => ('\\', 1),
            Some(b'x') => hex(&after[1..], 2..2).map_or(('\\', 0), |(c, used)| (c, used + 1)),
            Some(b'u') => hex(&after[1..], 4..4).map_or(('\\', 0), |(c, used)| (c, used + 1)),
            _ => ('\\', 0),
        };
        result.push(c);
        rest = &after[used..];
    }
    result.push_str(rest);
    result.into()
}

/// What matches are replaced with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Template {
    parts: Vec<Part>,
    uses_groups: bool,
    preserve_case: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Whole,
    /// A group number as written. `$12` means group 12 if there is one, and
    /// group 1 followed by a 2 otherwise.
    Group(String),
    Name(String),
    Case(Case),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Upper,
    Lower,
    UpperNext,
    LowerNext,
    End,
}

impl Template {
    /// Reads a replacement. Patterns can use `$1` or `\1` for a group, `$0` for
    /// the whole match, `${name}`, and `\U…\E`, `\L…\E`, `\u` and `\l` to change
    /// case.
    pub fn new(
        replacement: &str,
        mode: Mode,
        preserve_case: bool,
        line_ending: LineEnding,
    ) -> Self {
        let mut template = match mode {
            Mode::Text => Self::literal(replacement),
            Mode::Escapes => Self::literal(&unescape(replacement)),
            Mode::Regex => Self::parse(replacement),
        };
        template.preserve_case = preserve_case;
        for part in &mut template.parts {
            if let Part::Text(text) = part
                && let Cow::Owned(normal) = line_ending.normalize(text)
            {
                *text = normal;
            }
        }
        template
    }

    fn literal(text: &str) -> Self {
        Self {
            parts: vec![Part::Text(text.to_owned())],
            ..Self::default()
        }
    }

    fn parse(source: &str) -> Self {
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut rest = source;
        while let Some(at) = rest.find(['$', '\\']) {
            text.push_str(&rest[..at]);
            let sign = rest.as_bytes()[at];
            let after = &rest[at + 1..];
            let digits = after.bytes().take(2).take_while(u8::is_ascii_digit).count();
            let (part, used) = match after.bytes().next() {
                Some(b'$') if sign == b'$' => (Part::Text("$".into()), 1),
                Some(b'&') if sign == b'$' => (Part::Whole, 1),
                Some(b'0') => (Part::Whole, 1),
                Some(b'1'..=b'9') => (Part::Group(after[..digits].to_owned()), digits),
                Some(b'{') if sign == b'$' => match after.find('}') {
                    Some(end) if end > 1 => {
                        let name = &after[1..end];
                        let part = if name == "0" {
                            Part::Whole
                        } else if name.bytes().all(|b| b.is_ascii_digit()) {
                            Part::Group(name.to_owned())
                        } else {
                            Part::Name(name.to_owned())
                        };
                        (part, end + 1)
                    }
                    _ => (Part::Text("$".into()), 0),
                },
                Some(b'n') if sign == b'\\' => (Part::Text("\n".into()), 1),
                Some(b't') if sign == b'\\' => (Part::Text("\t".into()), 1),
                Some(b'r') if sign == b'\\' => (Part::Text("\r".into()), 1),
                Some(b'\\') if sign == b'\\' => (Part::Text("\\".into()), 1),
                Some(b'$') if sign == b'\\' => (Part::Text("$".into()), 1),
                Some(b'U') if sign == b'\\' => (Part::Case(Case::Upper), 1),
                Some(b'L') if sign == b'\\' => (Part::Case(Case::Lower), 1),
                Some(b'u') if sign == b'\\' => (Part::Case(Case::UpperNext), 1),
                Some(b'l') if sign == b'\\' => (Part::Case(Case::LowerNext), 1),
                Some(b'E') if sign == b'\\' => (Part::Case(Case::End), 1),
                Some(b'x') if sign == b'\\' => match hex(&after[1..], 2..2) {
                    Some((c, used)) => (Part::Text(c.into()), used + 1),
                    None => (Part::Text("\\".into()), 0),
                },
                _ => (Part::Text((sign as char).into()), 0),
            };
            match part {
                Part::Text(piece) => text.push_str(&piece),
                part => {
                    if !text.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut text)));
                    }
                    parts.push(part);
                }
            }
            rest = &after[used..];
        }
        text.push_str(rest);
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        let uses_groups = parts
            .iter()
            .any(|part| matches!(part, Part::Group(_) | Part::Name(_)));
        Self {
            parts,
            uses_groups,
            preserve_case: false,
        }
    }

    fn expand<'t>(
        &self,
        whole: &'t str,
        group: impl Fn(usize) -> Option<&'t str>,
        name: impl Fn(&str) -> Option<&'t str>,
    ) -> String {
        let mut result = String::new();
        let (mut run, mut next) = (None, None);
        for part in &self.parts {
            let mut push = |text: &str| push_cased(&mut result, text, run, &mut next);
            match part {
                Part::Text(text) => push(text),
                Part::Whole => push(whole),
                Part::Name(wanted) => push(name(wanted).unwrap_or_default()),
                Part::Group(digits) => {
                    let number = digits.parse().unwrap_or(usize::MAX);
                    match (group(number), digits.split_at_checked(1)) {
                        (Some(text), _) => push(text),
                        (None, Some((first, second))) if !second.is_empty() => {
                            let first = first.parse().unwrap_or(usize::MAX);
                            if let Some(text) = group(first) {
                                push(text);
                                push(second);
                            }
                        }
                        _ => {}
                    }
                }
                Part::Case(Case::End) => (run, next) = (None, None),
                Part::Case(case @ (Case::Upper | Case::Lower)) => run = Some(*case),
                Part::Case(case) => next = Some(*case),
            }
        }
        if self.preserve_case {
            return match_case(whole, &result);
        }
        result
    }
}

fn push_cased(result: &mut String, text: &str, run: Option<Case>, next: &mut Option<Case>) {
    let mut rest = text;
    if let Some(case) = *next
        && let Some(first) = text.chars().next()
    {
        *next = None;
        match case {
            Case::UpperNext => result.extend(first.to_uppercase()),
            _ => result.extend(first.to_lowercase()),
        }
        rest = &text[first.len_utf8()..];
    }
    match run {
        Some(Case::Upper) => result.push_str(&rest.to_uppercase()),
        Some(Case::Lower) => result.push_str(&rest.to_lowercase()),
        _ => result.push_str(rest),
    }
}

/// Gives `text` the capitals of what it replaces: `Foo` becomes `Bar`, and
/// `FOO` becomes `BAR`.
fn match_case(model: &str, text: &str) -> String {
    let mut letters = model.chars().filter(|c| c.is_alphabetic());
    let Some(first) = letters.next() else {
        return text.to_owned();
    };
    let mut others = letters.peekable();
    let has_more = others.peek().is_some();
    let other_upper = others.clone().all(char::is_uppercase);
    let other_lower = others.all(char::is_lowercase);
    if first.is_uppercase() && has_more && other_upper {
        return text.to_uppercase();
    }
    let mut chars = text.chars();
    let Some(start) = chars.next() else {
        return String::new();
    };
    if first.is_uppercase() && other_lower {
        return start.to_uppercase().chain(chars).collect();
    }
    if first.is_lowercase() && has_more && other_lower {
        return start.to_lowercase().chain(chars).collect();
    }
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(query: Query, text: &str) -> Vec<&str> {
        Finder::new(&query)
            .unwrap()
            .find_all(text, 0..text.len(), usize::MAX, &|| false)
            .unwrap()
            .matches
            .into_iter()
            .map(|hit| &text[hit])
            .collect()
    }

    fn replace(query: Query, text: &str, with: &str) -> String {
        replace_as(query, text, with, false)
    }

    fn replace_as(query: Query, text: &str, with: &str, preserve_case: bool) -> String {
        let template = Template::new(with, query.mode, preserve_case, LineEnding::Lf);
        let finder = Finder::new(&query).unwrap();
        let mut result = text.to_owned();
        let edits = finder
            .replace_all(text, &[0..text.len()], &template)
            .unwrap();
        for edit in edits.into_iter().rev() {
            result.replace_range(edit.range, &edit.text);
        }
        result
    }

    #[test]
    fn a_text_as_a_pattern_finds_itself() {
        for text in [
            "a-b #1",
            r"C:\temp\x.log",
            "f(a[0], {b}) + c* ^$?|",
            "é\t🙂",
        ] {
            let finder = Finder::new(&Query::regex(as_pattern(text))).unwrap();
            assert!(finder.is_all_of(text), "{text}");
            assert!(!finder.is_all_of(&format!("{text}x")), "{text}");
        }
        assert_eq!(as_pattern("a-b #1"), "a-b #1");
    }

    #[test]
    fn plain_text_means_exactly_that() {
        assert_eq!(all(Query::text("a.b"), "a.b axb A.B"), ["a.b", "A.B"]);
        let query = Query {
            match_case: true,
            ..Query::text("a.b")
        };
        assert_eq!(all(query, "a.b axb A.B"), ["a.b"]);
        assert_eq!(
            all(Query::text("Straße"), "STRAßE straße"),
            ["STRAßE", "straße"]
        );
    }

    #[test]
    fn whole_words_can_start_with_punctuation() {
        let word = |find: &str| Query {
            whole_word: true,
            ..Query::text(find)
        };
        assert_eq!(
            all(word("cat"), "cat concat cats cat_ cat."),
            ["cat", "cat"]
        );
        assert_eq!(all(word("f()"), "f() xf() f()x"), ["f()"]);
        let lookahead = Query {
            whole_word: true,
            ..Query::regex("c(?=a)a")
        };
        assert_eq!(all(lookahead, "ca xca cax ca"), ["ca", "ca"]);
    }

    #[test]
    fn line_breaks_match_any_line_ending() {
        for text in ["a\nb", "a\r\nb", "a\rb"] {
            assert_eq!(all(Query::text("a\nb"), text).len(), 1, "{text:?}");
            assert_eq!(all(Query::regex(r"a\nb"), text).len(), 1, "{text:?}");
            let escapes = Query {
                mode: Mode::Escapes,
                ..Query::text(r"a\nb")
            };
            assert_eq!(all(escapes, text).len(), 1, "{text:?}");
        }
        assert_eq!(all(Query::regex(r"\r\n"), "a\r\nb\n"), ["\r\n"]);
        assert_eq!(all(Query::regex(r"[^\n]+"), "a\nb"), ["a", "b"]);
    }

    #[test]
    fn anchors_work_on_every_line() {
        let crlf = "one\r\ntwo\r\n";
        assert_eq!(all(Query::regex(r"^\w+$"), crlf), ["one", "two"]);
        assert_eq!(replace(Query::regex("^"), "a\nb", "> "), "> a\n> b");
        assert_eq!(replace(Query::regex("$"), "a\r\nb", ";"), "a;\r\nb;");
        assert_eq!(replace(Query::regex("x*"), "axb", "-"), "-a-b-");
    }

    #[test]
    fn look_around_and_back_references_work() {
        assert_eq!(all(Query::regex(r"(?<=\$)\d+"), "$10 20 $30"), ["10", "30"]);
        assert_eq!(all(Query::regex(r"(\w)\1"), "aa ab bb"), ["aa", "bb"]);
        assert_eq!(
            replace(Query::regex(r"(\w+) (?=b)"), "a b c", "[$1]"),
            "[a]b c"
        );
    }

    #[test]
    fn a_hopeless_pattern_gives_up() {
        let finder = Finder::new(&Query::regex(r"(?:a+)+(?=b)c\1?"))
            .or_else(|_| Finder::new(&Query::regex(r"(?=(a+))(?:a|a)+$(?<!a)")));
        let text = "a".repeat(40);
        // Either an answer or a message, but never a hang.
        let _ = finder.unwrap().find_at(&text, 0);
    }

    #[test]
    fn mistakes_are_explained() {
        let message = |find: &str| Finder::new(&Query::regex(find)).unwrap_err();
        assert_eq!(message("(a"), "Unclosed group");
        assert_eq!(message("[a"), "Unclosed character class");
        assert_eq!(message("*a"), "Repetition operator missing expression");
    }

    #[test]
    fn replacements_can_use_groups_and_change_case() {
        let name = || Query::regex(r"(?P<first>\w+) (\w+)");
        assert_eq!(
            replace(name(), "ada lovelace", r"\u\2, \u$1"),
            "Lovelace, Ada"
        );
        assert_eq!(replace(name(), "ada lovelace", r"${first}!"), "ada!");
        assert_eq!(
            replace(name(), "ada lovelace", r"\U$1\E $2"),
            "ADA lovelace"
        );
        assert_eq!(replace(name(), "ada lovelace", r"$&$$"), "ada lovelace$");
        assert_eq!(replace(name(), "ada lovelace", r"$10|$3"), "ada0|");
        assert_eq!(replace(name(), "ada lovelace", r"\t\x41\\"), "\tA\\");
        assert_eq!(replace(Query::text("a"), "a", r"$1\n"), r"$1\n");
        let escapes = Query {
            mode: Mode::Escapes,
            ..Query::text(r"\t")
        };
        assert_eq!(replace(escapes, "a\tb", r"\n\u00e9$1"), "a\né$1b");
    }

    #[test]
    fn case_can_be_preserved() {
        let result = replace_as(Query::text("foo"), "foo Foo FOO fOo", "bar", true);
        assert_eq!(result, "bar Bar BAR bar");
    }

    #[test]
    fn a_range_limits_the_search_but_not_the_view() {
        let finder = Finder::new(&Query::regex(r"\bcat")).unwrap();
        let text = "concat cat";
        // `\b` still sees the letters before the range.
        let found = finder.find_all(text, 3..10, 10, &|| false).unwrap();
        assert_eq!(found.matches, vec![7..10]);
        let found = Finder::new(&Query::text("c"))
            .unwrap()
            .find_all("cccc", 0..4, 2, &|| false)
            .unwrap();
        assert!(found.is_partial && found.matches.len() == 2);
    }
}
