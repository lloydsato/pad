//! Files that people write themselves: settings, themes, languages, snippets.
//! Reads them, and says in plain words what is wrong with them.

use std::{fmt, ops::Range};

use serde::de::DeserializeOwned;
use toml_edit::{Document, Item, TableLike, Value};

/// Something that is wrong in such a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mistake {
    /// Counted from one. What is missing is in no line.
    pub line: Option<usize>,
    pub what: String,
}

impl From<String> for Mistake {
    fn from(what: String) -> Self {
        Self { line: None, what }
    }
}

impl fmt::Display for Mistake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(line) = self.line {
            write!(f, "Line {line}: ")?;
        }
        f.write_str(&self.what)
    }
}

/// Reads a file. If that does not work, says what is wrong first, and where.
pub fn read<T: DeserializeOwned>(source: &str) -> Result<T, Mistake> {
    let source = without_mark(source);
    toml::from_str(source).map_err(|error| {
        let span = error.span().unwrap_or_default();
        mistake(source, span, error.message())
    })
}

/// A file without the mark that some editors put at its beginning.
pub(crate) fn without_mark(source: &str) -> &str {
    source.strip_prefix('\u{feff}').unwrap_or(source)
}

fn line_at(source: &str, at: usize) -> usize {
    source.get(..at).unwrap_or(source).matches('\n').count() + 1
}

/// The line that something is in, counted from one. `path` is what it is
/// called, from the outside in, with numbers for what is in a list. If it is
/// not there, this is the line of what it should be in.
pub(crate) fn line_of(source: &str, path: &[impl AsRef<str>]) -> Option<usize> {
    let source = without_mark(source);
    let document = Document::parse(source).ok()?;
    let mut table: &dyn TableLike = document.as_table();
    let mut start = None;
    let mut names = path.iter().map(AsRef::as_ref);
    while let Some(name) = names.next() {
        let Some((key, item)) = table.get_key_value(name) else {
            break;
        };
        start = key.span().map_or(start, |span| Some(span.start));
        let mut nth = || names.next()?.parse::<usize>().ok();
        let (inside, span): (Option<&dyn TableLike>, _) = match item {
            Item::ArrayOfTables(list) => {
                let table = nth().and_then(|nth| list.get(nth));
                let span = table.and_then(|table| table.span());
                (table.map(|table| table as _), span)
            }
            Item::Value(Value::Array(list)) => {
                let value = nth().and_then(|nth| list.get(nth));
                let span = value.and_then(Value::span);
                let table = value.and_then(Value::as_inline_table);
                (table.map(|table| table as _), span)
            }
            _ => (item.as_table_like(), None),
        };
        start = span.map_or(start, |span| Some(span.start));
        let Some(inside) = inside else { break };
        table = inside;
    }
    start.map(|start| line_at(source, start))
}

/// Whether the reader of a file only complains that it does not go on.
pub(crate) fn is_unfinished(message: &str) -> bool {
    message.starts_with("unclosed ") || message.starts_with("invalid multi-line ")
}

/// What is wrong in a file, from what the reader of it says about a place.
pub(crate) fn mistake(source: &str, span: Range<usize>, message: &str) -> Mistake {
    // What else could be there is of no help.
    let found = message.split(", expected ").next().unwrap_or_default();
    let before = source.get(..span.start).unwrap_or(source);
    let is_comma = found.starts_with("missing comma ");
    // It shows later than it is. A comma is missing after what comes before,
    // and a text without an end is the one that began last.
    let place = match found {
        _ if is_comma => Some(before.trim_end().len()),
        "invalid multi-line literal string" if span.is_empty() => before.rfind("'''"),
        "invalid multi-line basic string" if span.is_empty() => before.rfind("\"\"\""),
        _ => None,
    };
    let place = place.unwrap_or(before.len());
    let found = match is_comma && before[place..].contains('\n') {
        true => "missing comma or bracket",
        false => found,
    };
    let written = source.get(span).unwrap_or_default();
    let what = match slip(found, written) {
        Some(slip) if found == "duplicate key" => slip,
        Some(_) if written.contains(is_invisible) => {
            "There is an invisible character here, as on some web pages. Type it anew".to_owned()
        }
        Some(_) if is_other_comment(source, place) => "Comments start with “#” here".to_owned(),
        Some(slip) => slip,
        None => {
            let (name, is_listed) = name_before(before);
            in_plain_words(name, is_listed, message)
        }
    };
    // What is missing in the whole file is missing nowhere in particular.
    let is_nowhere = before.is_empty() && message.starts_with(MISSING);
    Mistake {
        line: (!is_nowhere).then(|| line_at(source, place)),
        what,
    }
}

fn is_invisible(c: char) -> bool {
    let has_no_width = matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{feff}');
    let is_odd = match c.is_whitespace() {
        true => !c.is_ascii(),
        false => c.is_control(),
    };
    is_odd || has_no_width
}

/// Whether there is a comment like in other languages at a place.
fn is_other_comment(source: &str, place: usize) -> bool {
    let start = source[..place].rfind('\n').map_or(0, |end| end + 1);
    let line = source[start..].lines().next().unwrap_or_default();
    // What is in quotes does not count.
    let quote = source[start..place].rfind(['"', '\'']);
    let rest = &line[quote.map_or(0, |quote| quote + 1)..];
    let rest = rest.split(['"', '\'', '#']).next().unwrap_or_default();
    let begins = |sign: &&str| line.trim_start().starts_with(*sign);
    ["//", "/*", "--", ";"].iter().any(begins) || rest.contains(" //") || rest.contains(" /*")
}

/// What is wrong with the way something is written, if it is that.
fn slip(found: &str, written: &str) -> Option<String> {
    let written = written.trim();
    let quoted = || match written {
        "yes" => "Instead of “yes”, write true".to_owned(),
        "no" => "Instead of “no”, write false".to_owned(),
        "on" | "off" => format!("“{written}” has to be in quotes, or else true or false"),
        _ if written.starts_with(['“', '”', '„', '«', '»', '‘', '’', '‚']) => {
            "Quotation marks have to be straight, like \"this\"".to_owned()
        }
        _ if written.starts_with(char::is_alphabetic) => format!("“{written}” has to be in quotes"),
        _ => format!("“{written}” is neither a number nor text in quotes"),
    };
    let plain = match found {
        "duplicate key" => return Some(format!("“{written}” is there twice")),
        "string values must be quoted" if !written.is_empty() => &quoted(),
        "invalid unquoted key" => &format!("“{written}” has to be in quotes"),
        "string values must be quoted" | "missing value" | "missing value for key" => {
            "There is nothing after the equals sign"
        }
        "key with no value" | "missing assignment between key-value pairs" => {
            "An equals sign with a value after it is missing"
        }
        "unquoted keys cannot be empty" => "A name is missing",
        "unexpected key or value" | "unexpected content" => {
            "There is something after the value that does not belong there"
        }
        "extra `=`" | "extra assignment between key-value pairs" => {
            "There is one equals sign too many"
        }
        "extra comma in array" | "extra comma in inline table" => "There is one comma too many",
        "missing comma or bracket" => "A comma or a closing bracket is missing",
        "missing comma between array elements" | "missing comma between key-value pairs" => {
            "A comma is missing"
        }
        "unclosed table" | "unclosed array" | "unclosed inline table" | "unclosed array table" => {
            "A closing bracket is missing"
        }
        "invalid literal string"
        | "invalid basic string"
        | "invalid multi-line literal string"
        | "invalid multi-line basic string"
        | "missing opening quote" => "A quotation mark is missing",
        "missing escaped value" | "too few unicode value digits" => {
            "In double quotes, a backslash has to be written twice"
        }
        "invalid boolean" => "True and false are written in small letters",
        "unexpected leading zero" => "Numbers are written without a zero in front",
        "integer number overflowed" | "floating-point number overflowed" => {
            "This number is too large"
        }
        _ if found.ends_with("` as i128") || found.ends_with("` as u128") => {
            "This number is too large"
        }
        _ if found.starts_with("cannot extend value of type") => {
            "There is a value with this name already"
        }
        _ if [
            "number",
            "float",
            "fraction",
            "exponent",
            "mantissa",
            "date-time",
        ]
        .iter()
        .any(|kind| found.starts_with("invalid ") && found.ends_with(kind)) =>
        {
            "This is not a number"
        }
        "invalid key-value pair" | "invalid value" | "invalid key" | "invalid table" => {
            "This line cannot be read"
        }
        _ => return None,
    };
    Some(plain.to_owned())
}

const MISSING: &str = "missing field ";

/// The name of the value that starts after `before`, and whether it is one of
/// several in a list.
fn name_before(before: &str) -> (&str, bool) {
    let is_bare = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    let mut outer: Vec<(&str, usize)> = Vec::new();
    // The last name, and how many lists began after it.
    let (mut name, mut lists) = ("", 0_usize);
    let mut at = 0;
    while let Some(c) = before[at..].chars().next() {
        let rest = &before[at..];
        at += c.len_utf8();
        match c {
            '"' | '\'' => {
                let quote = ["\"\"\"", "'''", "\"", "'"];
                let quote = quote.into_iter().find(|quote| rest.starts_with(quote));
                at += end_of_text(&rest[c.len_utf8()..], quote.unwrap_or("'"));
            }
            '#' => at += rest.find('\n').unwrap_or(rest.len()) - 1,
            '=' => {
                let left = before[..at - 1].trim_end();
                name = match left.strip_suffix(['"', '\'']) {
                    Some(left) => left.rsplit(['"', '\'']).next().unwrap_or_default(),
                    None => &left[left.trim_end_matches(is_bare).len()..],
                };
                lists = 0;
            }
            '{' => {
                outer.push((name, lists));
                (name, lists) = ("", 0);
            }
            '}' => (name, lists) = outer.pop().unwrap_or_default(),
            '[' => lists += 1,
            ']' => lists = lists.saturating_sub(1),
            _ => {}
        }
    }
    (name, lists > 0 && !name.is_empty())
}

/// How long the rest of a text in quotes is, without the first sign of `quote`.
fn end_of_text(rest: &str, quote: &str) -> usize {
    let mut at = quote.len() - 1;
    while let Some(c) = rest.get(at..).and_then(|rest| rest.chars().next()) {
        if rest[at..].starts_with(quote) {
            return at + quote.len();
        }
        at += c.len_utf8();
        if c == '\\' && quote.starts_with('"') {
            at += rest[at..].chars().next().map_or(0, char::len_utf8);
        }
    }
    rest.len()
}

/// What is wrong with the thing called `name`, from what the reader of a file
/// says about it. `is_listed` is for things in a list.
pub(crate) fn in_plain_words(name: &str, is_listed: bool, message: &str) -> String {
    let (found, expected) = match message.strip_prefix("expected ") {
        Some(expected) => ("", expected),
        None => message.split_once(", expected ").unwrap_or((message, "")),
    };
    let names = || expected.split('`').skip(1).step_by(2);
    let in_ticks = |text: &str| text.trim_matches('`').to_owned();
    if let Some(unknown) = found.strip_prefix("unknown field ") {
        return nothing_called(&in_ticks(unknown), names());
    }
    if let Some(missing) = found.strip_prefix(MISSING) {
        return format!("“{}” is missing", in_ticks(missing));
    }
    let subject = match (name, is_listed && !found.ends_with(": sequence")) {
        ("", _) => "This".to_owned(),
        (name, false) => format!("“{name}”"),
        (name, true) => format!("Each one in “{name}”"),
    };
    if let Some(unknown) = found.strip_prefix("unknown variant ") {
        let names: Vec<&str> = names().collect();
        if names.len() <= FEW {
            return format!("{subject} can be {}", one_of(&names));
        }
        let unknown = in_ticks(unknown);
        let guess = did_you_mean(&unknown, names);
        return format!("{subject} cannot be “{unknown}”{guess}");
    }
    let is_whole = ["usize", "u8", "u16", "u32", "u64", "i32", "i64"].contains(&expected);
    let wanted = match expected {
        "a boolean" => "true or false",
        "a string" => "text in quotes",
        "a sequence" => "a list in brackets",
        "an array of length 2" => "a list of two in brackets",
        "f32" | "f64" => "a number",
        _ if is_whole && found.starts_with("invalid value") => "a whole number above 0",
        _ if is_whole => "a whole number",
        _ if expected == "a map" || expected.starts_with("struct ") => {
            "a heading in brackets with lines below it"
        }
        _ if message == NOT_A_NAME => "text in quotes",
        // Some say themselves what they can be.
        _ if found.is_empty() => expected,
        _ => return sentence(found),
    };
    format!("{subject} has to be {wanted}")
}

/// For something that is one of several names, if it is not even a text.
pub(crate) const NOT_A_NAME: &str = "wanted string or table";

/// With a capital at its beginning.
pub(crate) fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The reason why a pattern is not valid, out of many lines about it.
pub(crate) fn pattern_problem(error: &str) -> String {
    let mut lines = error.lines().rev();
    let reason = lines.find_map(|line| line.trim().strip_prefix("error: "));
    sentence(reason.unwrap_or("this pattern is not valid"))
}

/// As many names can be listed in a sentence.
const FEW: usize = 7;

/// Says that there is no such name, and which one may have been meant, or which
/// ones there are.
pub(crate) fn nothing_called<'a>(name: &str, known: impl IntoIterator<Item = &'a str>) -> String {
    let known: Vec<&str> = known.into_iter().collect();
    let guess = did_you_mean(name, known.iter().copied());
    let hint = match guess.is_empty() && (1..=FEW).contains(&known.len()) {
        true => format!(" here, only {}", several(&known, "and")),
        false => guess,
    };
    format!("There is nothing called “{name}”{hint}")
}

/// Another question, or nothing if no name is close to what was written.
pub fn did_you_mean<'a>(name: &str, known: impl IntoIterator<Item = &'a str>) -> String {
    let plain = |name: &str| name.to_lowercase().replace(['_', ' '], "-");
    let name = plain(name);
    let known = known.into_iter().map(|known| {
        let distance = distance(&name, &plain(known));
        (distance, known)
    });
    // Short names are soon like others that have nothing to do with them.
    let most = (name.chars().count() / 3).clamp(1, 3);
    let closest = known.min_by_key(|(distance, _)| *distance);
    match closest.filter(|(distance, _)| *distance <= most) {
        Some((_, close)) => format!(". Did you mean “{close}”?"),
        None => String::new(),
    }
}

/// How many slips of a finger are between two names: a letter too many, one too
/// few, a wrong one, or two that changed places.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for (row, x) in a.iter().enumerate() {
        let mut next = vec![row + 1];
        for (column, y) in b.iter().enumerate() {
            let wrong = last[column] + usize::from(x != y);
            let mut least = wrong.min(last[column + 1] + 1).min(next[column] + 1);
            if row > 0 && column > 0 && a[row - 1] == *y && b[column - 1] == *x {
                least = least.min(before[column - 1] + 1);
            }
            next.push(least);
        }
        before = std::mem::replace(&mut last, next);
    }
    last[b.len()]
}

/// `“a”, “b” or “c”`.
pub(crate) fn one_of(names: &[&str]) -> String {
    several(names, "or")
}

fn several(names: &[&str], word: &str) -> String {
    let quoted = |name: &&str| format!("“{name}”");
    match names {
        [] => String::new(),
        [one] => quoted(one),
        [all @ .., last] => {
            let all: Vec<String> = all.iter().map(quoted).collect();
            format!("{} {word} {}", all.join(", "), quoted(last))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "kebab-case")]
    enum Kind {
        Round,
        Flat,
        Hollow,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "kebab-case")]
    #[allow(dead_code)]
    struct File {
        name: String,
        line_height: Option<f32>,
        count: Option<usize>,
        is_new: Option<bool>,
        kind: Option<Kind>,
        words: Option<Vec<String>>,
        pair: Option<[String; 2]>,
        others: Option<BTreeMap<String, File>>,
    }

    #[test]
    fn mistakes_are_told_in_plain_words() {
        for (source, expected) in [
            ("", "“name” is missing"),
            ("name = 3", "Line 1: “name” has to be text in quotes"),
            ("name = x", "Line 1: “x” has to be in quotes"),
            ("name = 'x", "Line 1: A quotation mark is missing"),
            (
                "name = \"C:\\pad\"",
                "Line 1: In double quotes, a backslash has to be written twice",
            ),
            (
                "name = \"C:\\Users\"",
                "Line 1: In double quotes, a backslash has to be written twice",
            ),
            (
                "name 'x'",
                "Line 1: An equals sign with a value after it is missing",
            ),
            ("name = 'x'\nname = 'y'", "Line 2: “name” is there twice"),
            (
                "name = 'x'\n\nline-height = 'big'",
                "Line 3: “line-height” has to be a number",
            ),
            (
                "name = 'x'\ncount = 2.5",
                "Line 2: “count” has to be a whole number",
            ),
            (
                "name = 'x'\ncount = -2",
                "Line 2: “count” has to be a whole number above 0",
            ),
            (
                "name = 'x'\nis-new = 1",
                "Line 2: “is-new” has to be true or false",
            ),
            (
                "name = 'x'\nkind = 'square'",
                "Line 2: “kind” can be “round”, “flat” or “hollow”",
            ),
            (
                "name = 'x'\nkind = 1",
                "Line 2: “kind” has to be text in quotes",
            ),
            (
                "name = 'x'\nwords = 'a'",
                "Line 2: “words” has to be a list in brackets",
            ),
            (
                "name = 'x'\nwords = [\n  'a=b',\n  3\n]",
                "Line 4: Each one in “words” has to be text in quotes",
            ),
            ("name = ['x']", "Line 1: “name” has to be text in quotes"),
            (
                "name = 'x'\nwords = ['a'",
                "Line 2: A closing bracket is missing",
            ),
            (
                "name = 'x'\nwords = ['a' 'b']",
                "Line 2: A comma is missing",
            ),
            (
                "name = 'x'\npair = ['a']",
                "Line 2: “pair” has to be a list of two in brackets",
            ),
            (
                "name = 'x'\nothers = 1",
                "Line 2: “others” has to be a heading in brackets with lines below it",
            ),
            (
                "name = 'x'\n[others]\none = 1",
                "Line 3: “one” has to be a heading in brackets with lines below it",
            ),
            (
                "name = 'x'\n[others.one]\n\"name\" = 1",
                "Line 3: “name” has to be text in quotes",
            ),
            (
                "name = 'x'\n[others.one]\ncount = 1",
                "Line 2: “name” is missing",
            ),
            (
                "name = 'x'\nline_height = 1",
                "Line 2: There is nothing called “line_height”. Did you mean “line-height”?",
            ),
            (
                "name = 'x'\nlien-hieght = 1",
                "Line 2: There is nothing called “lien-hieght”. Did you mean “line-height”?",
            ),
            (
                "name = 'x'\ncolor = 1",
                "Line 2: There is nothing called “color”",
            ),
        ] {
            let mistake = read::<File>(source).unwrap_err();
            assert_eq!(mistake.to_string(), expected, "{source}");
        }
        assert_eq!(read::<File>("\u{feff}name = 'x'").unwrap().name, "x");
    }

    #[test]
    fn slips_are_told_in_plain_words() {
        for (source, expected) in [
            ("a = \"b", "A quotation mark is missing"),
            ("a = 'b\"", "A quotation mark is missing"),
            ("a = '''b", "A quotation mark is missing"),
            ("a = Menlo", "“Menlo” has to be in quotes"),
            (
                "a = “b”",
                "Quotation marks have to be straight, like \"this\"",
            ),
            ("a = 12pt", "“12pt” is neither a number nor text in quotes"),
            ("a = yes", "Instead of “yes”, write true"),
            (
                "a = off",
                "“off” has to be in quotes, or else true or false",
            ),
            ("a = True", "True and false are written in small letters"),
            ("a \"b\"", "An equals sign with a value after it is missing"),
            (
                "a: \"b\"",
                "An equals sign with a value after it is missing",
            ),
            (
                "a = { b: 1 }",
                "An equals sign with a value after it is missing",
            ),
            ("// b", "Comments start with “#” here"),
            ("; b", "Comments start with “#” here"),
            ("-- b", "Comments start with “#” here"),
            ("/* b */", "Comments start with “#” here"),
            ("a = 1 /* b */", "Comments start with “#” here"),
            ("a = [\n1, // b\n2]", "Comments start with “#” here"),
            (
                "a = [1, 2\nb = 3",
                "A comma or a closing bracket is missing",
            ),
            ("a = ['b'\n'c']", "A comma or a closing bracket is missing"),
            ("a = ['b' 'c // d']", "A comma is missing"),
            ("a = b # see // c", "“b” has to be in quotes"),
            (
                "a = ['b // c'\n'd']",
                "A comma or a closing bracket is missing",
            ),
            ("a = ['b' // c\n'd']", "Comments start with “#” here"),
            (
                "a = 'b'; c = 2",
                "There is something after the value that does not belong there",
            ),
            ("a = 1 // b", "Comments start with “#” here"),
            ("a = 'b' // c", "Comments start with “#” here"),
            ("a =", "There is nothing after the equals sign"),
            ("a = = 1", "There is one equals sign too many"),
            ("= 1", "A name is missing"),
            ("[]", "A name is missing"),
            (
                "a = 12,5",
                "There is something after the value that does not belong there",
            ),
            ("a = [1, 2", "A closing bracket is missing"),
            ("[a", "A closing bracket is missing"),
            ("a = { b = 1", "A closing bracket is missing"),
            ("a = [1,,2]", "There is one comma too many"),
            ("a = 012", "Numbers are written without a zero in front"),
            ("a = 1..2", "This is not a number"),
            ("a = 99999999999999999999", "This number is too large"),
            ("a = 1e999", "This number is too large"),
            (
                "a = \"C:\\Users\"",
                "In double quotes, a backslash has to be written twice",
            ),
            ("é = 1", "“é” has to be in quotes"),
            (
                "a\u{a0}= 1",
                "There is an invisible character here, as on some web pages. Type it anew",
            ),
            ("a = 1\na = 2", "“a” is there twice"),
            ("a = 1\na.b = 2", "There is a value with this name already"),
            ("{", "This line cannot be read"),
        ] {
            let mistake = read::<BTreeMap<String, toml::Value>>(source).unwrap_err();
            assert_eq!(mistake.what, expected, "{source}");
        }
    }

    #[test]
    fn slips_are_told_where_they_are() {
        for (source, line) in [
            ("a = 1\nb = [1, 2\n\n\nc = 3\n", 2),
            ("a = [\n1,\n2 # two\n3\n]", 3),
            ("a = [\n1,\nb,\n2\n]", 3),
            ("a = [\n1, // one\n2]", 2),
            ("a = { b = 1\nc = 2", 1),
            ("a = [\n1,\n2\n\n\n", 3),
            ("a = 1\nb = '''c\nd\ne\n", 2),
            ("a = \"\"\"b\"\"\"\nb = \"\"\"c\nd\ne\n", 2),
            ("a = 'b\nc = 'd'", 1),
            ("[a\nb = 1", 1),
            ("a = 1\n\n\nb", 4),
        ] {
            let mistake = read::<BTreeMap<String, toml::Value>>(source).unwrap_err();
            assert_eq!(mistake.line, Some(line), "{source}: {}", mistake.what);
        }
    }

    #[test]
    fn what_looks_like_a_comment_need_not_be_one() {
        let source = "a = 'b // c'";
        let mistake = read::<BTreeMap<String, u32>>(source).unwrap_err();
        assert_eq!(mistake.what, "“a” has to be a whole number");
    }

    #[test]
    fn names_are_found_before_their_values() {
        for (before, expected) in [
            ("", ("", false)),
            ("name = ", ("name", false)),
            ("a = 1\nb-c = ", ("b-c", false)),
            ("\"*.a b\" = ", ("*.a b", false)),
            ("a = ['b = [', ", ("a", true)),
            ("a = [\n  \"b\\\" = [\", # c = [\n  ", ("a", true)),
            ("a = [1, 2]\nb = ", ("b", false)),
            ("a = [{ b = 'x', c = ", ("c", false)),
            ("a = [{ b = [1], c = 'x' }, ", ("a", true)),
            ("a = { b = 'x' }\n'''c = '''", ("a", false)),
            ("a = '''\nb = ''c''\n''' # é\nd = [", ("d", true)),
            ("a = \"\"\"b = \\\"\"\" c = ", ("a", false)),
            ("a = 'é = ", ("a", false)),
            ("a.b = ", ("b", false)),
            ("[[a]]\n", ("", false)),
            ("}]", ("", false)),
        ] {
            assert_eq!(name_before(before), expected, "{before}");
        }
    }

    #[test]
    fn lines_are_found() {
        let source = "\u{feff}a = 1\n\n[b.c]\n\"d e\" = [1,\n2]\n[b]\nf = 'x'\n[[g]]\nh = 1\n\
            [[g]]\n# i = 2\nj = { k = 3 }\n[l]\nm = [\n  { n = 1 },\n  { n = 2,\n    o = 3 },\n]\n";
        for (path, line) in [
            ("a", Some(1)),
            ("b/c", Some(3)),
            ("b/c/d e", Some(4)),
            ("b/f", Some(7)),
            ("g/0", Some(8)),
            ("g/0/h", Some(9)),
            ("g/1/j/k", Some(12)),
            ("l/m/0/n", Some(15)),
            ("l/m/1", Some(16)),
            ("l/m/1/o", Some(17)),
            // What is not there should be in there.
            ("g/1/i", Some(10)),
            ("l/m/7/n", Some(14)),
            ("a/x/y", Some(1)),
            ("z", None),
            ("", None),
        ] {
            let names: Vec<&str> = path.split('/').collect();
            assert_eq!(line_of(source, &names), line, "{path}");
        }
        assert_eq!(line_of("a = ", &["a"]), None);
    }

    #[test]
    fn slips_of_a_finger_are_counted() {
        for (a, b, slips) in [
            ("", "", 0),
            ("", "ab", 2),
            ("wrap", "wrap", 0),
            ("warp", "wrap", 1),
            ("tab-witdh", "tab-width", 1),
            ("colour", "color", 1),
            ("keywrod", "keyword", 1),
            ("füße", "fuße", 1),
            ("abc", "xyz", 3),
        ] {
            assert_eq!(distance(a, b), slips, "{a} {b}");
            assert_eq!(distance(b, a), slips, "{b} {a}");
        }
        let guess = |name: &str| did_you_mean(name, ["ink", "ink-soft", "sheet", "on-accent"]);
        assert_eq!(guess("Ink_Soft"), ". Did you mean “ink-soft”?");
        assert_eq!(guess("shet"), ". Did you mean “sheet”?");
        assert_eq!(guess("page"), "");
    }
}
