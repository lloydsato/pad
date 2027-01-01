//! Web addresses in a text.

use std::ops::Range;

use crate::text::{Bias, Text};

/// What an address can start with. Nothing that could start another app
/// without being asked.
const STARTS: [&str; 5] = ["https://", "http://", "ftp://", "mailto:", WWW];

/// An address without the part that says how to get there.
const WWW: &str = "www.";

/// How far to look for the start and the end of an address.
const REACH: usize = 16 << 10;

/// The web address at an offset.
pub fn link_at(text: &Text, offset: usize) -> Option<Range<usize>> {
    let line = text.line_range(text.line_of(offset));
    let start = text.clip(offset.saturating_sub(REACH).max(line.start), Bias::Left);
    let end = text.clip((offset + REACH).min(line.end), Bias::Right);
    let part = text.slice(start..end);
    let at = offset.min(end) - start;
    links(&part)
        .find(|link| link.start <= at && at < link.end)
        .map(|link| link.start + start..link.end + start)
}

/// What to open for an address in a text.
pub fn whole_address(link: &str) -> String {
    match link.starts_with(WWW) {
        true => format!("https://{link}"),
        false => link.to_owned(),
    }
}

/// All addresses in a piece of text.
fn links(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut from = 0;
    std::iter::from_fn(move || {
        loop {
            let (start, scheme) = STARTS
                .iter()
                .filter_map(|scheme| Some((from + text[from..].find(scheme)?, scheme)))
                .min()?;
            let end = end_of(text, start);
            from = end.max(start + scheme.len());
            let before = text[..start].chars().next_back();
            let is_start = before.is_none_or(|c| !c.is_alphanumeric());
            let Some(rest) = text.get(start + scheme.len()..end) else {
                continue;
            };
            let is_whole = match *scheme == WWW {
                // At least www.example.org, and not in the middle of a name.
                true => {
                    let name = rest.split(['/', '?', '#', ':']).next().unwrap_or_default();
                    let mut parts = name.split('.');
                    let is_name = name.contains('.') && parts.all(|part| !part.is_empty());
                    is_name && !before.is_some_and(|c| ".-_@/".contains(c))
                }
                false => !rest.is_empty(),
            };
            if is_start && is_whole {
                return Some(start..end);
            }
        }
    })
}

/// Where an address ends that is part of a sentence, such as in
/// (see https://example.org/a_(b)).
fn end_of(text: &str, start: usize) -> usize {
    let is_outside =
        |c: char| c.is_whitespace() || c.is_control() || "\"<>`{}|\\^“”„«»".contains(c);
    let rest = &text[start..];
    let mut address = &rest[..rest.find(is_outside).unwrap_or(rest.len())];
    while let Some(last) = address.chars().next_back() {
        let opening = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' | '~' | '…' | '’' | '‘' => {
                None
            }
            ')' => Some('('),
            ']' => Some('['),
            _ => break,
        };
        // A closing bracket belongs to it if the opening one does.
        if let Some(opening) = opening
            && address.matches(opening).count() >= address.matches(last).count()
        {
            break;
        }
        address = &address[..address.len() - last.len_utf8()];
    }
    start + address.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str) -> Vec<&str> {
        links(text).map(|link| &text[link]).collect()
    }

    #[test]
    fn addresses_in_sentences() {
        assert_eq!(
            all(
                "See https://example.org/a, or (http://b.example/c_(d)), or <mailto:me@example.org>."
            ),
            [
                "https://example.org/a",
                "http://b.example/c_(d)",
                "mailto:me@example.org"
            ]
        );
        assert_eq!(
            all("[text](https://example.org/x?y=1&z=[2]#top) “https://example.org/”"),
            [
                "https://example.org/x?y=1&z=[2]#top",
                "https://example.org/"
            ]
        );
        // Japanese and emoji around it, and more than one in a row.
        assert_eq!(
            all(
                "。https://example.org/日本 😀http://x.example/😀 https://a.example;https://b.example"
            ),
            [
                "https://example.org/日本",
                "http://x.example/😀",
                "https://a.example;https://b.example"
            ]
        );
    }

    #[test]
    fn what_is_no_address() {
        assert!(all("https:// http://. xhttp://example.org mailto: ").is_empty());
        assert!(all("javascript:alert(1) file:///etc/passwd").is_empty());
    }

    #[test]
    fn addresses_that_leave_out_how_to_get_there() {
        assert_eq!(
            all("Ask www.example.org, or (www.b.example/c?d=1). https://www.c.example/www.d.e"),
            [
                "www.example.org",
                "www.b.example/c?d=1",
                "https://www.c.example/www.d.e"
            ]
        );
        assert!(all("www. www.. www.example www.a..b me@www.a.b sub.www.a.b awww.a.b").is_empty());
        assert_eq!(whole_address("www.example.org"), "https://www.example.org");
        assert_eq!(whole_address("http://a.example"), "http://a.example");
    }

    #[test]
    fn the_address_at_a_place() {
        let text = Text::from("one\nsee https://example.org/a, now\nhttp://b.example");
        let at = |place: &str| text.to_string().find(place).unwrap();
        let link = |offset| link_at(&text, offset).map(|link| text.slice(link).into_owned());
        assert_eq!(link(at("see")), None);
        assert_eq!(link(at("https")).unwrap(), "https://example.org/a");
        assert_eq!(link(at("org/a")).unwrap(), "https://example.org/a");
        assert_eq!(link(at(", now")), None);
        assert_eq!(link(at("http://b")).unwrap(), "http://b.example");
        assert_eq!(link(text.len()), None);

        // A line that is far too long to look at all of it.
        let long = "x ".repeat(50_000) + "https://example.org/ " + &"y ".repeat(50_000);
        let text = Text::from(long.as_str());
        let link = link_at(&text, 100_004).unwrap();
        assert_eq!(text.slice(link), "https://example.org/");
    }
}
