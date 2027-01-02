//! Looking closely at characters: what they are, and which ones are not what
//! they seem.

use std::ops::Range;

use crate::{change::Edit, chars::is_mark, text::Text};

/// Why a character deserves a second look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Concern {
    /// It takes up no space and cannot be seen.
    Invisible,
    /// A space that is not the ordinary one.
    OddSpace,
    /// It turns the direction of text around, which can make code read
    /// differently from what it does.
    Direction,
    /// A control character that has no business in text.
    Control,
    /// It looks like a Latin letter but belongs to another alphabet.
    Lookalike,
    /// Stands for something that could not be read.
    Broken,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub range: Range<usize>,
    pub character: char,
    pub concern: Concern,
}

/// What is known about a character that is easy to miss.
const SPECIAL: &[(char, Concern, &str)] = &[
    ('\u{0085}', Concern::Control, "next line"),
    ('\u{00A0}', Concern::OddSpace, "no-break space"),
    ('\u{00AD}', Concern::Invisible, "soft hyphen"),
    ('\u{034F}', Concern::Invisible, "combining grapheme joiner"),
    ('\u{061C}', Concern::Direction, "Arabic letter mark"),
    ('\u{115F}', Concern::Invisible, "Hangul choseong filler"),
    ('\u{1160}', Concern::Invisible, "Hangul jungseong filler"),
    ('\u{1680}', Concern::OddSpace, "Ogham space mark"),
    ('\u{180E}', Concern::Invisible, "Mongolian vowel separator"),
    ('\u{2000}', Concern::OddSpace, "en quad"),
    ('\u{2001}', Concern::OddSpace, "em quad"),
    ('\u{2002}', Concern::OddSpace, "en space"),
    ('\u{2003}', Concern::OddSpace, "em space"),
    ('\u{2004}', Concern::OddSpace, "three-per-em space"),
    ('\u{2005}', Concern::OddSpace, "four-per-em space"),
    ('\u{2006}', Concern::OddSpace, "six-per-em space"),
    ('\u{2007}', Concern::OddSpace, "figure space"),
    ('\u{2008}', Concern::OddSpace, "punctuation space"),
    ('\u{2009}', Concern::OddSpace, "thin space"),
    ('\u{200A}', Concern::OddSpace, "hair space"),
    ('\u{200B}', Concern::Invisible, "zero width space"),
    ('\u{200C}', Concern::Invisible, "zero width non-joiner"),
    ('\u{200D}', Concern::Invisible, "zero width joiner"),
    ('\u{200E}', Concern::Direction, "left-to-right mark"),
    ('\u{200F}', Concern::Direction, "right-to-left mark"),
    ('\u{2028}', Concern::Control, "line separator"),
    ('\u{2029}', Concern::Control, "paragraph separator"),
    ('\u{202A}', Concern::Direction, "left-to-right embedding"),
    ('\u{202B}', Concern::Direction, "right-to-left embedding"),
    ('\u{202C}', Concern::Direction, "pop directional formatting"),
    ('\u{202D}', Concern::Direction, "left-to-right override"),
    ('\u{202E}', Concern::Direction, "right-to-left override"),
    ('\u{202F}', Concern::OddSpace, "narrow no-break space"),
    ('\u{205F}', Concern::OddSpace, "medium mathematical space"),
    ('\u{2060}', Concern::Invisible, "word joiner"),
    ('\u{2061}', Concern::Invisible, "function application"),
    ('\u{2062}', Concern::Invisible, "invisible times"),
    ('\u{2063}', Concern::Invisible, "invisible separator"),
    ('\u{2064}', Concern::Invisible, "invisible plus"),
    ('\u{2066}', Concern::Direction, "left-to-right isolate"),
    ('\u{2067}', Concern::Direction, "right-to-left isolate"),
    ('\u{2068}', Concern::Direction, "first strong isolate"),
    ('\u{2069}', Concern::Direction, "pop directional isolate"),
    ('\u{2800}', Concern::OddSpace, "blank Braille pattern"),
    ('\u{3164}', Concern::Invisible, "Hangul filler"),
    ('\u{FEFF}', Concern::Invisible, "byte order mark"),
    ('\u{FFA0}', Concern::Invisible, "halfwidth Hangul filler"),
    ('\u{FFFC}', Concern::Broken, "object replacement character"),
    ('\u{FFFD}', Concern::Broken, "replacement character"),
];

/// Names of control characters.
const CONTROLS: [&str; 32] = [
    "null",
    "start of heading",
    "start of text",
    "end of text",
    "end of transmission",
    "enquiry",
    "acknowledge",
    "bell",
    "backspace",
    "tab",
    "line feed",
    "vertical tab",
    "form feed",
    "carriage return",
    "shift out",
    "shift in",
    "data link escape",
    "device control 1",
    "device control 2",
    "device control 3",
    "device control 4",
    "negative acknowledge",
    "synchronous idle",
    "end of transmission block",
    "cancel",
    "end of medium",
    "substitute",
    "escape",
    "file separator",
    "group separator",
    "record separator",
    "unit separator",
];

/// What to write in place of a control character: those from 0 on, and those
/// from 128 on.
const SIGNS: [[&str; 32]; 2] = [
    [
        "NUL", "SOH", "STX", "ETX", "EOT", "ENQ", "ACK", "BEL", "BS", "HT", "LF", "VT", "FF", "CR",
        "SO", "SI", "DLE", "DC1", "DC2", "DC3", "DC4", "NAK", "SYN", "ETB", "CAN", "EM", "SUB",
        "ESC", "FS", "GS", "RS", "US",
    ],
    [
        "PAD", "HOP", "BPH", "NBH", "IND", "NEL", "SSA", "ESA", "HTS", "HTJ", "VTS", "PLD", "PLU",
        "RI", "SS2", "SS3", "DCS", "PU1", "PU2", "STS", "CCH", "MW", "SPA", "EPA", "SOS", "SGC",
        "SCI", "CSI", "ST", "OSC", "PM", "APC",
    ],
];

/// Letters of other alphabets that look exactly like Latin ones, with what they
/// look like.
const LOOKALIKES: &[(char, char)] = &[
    // Cyrillic
    ('А', 'A'),
    ('В', 'B'),
    ('С', 'C'),
    ('Е', 'E'),
    ('Н', 'H'),
    ('І', 'I'),
    ('Ј', 'J'),
    ('К', 'K'),
    ('М', 'M'),
    ('О', 'O'),
    ('Р', 'P'),
    ('Ѕ', 'S'),
    ('Т', 'T'),
    ('Х', 'X'),
    ('У', 'Y'),
    ('Ү', 'Y'),
    ('Ԛ', 'Q'),
    ('Ԝ', 'W'),
    ('а', 'a'),
    ('с', 'c'),
    ('ԁ', 'd'),
    ('е', 'e'),
    ('һ', 'h'),
    ('і', 'i'),
    ('ј', 'j'),
    ('ӏ', 'l'),
    ('о', 'o'),
    ('р', 'p'),
    ('ԛ', 'q'),
    ('ѕ', 's'),
    ('ѵ', 'v'),
    ('ԝ', 'w'),
    ('х', 'x'),
    ('у', 'y'),
    // Greek
    ('Α', 'A'),
    ('Β', 'B'),
    ('Ε', 'E'),
    ('Ζ', 'Z'),
    ('Η', 'H'),
    ('Ι', 'I'),
    ('Κ', 'K'),
    ('Μ', 'M'),
    ('Ν', 'N'),
    ('Ο', 'O'),
    ('Ρ', 'P'),
    ('Τ', 'T'),
    ('Υ', 'Y'),
    ('Χ', 'X'),
    ('ο', 'o'),
    ('ν', 'v'),
    ('ϲ', 'c'),
    ('ϳ', 'j'),
    // Armenian
    ('օ', 'o'),
    ('ս', 'u'),
    ('հ', 'h'),
    ('ո', 'n'),
    ('ց', 'g'),
    ('զ', 'q'),
    ('Օ', 'O'),
    ('Տ', 'S'),
    ('Լ', 'L'),
];

/// The Latin letter that a letter could be mistaken for.
pub fn looks_like(c: char) -> Option<char> {
    if c.is_ascii() {
        return None;
    }
    if let '\u{FF01}'..='\u{FF5E}' = c {
        // Full-width forms of ASCII.
        return char::from_u32(c as u32 - 0xFF01 + 0x21);
    }
    LOOKALIKES
        .iter()
        .find(|(other, _)| *other == c)
        .map(|(_, latin)| *latin)
}

fn special(c: char) -> Option<(Concern, &'static str)> {
    if let Ok(byte) = u8::try_from(c) {
        if byte < 0x20 && !matches!(c, '\t' | '\n' | '\r') {
            return Some((Concern::Control, CONTROLS[byte as usize]));
        }
        if byte == 0x7F {
            return Some((Concern::Control, "delete"));
        }
        if (0x80..0xA0).contains(&byte) && c != '\u{85}' {
            return Some((Concern::Control, "control character"));
        }
    }
    if ('\u{E0000}'..='\u{E007F}').contains(&c) {
        return Some((Concern::Invisible, "tag character"));
    }
    SPECIAL
        .binary_search_by_key(&c, |(known, ..)| *known)
        .ok()
        .map(|index| (SPECIAL[index].1, SPECIAL[index].2))
}

/// Why a character deserves a second look wherever it is.
pub fn concern(c: char) -> Option<Concern> {
    special(c).map(|(concern, _)| concern)
}

/// The short name to show in place of a character that cannot be seen, or that
/// would turn around the text after it. Joiners and the like have none: they
/// are part of the character before them.
pub fn sign(c: char) -> Option<&'static str> {
    Some(match c {
        '\t' | '\n' | '\r' | ' '..='~' => return None,
        '\0'..='\x1F' => SIGNS[0][c as usize],
        '\x7F' => "DEL",
        '\u{80}'..='\u{9F}' => SIGNS[1][c as usize - 0x80],
        '\u{AD}' => "SHY",
        '\u{61C}' => "ALM",
        '\u{180E}' => "MVS",
        '\u{200B}' => "ZWSP",
        '\u{200E}' => "LRM",
        '\u{200F}' => "RLM",
        '\u{2028}' => "LS",
        '\u{2029}' => "PS",
        '\u{202A}' => "LRE",
        '\u{202B}' => "RLE",
        '\u{202C}' => "PDF",
        '\u{202D}' => "LRO",
        '\u{202E}' => "RLO",
        '\u{2060}' => "WJ",
        '\u{2061}' => "FA",
        '\u{2062}' => "IT",
        '\u{2063}' => "IS",
        '\u{2064}' => "IP",
        '\u{2066}' => "LRI",
        '\u{2067}' => "RLI",
        '\u{2068}' => "FSI",
        '\u{2069}' => "PDI",
        '\u{FEFF}' => "BOM",
        _ => return None,
    })
}

/// A few words about a character that has no picture.
pub fn name(c: char) -> Option<&'static str> {
    match c {
        ' ' => Some("space"),
        '\t' => Some("tab"),
        '\n' => Some("line feed"),
        '\r' => Some("carriage return"),
        '\u{3000}' => Some("ideographic space"),
        '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}' => Some("variation selector"),
        c => special(c).map(|(_, name)| name),
    }
}

/// A character to look at, by itself. What has no picture has a sign at best.
pub fn picture(c: char) -> Option<String> {
    match (sign(c), name(c)) {
        (Some(sign), _) => Some(sign.to_owned()),
        (None, Some(_)) => None,
        // Something has to be there for it to stand on.
        (None, None) if is_mark(c) => Some(format!("◌{c}")),
        (None, None) => Some(c.to_string()),
    }
}

/// Which alphabet or kind a character belongs to, roughly.
pub fn kind(c: char) -> &'static str {
    match c as u32 {
        0x00..=0x1F | 0x7F..=0x9F => "Control character",
        0x20 | 0xA0 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000 => "Space",
        0x30..=0x39 => "Digit",
        0x41..=0x5A | 0x61..=0x7A => "Latin letter",
        0x21..=0x7E => "ASCII symbol",
        0xC0..=0xD6 | 0xD8..=0xF6 | 0xF8..=0x24F | 0x1E00..=0x1EFF => "Latin letter",
        0x250..=0x2AF => "Phonetic letter",
        0x300..=0x36F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF => "Combining mark",
        0x370..=0x3FF | 0x1F00..=0x1FFF => "Greek letter",
        0x400..=0x52F => "Cyrillic letter",
        0x530..=0x58F => "Armenian letter",
        0x590..=0x5FF => "Hebrew letter",
        0x600..=0x6FF | 0x750..=0x77F | 0x8A0..=0x8FF => "Arabic letter",
        0x900..=0xDFF => "Indic letter",
        0xE00..=0xE7F => "Thai letter",
        0x10A0..=0x10FF => "Georgian letter",
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => "Hangul",
        0x2010..=0x205E => "Punctuation",
        0x20A0..=0x20CF => "Currency sign",
        0x2100..=0x214F => "Letterlike symbol",
        0x2150..=0x218F => "Number form",
        0x2190..=0x21FF | 0x27F0..=0x27FF | 0x2900..=0x297F => "Arrow",
        0x2200..=0x22FF | 0x2A00..=0x2AFF => "Mathematical symbol",
        0x2500..=0x259F => "Box drawing",
        0x3040..=0x309F => "Hiragana",
        0x30A0..=0x30FF => "Katakana",
        0x3000..=0x303F => "CJK punctuation",
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF => "Han character",
        0xFE00..=0xFE0F => "Variation selector",
        0xFF00..=0xFFEF => "Full-width or half-width form",
        0x1F300..=0x1FAFF | 0x2600..=0x27BF => "Emoji or symbol",
        0xE000..=0xF8FF | 0xF0000..=0x10FFFF => "Private use",
        _ if c.is_alphabetic() => "Letter",
        _ => "Symbol",
    }
}

/// Everything in a stretch of text that deserves a second look.
pub fn findings(text: &str, limit: usize) -> Vec<Finding> {
    let mut found = Vec::new();
    // What is known about the word that is being read: whether it has Latin
    // letters, and its lookalikes so far.
    let (mut has_latin, mut suspects) = (false, Vec::new());
    let mut previous = None;
    for (at, c) in text.char_indices().chain([(text.len(), ' ')]) {
        if found.len() >= limit {
            break;
        }
        let range = at..at + c.len_utf8();
        if c.is_ascii() {
            if c.is_ascii_alphabetic() {
                has_latin = true;
            } else if !c.is_ascii_digit() && c != '_' {
                if has_latin {
                    found.append(&mut suspects);
                }
                suspects.clear();
                has_latin = false;
            }
            if c >= ' ' && c != '\u{7F}' || matches!(c, '\t' | '\n' | '\r') {
                previous = Some(c);
                continue;
            }
        }
        if let Some((concern, _)) = special(c) {
            // Joiners are part of emoji and of several scripts.
            let joins = matches!(c, '\u{200C}' | '\u{200D}')
                && previous.is_some_and(|before| !before.is_ascii() && special(before).is_none());
            // The mark at the very start of a file says how it is encoded.
            if !joins && !(c == '\u{FEFF}' && at == 0) {
                found.push(Finding {
                    range,
                    character: c,
                    concern,
                });
            }
        } else if looks_like(c).is_some() {
            suspects.push(Finding {
                range,
                character: c,
                concern: Concern::Lookalike,
            });
        }
        previous = Some(c);
    }
    found.sort_by_key(|finding| finding.range.start);
    found.truncate(limit);
    found
}

/// Takes care of what is found: odd spaces become ordinary ones, lookalikes the
/// letters they look like, and everything else goes.
pub fn clean_up(text: &Text, findings: &[Finding]) -> Vec<Edit> {
    findings
        .iter()
        .filter(|finding| text.char_at(finding.range.start) == Some(finding.character))
        .map(|finding| {
            let replacement = match finding.concern {
                Concern::OddSpace => " ".to_owned(),
                Concern::Lookalike => looks_like(finding.character)
                    .map(String::from)
                    .unwrap_or_default(),
                Concern::Control
                    if matches!(finding.character, '\u{2028}' | '\u{2029}' | '\u{85}') =>
                {
                    "\n".to_owned()
                }
                _ => String::new(),
            };
            Edit::new(finding.range.clone(), replacement)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::Transaction;

    fn found(text: &str) -> Vec<(usize, Concern)> {
        findings(text, 100)
            .into_iter()
            .map(|finding| (finding.range.start, finding.concern))
            .collect()
    }

    /// What has a sign is cut out of the text when it is drawn, so it may not be
    /// part of anything else, and it has to be worth a second look.
    #[test]
    fn signs_stand_alone() {
        use unicode_segmentation::UnicodeSegmentation;
        for c in '\0'..=char::MAX {
            if sign(c).is_some() {
                let text = format!("a{c}\u{301}{c}é");
                assert_eq!(text.graphemes(true).count(), 5, "{c:?}");
                assert!(special(c).is_some(), "{c:?}");
            }
        }
    }

    #[test]
    fn the_table_can_be_searched() {
        assert!(SPECIAL.is_sorted_by_key(|(c, ..)| *c));
    }

    #[test]
    fn finds_what_cannot_be_seen() {
        assert_eq!(found("a\u{200B}b"), [(1, Concern::Invisible)]);
        assert_eq!(found("a\u{A0}b"), [(1, Concern::OddSpace)]);
        assert_eq!(found("x\u{202E}y"), [(1, Concern::Direction)]);
        assert_eq!(found("bell\u{7}"), [(4, Concern::Control)]);
        assert_eq!(found("tab\tand\r\nlines"), []);
        assert_eq!(found("\u{FEFF}start"), []);
        assert_eq!(found("not \u{FEFF}start"), [(4, Concern::Invisible)]);
    }

    #[test]
    fn letters_from_elsewhere_inside_latin_words() {
        // The second letter is Cyrillic.
        assert_eq!(found("pаypal"), [(1, Concern::Lookalike)]);
        // A word that is all Cyrillic is just Russian.
        assert_eq!(found("а сон"), []);
        assert_eq!(found("Привет, мир"), []);
        assert_eq!(found("Ωmega ο"), []);
    }

    #[test]
    fn emoji_and_scripts_that_need_joiners_are_fine() {
        assert_eq!(found("👩\u{200D}💻 می\u{200C}خواهم"), []);
    }

    #[test]
    fn cleans_up() {
        let mut text = Text::from("a\u{200B}b\u{A0}pаy\u{2028}x\u{7}");
        let list = findings(&text.to_string(), 100);
        Transaction::new(clean_up(&text, &list)).apply(&mut text);
        assert_eq!(text, "ab pay\nx");
    }

    /// Whatever it is, there is something to see, and nothing that only looks
    /// empty.
    #[test]
    fn pictures_can_be_seen() {
        for c in '\0'..=char::MAX {
            let Some(picture) = picture(c) else {
                assert!(name(c).is_some(), "{c:?}");
                continue;
            };
            assert!(!picture.contains(char::is_control), "{c:?}");
            assert_eq!(picture.trim(), picture, "{c:?}");
            assert!(!picture.is_empty(), "{c:?}");
        }
        assert_eq!(picture('é').as_deref(), Some("é"));
        assert_eq!(picture('\u{301}').as_deref(), Some("◌\u{301}"));
        assert_eq!(picture('\u{200B}').as_deref(), Some("ZWSP"));
        assert_eq!(picture('\u{1B}').as_deref(), Some("ESC"));
        for blank in [' ', '\u{A0}', '\u{3000}', '\u{FE0F}', '\u{200D}', '\t'] {
            assert_eq!(picture(blank), None, "{blank:?}");
        }
    }

    #[test]
    fn says_what_a_character_is() {
        assert_eq!(name('\u{200B}'), Some("zero width space"));
        assert_eq!(name('\u{1B}'), Some("escape"));
        assert_eq!(name('a'), None);
        assert_eq!(kind('a'), "Latin letter");
        assert_eq!(kind('Ж'), "Cyrillic letter");
        assert_eq!(kind('漢'), "Han character");
        assert_eq!(kind('€'), "Currency sign");
        assert_eq!(looks_like('Ａ'), Some('A'));
    }
}
