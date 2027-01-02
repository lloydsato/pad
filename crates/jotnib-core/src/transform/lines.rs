//! Sorting, filtering and tidying lines.

use std::{borrow::Cow, cmp::Ordering, collections::HashSet, hash::Hash};

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SortKey {
    /// By character code: capitals first.
    #[default]
    Exact,
    /// The way a person would: `a`, `B`, `file2`, `file10`.
    Natural,
    /// By the first number on each line. Lines without one go last.
    Number,
    Length,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Sort {
    pub key: SortKey,
    pub descending: bool,
}

/// Sorts lines by what `key` cuts out of each. Equal lines keep their order.
pub fn sort_lines<'a>(lines: &mut [&'a str], sort: Sort, key: impl Fn(&'a str) -> &'a str) {
    fn by<T>(
        lines: &mut [&str],
        descending: bool,
        mut compare: impl FnMut(&T, &T) -> Ordering,
        keys: Vec<T>,
    ) {
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by(|&a, &b| {
            let ordering = compare(&keys[a], &keys[b]);
            if descending {
                ordering.reverse()
            } else {
                ordering
            }
        });
        let old = lines.to_vec();
        for (slot, from) in lines.iter_mut().zip(order) {
            *slot = old[from];
        }
    }
    let descending = sort.descending;
    let keys = || lines.iter().map(|line| key(line));
    match sort.key {
        SortKey::Exact => {
            let keys: Vec<&str> = keys().collect();
            by(lines, descending, |a: &&str, b: &&str| a.cmp(b), keys);
        }
        SortKey::Natural => {
            let keys: Vec<&str> = keys().collect();
            by(lines, descending, |a, b| natural_cmp(a, b), keys);
        }
        SortKey::Length => {
            let keys: Vec<usize> = keys().map(|key| key.graphemes(true).count()).collect();
            by(lines, descending, usize::cmp, keys);
        }
        SortKey::Number => {
            let keys: Vec<Option<f64>> = keys().map(number_in).collect();
            by(
                lines,
                false,
                |a, b| match (a, b) {
                    (Some(a), Some(b)) if descending => b.total_cmp(a),
                    (Some(a), Some(b)) => a.total_cmp(b),
                    (a, b) => b.is_some().cmp(&a.is_some()),
                },
                keys,
            );
        }
    }
}

/// Compares text so that numbers inside it count as numbers and case only
/// matters between otherwise equal lines.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let digits = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut number = String::new();
                    while let Some(digit) = chars.next_if(char::is_ascii_digit) {
                        number.push(digit);
                    }
                    number
                };
                let (x, y) = (digits(&mut left), digits(&mut right));
                let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                match x.len().cmp(&y.len()).then_with(|| x.cmp(y)) {
                    Ordering::Equal => {}
                    other => return other,
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                left.next();
                right.next();
            }
        }
    }
}

/// The first number in a text. Understands `1,234.5`, `-3` and `2.5e3`.
pub fn number_in(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let digit = bytes[at].is_ascii_digit();
        let point = bytes[at] == b'.' && bytes.get(at + 1).is_some_and(u8::is_ascii_digit);
        if !digit && !point {
            at += 1;
            continue;
        }
        let negative = at > 0
            && bytes[at - 1] == b'-'
            && !(at > 1 && (bytes[at - 2].is_ascii_alphanumeric() || bytes[at - 2] == b')'));
        let mut number = String::new();
        let mut seen_point = false;
        while let Some(&byte) = bytes.get(at) {
            let grouped = || {
                let digits = bytes[at + 1..]
                    .iter()
                    .take_while(|byte| byte.is_ascii_digit());
                digits.count() == 3
            };
            match byte {
                b'0'..=b'9' => number.push(byte as char),
                b'.' if !seen_point && bytes.get(at + 1).is_some_and(u8::is_ascii_digit) => {
                    seen_point = true;
                    number.push('.');
                }
                b',' if !seen_point && !number.is_empty() && grouped() => {}
                b'e' | b'E' => {
                    let sign = usize::from(matches!(bytes.get(at + 1), Some(b'+' | b'-')));
                    let digits = bytes[at + 1 + sign..]
                        .iter()
                        .take_while(|byte| byte.is_ascii_digit())
                        .count();
                    if digits > 0 {
                        number.push_str(&text[at..at + 1 + sign + digits]);
                    }
                    break;
                }
                _ => break,
            }
            at += 1;
        }
        return number
            .parse::<f64>()
            .ok()
            .map(|number| if negative { -number } else { number });
    }
    None
}

/// Drops lines that were there before. With `consecutive`, only the ones right
/// after each other.
pub fn unique_lines<'a>(lines: &[&'a str], consecutive: bool, ignore_case: bool) -> Vec<&'a str> {
    fn keep<'a, K: Hash + Eq>(
        lines: &[&'a str],
        consecutive: bool,
        key: impl Fn(&'a str) -> K,
    ) -> Vec<&'a str> {
        let mut seen = HashSet::new();
        lines
            .iter()
            .copied()
            .filter(|line| {
                let key = key(line);
                if consecutive && !seen.contains(&key) {
                    seen.clear();
                }
                seen.insert(key)
            })
            .collect()
    }
    if ignore_case {
        keep(lines, consecutive, str::to_lowercase)
    } else {
        keep(lines, consecutive, |line| line)
    }
}

/// Which blank space to take away.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Blanks {
    Trailing,
    Leading,
    Both,
    /// Runs of blanks inside a line become one space. Indentation stays.
    Inner,
}

pub fn remove_blanks(line: &str, blanks: Blanks) -> Cow<'_, str> {
    const BLANK: [char; 3] = [' ', '\t', '\u{a0}'];
    match blanks {
        Blanks::Trailing => line.trim_end_matches(BLANK).into(),
        Blanks::Leading => line.trim_start_matches(BLANK).into(),
        Blanks::Both => line.trim_matches(BLANK).into(),
        Blanks::Inner => {
            let content = line.trim_start_matches(BLANK);
            let mut result = line[..line.len() - content.len()].to_owned();
            let mut was_blank = false;
            for c in content.chars() {
                let is_blank = BLANK.contains(&c);
                if !is_blank {
                    result.push(c);
                } else if !was_blank {
                    result.push(' ');
                }
                was_blank = is_blank;
            }
            if result == line {
                line.into()
            } else {
                result.into()
            }
        }
    }
}

/// Rewrites blanks as tabs or as spaces. With `leading` only the indentation is
/// touched; text further along can only be turned into spaces safely, since a
/// tab may not fit where the spaces were.
pub fn convert_indent(line: &str, width: usize, to_tabs: bool, leading: bool) -> Cow<'_, str> {
    let content = line.trim_start_matches([' ', '\t']);
    let blank = &line[..line.len() - content.len()];
    let has_inner_tab = !leading && content.contains('\t');
    if blank.is_empty() && !has_inner_tab {
        return line.into();
    }
    let mut column = 0;
    for c in blank.chars() {
        column = match c {
            '\t' => (column / width + 1) * width,
            _ => column + 1,
        };
    }
    let mut result = if to_tabs {
        let mut tabs = "\t".repeat(column / width);
        tabs.push_str(&" ".repeat(column % width));
        tabs
    } else {
        " ".repeat(column)
    };
    if to_tabs || !has_inner_tab {
        result.push_str(content);
    } else {
        for piece in content.split_inclusive('\t') {
            let text = piece.trim_end_matches('\t');
            result.push_str(text);
            column += text.width();
            if text.len() < piece.len() {
                let next = (column / width + 1) * width;
                result.push_str(&" ".repeat(next - column));
                column = next;
            }
        }
    }
    if result == line {
        line.into()
    } else {
        result.into()
    }
}

/// Breaks lines so that none is wider than `width` where that can be helped.
/// Continuation lines are indented like the line they came from.
pub fn wrap_lines(line: &str, width: usize) -> Vec<String> {
    let content = line.trim_start();
    let indent = &line[..line.len() - content.len()];
    let room = width.saturating_sub(indent.width()).max(1);
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut used = 0;
    for word in content.split_word_bounds() {
        let size = word.width();
        let is_blank = word.trim().is_empty();
        if used + size > room && used > 0 && !is_blank {
            lines.push(format!("{indent}{}", current.trim_end()));
            (current, used) = (String::new(), 0);
        }
        if used == 0 && is_blank {
            continue;
        }
        current.push_str(word);
        used += size;
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(format!("{indent}{}", current.trim_end()));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted<'a>(lines: &[&'a str], key: SortKey, descending: bool) -> Vec<&'a str> {
        let mut lines = lines.to_vec();
        sort_lines(&mut lines, Sort { key, descending }, |line| line);
        lines
    }

    #[test]
    fn sorting() {
        let files = ["file10", "File2", "b", "a", "file1", "B"];
        assert_eq!(
            sorted(&files, SortKey::Natural, false),
            ["a", "B", "b", "file1", "File2", "file10"]
        );
        assert_eq!(
            sorted(&files, SortKey::Exact, false),
            ["B", "File2", "a", "b", "file1", "file10"]
        );
        let sizes = ["x 10 kg", "none", "-2", "1,200.5", "y3"];
        assert_eq!(
            sorted(&sizes, SortKey::Number, false),
            ["-2", "y3", "x 10 kg", "1,200.5", "none"]
        );
        // Lines without a number stay last either way.
        assert_eq!(
            sorted(&sizes, SortKey::Number, true),
            ["1,200.5", "x 10 kg", "y3", "-2", "none"]
        );
        assert_eq!(
            sorted(&["ccc", "a", "bb", "é"], SortKey::Length, false),
            ["a", "é", "bb", "ccc"]
        );
        // By a part of each line.
        let mut lines = vec!["1 b", "2 a"];
        sort_lines(&mut lines, Sort::default(), |line| &line[2..]);
        assert_eq!(lines, ["2 a", "1 b"]);
    }

    #[test]
    fn numbers() {
        assert_eq!(number_in("a-3"), Some(3.0));
        assert_eq!(number_in("a -3.50 b"), Some(-3.5));
        assert_eq!(number_in("1,234,567"), Some(1_234_567.0));
        assert_eq!(number_in("1,2"), Some(1.0));
        assert_eq!(number_in("x 2.5e3m"), Some(2500.0));
        assert_eq!(number_in(".5"), Some(0.5));
        assert_eq!(number_in("3."), Some(3.0));
        assert_eq!(number_in("none"), None);
    }

    #[test]
    fn duplicates() {
        let lines = ["a", "b", "a", "A", "b", "b"];
        assert_eq!(unique_lines(&lines, false, false), ["a", "b", "A"]);
        assert_eq!(unique_lines(&lines, false, true), ["a", "b"]);
        assert_eq!(unique_lines(&lines, true, false), ["a", "b", "a", "A", "b"]);
    }

    #[test]
    fn blanks_and_indentation() {
        assert_eq!(remove_blanks(" a  b\t", Blanks::Trailing), " a  b");
        assert_eq!(remove_blanks(" a  b\t", Blanks::Both), "a  b");
        assert_eq!(remove_blanks("  a \t b", Blanks::Inner), "  a b");
        assert_eq!(convert_indent("\t  a\tb", 4, false, true), "      a\tb");
        assert_eq!(convert_indent("\ta\tb", 4, false, false), "    a   b");
        assert_eq!(convert_indent("      a  b", 4, true, true), "\t  a  b");
        assert_eq!(convert_indent("  \ta", 4, true, true), "\ta");
    }

    #[test]
    fn wrapping() {
        assert_eq!(
            wrap_lines("  the quick brown fox", 12),
            ["  the quick", "  brown fox"]
        );
        assert_eq!(wrap_lines("incomprehensible", 4), ["incomprehensible"]);
        assert_eq!(wrap_lines("", 4), [""]);
    }
}
