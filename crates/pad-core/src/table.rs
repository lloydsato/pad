//! Tables in text: values separated by commas, semicolons, tabs or bars.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::{
    display::{Columns, Metrics},
    text::Text,
};

/// Lines that are looked at to find out how a table is written.
const SAMPLE: usize = 50;
/// A cell may push its neighbours this many characters to the right at most.
/// What is longer sticks out instead of moving everything off the screen.
const WIDEST: f32 = 60.0;
/// Space between columns, in characters.
const GAP: f32 = 2.0;

/// Cuts a line into its cells, without the delimiters.
pub fn cells(line: &str, delimiter: char) -> Vec<Range<usize>> {
    let mut cells = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (index, c) in line.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if c == delimiter && !quoted {
            cells.push(start..index);
            start = index + c.len_utf8();
        }
    }
    cells.push(start..line.len());
    cells
}

/// What separates the cells, if this looks like a table at all: the character
/// that cuts nearly every line into the same number of cells.
pub fn delimiter(text: &Text) -> Option<char> {
    let lines: Vec<String> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(SAMPLE)
        .map(|line| line.into_owned())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut best = None;
    for delimiter in ['\t', ',', ';', '|'] {
        let counts: Vec<usize> = lines
            .iter()
            .map(|line| cells(line, delimiter).len())
            .collect();
        let expected = counts[0];
        if expected < 2 {
            continue;
        }
        let same = counts.iter().filter(|&&count| count == expected).count();
        // Prose has commas too, but never the same number on every line.
        if same * 10 < lines.len() * 8 || (lines.len() == 1 && expected < 3) {
            continue;
        }
        let score = (same, expected);
        if best.is_none_or(|(known, _)| score > known) {
            best = Some((score, delimiter));
        }
    }
    best.map(|(_, delimiter)| delimiter)
}

/// Measures every cell and says where the columns have to start.
pub fn columns(text: &Text, delimiter: char, metrics: &dyn Metrics) -> Columns {
    let cell = metrics.width("0");
    let mut widths: Vec<f32> = Vec::new();
    for line in text.lines() {
        for (index, range) in cells(&line, delimiter).into_iter().enumerate() {
            let width = width(&line[range], metrics) + metrics.width(",");
            if index == widths.len() {
                widths.push(0.0);
            }
            if width <= WIDEST * cell {
                widths[index] = widths[index].max(width);
            }
        }
    }
    let mut x = 0.0;
    let starts = widths
        .iter()
        .take(widths.len().saturating_sub(1))
        .map(|width| {
            x += width + GAP * cell;
            x
        })
        .collect();
    Columns {
        delimiter,
        quote: Some('"'),
        starts,
    }
}

fn width(content: &str, metrics: &dyn Metrics) -> f32 {
    match metrics.ascii_width() {
        Some(width) if content.is_ascii() => width * content.len() as f32,
        _ => content
            .graphemes(true)
            .map(|cluster| metrics.width(cluster))
            .sum(),
    }
}

/// Which column a place is in, counting from zero, and what the first line calls
/// it.
pub fn column_at(text: &Text, offset: usize, delimiter: char) -> (usize, String) {
    let line = text.line_of(offset);
    let within = offset - text.line_start(line);
    let content = text.line(line);
    let column = cells(&content, delimiter)
        .iter()
        .take_while(|cell| cell.end < within)
        .count();
    let first = text.line(0);
    let name = cells(&first, delimiter)
        .get(column)
        .map(|cell| {
            let name = first[cell.clone()].trim();
            let inner = name
                .strip_prefix('"')
                .and_then(|name| name.strip_suffix('"'));
            inner.unwrap_or(name).chars().take(40).collect()
        })
        .unwrap_or_default();
    (column, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::{CellMetrics, DisplayMap};
    use std::sync::Arc;

    #[test]
    fn finds_out_what_separates_cells() {
        let found = |text: &str| delimiter(&Text::from(text));
        assert_eq!(found("a,b,c\n1,2,3\n"), Some(','));
        assert_eq!(found("a;b\n1,5;2,5\n3,5;4\n"), Some(';'));
        assert_eq!(found("a\tb\n1\t2"), Some('\t'));
        assert_eq!(found("name,note\n\"Smith, John\",\"a, b, c\"\n"), Some(','));
        assert_eq!(
            found("Well, this is text.\nNothing else here.\nOr, is, it?"),
            None
        );
        assert_eq!(found("one line, only"), None);
        assert_eq!(found(""), None);
    }

    #[test]
    fn columns_start_after_the_widest_cell() {
        let text = Text::from("id,name,city\n1,Ann,Rome\n200,Bo,Oslo");
        let columns = columns(&text, ',', &CellMetrics);
        // "200," and a gap of two; then "name," and a gap of two.
        assert_eq!(&*columns.starts, [6.0, 13.0]);

        let mut map = DisplayMap::new(&text, Arc::new(CellMetrics), 4);
        map.set_columns(Some(columns));
        for (line, name) in [(0, "name"), (1, "Ann"), (2, "Bo")] {
            let at = text.line_start(line) + text.line(line).find(name).unwrap();
            assert_eq!(map.x_of(&text, at), 6.0, "{name}");
        }
        for (line, city) in [(0, "city"), (1, "Rome"), (2, "Oslo")] {
            let at = text.line_start(line) + text.line(line).find(city).unwrap();
            assert_eq!(map.x_of(&text, at), 13.0, "{city}");
        }
    }

    #[test]
    fn a_very_long_cell_sticks_out() {
        let text = Text::from(format!("a,b\n{},c", "x".repeat(500)));
        assert_eq!(&*columns(&text, ',', &CellMetrics).starts, [4.0]);
    }

    #[test]
    fn names_the_column_of_a_place() {
        let text = Text::from("id,\"full name\",city\n1,Ann,Rome");
        let at = |needle: &str| {
            let offset = text.to_string().find(needle).unwrap();
            column_at(&text, offset, ',')
        };
        assert_eq!(at("1,"), (0, "id".into()));
        assert_eq!(at("Ann"), (1, "full name".into()));
        assert_eq!(at("Rome"), (2, "city".into()));
        // Right before a comma is still in the cell.
        assert_eq!(at(",Rome"), (1, "full name".into()));
    }
}
