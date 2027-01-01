//! Line endings.

use std::{borrow::Cow, fmt};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineEnding {
    /// macOS, Linux and nearly everything else.
    #[default]
    Lf,
    /// Windows.
    CrLf,
    /// Classic Mac OS.
    Cr,
}

impl LineEnding {
    pub const ALL: [Self; 3] = [Self::Lf, Self::CrLf, Self::Cr];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }

    /// The short name shown in the status bar.
    pub fn name(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
            Self::Cr => "CR",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF — macOS and Linux",
            Self::CrLf => "CRLF — Windows",
            Self::Cr => "CR — Classic Mac OS",
        }
    }

    /// Rewrites every line ending in `text` to this one.
    pub fn normalize(self, text: &str) -> Cow<'_, str> {
        let counts = LineEndingCounts::of(text);
        if counts.total() == counts.count(self) {
            return Cow::Borrowed(text);
        }
        let mut result = String::with_capacity(text.len() + counts.total());
        let bytes = text.as_bytes();
        let mut start = 0;
        for at in memchr::memchr2_iter(b'\n', b'\r', bytes) {
            if at < start {
                continue;
            }
            result.push_str(&text[start..at]);
            result.push_str(self.as_str());
            let pair = bytes[at] == b'\r' && bytes.get(at + 1) == Some(&b'\n');
            start = at + if pair { 2 } else { 1 };
        }
        result.push_str(&text[start..]);
        Cow::Owned(result)
    }
}

impl fmt::Display for LineEnding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// How many of each line ending a text contains.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineEndingCounts {
    pub lf: usize,
    pub crlf: usize,
    pub cr: usize,
}

impl LineEndingCounts {
    pub fn of(text: &str) -> Self {
        Self::of_chunks([text])
    }

    /// Counts a text that comes in pieces, where a CRLF may be split across two
    /// of them.
    pub fn of_chunks<'a>(chunks: impl IntoIterator<Item = &'a str>) -> Self {
        let mut counts = Self::default();
        // Whether the byte just before the one being looked at was a CR.
        let mut after_cr = false;
        for chunk in chunks {
            let bytes = chunk.as_bytes();
            if bytes.is_empty() {
                continue;
            }
            let mut next = 0;
            for at in memchr::memchr2_iter(b'\n', b'\r', bytes) {
                after_cr &= at == next;
                if bytes[at] == b'\r' {
                    counts.cr += 1;
                    after_cr = true;
                } else {
                    if after_cr {
                        counts.cr -= 1;
                        counts.crlf += 1;
                    } else {
                        counts.lf += 1;
                    }
                    after_cr = false;
                }
                next = at + 1;
            }
            after_cr &= next == bytes.len();
        }
        counts
    }

    pub fn with(self, more: Self) -> Self {
        Self {
            lf: self.lf + more.lf,
            crlf: self.crlf + more.crlf,
            cr: self.cr + more.cr,
        }
    }

    pub fn without(self, some: Self) -> Self {
        Self {
            lf: self.lf - some.lf,
            crlf: self.crlf - some.crlf,
            cr: self.cr - some.cr,
        }
    }

    pub fn count(&self, ending: LineEnding) -> usize {
        match ending {
            LineEnding::Lf => self.lf,
            LineEnding::CrLf => self.crlf,
            LineEnding::Cr => self.cr,
        }
    }

    pub fn total(&self) -> usize {
        self.lf + self.crlf + self.cr
    }

    /// The most common ending, or `None` for a text with a single line.
    pub fn dominant(&self) -> Option<LineEnding> {
        LineEnding::ALL
            .into_iter()
            .rev()
            .max_by_key(|&ending| self.count(ending))
            .filter(|&ending| self.count(ending) > 0)
    }

    pub fn is_mixed(&self) -> bool {
        LineEnding::ALL
            .into_iter()
            .filter(|&ending| self.count(ending) > 0)
            .count()
            > 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_dominance() {
        let counts = LineEndingCounts::of("a\r\nb\nc\rd\r\n\r\r\n");
        assert_eq!(
            counts,
            LineEndingCounts {
                lf: 1,
                crlf: 3,
                cr: 2
            }
        );
        assert!(counts.is_mixed());
        assert_eq!(counts.dominant(), Some(LineEnding::CrLf));
        assert_eq!(LineEndingCounts::of("one line").dominant(), None);
        assert_eq!(
            LineEndingCounts::of("a\nb\r\n").dominant(),
            Some(LineEnding::Lf)
        );
    }

    #[test]
    fn counting_does_not_depend_on_how_the_text_is_cut_up() {
        let text = "a\r\nb\nc\rd\r\n\r\r\n\n\r";
        let whole = LineEndingCounts::of(text);
        for first in 0..=text.len() {
            for second in first..=text.len() {
                let chunks = [&text[..first], &text[first..second], "", &text[second..]];
                assert_eq!(
                    LineEndingCounts::of_chunks(chunks),
                    whole,
                    "cut at {first} and {second}"
                );
            }
        }
    }

    #[test]
    fn normalizing_touches_only_what_it_must() {
        assert!(matches!(LineEnding::Lf.normalize("a\nb"), Cow::Borrowed(_)));
        assert_eq!(LineEnding::CrLf.normalize("a\nb\r\nc\r"), "a\r\nb\r\nc\r\n");
        assert_eq!(LineEnding::Lf.normalize("\r\n\r\n\r"), "\n\n\n");
        assert_eq!(LineEnding::Cr.normalize("x\r\ny\n"), "x\ry\r");
    }
}
