//! Suggesting words while typing: from the document itself and from the words
//! its language knows.

use std::ops::Range;

use rustc_hash::FxHashMap;

use crate::{chars::WordChars, fuzzy::fuzzy_match, text::Text};

/// How far around the caret words are taken from, in bytes.
const REACH: usize = 1 << 20;
const LIMIT: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub text: String,
    /// What matched what was typed.
    pub ranges: Vec<Range<usize>>,
}

/// The part of a word right before a place.
pub fn prefix(text: &Text, offset: usize, words: &WordChars) -> Range<usize> {
    let length: usize = text
        .chars_before(offset)
        .take(200)
        .take_while(|&c| words.is_word(c))
        .map(char::len_utf8)
        .sum();
    offset - length..offset
}

/// Words that continue what stands before `offset`, the likeliest first.
pub fn suggest(
    text: &Text,
    offset: usize,
    words: &WordChars,
    vocabulary: &[String],
) -> Vec<Suggestion> {
    let typed = prefix(text, offset, words);
    let query = text.slice(typed.clone()).into_owned();
    if query.is_empty() {
        return Vec::new();
    }
    let from = text.clip(offset.saturating_sub(REACH), crate::Bias::Left);
    let to = text.clip((offset + REACH).min(text.len()), crate::Bias::Left);
    let nearby = text.slice(from..to);

    // The shortest distance from the caret, and how often each word occurs.
    let mut known: FxHashMap<&str, (usize, usize)> = FxHashMap::default();
    let counts = |start: usize, word: &str| -> bool {
        let has_letter = word.chars().next().is_some_and(|c| !c.is_ascii_digit());
        has_letter && word.len() <= 120 && from + start != typed.start
    };
    let mut start = None;
    let ends = nearby
        .char_indices()
        .chain(std::iter::once((nearby.len(), ' ')));
    for (index, c) in ends {
        match (words.is_word(c) && index < nearby.len(), start) {
            (true, None) => start = Some(index),
            (false, Some(first)) => {
                start = None;
                let word = &nearby[first..index];
                if counts(first, word) {
                    let distance = (from + first).abs_diff(offset);
                    let entry = known.entry(word).or_insert((distance, 0));
                    entry.0 = entry.0.min(distance);
                    entry.1 += 1;
                }
            }
            _ => {}
        }
    }
    for word in vocabulary {
        known.entry(word).or_insert((REACH, 1));
    }

    let mut found: Vec<(i64, Suggestion)> = known
        .into_iter()
        .filter(|(word, _)| *word != query)
        .filter_map(|(word, (distance, count))| {
            let hit = fuzzy_match(&query, word)?;
            // Something that starts the same is nearly always what is meant.
            let starts = word.starts_with(&query);
            let starts_loosely = word
                .get(..query.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(&query));
            if !starts_loosely && query.chars().count() < 2 {
                return None;
            }
            let nearness = 30 - i64::from((distance as u32 / 64 + 1).ilog2()) * 2;
            let score = i64::from(hit.score)
                + i64::from(starts) * 1000
                + i64::from(starts_loosely) * 500
                + nearness
                + (count.min(8) as i64);
            let suggestion = Suggestion {
                text: word.to_owned(),
                ranges: hit.ranges,
            };
            Some((score, suggestion))
        })
        .collect();
    found.sort_by(|(a, left), (b, right)| b.cmp(a).then_with(|| left.text.cmp(&right.text)));
    found.truncate(LIMIT);
    found
        .into_iter()
        .map(|(_, suggestion)| suggestion)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Suggestions at the `|` in the text.
    fn at(marked: &str, vocabulary: &[&str]) -> Vec<String> {
        let offset = marked.find('|').unwrap();
        let text = Text::from(marked.replacen('|', "", 1));
        let vocabulary: Vec<String> = vocabulary.iter().map(|&word| word.to_owned()).collect();
        suggest(&text, offset, &WordChars::new(""), &vocabulary)
            .into_iter()
            .map(|suggestion| suggestion.text)
            .collect()
    }

    #[test]
    fn words_from_the_document_and_the_language() {
        assert_eq!(at("selection select se|", &[]), ["select", "selection"]);
        assert_eq!(
            at("let value = va|", &["var", "val"]),
            ["value", "val", "var"]
        );
        assert!(at("selection |", &[]).is_empty());
        assert!(at("nothing else qu|", &[]).is_empty());
    }

    #[test]
    fn never_what_is_already_there() {
        // The word being typed is not a suggestion for itself, but the same
        // start elsewhere is.
        assert!(at("unique|", &[]).is_empty());
        assert_eq!(at("count counter count|", &[]), ["counter"]);
    }

    #[test]
    fn parts_of_words_and_other_case() {
        assert_eq!(at("fn document_length() {} dl|", &[]), ["document_length"]);
        assert_eq!(at("HashMap hash|", &[]), ["HashMap"]);
        // One letter in the middle of a word says nothing.
        assert!(at("banana n|", &[]).is_empty());
    }

    #[test]
    fn near_before_far() {
        let far = "alpha_far ".to_owned() + &"x ".repeat(4000) + "alpha_near al|";
        assert_eq!(at(&far, &[]), ["alpha_near", "alpha_far"]);
    }

    #[test]
    fn letters_of_any_script() {
        assert_eq!(at("größe grö|", &[]), ["größe"]);
    }
}
