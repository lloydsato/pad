//! Matching a few typed letters against names, for the palettes.

use std::ops::Range;

/// How well a name matches, and where. Higher is better.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    /// Byte ranges of the letters that matched, for drawing them bold.
    pub ranges: Vec<Range<usize>>,
    pub fit: Fit,
}

/// How the letters that were typed are in a name, the best way first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// Just like that.
    #[default]
    Together,
    /// In pieces that all begin a word, as in an abbreviation.
    Words,
    /// Anywhere.
    Scattered,
}

/// Whoever types “sort” does not mean “Close Other Tabs”. Once there is a name
/// with just what was typed, those that have it only in scattered letters are
/// left out.
pub fn leave_out_scattered<T>(found: &mut Vec<T>, fit: impl Fn(&T) -> Fit) {
    if found.iter().any(|found| fit(found) == Fit::Together) {
        found.retain(|found| fit(found) != Fit::Scattered);
    }
}

const CONSECUTIVE: i32 = 16;
const WORD_START: i32 = 24;
const NAME_START: i32 = 12;
const SAME_CASE: i32 = 2;
const GAP: i32 = -1;
/// Names longer than this are cut off for matching.
const LONGEST: usize = 400;

/// Matches letters in order, ignoring case. Spaces in the query separate parts
/// that may come in any order. An empty query matches everything.
pub fn fuzzy_match(query: &str, name: &str) -> Option<Match> {
    let mut total = Match {
        score: 0,
        ranges: Vec::new(),
        fit: Fit::Together,
    };
    let letters: Vec<(usize, char)> = name.char_indices().take(LONGEST).collect();
    for part in query.split_whitespace() {
        let part = match_part(part, name, &letters)?;
        total.score += part.score;
        total.ranges.extend(part.ranges);
        total.fit = total.fit.max(part.fit);
    }
    total.ranges.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(total.ranges.len());
    for range in total.ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    total.ranges = merged;
    // Between equals, the shorter name is the more likely one.
    total.score = total.score * 8 - letters.len() as i32 / 4;
    Some(total)
}

fn same_letter(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

fn match_part(query: &str, name: &str, letters: &[(usize, char)]) -> Option<Match> {
    let wanted: Vec<char> = query.chars().collect();
    // Most names do not match at all, which a single pass can tell.
    let mut rest = letters.iter();
    for &c in &wanted {
        rest.find(|(_, letter)| same_letter(*letter, c))?;
    }

    let name_start = name.rfind(['/', '\\']).map_or(0, |at| at + 1);
    let starts_word = |index: usize| {
        let c = letters[index].1;
        match index.checked_sub(1).map(|index| letters[index].1) {
            None => true,
            Some(previous) => {
                !previous.is_alphanumeric() && c.is_alphanumeric()
                    || previous.is_lowercase() && c.is_uppercase()
                    || previous.is_alphabetic() != c.is_alphabetic() && c.is_numeric()
            }
        }
    };
    let bonus: Vec<i32> = letters
        .iter()
        .enumerate()
        .map(|(index, &(at, _))| {
            let in_name = if at >= name_start { NAME_START } else { 0 };
            in_name + if starts_word(index) { WORD_START } else { 0 }
        })
        .collect();

    // The best score with the last wanted letter matched exactly here, for
    // every letter of the name, one wanted letter at a time.
    const NONE: i32 = i32::MIN / 2;
    let width = letters.len();
    let mut scores = vec![NONE; width * wanted.len()];
    let mut from = vec![usize::MAX; width * wanted.len()];
    for (row, &c) in wanted.iter().enumerate() {
        // The best way to have matched the letters before, somewhere earlier,
        // with the cost of the gap since then.
        let (mut best, mut best_at) = (NONE, usize::MAX);
        for column in 0..width {
            if row > 0 && column > 0 {
                let previous = scores[(row - 1) * width + column - 1];
                best += GAP;
                if previous > best {
                    (best, best_at) = (previous, column - 1);
                }
            }
            let letter = letters[column].1;
            if !same_letter(letter, c) {
                continue;
            }
            let own = bonus[column] + if letter == c { SAME_CASE } else { 0 };
            let (score, source) = if row == 0 {
                (own, usize::MAX)
            } else if best <= NONE {
                continue;
            } else {
                let adjacent = scores[(row - 1) * width + column - 1];
                if adjacent > NONE && adjacent + CONSECUTIVE >= best {
                    (adjacent + CONSECUTIVE + own, column - 1)
                } else {
                    (best + own, best_at)
                }
            };
            scores[row * width + column] = score;
            from[row * width + column] = source;
        }
    }

    let last = (wanted.len() - 1) * width;
    let (mut column, &score) = scores[last..]
        .iter()
        .enumerate()
        .max_by_key(|(column, score)| (**score, std::cmp::Reverse(*column)))?;
    if score <= NONE {
        return None;
    }
    let mut ranges = Vec::with_capacity(wanted.len());
    let mut fit = Fit::Together;
    for row in (0..wanted.len()).rev() {
        let (at, c) = letters[column];
        ranges.push(at..at + c.len_utf8());
        let before = from[row * width + column];
        let is_piece = before == usize::MAX || before + 1 != column;
        if is_piece && !starts_word(column) && !(row == 0 && fit == Fit::Together) {
            fit = Fit::Scattered;
        } else if is_piece && row > 0 {
            fit = fit.max(Fit::Words);
        }
        column = before;
    }
    Some(Match { score, ranges, fit })
}

/// The names that match, best first, without the far-fetched ones. Ties keep
/// the order they came in.
pub fn rank<'a, T>(
    query: &str,
    items: impl IntoIterator<Item = T>,
    name: impl Fn(&T) -> &'a str,
    limit: usize,
) -> Vec<(T, Match)>
where
    T: 'a,
{
    let mut found: Vec<(T, Match)> = items
        .into_iter()
        .filter_map(|item| {
            let found = fuzzy_match(query, name(&item))?;
            Some((item, found))
        })
        .collect();
    leave_out_scattered(&mut found, |(_, found)| found.fit);
    found.sort_by_key(|(_, found)| std::cmp::Reverse(found.score));
    found.truncate(limit);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best<'a>(query: &str, names: &[&'a str]) -> Vec<&'a str> {
        rank(query, names.iter().copied(), |name| *name, 10)
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    }

    #[test]
    fn the_obvious_one_comes_first() {
        let commands = [
            "Sort Lines",
            "Select Line",
            "Split Into Lines",
            "Toggle Line Comment",
        ];
        assert_eq!(best("sl", &commands)[..2], ["Sort Lines", "Select Line"]);
        assert_eq!(best("tlc", &commands), ["Toggle Line Comment"]);
        assert_eq!(best("line sort", &commands), ["Sort Lines"]);
        assert_eq!(best("xyz", &commands), Vec::<&str>::new());
        assert_eq!(best("", &commands).len(), 4);

        let files = [
            "src/editor/main.rs",
            "src/main/editor.rs",
            "main.rs",
            "domain.rs",
        ];
        assert_eq!(best("main", &files)[0], "main.rs");
        assert_eq!(best("editor", &files)[0], "src/main/editor.rs");
        assert_eq!(best("édi", &["Édition", "edit"]), ["Édition"]);
    }

    #[test]
    fn nothing_far_fetched() {
        let commands = [
            "Sort Lines",
            "Keyboard Shortcuts",
            "Close Other Tabs",
            "Toggle Comment",
            "Close All Tabs",
            "Concatenate",
        ];
        assert_eq!(best("sort", &commands), ["Sort Lines"]);
        // There is nothing better for these.
        assert_eq!(best("srt", &commands)[0], "Sort Lines");
        assert_eq!(best("cmt", &commands), ["Toggle Comment"]);
        // An abbreviation is as good as a part of a word.
        assert_eq!(best("cat", &commands), ["Close All Tabs", "Concatenate"]);

        let fit = |query, name| fuzzy_match(query, name).unwrap().fit;
        assert_eq!(fit("", "Sort Lines"), Fit::Together);
        assert_eq!(fit("ort", "Sort Lines"), Fit::Together);
        assert_eq!(fit("lines so", "Sort Lines"), Fit::Together);
        assert_eq!(fit("sol", "Sort Lines"), Fit::Words);
        assert_eq!(fit("sl", "Sort Lines"), Fit::Words);
        assert_eq!(fit("ol", "Sort Lines"), Fit::Scattered);
        assert_eq!(fit("se", "Sort Lines"), Fit::Scattered);
        assert_eq!(fit("se lines", "Sort Lines"), Fit::Scattered);
    }

    #[test]
    fn matched_letters_are_reported() {
        let found = fuzzy_match("gtl", "Go to Line").unwrap();
        assert_eq!(found.ranges, [0..1, 3..4, 6..7]);
        let found = fuzzy_match("line", "Go to Line").unwrap();
        assert_eq!(found.ranges, [6..10]);
        let found = fuzzy_match("line go", "Go to Line").unwrap();
        assert_eq!(found.ranges, [0..2, 6..10]);
    }
}
