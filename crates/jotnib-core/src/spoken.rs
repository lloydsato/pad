//! Text the way screen readers want it: in pieces of a limited length that say
//! where each letter and each word starts.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::{Text, chars::WordChars};

/// Letters are counted, and their length is told, in a single byte.
const MOST: usize = u8::MAX as usize;

/// A piece of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// Where in the text it is. A line ending belongs to what is before it.
    pub range: Range<usize>,
    /// What it says, in exactly as many bytes as there are in the text.
    pub value: String,
    /// How many bytes each letter has. A line ending is a single letter.
    pub letters: Vec<u8>,
    /// The letters that words start with. Blanks belong to the word before.
    pub words: Vec<u8>,
}

impl Piece {
    fn new(start: usize) -> Self {
        Self {
            range: start..start,
            value: String::new(),
            letters: Vec::new(),
            words: Vec::new(),
        }
    }

    pub fn ends_line(&self) -> bool {
        self.value.ends_with('\n')
    }

    /// Where a letter starts. One past the last letter is the end.
    pub fn offset_of(&self, letter: usize) -> usize {
        let before = self.letters.iter().take(letter);
        self.range.start + before.map(|length| usize::from(*length)).sum::<usize>()
    }

    /// The letter that starts at an offset, or that it is within.
    pub fn letter_at(&self, offset: usize) -> usize {
        let mut end = self.range.start;
        self.letters
            .iter()
            .position(|length| {
                end += usize::from(*length);
                offset < end
            })
            .unwrap_or(self.letters.len())
    }
}

/// Cuts part of a line into pieces. There is at least one, even for no text.
pub fn pieces(text: &Text, range: Range<usize>, words: &WordChars) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut piece = Piece::new(range.start);
    let mut before = text.char_before(range.start).map(|c| words.class(c));
    for letter in text.slice(range).graphemes(true) {
        let class = letter.chars().next().map(|c| words.class(c));
        let is_start = class != before && class.is_some_and(|class| !class.is_blank());
        before = class;
        for (index, part) in parts(letter).enumerate() {
            if piece.letters.len() == MOST {
                let next = Piece::new(piece.range.end);
                pieces.push(std::mem::replace(&mut piece, next));
            }
            if is_start && index == 0 {
                piece.words.push(piece.letters.len() as u8);
            }
            piece.letters.push(part.len() as u8);
            piece.range.end += part.len();
            match part {
                // Nobody knows the line endings of old Macs any more.
                "\r" => piece.value.push('\n'),
                // Cannot be passed on everywhere.
                "\0" => piece.value.push(' '),
                part => piece.value.push_str(part),
            }
        }
    }
    pieces.push(piece);
    pieces
}

/// Any number of accents can be piled up on one letter. Too many of them have
/// to be told as letters of their own.
fn parts(letter: &str) -> impl Iterator<Item = &str> {
    let mut rest = letter;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let (part, after) = rest.split_at(rest.floor_char_boundary(MOST));
        rest = after;
        Some(part)
    })
}

/// Whether a caret at an offset is in one of the pieces.
pub fn covers(pieces: &[Piece], offset: usize) -> bool {
    let (Some(first), Some(last)) = (pieces.first(), pieces.last()) else {
        return false;
    };
    let is_before_end = offset < last.range.end;
    offset >= first.range.start && (is_before_end || offset == last.range.end && !last.ends_line())
}

/// The place of an offset, or the nearest one to it: a piece, and a letter in
/// it. There has to be a piece.
pub fn place(pieces: &[Piece], offset: usize) -> (usize, usize) {
    let index = pieces
        .partition_point(|piece| piece.range.start <= offset)
        .saturating_sub(1);
    (index, pieces[index].letter_at(offset))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Rng;

    fn cut(text: &str) -> Vec<Piece> {
        let text = Text::from(text);
        pieces(&text, 0..text.len(), &WordChars::default())
    }

    #[test]
    fn letters_and_words() {
        let [piece] = &cut("  let foo = bar();\n")[..] else {
            panic!();
        };
        assert_eq!(piece.letters, [1; 19]);
        assert_eq!(piece.words, [2, 6, 10, 12, 15]);
        assert_eq!(piece.range, 0..19);
        assert!(piece.ends_line());
        // What a person calls a letter.
        let [piece] = &cut("né👋🏽e\u{301}\t漢字")[..] else {
            panic!();
        };
        assert_eq!(piece.letters, [1, 2, 8, 3, 1, 3, 3]);
        assert_eq!(piece.words, [0, 2, 3, 5]);
        assert!(!piece.ends_line());
    }

    #[test]
    fn nothing_is_a_piece_too() {
        assert_eq!(cut(""), [Piece::new(0)]);
        assert_eq!(place(&cut(""), 0), (0, 0));
        assert!(covers(&cut(""), 0));
    }

    #[test]
    fn line_endings_are_one_letter() {
        for (ending, length) in [("\n", 1), ("\r\n", 2), ("\r", 1)] {
            let pieces = cut(&format!("ab{ending}"));
            assert_eq!(pieces[0].letters, [1, 1, length]);
            assert!(pieces[0].ends_line());
            // The caret is before the line ending, never in it or after it.
            assert_eq!(place(&pieces, 2), (0, 2));
            assert!(covers(&pieces, 2));
            assert!(!covers(&pieces, 2 + usize::from(length)));
        }
    }

    #[test]
    fn long_lines_come_in_several_pieces() {
        let text = format!("{} {}", "a".repeat(300), "b".repeat(300));
        let pieces = cut(&text);
        let lengths: Vec<usize> = pieces.iter().map(|piece| piece.letters.len()).collect();
        assert_eq!(lengths, [255, 255, 91]);
        // A word that goes on does not start again.
        let words: Vec<&[u8]> = pieces.iter().map(|piece| &piece.words[..]).collect();
        assert_eq!(words, [&[0][..], &[46], &[]]);
        assert_eq!(place(&pieces, 255), (1, 0));
        assert_eq!(place(&pieces, 601), (2, 91));
    }

    #[test]
    fn a_pile_of_accents() {
        let text = format!("a{}b", "\u{301}".repeat(400));
        let pieces = cut(&text);
        assert_eq!(pieces[0].letters, [255, 254, 254, 38, 1]);
        assert_eq!(pieces[0].words, [0]);
        assert_eq!(pieces[0].value, text);
    }

    #[test]
    fn words_that_started_before() {
        let text = Text::from("something else");
        let words = WordChars::default();
        let piece = |range| pieces(&text, range, &words).remove(0);
        assert_eq!(piece(4..14).words, [6]);
        assert_eq!(piece(9..14).words, [1]);
        assert_eq!(piece(10..14).words, [0]);
    }

    #[test]
    fn there_and_back_in_any_text() {
        let parts = [
            "a",
            "B",
            "_",
            " ",
            "  ",
            "\t",
            "(",
            ")",
            "é",
            "e\u{301}",
            "👩‍👩‍👧",
            "漢",
            "か",
            "カ",
            "ش",
            "\u{200d}",
            "\u{0}",
            "\u{fe0f}",
            "🇩🇪",
            "🇩",
            "--",
            "word ",
        ];
        for seed in 0..300 {
            let mut rng = Rng::new(seed);
            let count = rng.below(600);
            let mut content: String = (0..count).map(|_| *rng.pick(&parts)).collect();
            let length = content.len();
            content += *rng.pick(&["", "\n", "\r\n", "\r"]);
            let text = Text::from(content.as_str());
            let pieces = cut(&content);
            let mut end = 0;
            for piece in &pieces {
                assert_eq!(piece.range.start, end);
                end = piece.range.end;
                let sum: usize = piece
                    .letters
                    .iter()
                    .map(|length| usize::from(*length))
                    .sum();
                assert_eq!(sum, piece.range.len());
                assert_eq!(sum, piece.value.len());
                assert!(piece.letters.len() <= MOST);
                assert!(!piece.letters.contains(&0));
                assert!(piece.words.is_sorted_by(|a, b| a < b));
                let last = piece.words.last().copied().unwrap_or(0);
                assert!(piece.letters.is_empty() || usize::from(last) < piece.letters.len());
                assert!(
                    (0..=piece.letters.len())
                        .all(|letter| piece.letter_at(piece.offset_of(letter)) == letter)
                );
            }
            assert_eq!(end, content.len());
            // Wherever a caret can be.
            let mut offset = 0;
            loop {
                let (index, letter) = place(&pieces, offset);
                assert_eq!(pieces[index].offset_of(letter), offset);
                assert!(covers(&pieces, offset));
                if offset >= length {
                    break;
                }
                offset = text.next_grapheme(offset);
            }
        }
    }
}
