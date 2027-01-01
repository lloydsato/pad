//! Counting what is in a text.

use unicode_segmentation::UnicodeSegmentation;

use crate::transform::number_in;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub bytes: usize,
    /// What a person would count: an emoji is one, and so is `é` however it is
    /// stored. Line endings do not count.
    pub characters: usize,
    /// Characters other than blanks.
    pub letters: usize,
    pub words: usize,
    pub lines: usize,
    pub paragraphs: usize,
}

impl Stats {
    /// Minutes it takes to read, at an unhurried 230 words a minute.
    pub fn reading_minutes(&self) -> f32 {
        self.words as f32 / 230.0
    }

    /// Counts a text given in pieces that do not split a line ending, such as
    /// lines with their endings.
    pub fn of<'a>(pieces: impl IntoIterator<Item = &'a str>) -> Self {
        let mut stats = Self::default();
        let mut in_paragraph = false;
        for piece in pieces {
            stats.bytes += piece.len();
            for line in piece.split_inclusive('\n') {
                let content = line.trim_end_matches(['\n', '\r']);
                stats.lines += usize::from(content.len() < line.len());
                stats.add_line(content);
                let is_blank = content.trim().is_empty();
                if !is_blank && !in_paragraph {
                    stats.paragraphs += 1;
                }
                in_paragraph = !is_blank;
            }
        }
        stats.lines += 1;
        stats
    }

    fn add_line(&mut self, line: &str) {
        if line.is_ascii() {
            self.characters += line.len();
            self.letters += line
                .bytes()
                .filter(|byte| !byte.is_ascii_whitespace())
                .count();
            // `don't` and `3.14` are one word each, a dash on its own is none.
            self.words += line
                .split_ascii_whitespace()
                .map(count_ascii_words)
                .sum::<usize>();
            return;
        }
        for cluster in line.graphemes(true) {
            self.characters += 1;
            self.letters += usize::from(!cluster.trim().is_empty());
        }
        self.words += line.unicode_words().count();
    }
}

fn count_ascii_words(chunk: &str) -> usize {
    if chunk.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return 1;
    }
    chunk.unicode_words().count()
}

/// What the numbers in a selection add up to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sum {
    pub count: usize,
    pub total: f64,
    pub smallest: f64,
    pub largest: f64,
}

impl Sum {
    /// Takes the first number of each piece, such as the lines of a column.
    /// `None` unless there are at least two.
    pub fn of<'a>(pieces: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let mut sum = Self {
            count: 0,
            total: 0.0,
            smallest: f64::INFINITY,
            largest: f64::NEG_INFINITY,
        };
        for number in pieces.into_iter().filter_map(number_in) {
            sum.count += 1;
            sum.total += number;
            sum.smallest = sum.smallest.min(number);
            sum.largest = sum.largest.max(number);
        }
        (sum.count > 1).then_some(sum)
    }

    pub fn average(&self) -> f64 {
        self.total / self.count as f64
    }
}

/// A number the way people write it: no long tail of digits that only comes
/// from how computers count.
pub fn readable(number: f64) -> String {
    let rounded = format!("{number:.4}");
    let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
    let (sign, digits) = match trimmed.strip_prefix('-') {
        Some(digits) => ("−", digits),
        None => ("", trimmed),
    };
    let (whole, rest) = digits.split_at(digits.find('.').unwrap_or(digits.len()));
    match whole.parse() {
        Ok(whole) => format!("{sign}{}{rest}", crate::editor::grouped(whole)),
        Err(_) => trimmed.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counting() {
        let text = "Don't panic — it's 3.14!\r\n\r\nÉtait 👩‍👧 là\n日本語\n";
        let stats = Stats::of([text]);
        assert_eq!(stats.lines, 5);
        assert_eq!(stats.paragraphs, 2);
        assert_eq!(stats.characters, 24 + 10 + 3);
        assert_eq!(stats.words, 4 + 2 + 3);
        assert_eq!(stats.bytes, text.len());
        assert_eq!(Stats::of([""]).lines, 1);
        // However it is cut into lines, the result is the same.
        assert_eq!(Stats::of(text.split_inclusive('\n')), stats);
    }

    #[test]
    fn adding_up() {
        let sum = Sum::of(["a 1.1", "b 2.2", "none", "c -3"]).unwrap();
        assert_eq!(readable(sum.total), "0.3");
        assert_eq!((sum.count, sum.smallest, sum.largest), (3, -3.0, 2.2));
        assert!(Sum::of(["1"]).is_none());
        assert_eq!(readable(1_234_567.5), "1,234,567.5");
        assert_eq!(readable(-3.0), "−3");
        assert_eq!(readable(1.0 / 3.0), "0.3333");
    }
}
