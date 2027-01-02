//! Character classes and word boundaries.

use std::ops::Range;

use crate::text::Text;

/// Characters of one class stick together when moving by word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharClass {
    Newline,
    Space,
    Word,
    /// Scripts written without spaces: a run of one script is a word.
    Han,
    Hiragana,
    Katakana,
    Punctuation,
}

impl CharClass {
    pub fn is_blank(self) -> bool {
        matches!(self, Self::Space | Self::Newline)
    }

    pub fn is_word(self) -> bool {
        !matches!(self, Self::Space | Self::Newline | Self::Punctuation)
    }
}

/// Classifies characters. Some languages let more characters into a word, such
/// as `-` in CSS.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WordChars {
    extra: String,
}

impl WordChars {
    pub fn new(extra: impl Into<String>) -> Self {
        Self {
            extra: extra.into(),
        }
    }

    pub fn class(&self, c: char) -> CharClass {
        match c {
            '\n' | '\r' => CharClass::Newline,
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' => CharClass::Word,
            ' ' | '\t' => CharClass::Space,
            _ if self.extra.contains(c) => CharClass::Word,
            _ if c.is_ascii() => CharClass::Punctuation,
            '\u{4E00}'..='\u{9FFF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{3FFFF}'
            | '々' => CharClass::Han,
            '\u{3040}'..='\u{309F}' => CharClass::Hiragana,
            '\u{30A0}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}' => {
                CharClass::Katakana
            }
            _ if c.is_whitespace() => CharClass::Space,
            _ if c.is_alphanumeric() || is_mark(c) => CharClass::Word,
            _ => CharClass::Punctuation,
        }
    }

    pub fn is_word(&self, c: char) -> bool {
        self.class(c).is_word()
    }
}

/// Combining marks, joiners and variation selectors belong to whatever they
/// follow.
pub(crate) fn is_mark(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036F}'
        | '\u{0483}'..='\u{0489}'
        | '\u{0591}'..='\u{05BD}'
        | '\u{064B}'..='\u{065F}'
        | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}'
        | '\u{20D0}'..='\u{20FF}'
        | '\u{200C}'..='\u{200D}'
        | '\u{FE00}'..='\u{FE0F}')
}

/// Where a word motion stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordStop {
    /// The edge of a word nearest the direction of travel. What ⌥→ does on a Mac.
    End,
    /// The start of a word. What Ctrl+→ does on Windows and Linux.
    Start,
    /// Also stops at the humps in `camelCase` and the gaps in `snake_case`.
    Subword,
}

/// How many characters a person would count.
pub fn graphemes(text: &str) -> usize {
    if text.is_ascii() {
        // Only a Windows line ending is two bytes for one character.
        text.len() - text.matches("\r\n").count()
    } else {
        unicode_segmentation::UnicodeSegmentation::graphemes(text, true).count()
    }
}

/// The next word boundary after `offset`.
pub fn next_word(text: &Text, offset: usize, words: &WordChars, stop: WordStop) -> usize {
    let mut position = offset;
    let mut previous: Option<char> = None;
    for c in text.chars_from(offset) {
        if let Some(left) = previous
            && is_stop_forward(words, left, c, stop)
            && position > offset
        {
            return text.clip(position, crate::text::Bias::Right);
        }
        previous = Some(c);
        position += c.len_utf8();
    }
    text.len()
}

/// The previous word boundary before `offset`.
pub fn prev_word(text: &Text, offset: usize, words: &WordChars, stop: WordStop) -> usize {
    let mut position = offset;
    let mut previous: Option<char> = None;
    for c in text.chars_before(offset) {
        if let Some(right) = previous
            && is_stop_backward(words, c, right, stop)
            && position < offset
        {
            return text.clip(position, crate::text::Bias::Left);
        }
        previous = Some(c);
        position -= c.len_utf8();
    }
    0
}

fn is_stop_forward(words: &WordChars, left: char, right: char, stop: WordStop) -> bool {
    if left == '\r' && right == '\n' {
        return false;
    }
    let (l, r) = (words.class(left), words.class(right));
    if r == CharClass::Newline {
        return true;
    }
    match stop {
        WordStop::End => l != r && !l.is_blank(),
        WordStop::Start => l == CharClass::Newline || (l != r && !r.is_blank()),
        WordStop::Subword => (l != r && !l.is_blank()) || is_hump(left, right),
    }
}

fn is_stop_backward(words: &WordChars, left: char, right: char, stop: WordStop) -> bool {
    if left == '\r' && right == '\n' {
        return false;
    }
    let (l, r) = (words.class(left), words.class(right));
    l == CharClass::Newline
        || (l != r && !r.is_blank())
        || (stop == WordStop::Subword && is_hump(left, right))
}

fn is_hump(left: char, right: char) -> bool {
    (left == '_') != (right == '_')
        || (left.is_lowercase() && right.is_uppercase())
        || (left.is_alphabetic() != right.is_alphabetic()
            && left.is_alphanumeric()
            && right.is_alphanumeric())
}

/// The run of same-class characters around `offset`. Prefers the word when
/// `offset` sits on the edge between a word and something else. Punctuation is
/// returned one character at a time.
pub fn word_at(text: &Text, offset: usize, words: &WordChars) -> Range<usize> {
    let after = text.char_at(offset).map(|c| words.class(c));
    let before = text.char_before(offset).map(|c| words.class(c));
    let class = match (before, after) {
        (_, Some(class)) if class.is_word() => class,
        (Some(class), _) if class.is_word() => class,
        (_, Some(CharClass::Punctuation)) => return offset..text.next_grapheme(offset),
        (_, Some(CharClass::Newline)) | (_, None) => match before {
            Some(CharClass::Punctuation) => return text.prev_grapheme(offset)..offset,
            Some(CharClass::Space) => CharClass::Space,
            _ => return offset..offset,
        },
        (_, Some(class)) => class,
    };
    let start = offset
        - text
            .chars_before(offset)
            .take_while(|&c| words.class(c) == class)
            .map(char::len_utf8)
            .sum::<usize>();
    let end = offset
        + text
            .chars_from(offset)
            .take_while(|&c| words.class(c) == class)
            .map(char::len_utf8)
            .sum::<usize>();
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stops_forward(source: &str, stop: WordStop) -> Vec<usize> {
        let (text, words) = (Text::from(source), WordChars::default());
        let mut stops = vec![];
        let mut position = 0;
        while position < text.len() {
            position = next_word(&text, position, &words, stop);
            stops.push(position);
        }
        stops
    }

    fn stops_backward(source: &str, stop: WordStop) -> Vec<usize> {
        let (text, words) = (Text::from(source), WordChars::default());
        let mut stops = vec![];
        let mut position = text.len();
        while position > 0 {
            position = prev_word(&text, position, &words, stop);
            stops.push(position);
        }
        stops
    }

    #[test]
    fn word_motion_on_a_mac_goes_to_word_ends_then_starts() {
        assert_eq!(
            stops_forward("let foo = bar();", WordStop::End),
            [3, 7, 9, 13, 16]
        );
        assert_eq!(
            stops_backward("let foo = bar();", WordStop::End),
            [13, 10, 8, 4, 0]
        );
    }

    #[test]
    fn word_motion_elsewhere_goes_to_word_starts() {
        assert_eq!(
            stops_forward("let foo = bar()", WordStop::Start),
            [4, 8, 10, 13, 15]
        );
    }

    #[test]
    fn word_motion_stops_at_line_ends_and_blank_lines() {
        assert_eq!(stops_forward("ab\n\ncd", WordStop::End), [2, 3, 6]);
        assert_eq!(stops_backward("ab\n\ncd", WordStop::End), [4, 3, 0]);
        assert_eq!(stops_forward("ab\r\ncd", WordStop::End), [2, 6]);
        assert_eq!(stops_backward("ab\r\ncd", WordStop::End), [4, 0]);
    }

    #[test]
    fn subwords_split_camel_and_snake_case() {
        assert_eq!(
            stops_forward("fooBar_baz9", WordStop::Subword),
            [3, 6, 7, 10, 11]
        );
        assert_eq!(
            stops_backward("fooBar_baz9", WordStop::Subword),
            [10, 7, 6, 3, 0]
        );
    }

    #[test]
    fn japanese_breaks_between_scripts() {
        assert_eq!(stops_forward("漢字かなカナ", WordStop::End), [6, 12, 18]);
    }

    #[test]
    fn word_at_prefers_the_word_next_to_the_caret() {
        let text = Text::from("foo  (bar)");
        let words = WordChars::default();
        assert_eq!(word_at(&text, 1, &words), 0..3);
        assert_eq!(word_at(&text, 3, &words), 0..3);
        assert_eq!(word_at(&text, 4, &words), 3..5);
        assert_eq!(word_at(&text, 5, &words), 5..6);
        assert_eq!(word_at(&text, 9, &words), 6..9);
        assert_eq!(word_at(&text, 10, &words), 9..10);
        let css = WordChars::new("-");
        assert_eq!(word_at(&Text::from("max-width: 1"), 2, &css), 0..9);
    }
}
