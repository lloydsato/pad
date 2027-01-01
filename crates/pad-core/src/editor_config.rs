//! Reading `.editorconfig` files, the way projects tell every editor how their
//! files are to be written. Follows <https://spec.editorconfig.org> 0.17.

use std::{collections::BTreeMap, path::Path};

use crate::{encoding::Encoding, line_ending::LineEnding};

/// What a project asks for. Whatever it does not mention is left open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wishes {
    pub indent_with_tabs: Option<bool>,
    pub indent_width: Option<usize>,
    pub line_ending: Option<LineEnding>,
    pub encoding: Option<Encoding>,
    pub trim_trailing: Option<bool>,
    pub final_newline: Option<bool>,
    /// Where a ruler belongs.
    pub line_length: Option<usize>,
}

impl Wishes {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Everything that applies to a file, from the folder it is in and all the
    /// ones above.
    pub fn of(path: &Path) -> Self {
        let mut files = Vec::new();
        for folder in path.ancestors().skip(1) {
            let Ok(source) = std::fs::read_to_string(folder.join(".editorconfig")) else {
                continue;
            };
            let Ok(name) = path.strip_prefix(folder) else {
                break;
            };
            let name = name.to_string_lossy().replace('\\', "/");
            let (pairs, is_root) = matching(&source, &name);
            files.push(pairs);
            if is_root {
                break;
            }
        }
        // Closer files have the last word.
        let mut pairs = BTreeMap::new();
        for file in files.into_iter().rev() {
            pairs.extend(file);
        }
        Self::from_pairs(&pairs)
    }

    fn from_pairs(pairs: &BTreeMap<String, String>) -> Self {
        let value = |key: &str| {
            pairs
                .get(key)
                .map(String::as_str)
                .filter(|value| *value != "unset")
        };
        let number = |key: &str| {
            value(key)?
                .parse::<usize>()
                .ok()
                .filter(|number| *number > 0)
        };
        let truth = |key: &str| match value(key)? {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        };
        let size = number("indent_size");
        Self {
            indent_with_tabs: match value("indent_style") {
                Some("tab") => Some(true),
                Some("space") => Some(false),
                _ => None,
            },
            // `indent_size = tab` means as wide as a tab.
            indent_width: size
                .or_else(|| number("tab_width"))
                .map(|width| width.min(32)),
            line_ending: match value("end_of_line") {
                Some("lf") => Some(LineEnding::Lf),
                Some("crlf") => Some(LineEnding::CrLf),
                Some("cr") => Some(LineEnding::Cr),
                _ => None,
            },
            encoding: match value("charset") {
                Some("utf-8") => Some(Encoding::Utf8),
                Some("utf-8-bom") => Some(Encoding::Utf8Bom),
                Some("utf-16le") => "UTF-16 LE".parse().ok(),
                Some("utf-16be") => "UTF-16 BE".parse().ok(),
                Some("latin1") => "windows-1252".parse().ok(),
                _ => None,
            },
            trim_trailing: truth("trim_trailing_whitespace"),
            final_newline: truth("insert_final_newline"),
            line_length: number("max_line_length"),
        }
    }
}

/// The pairs in one file that apply to `name`, and whether the search ends
/// here.
fn matching(source: &str, name: &str) -> (BTreeMap<String, String>, bool) {
    let mut pairs = BTreeMap::new();
    let mut is_root = false;
    // Before the first section, then whether the section applies.
    let mut applies: Option<bool> = None;
    for line in source.trim_start_matches('\u{FEFF}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(glob) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            applies = Some(glob_matches(glob, name));
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_lowercase();
        let value = value.trim().to_lowercase();
        match applies {
            None => is_root |= key == "root" && value == "true",
            Some(true) => {
                pairs.insert(key, value);
            }
            Some(false) => {}
        }
    }
    (pairs, is_root)
}

/// Whether a section is about a file, given by its path from the folder that
/// the `.editorconfig` is in.
fn glob_matches(glob: &str, name: &str) -> bool {
    if glob.len() > 4096 {
        return false;
    }
    let Some(parts) = parse(&mut glob.chars().peekable(), false) else {
        return false;
    };
    let mut budget = 200_000;
    let has_path = has_separator(glob);
    if has_path {
        // A slash at the start only says that the path starts here.
        let parts = match parts.first() {
            Some(Part::Char('/')) => &parts[1..],
            _ => &parts[..],
        };
        return matches(parts, name, &mut budget);
    }
    // Without a path it is about the name alone, in any folder.
    let file = name.rsplit('/').next().unwrap_or(name);
    matches(&parts, file, &mut budget) || matches(&parts, name, &mut budget)
}

fn has_separator(glob: &str) -> bool {
    let mut in_class = false;
    let mut escaped = false;
    for c in glob.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => return true,
            _ => {}
        }
    }
    false
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Char(char),
    /// Anything up to the next slash.
    Star,
    /// Anything at all.
    DoubleStar,
    One,
    Class(Vec<(char, char)>, bool),
    Either(Vec<Vec<Part>>),
    Number(i64, i64),
}

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// Reads a glob up to its end or, inside braces, up to a comma or the closing
/// brace.
fn parse(chars: &mut Chars, in_braces: bool) -> Option<Vec<Part>> {
    let mut parts = Vec::new();
    while let Some(&c) = chars.peek() {
        if in_braces && (c == ',' || c == '}') {
            return Some(parts);
        }
        chars.next();
        match c {
            '\\' => parts.push(Part::Char(chars.next()?)),
            '*' if chars.peek() == Some(&'*') => {
                chars.next();
                parts.push(Part::DoubleStar);
            }
            '*' => parts.push(Part::Star),
            '?' => parts.push(Part::One),
            '[' => match class(chars) {
                Some(part) => parts.push(part),
                None => parts.push(Part::Char('[')),
            },
            '{' => parts.extend(braces(chars)),
            c => parts.push(Part::Char(c)),
        }
    }
    (!in_braces).then_some(parts)
}

fn class(chars: &mut Chars) -> Option<Part> {
    let mut ahead = chars.clone();
    let is_negated = ahead.next_if_eq(&'!').is_some();
    let mut ranges: Vec<(char, char)> = Vec::new();
    loop {
        let mut c = ahead.next()?;
        match c {
            ']' if !ranges.is_empty() => break,
            // A slash cannot be in a class, so this is none.
            '/' => return None,
            '\\' => c = ahead.next()?,
            _ => {}
        }
        let mut peek = ahead.clone();
        if peek.next() == Some('-')
            && let Some(end) = peek.next()
            && end != ']'
        {
            ranges.push((c, end));
            ahead = peek;
        } else {
            ranges.push((c, c));
        }
    }
    *chars = ahead;
    Some(Part::Class(ranges, is_negated))
}

fn braces(chars: &mut Chars) -> Vec<Part> {
    // `{1..5}` is a range of numbers.
    let inner: String = chars.clone().take_while(|c| *c != '}').collect();
    if let Some((first, last)) = inner.split_once("..")
        && let (Ok(first), Ok(last)) = (first.parse(), last.parse())
    {
        for _ in 0..=inner.chars().count() {
            chars.next();
        }
        return vec![Part::Number(first, last)];
    }
    let mut ahead = chars.clone();
    let mut options = Vec::new();
    loop {
        let Some(option) = parse(&mut ahead, true) else {
            // Never closed: the brace is just a brace.
            return vec![Part::Char('{')];
        };
        options.push(option);
        if ahead.next() == Some('}') {
            break;
        }
    }
    *chars = ahead;
    if options.len() == 1 {
        // `{x}` stands for itself, braces and all.
        let mut parts = vec![Part::Char('{')];
        parts.extend(options.remove(0));
        parts.push(Part::Char('}'));
        return parts;
    }
    vec![Part::Either(options)]
}

fn matches(parts: &[Part], name: &str, budget: &mut u32) -> bool {
    // A pattern of many stars could go on for ever.
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    let Some((part, rest)) = parts.split_first() else {
        return name.is_empty();
    };
    let mut chars = name.chars();
    match part {
        Part::Char(c) => chars.next() == Some(*c) && matches(rest, chars.as_str(), budget),
        Part::One => {
            chars.next().is_some_and(|c| c != '/') && matches(rest, chars.as_str(), budget)
        }
        Part::Class(ranges, is_negated) => {
            chars.next().is_some_and(|c| {
                let is_in = ranges.iter().any(|&(from, to)| (from..=to).contains(&c));
                c != '/' && is_in != *is_negated
            }) && matches(rest, chars.as_str(), budget)
        }
        Part::Star | Part::DoubleStar => {
            let stops_at_slash = *part == Part::Star;
            // `**/` also stands for no folder at all.
            if !stops_at_slash
                && rest.first() == Some(&Part::Char('/'))
                && matches(&rest[1..], name, budget)
            {
                return true;
            }
            let mut from = name;
            loop {
                if matches(rest, from, budget) {
                    return true;
                }
                let mut chars = from.chars();
                match chars.next() {
                    None => return false,
                    Some('/') if stops_at_slash => return false,
                    Some(_) => from = chars.as_str(),
                }
            }
        }
        Part::Either(options) => options.iter().any(|option| {
            let whole: Vec<Part> = option.iter().chain(rest).cloned().collect();
            matches(&whole, name, budget)
        }),
        Part::Number(first, last) => {
            let sign = usize::from(name.starts_with(['-', '+']));
            let digits = name[sign..].bytes().take_while(u8::is_ascii_digit).count();
            (1..=digits).rev().any(|count| {
                let end = sign + count;
                let is_in = name[..end]
                    .parse::<i64>()
                    .is_ok_and(|number| (*first..=*last).contains(&number));
                is_in && matches(rest, &name[end..], budget)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        let yes = [
            ("*", "a.rs"),
            ("*", "src/deep/a.rs"),
            ("*.rs", "src/a.rs"),
            ("*.{rs,toml}", "Cargo.toml"),
            ("{a,b}{1,2}", "b1"),
            ("{*.js,lib/*.ts}", "lib/x.ts"),
            ("src/*.rs", "src/a.rs"),
            ("/src/*.rs", "src/a.rs"),
            ("src/**.rs", "src/deep/a.rs"),
            ("src/**/a.rs", "src/a.rs"),
            ("src/**/a.rs", "src/x/y/a.rs"),
            ("**/a.rs", "a.rs"),
            ("?.c", "x.c"),
            ("[ab].c", "b.c"),
            ("[a-f].c", "e.c"),
            ("[!ab].c", "c.c"),
            ("file{1..3}.txt", "file2.txt"),
            ("{-2..2}", "-1"),
            ("{single}.b", "{single}.b"),
            ("a\\*b", "a*b"),
            ("Makefile", "deep/down/Makefile"),
            ("{,x}.y", "x.y"),
            ("{,x}.y", ".y"),
            ("[ab*c{1..2}]", "*"),
        ];
        for (glob, name) in yes {
            assert!(glob_matches(glob, name), "{glob} should match {name}");
        }
        let no = [
            ("*.rs", "a.rsx"),
            ("src/*.rs", "src/deep/a.rs"),
            ("src/*.rs", "other/src/a.rs"),
            ("?.c", "/.c"),
            ("[!ab].c", "a.c"),
            ("file{1..3}.txt", "file4.txt"),
            ("file{1..3}.txt", "file.txt"),
            ("{single}.b", "single.b"),
            ("a\\*b", "axb"),
            ("docs/", "docs"),
            ("{a,b", "a"),
        ];
        for (glob, name) in no {
            assert!(!glob_matches(glob, name), "{glob} should not match {name}");
        }
    }

    #[test]
    fn many_stars_do_not_take_for_ever() {
        // No name that ends with a "b" fits, and there are countless ways to try.
        let glob = "*a".repeat(40);
        assert!(!glob_matches(&glob, &("a".repeat(200) + "b")));
        assert!(glob_matches(&glob, &"a".repeat(200)));
    }

    #[test]
    fn closer_files_win() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let deep = root.join("a/b");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(
            root.join(".editorconfig"),
            "root = true\n\n[*]\nindent_style = space\nindent_size = 2\nend_of_line = LF\n\
             charset = utf-8\ninsert_final_newline = true\n[*.md]\ntrim_trailing_whitespace = false\n",
        )
        .unwrap();
        std::fs::write(
            root.join("a/.editorconfig"),
            "; closer\n[b/*.go]\nindent_style = tab\nindent_size = tab\ntab_width = 8\n\
             insert_final_newline = unset\nmax_line_length = 100\n",
        )
        .unwrap();
        let go = Wishes::of(&deep.join("x.go"));
        assert_eq!(go.indent_with_tabs, Some(true));
        assert_eq!(go.indent_width, Some(8));
        assert_eq!(go.line_ending, Some(LineEnding::Lf));
        assert_eq!(go.encoding, Some(Encoding::Utf8));
        assert_eq!(go.final_newline, None);
        assert_eq!(go.line_length, Some(100));
        let md = Wishes::of(&deep.join("x.md"));
        assert_eq!(md.indent_width, Some(2));
        assert_eq!(md.trim_trailing, Some(false));
    }

    #[test]
    fn a_root_file_ends_the_search() {
        let folder = tempfile::tempdir().unwrap();
        let inner = folder.path().join("inner");
        std::fs::create_dir(&inner).unwrap();
        std::fs::write(folder.path().join(".editorconfig"), "[*]\nindent_size=7").unwrap();
        std::fs::write(
            inner.join(".editorconfig"),
            "root=true\n[*.x]\nindent_size=3",
        )
        .unwrap();
        assert!(Wishes::of(&inner.join("a.y")).is_empty());
        assert_eq!(Wishes::of(&inner.join("a.x")).indent_width, Some(3));
        assert_eq!(Wishes::of(&folder.path().join("a.y")).indent_width, Some(7));
    }
}
