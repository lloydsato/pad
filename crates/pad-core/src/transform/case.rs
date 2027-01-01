//! Changing the case of text.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Case {
    Upper,
    Lower,
    /// Every Word Starts With a Capital.
    Title,
    /// Only the first letter of each sentence.
    Sentence,
    Invert,
    /// `likeThis`
    Camel,
    /// `LikeThis`
    Pascal,
    /// `like_this`
    Snake,
    /// `like-this`
    Kebab,
    /// `LIKE_THIS`
    Constant,
}

impl Case {
    pub const ALL: [Self; 10] = [
        Self::Upper,
        Self::Lower,
        Self::Title,
        Self::Sentence,
        Self::Invert,
        Self::Camel,
        Self::Pascal,
        Self::Snake,
        Self::Kebab,
        Self::Constant,
    ];
}

pub fn change_case(text: &str, case: Case) -> String {
    match case {
        Case::Upper => text.to_uppercase(),
        Case::Lower => text.to_lowercase(),
        Case::Title => title(text),
        Case::Sentence => sentence(text),
        Case::Invert => text.chars().flat_map(invert).collect(),
        Case::Camel | Case::Pascal | Case::Snake | Case::Kebab | Case::Constant => {
            rejoin(text, case)
        }
    }
}

fn invert(c: char) -> Box<dyn Iterator<Item = char>> {
    if c.is_uppercase() {
        Box::new(c.to_lowercase())
    } else {
        Box::new(c.to_uppercase())
    }
}

fn title(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut in_word = false;
    for c in text.chars() {
        if in_word {
            result.extend(c.to_lowercase());
        } else {
            result.extend(c.to_uppercase());
        }
        in_word = c.is_alphanumeric() || (in_word && matches!(c, '\'' | '’'));
    }
    result
}

fn sentence(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut starts = true;
    // A full stop only ends a sentence once a space follows it.
    let mut may_start = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if starts {
                result.extend(c.to_uppercase());
            } else {
                result.extend(c.to_lowercase());
            }
            (starts, may_start) = (false, false);
            continue;
        }
        result.push(c);
        match c {
            '.' | '!' | '?' | '…' => may_start = true,
            '。' | '！' | '？' => starts = true,
            _ if c.is_whitespace() => starts |= may_start,
            '"' | '\'' | ')' | ']' | '”' | '’' | '»' => {}
            _ => may_start = false,
        }
    }
    result
}

/// Cuts names apart at separators and humps: `parseHTTPRequest`, `parse-http`.
fn words(text: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut start = None;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (index, &(at, c)) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if let Some(start) = start.take() {
                words.push(&text[start..at]);
            }
            continue;
        }
        let previous = index.checked_sub(1).map(|index| chars[index].1);
        let next = chars.get(index + 1).map(|(_, c)| *c);
        let hump = previous.is_some_and(|previous| {
            c.is_uppercase()
                && (previous.is_lowercase()
                    || previous.is_numeric()
                    || (previous.is_uppercase() && next.is_some_and(char::is_lowercase)))
        });
        match start {
            Some(from) if hump => {
                words.push(&text[from..at]);
                start = Some(at);
            }
            None => start = Some(at),
            _ => {}
        }
    }
    if let Some(start) = start {
        words.push(&text[start..]);
    }
    words
}

fn rejoin(text: &str, case: Case) -> String {
    let mut result = String::with_capacity(text.len());
    for line in text.split_inclusive(['\n', '\r']) {
        let content = line.trim();
        let Some(at) = line.find(content).filter(|_| !content.is_empty()) else {
            result.push_str(line);
            continue;
        };
        result.push_str(&line[..at]);
        for (index, word) in words(content).into_iter().enumerate() {
            let separator = match case {
                Case::Snake | Case::Constant => "_",
                Case::Kebab => "-",
                _ => "",
            };
            if index > 0 {
                result.push_str(separator);
            }
            match case {
                Case::Constant => result.push_str(&word.to_uppercase()),
                Case::Pascal => result.push_str(&title(word)),
                Case::Camel if index > 0 => result.push_str(&title(word)),
                _ => result.push_str(&word.to_lowercase()),
            }
        }
        result.push_str(&line[at + content.len()..]);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prose() {
        assert_eq!(
            change_case("don't STOP — o’neill", Case::Title),
            "Don't Stop — O’neill"
        );
        assert_eq!(
            change_case(
                "HELLO. it costs 3.50 now! \"yes\" (ok). fine",
                Case::Sentence
            ),
            "Hello. It costs 3.50 now! \"Yes\" (ok). Fine"
        );
        assert_eq!(change_case("aB ß", Case::Invert), "Ab SS");
    }

    #[test]
    fn names() {
        for source in [
            "parse HTTP request2Body",
            "parse-http-request2-body",
            "ParseHTTPRequest2Body",
        ] {
            assert_eq!(change_case(source, Case::Snake), "parse_http_request2_body");
            assert_eq!(change_case(source, Case::Camel), "parseHttpRequest2Body");
        }
        assert_eq!(change_case("max_size", Case::Pascal), "MaxSize");
        assert_eq!(change_case("maxSize", Case::Constant), "MAX_SIZE");
        assert_eq!(
            change_case("  fooBar\n\n\tbaz_qux\n", Case::Kebab),
            "  foo-bar\n\n\tbaz-qux\n"
        );
    }
}
