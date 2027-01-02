//! [`Text`]: the document buffer.
//!
//! A thin, byte-addressed layer over a rope. Everything in OpenPad++ talks about
//! positions as UTF-8 byte offsets; this is the one place that knows how the
//! bytes are stored.
//!
//! Line endings are kept exactly as they were in the file. `\n`, `\r\n` and a
//! lone `\r` each end a line, and a file that mixes them still round-trips byte
//! for byte. The `*_end` and `line` accessors never include the line ending, so
//! most code does not have to care.

use std::{borrow::Cow, fmt, ops::Range};

use ropey::{Rope, RopeBuilder};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

use crate::line_ending::LineEndingCounts;

/// The document buffer. Cloning is O(1), so a background task can take a
/// snapshot and work on it while the user keeps typing.
#[derive(Clone, Default)]
pub struct Text {
    rope: Rope,
}

/// Which way to round an offset that falls inside a character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bias {
    Left,
    Right,
}

/// A zero-based line and a byte column within it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Point {
    pub line: usize,
    pub column: usize,
}

impl Point {
    pub fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }
}

impl Text {
    pub fn new() -> Self {
        Self::default()
    }

    /// Length in bytes.
    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_bytes() == 0
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn len_utf16(&self) -> usize {
        self.rope.len_utf16_cu()
    }

    /// Number of lines. Always at least one; a trailing line ending opens a
    /// final empty line, the way editors number them.
    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn last_line(&self) -> usize {
        self.line_count() - 1
    }

    // ----- lines ---------------------------------------------------------

    /// The line containing `offset`. An offset at a line's ending belongs to
    /// that line.
    pub fn line_of(&self, offset: usize) -> usize {
        self.rope.byte_to_line(offset.min(self.len()))
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_byte(line.min(self.line_count()))
    }

    /// End of the line's content, before its line ending.
    pub fn line_end(&self, line: usize) -> usize {
        let range = self.line_range_with_ending(line);
        range.end - self.ending_len_before(range.start, range.end)
    }

    /// The line's content, without its line ending.
    pub fn line_range(&self, line: usize) -> Range<usize> {
        self.line_start(line)..self.line_end(line)
    }

    /// The line including its line ending.
    pub fn line_range_with_ending(&self, line: usize) -> Range<usize> {
        let start = self.line_start(line);
        let end = if line + 1 < self.line_count() {
            self.line_start(line + 1)
        } else {
            self.len()
        };
        start..end
    }

    /// The line ending itself: `""`, `"\n"`, `"\r\n"` or `"\r"`.
    pub fn line_ending_str(&self, line: usize) -> &'static str {
        let range = self.line_range_with_ending(line);
        match self.ending_len_before(range.start, range.end) {
            0 => "",
            2 => "\r\n",
            _ if self.byte(range.end - 1) == Some(b'\n') => "\n",
            _ => "\r",
        }
    }

    fn ending_len_before(&self, start: usize, end: usize) -> usize {
        if end == start {
            return 0;
        }
        match self.byte(end - 1) {
            Some(b'\n') if end - start >= 2 && self.byte(end - 2) == Some(b'\r') => 2,
            Some(b'\n' | b'\r') => 1,
            _ => 0,
        }
    }

    /// The line's content, without its line ending. Borrows when the line sits
    /// in one chunk of the rope, which is nearly always.
    pub fn line(&self, line: usize) -> Cow<'_, str> {
        self.slice(self.line_range(line))
    }

    /// Iterates over line contents from `first` onwards.
    pub fn lines_from(&self, first: usize) -> impl Iterator<Item = Cow<'_, str>> {
        self.rope
            .lines_at(first.min(self.line_count()))
            .map(|slice| trim_ending(Cow::from(slice)))
    }

    pub fn lines(&self) -> impl Iterator<Item = Cow<'_, str>> {
        self.lines_from(0)
    }

    /// The same as [`Self::lines_from`], with the contents of very long lines
    /// cut off after `limit` bytes or a little less. What is left of a line
    /// comes in pieces, line ending and all.
    pub fn heads_from(
        &self,
        first: usize,
        limit: usize,
    ) -> impl Iterator<Item = (Cow<'_, str>, impl Iterator<Item = &str>)> {
        let lines = self.rope.lines_at(first.min(self.line_count()));
        lines
            .map(move |line| {
                let length = line.len_bytes();
                if length <= limit {
                    return (trim_ending(Cow::from(line)), None);
                }
                let cut = line.char_to_byte(line.byte_to_char(limit));
                let head = trim_ending(Cow::from(line.byte_slice(..cut)));
                (head, Some(line.byte_slice(cut..).chunks()))
            })
            .map(|(head, rest)| (head, rest.into_iter().flatten()))
    }

    /// The content of a line, cut off after about `limit` bytes.
    pub fn line_head(&self, line: usize, limit: usize) -> Cow<'_, str> {
        let range = self.line_range(line);
        let end = range.end.min(range.start + limit);
        self.slice(range.start..self.clip(end, Bias::Left).max(range.start))
    }

    // ----- points --------------------------------------------------------

    pub fn point_of(&self, offset: usize) -> Point {
        let offset = offset.min(self.len());
        let line = self.line_of(offset);
        Point::new(line, offset - self.line_start(line))
    }

    /// The offset of a point, clamped to the document and to a character
    /// boundary.
    pub fn offset_of(&self, point: Point) -> usize {
        if point.line >= self.line_count() {
            return self.len();
        }
        let range = self.line_range(point.line);
        self.clip((range.start + point.column).min(range.end), Bias::Left)
    }

    // ----- content -------------------------------------------------------

    pub fn byte(&self, offset: usize) -> Option<u8> {
        self.rope.get_byte(offset)
    }

    pub fn slice(&self, range: Range<usize>) -> Cow<'_, str> {
        let end = range.end.min(self.len());
        let start = range.start.min(end);
        Cow::from(self.rope.byte_slice(start..end))
    }

    /// The pieces of `range` in order, without copying.
    pub fn chunks(&self, range: Range<usize>) -> impl Iterator<Item = &str> {
        let end = range.end.min(self.len());
        let start = range.start.min(end);
        self.rope.byte_slice(start..end).chunks()
    }

    pub fn char_at(&self, offset: usize) -> Option<char> {
        if offset >= self.len() {
            return None;
        }
        let (chunk, start, ..) = self.rope.chunk_at_byte(offset);
        chunk.get(offset - start..)?.chars().next()
    }

    pub fn char_before(&self, offset: usize) -> Option<char> {
        if offset == 0 || offset > self.len() {
            return None;
        }
        let (chunk, start, ..) = self.rope.chunk_at_byte(offset - 1);
        chunk.get(..offset - start)?.chars().next_back()
    }

    /// Characters from `offset` to the end of the document.
    pub fn chars_from(&self, offset: usize) -> impl Iterator<Item = char> {
        let offset = offset.min(self.len());
        self.rope.chars_at(self.rope.byte_to_char(offset))
    }

    /// Characters backwards from just before `offset`.
    pub fn chars_before(&self, offset: usize) -> impl Iterator<Item = char> {
        let offset = offset.min(self.len());
        let mut chars = self.rope.chars_at(self.rope.byte_to_char(offset));
        std::iter::from_fn(move || chars.prev())
    }

    // ----- boundaries ----------------------------------------------------

    /// How many of each line ending there are.
    pub fn line_endings(&self) -> LineEndingCounts {
        LineEndingCounts::of_chunks(self.chunks(0..self.len()))
    }

    /// The first of the longest lines, by their length in bytes.
    pub fn longest_line(&self) -> usize {
        let (mut longest, mut most) = (0, 0);
        let (mut line, mut length) = (0, 0);
        // Whether everything so far ends with a CR, which a LF may belong to.
        let mut after_cr = false;
        for chunk in self.chunks(0..self.len()) {
            let bytes = chunk.as_bytes();
            let mut from = 0;
            for at in memchr::memchr2_iter(b'\n', b'\r', bytes) {
                let is_cr = bytes[at] == b'\r';
                if after_cr && at == from && !is_cr {
                    after_cr = false;
                } else {
                    length += at - from;
                    if length > most {
                        (longest, most) = (line, length);
                    }
                    line += 1;
                    length = 0;
                    after_cr = is_cr;
                }
                from = at + 1;
            }
            length += bytes.len() - from;
            after_cr &= from == bytes.len();
        }
        if length > most { line } else { longest }
    }

    pub fn is_char_boundary(&self, offset: usize) -> bool {
        match self.byte(offset) {
            Some(byte) => (byte as i8) >= -0x40,
            None => offset == self.len(),
        }
    }

    /// Clamps to the document and rounds to a character boundary. Never lands
    /// between the two halves of a `\r\n`.
    pub fn clip(&self, offset: usize, bias: Bias) -> usize {
        let mut offset = offset.min(self.len());
        while !self.is_char_boundary(offset) {
            match bias {
                Bias::Left => offset -= 1,
                Bias::Right => offset += 1,
            }
        }
        if offset > 0 && self.byte(offset) == Some(b'\n') && self.byte(offset - 1) == Some(b'\r') {
            return match bias {
                Bias::Left => offset - 1,
                Bias::Right => offset + 1,
            };
        }
        offset
    }

    /// The next user-perceived character boundary after `offset`. Emoji
    /// sequences, combining marks and `\r\n` each count as one step.
    pub fn next_grapheme(&self, offset: usize) -> usize {
        let len = self.len();
        if offset >= len {
            return len;
        }
        // Plain ASCII followed by plain ASCII is always a boundary.
        if let (Some(a), Some(b)) = (self.byte(offset), self.byte(offset + 1))
            && a.is_ascii()
            && b.is_ascii()
            && !(a == b'\r' && b == b'\n')
        {
            return offset + 1;
        }
        let mut cursor = GraphemeCursor::new(offset, len, true);
        let (mut chunk, mut start, ..) = self.rope.chunk_at_byte(offset);
        loop {
            match cursor.next_boundary(chunk, start) {
                Ok(next) => return next.unwrap_or(len),
                Err(GraphemeIncomplete::NextChunk) => {
                    (chunk, start, ..) = self.rope.chunk_at_byte(start + chunk.len());
                }
                Err(GraphemeIncomplete::PreContext(at)) => {
                    let (context, context_start, ..) = self.rope.chunk_at_byte(at - 1);
                    cursor.provide_context(&context[..at - context_start], context_start);
                }
                Err(_) => return self.clip(offset + 1, Bias::Right),
            }
        }
    }

    /// The previous user-perceived character boundary before `offset`.
    pub fn prev_grapheme(&self, offset: usize) -> usize {
        let len = self.len();
        let offset = offset.min(len);
        if offset == 0 {
            return 0;
        }
        if let Some(a) = self.byte(offset - 1)
            && a.is_ascii()
            && a != b'\n'
        {
            return offset - 1;
        }
        let mut cursor = GraphemeCursor::new(offset, len, true);
        let (mut chunk, mut start, ..) = self.rope.chunk_at_byte(offset.min(len - 1));
        loop {
            match cursor.prev_boundary(chunk, start) {
                Ok(previous) => return previous.unwrap_or(0),
                Err(GraphemeIncomplete::PrevChunk) => {
                    (chunk, start, ..) = self.rope.chunk_at_byte(start - 1);
                }
                Err(GraphemeIncomplete::PreContext(at)) => {
                    let (context, context_start, ..) = self.rope.chunk_at_byte(at - 1);
                    cursor.provide_context(&context[..at - context_start], context_start);
                }
                Err(_) => return self.clip(offset - 1, Bias::Left),
            }
        }
    }

    // ----- UTF-16, for the operating system's text input -------------------

    pub fn to_utf16(&self, offset: usize) -> usize {
        let offset = self.clip_char(offset);
        self.rope.char_to_utf16_cu(self.rope.byte_to_char(offset))
    }

    pub fn from_utf16(&self, utf16: usize) -> usize {
        let utf16 = utf16.min(self.len_utf16());
        self.rope.char_to_byte(self.rope.utf16_cu_to_char(utf16))
    }

    fn clip_char(&self, offset: usize) -> usize {
        let mut offset = offset.min(self.len());
        while !self.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    // ----- mutation --------------------------------------------------------

    /// Replaces `range` with `text`. Both ends must be character boundaries.
    pub fn replace(&mut self, range: Range<usize>, text: &str) {
        debug_assert!(self.is_char_boundary(range.start) && self.is_char_boundary(range.end));
        let start = self.rope.byte_to_char(range.start);
        if !range.is_empty() {
            let end = self.rope.byte_to_char(range.end);
            self.rope.remove(start..end);
        }
        if !text.is_empty() {
            self.rope.insert(start, text);
        }
    }

    /// Applies many sorted, non-overlapping replacements in a single pass. This
    /// is what makes replacing a million matches take milliseconds.
    pub fn rebuild<'a>(&mut self, edits: impl Iterator<Item = (Range<usize>, &'a str)>) {
        let mut builder = RopeBuilder::new();
        let mut position = 0;
        for (range, text) in edits {
            for chunk in self.chunks(position..range.start) {
                builder.append(chunk);
            }
            builder.append(text);
            position = range.end;
        }
        for chunk in self.chunks(position..self.len()) {
            builder.append(chunk);
        }
        self.rope = builder.finish();
    }
}

fn trim_ending(line: Cow<'_, str>) -> Cow<'_, str> {
    let bytes = line.as_bytes();
    let trim = match bytes {
        [.., b'\r', b'\n'] => 2,
        [.., b'\n' | b'\r'] => 1,
        _ => return line,
    };
    let keep = bytes.len() - trim;
    match line {
        Cow::Borrowed(line) => Cow::Borrowed(&line[..keep]),
        Cow::Owned(mut line) => {
            line.truncate(keep);
            Cow::Owned(line)
        }
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
        }
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::from(text.as_str())
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.rope.chunks().try_for_each(|chunk| f.write_str(chunk))
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.to_string(), f)
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.rope.is_instance(&other.rope) || self.rope == other.rope
    }
}

impl Eq for Text {}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.rope == *other
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.rope == **other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_recognise_every_ending_but_only_real_ones() {
        let text = Text::from("a\nbb\r\nccc\rdddd\u{2028}e\u{b}f");
        assert_eq!(text.line_count(), 4);
        let lines: Vec<_> = text.lines().map(|l| l.into_owned()).collect();
        assert_eq!(lines, ["a", "bb", "ccc", "dddd\u{2028}e\u{b}f"]);
        let endings: Vec<_> = (0..4).map(|l| text.line_ending_str(l)).collect();
        assert_eq!(endings, ["\n", "\r\n", "\r", ""]);
        assert_eq!(text.line_range(1), 2..4);
        assert_eq!(text.line_range_with_ending(1), 2..6);
    }

    #[test]
    fn a_trailing_newline_opens_an_empty_last_line() {
        let text = Text::from("one\n");
        assert_eq!(text.line_count(), 2);
        assert_eq!(text.line(1), "");
        assert_eq!(text.line_range(1), 4..4);
        assert_eq!(Text::new().line_count(), 1);
        assert_eq!(Text::new().line(0), "");
    }

    #[test]
    fn the_longest_line_is_found_in_one_go() {
        let mut rng = crate::testing::Rng::new(11);
        let pieces = ["a", "é", "xyz", "\n", "\r", "\r\n", "😀"];
        for round in 0..300 {
            // Some of them long enough to be stored in many pieces.
            let count = if round % 10 == 0 { 4000 } else { 30 };
            let source: String = (0..rng.below(count)).map(|_| *rng.pick(&pieces)).collect();
            let text = Text::from(source.as_str());
            let length = |line: usize| text.line_range(line).len();
            let most = (0..text.line_count()).map(length).max().unwrap();
            let longest = text.longest_line();
            assert_eq!(length(longest), most, "{source:?}");
            assert!((0..longest).all(|line| length(line) < most));
        }
    }

    #[test]
    fn graphemes_step_over_emoji_combining_marks_and_crlf() {
        // family emoji (zwj sequence), e + combining acute, flag, crlf
        let source = "👨‍👩‍👧e\u{301}🇯🇵\r\nx";
        let text = Text::from(source);
        let mut stops = vec![0];
        while *stops.last().unwrap() < text.len() {
            stops.push(text.next_grapheme(*stops.last().unwrap()));
        }
        assert_eq!(stops, [0, 18, 21, 29, 31, 32]);
        let mut back = vec![text.len()];
        while *back.last().unwrap() > 0 {
            back.push(text.prev_grapheme(*back.last().unwrap()));
        }
        back.reverse();
        assert_eq!(back, stops);
    }

    #[test]
    fn graphemes_survive_chunk_boundaries() {
        // Long enough that the rope splits it into many chunks.
        let source = "ab👩🏽‍🚀e\u{301}".repeat(2000);
        let text = Text::from(source.as_str());
        let mut expected = vec![0];
        expected.extend(
            unicode_segmentation::UnicodeSegmentation::grapheme_indices(source.as_str(), true)
                .map(|(start, g)| start + g.len()),
        );
        let mut position = 0;
        for &stop in &expected[1..] {
            position = text.next_grapheme(position);
            assert_eq!(position, stop);
        }
        for &stop in expected.iter().rev().skip(1) {
            position = text.prev_grapheme(position);
            assert_eq!(position, stop);
        }
    }

    #[test]
    fn clip_rounds_to_characters_and_keeps_crlf_whole() {
        let text = Text::from("é\r\n");
        assert_eq!(text.clip(1, Bias::Left), 0);
        assert_eq!(text.clip(1, Bias::Right), 2);
        assert_eq!(text.clip(3, Bias::Left), 2);
        assert_eq!(text.clip(3, Bias::Right), 4);
        assert_eq!(text.clip(99, Bias::Left), 4);
    }

    #[test]
    fn utf16_offsets_round_trip() {
        let source = "a😀é\n漢字";
        let text = Text::from(source);
        for (offset, _) in source.char_indices() {
            let utf16 = source[..offset].encode_utf16().count();
            assert_eq!(text.to_utf16(offset), utf16);
            assert_eq!(text.from_utf16(utf16), offset);
        }
        assert_eq!(text.to_utf16(text.len()), text.len_utf16());
    }

    #[test]
    fn rebuild_matches_replacing_one_by_one() {
        let source = "the cat sat on the mat with the hat".repeat(50);
        let edits: Vec<_> = source
            .match_indices("the")
            .map(|(at, m)| (at..at + m.len(), if at % 2 == 0 { "THE" } else { "" }))
            .collect();
        let mut one_by_one = Text::from(source.as_str());
        for (range, replacement) in edits.iter().rev() {
            one_by_one.replace(range.clone(), replacement);
        }
        let mut rebuilt = Text::from(source.as_str());
        rebuilt.rebuild(edits.iter().map(|(range, text)| (range.clone(), *text)));
        assert_eq!(rebuilt, one_by_one);
    }

    #[test]
    fn joining_a_split_crlf_changes_the_line_count() {
        let mut text = Text::from("a\rX\nb");
        assert_eq!(text.line_count(), 3);
        text.replace(2..3, "");
        assert_eq!(text, "a\r\nb");
        assert_eq!(text.line_count(), 2);
        assert_eq!(text.line_end(0), 1);
    }
}
