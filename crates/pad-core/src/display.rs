//! From lines of text to rows on screen.
//!
//! A *line* is what the file contains; a *row* is what the editor draws. Soft
//! wrapping turns one line into several rows and folding turns several lines
//! into none. [`DisplayMap`] converts between the two in both directions, and
//! keeps up with edits by looking only at the lines that changed.

use std::{cell::RefCell, ops::Range, sync::Arc};

use smallvec::SmallVec;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::{
    change::ChangeSet,
    text::{Bias, Text},
};

/// How wide things are. The UI answers from the real font; tests use cells.
pub trait Metrics: Send + Sync {
    /// Width of one user-perceived character.
    fn width(&self, cluster: &str) -> f32;

    /// The width every printable ASCII character shares, when the font is
    /// monospaced. Lets most lines skip measuring altogether.
    fn ascii_width(&self) -> Option<f32>;
}

/// A terminal-like grid: one cell for most characters, two for wide ones.
#[derive(Clone, Copy, Debug, Default)]
pub struct CellMetrics;

impl Metrics for CellMetrics {
    fn width(&self, cluster: &str) -> f32 {
        cluster.width().min(2) as f32
    }

    fn ascii_width(&self) -> Option<f32> {
        Some(1.0)
    }
}

/// Where the rows after the first one start when a line wraps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WrapIndent {
    /// At the left edge.
    None,
    /// Under the first character of the line, so indented code stays readable.
    #[default]
    Aligned,
}

/// A collapsed region: `first` stays visible, the lines after it up to and
/// including `last` are hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fold {
    pub first: usize,
    pub last: usize,
}

impl Fold {
    pub fn hides(&self, line: usize) -> bool {
        self.first < line && line <= self.last
    }
}

/// One row on screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub index: usize,
    pub line: usize,
    /// Document offsets of the row's text, without the line ending.
    pub range: Range<usize>,
    /// Where the row's text starts, for continuation rows of a wrapped line.
    pub indent: f32,
    pub is_first: bool,
    pub is_last: bool,
    /// How many lines are folded away behind this row.
    pub folded: usize,
}

pub struct DisplayMap {
    metrics: Arc<dyn Metrics>,
    tab_size: usize,
    wrap_width: Option<f32>,
    wrap_indent: WrapIndent,
    folds: Vec<Fold>,
    rows: RowIndex,
    /// Break positions of recently used lines.
    cache: RefCell<Vec<(usize, Arc<Breaks>)>>,
}

/// Byte offsets into a line where its second, third, … rows start.
#[derive(Clone, Debug, Default, PartialEq)]
struct Breaks {
    starts: SmallVec<[usize; 4]>,
    indent: f32,
}

impl DisplayMap {
    pub fn new(text: &Text, metrics: Arc<dyn Metrics>, tab_size: usize) -> Self {
        Self {
            metrics,
            tab_size: tab_size.max(1),
            wrap_width: None,
            wrap_indent: WrapIndent::default(),
            folds: Vec::new(),
            rows: RowIndex::uniform(text.line_count()),
            cache: RefCell::default(),
        }
    }

    // ----- configuration ---------------------------------------------------

    /// Changes anything that affects where lines wrap. Returns whether rows
    /// moved.
    pub fn configure(
        &mut self,
        text: &Text,
        metrics: Option<Arc<dyn Metrics>>,
        tab_size: usize,
        wrap_width: Option<f32>,
        wrap_indent: WrapIndent,
    ) -> bool {
        let tab_size = tab_size.max(1);
        let unchanged = metrics.is_none()
            && self.tab_size == tab_size
            && self.wrap_width == wrap_width
            && self.wrap_indent == wrap_indent;
        if unchanged {
            return false;
        }
        let was_wrapped = self.wrap_width.is_some();
        if let Some(metrics) = metrics {
            self.metrics = metrics;
        }
        self.tab_size = tab_size;
        self.wrap_width = wrap_width;
        self.wrap_indent = wrap_indent;
        self.cache.borrow_mut().clear();
        if was_wrapped || wrap_width.is_some() {
            self.recount(text, 0..text.line_count());
        }
        true
    }

    pub fn is_wrapped(&self) -> bool {
        self.wrap_width.is_some()
    }

    pub fn tab_size(&self) -> usize {
        self.tab_size
    }

    pub fn metrics(&self) -> &Arc<dyn Metrics> {
        &self.metrics
    }

    /// Starts over for a different text, dropping all folds.
    pub fn reset(&mut self, text: &Text) {
        self.folds.clear();
        self.cache.borrow_mut().clear();
        self.rows = RowIndex::uniform(text.line_count());
        if self.wrap_width.is_some() {
            self.recount(text, 0..text.line_count());
        }
    }

    /// Follows an edit. `text` is the document after the change.
    pub fn apply_change(&mut self, text: &Text, changes: &ChangeSet) {
        if changes.is_empty() {
            return;
        }
        let lines = changes.lines();
        self.cache.borrow_mut().clear();
        let mut opened = Vec::new();
        self.folds.retain_mut(|fold| {
            if fold.last < lines.first {
                return true;
            }
            if fold.first >= lines.old_last {
                // Only the visible header line was touched, or nothing was.
                fold.first = fold.first.strict_add_signed(lines.delta());
                fold.last = fold.last.strict_add_signed(lines.delta());
                return true;
            }
            // Something inside changed. Hiding the result would be a surprise.
            opened.push(*fold);
            false
        });

        let first = lines.first;
        let counts: Vec<u32> = (first..=lines.new_last)
            .map(|line| self.count_for(text, line))
            .collect();
        self.rows.splice(first, lines.old_last - first + 1, &counts);
        for fold in opened {
            let last = if fold.last >= lines.old_last {
                fold.last.strict_add_signed(lines.delta())
            } else {
                lines.new_last
            };
            self.recount(text, fold.first.min(first)..last + 1);
        }
    }

    // ----- folding -----------------------------------------------------------

    pub fn folds(&self) -> &[Fold] {
        &self.folds
    }

    /// The fold whose visible line is `line`.
    pub fn fold_at(&self, line: usize) -> Option<Fold> {
        let start = self.folds.partition_point(|fold| fold.first < line);
        self.folds[start..]
            .iter()
            .take_while(|fold| fold.first == line)
            .max_by_key(|fold| fold.last)
            .copied()
    }

    pub fn is_hidden(&self, line: usize) -> bool {
        !self.folds.is_empty() && self.rows.count(line) == 0
    }

    pub fn fold(&mut self, text: &Text, folds: impl IntoIterator<Item = Fold>) {
        let last_line = text.last_line();
        let mut touched: Option<Range<usize>> = None;
        for mut fold in folds {
            fold.last = fold.last.min(last_line);
            if fold.last <= fold.first || self.folds.contains(&fold) {
                continue;
            }
            self.folds.push(fold);
            touched = Some(match touched {
                Some(range) => range.start.min(fold.first)..range.end.max(fold.last + 1),
                None => fold.first..fold.last + 1,
            });
        }
        if let Some(range) = touched {
            self.folds.sort_unstable();
            self.recount(text, range);
        }
    }

    /// Removes folds matching `remove`. Returns whether any did.
    pub fn unfold(&mut self, text: &Text, mut remove: impl FnMut(&Fold) -> bool) -> bool {
        let mut touched: Option<Range<usize>> = None;
        self.folds.retain(|fold| {
            if !remove(fold) {
                return true;
            }
            touched = Some(match touched.take() {
                Some(range) => range.start.min(fold.first)..range.end.max(fold.last + 1),
                None => fold.first..fold.last + 1,
            });
            false
        });
        match touched {
            Some(range) => {
                self.recount(text, range);
                true
            }
            None => false,
        }
    }

    /// Opens whatever is hiding `line`.
    pub fn reveal(&mut self, text: &Text, line: usize) -> bool {
        self.is_hidden(line) && self.unfold(text, |fold| fold.hides(line))
    }

    // ----- rows ----------------------------------------------------------------

    pub fn row_count(&self) -> usize {
        self.rows.total_rows
    }

    /// The first row of a line, or of the fold that hides it.
    pub fn row_of_line(&self, line: usize) -> usize {
        let line = self.visible_line(line);
        self.rows.row_of_line(line)
    }

    fn visible_line(&self, line: usize) -> usize {
        let mut line = line.min(self.rows.total_lines - 1);
        while self.is_hidden(line) {
            match self.folds.iter().find(|fold| fold.hides(line)) {
                Some(fold) => line = fold.first,
                None => break,
            }
        }
        line
    }

    pub fn row_of(&self, text: &Text, offset: usize) -> usize {
        let line = text.line_of(offset);
        if self.is_hidden(line) {
            let header = self.visible_line(line);
            return self.rows.row_of_line(header) + self.rows.count(header) as usize - 1;
        }
        let first = self.rows.row_of_line(line);
        if self.wrap_width.is_none() {
            return first;
        }
        let column = offset - text.line_start(line);
        let breaks = self.breaks(text, line);
        first + breaks.starts.partition_point(|&start| start <= column)
    }

    /// The line and sub-row at a row index, clamped to the document.
    pub fn line_at_row(&self, row: usize) -> (usize, usize) {
        self.rows.line_at_row(row.min(self.row_count() - 1))
    }

    /// The rows in `range`, ready to draw.
    pub fn rows(&self, text: &Text, range: Range<usize>) -> Vec<Row> {
        let end = range.end.min(self.row_count());
        let mut rows = Vec::with_capacity(end.saturating_sub(range.start));
        if range.start >= end {
            return rows;
        }
        let (mut line, mut sub_row) = self.rows.line_at_row(range.start);
        let mut index = range.start;
        while index < end {
            let count = self.rows.count(line) as usize;
            if count == 0 {
                line += 1;
                continue;
            }
            let content = text.line_range(line);
            let breaks = self.breaks(text, line);
            let folded = self.fold_at(line).map_or(0, |fold| fold.last - fold.first);
            while sub_row < count && index < end {
                let start = match sub_row {
                    0 => 0,
                    _ => breaks.starts[sub_row - 1],
                };
                let stop = breaks.starts.get(sub_row).copied().unwrap_or(content.len());
                let is_last = sub_row + 1 == count;
                rows.push(Row {
                    index,
                    line,
                    range: content.start + start..content.start + stop,
                    indent: if sub_row == 0 { 0.0 } else { breaks.indent },
                    is_first: sub_row == 0,
                    is_last,
                    folded: if is_last { folded } else { 0 },
                });
                sub_row += 1;
                index += 1;
            }
            sub_row = 0;
            line += 1;
        }
        rows
    }

    pub fn row(&self, text: &Text, index: usize) -> Row {
        let index = index.min(self.row_count() - 1);
        self.rows(text, index..index + 1)
            .pop()
            .expect("a clamped row index always exists")
    }

    // ----- horizontal positions --------------------------------------------------

    /// Distance from the left edge of the text to `offset`, on its own row.
    pub fn x_of(&self, text: &Text, offset: usize) -> f32 {
        let row = self.row(text, self.row_of(text, offset));
        self.x_in_row(text, &row, offset)
    }

    pub fn x_in_row(&self, text: &Text, row: &Row, offset: usize) -> f32 {
        let offset = offset.clamp(row.range.start, row.range.end);
        self.advance(row.indent, &text.slice(row.range.start..offset))
    }

    /// The offset nearest to `x` on a row. With `Bias::Left` it is the
    /// character `x` is inside of instead, which is what hovering wants.
    pub fn offset_at(&self, text: &Text, row: &Row, x: f32, bias: Bias) -> usize {
        let content = text.slice(row.range.clone());
        let limit = self.caret_limit(row, &content);
        if let Some(width) = self.metrics.ascii_width()
            && content.is_ascii()
            && !content.contains('\t')
        {
            let cells = (x - row.indent) / width;
            let cells = if bias == Bias::Left {
                cells.floor()
            } else {
                cells.round()
            };
            return row.range.start + (cells.max(0.0) as usize).min(limit);
        }
        let mut position = row.indent;
        for (index, cluster) in content.grapheme_indices(true) {
            let width = self.cluster_width(position, cluster);
            let edge = if bias == Bias::Left {
                width
            } else {
                width / 2.0
            };
            if x < position + edge || index >= limit {
                return row.range.start + index.min(limit);
            }
            position += width;
        }
        row.range.start + limit
    }

    /// The last place a caret can sit on a row. The position after the final
    /// character of a wrapped row is also the start of the next row, so a
    /// wrapped row stops one short, which hides in the space it wrapped at.
    fn caret_limit(&self, row: &Row, content: &str) -> usize {
        if row.is_last {
            return content.len();
        }
        content
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    /// Where the caret goes for "end of row".
    pub fn row_end(&self, text: &Text, row: &Row) -> usize {
        row.range.start + self.caret_limit(row, &text.slice(row.range.clone()))
    }

    /// Moves a position by whole rows, aiming for `goal`. Going past either end
    /// lands on the very start or end of the document, as Mac text views do.
    pub fn move_rows(
        &self,
        text: &Text,
        offset: usize,
        goal: Option<f32>,
        delta: isize,
    ) -> (usize, f32) {
        let from = self.row_of(text, offset);
        let goal = goal.unwrap_or_else(|| {
            let row = self.row(text, from);
            self.x_in_row(text, &row, offset)
        });
        let target = from as isize + delta;
        if target < 0 {
            return (0, goal);
        }
        if target >= self.row_count() as isize {
            return (text.len(), goal);
        }
        let row = self.row(text, target as usize);
        (self.offset_at(text, &row, goal, Bias::Right), goal)
    }

    /// Width of `content` when it starts at `x`. Tabs depend on where they are.
    pub fn advance(&self, x: f32, content: &str) -> f32 {
        if let Some(width) = self.metrics.ascii_width()
            && content.is_ascii()
            && !content.contains('\t')
        {
            return x + width * content.len() as f32;
        }
        content
            .graphemes(true)
            .fold(x, |x, cluster| x + self.cluster_width(x, cluster))
    }

    fn cluster_width(&self, x: f32, cluster: &str) -> f32 {
        if cluster == "\t" {
            let tab = self.tab_size as f32 * self.metrics.width(" ");
            // A hair of tolerance keeps a tab that starts exactly on a stop
            // from being swallowed by rounding.
            let stops = ((x + 0.01) / tab).floor() + 1.0;
            return stops * tab - x;
        }
        self.metrics.width(cluster)
    }

    // ----- wrapping ---------------------------------------------------------------

    fn breaks(&self, text: &Text, line: usize) -> Arc<Breaks> {
        if self.wrap_width.is_none() {
            return Arc::default();
        }
        let mut cache = self.cache.borrow_mut();
        if let Some((_, breaks)) = cache.iter().find(|(cached, _)| *cached == line) {
            return breaks.clone();
        }
        let breaks = Arc::new(self.break_line(&text.line(line)));
        if cache.len() >= 256 {
            cache.drain(..128);
        }
        cache.push((line, breaks.clone()));
        breaks
    }

    fn count_for(&self, text: &Text, line: usize) -> u32 {
        if self.folds.iter().any(|fold| fold.hides(line)) {
            return 0;
        }
        match self.wrap_width {
            None => 1,
            Some(_) => self.break_line(&text.line(line)).starts.len() as u32 + 1,
        }
    }

    fn recount(&mut self, text: &Text, lines: Range<usize>) {
        self.cache.borrow_mut().clear();
        let lines = lines.start..lines.end.min(text.line_count());
        // Folds are sorted by where they start, so one sweep finds every
        // hidden line without rescanning the list.
        let mut hidden_until = self
            .folds
            .iter()
            .take_while(|fold| fold.first < lines.start)
            .map(|fold| fold.last + 1)
            .max()
            .unwrap_or(0);
        let mut next_fold = self.folds.partition_point(|fold| fold.first < lines.start);
        let mut contents = text.lines_from(lines.start);
        let mut counts = Vec::with_capacity(lines.len());
        for line in lines.clone() {
            let content = contents.next().unwrap_or_default();
            if line < hidden_until {
                counts.push(0);
            } else if self.wrap_width.is_none() {
                counts.push(1);
            } else {
                counts.push(self.break_line(&content).starts.len() as u32 + 1);
            }
            while let Some(fold) = self.folds.get(next_fold)
                && fold.first == line
            {
                hidden_until = hidden_until.max(fold.last + 1);
                next_fold += 1;
            }
        }
        drop(contents);
        self.rows.splice(lines.start, lines.len(), &counts);
    }

    fn break_line(&self, line: &str) -> Breaks {
        let Some(limit) = self.wrap_width else {
            return Breaks::default();
        };
        if let Some(width) = self.metrics.ascii_width()
            && line.len() as f32 * width <= limit
            && line.is_ascii()
            && !line.contains('\t')
        {
            return Breaks::default();
        }

        let indent = match self.wrap_indent {
            WrapIndent::None => 0.0,
            WrapIndent::Aligned => {
                let content = line.trim_start_matches([' ', '\t']);
                let width = self.advance(0.0, &line[..line.len() - content.len()]);
                // Deeply indented text still needs room to be read.
                if width <= limit * 0.5 { width } else { 0.0 }
            }
        };

        let mut starts = SmallVec::new();
        let mut row_start = 0;
        let mut x = 0.0;
        // Where this row could end, if the next character does not fit.
        let mut opportunity: Option<usize> = None;
        let mut previous: Option<&str> = None;
        let mut position = 0;
        while let Some(cluster) = line[position..].graphemes(true).next() {
            if let Some(previous) = previous
                && can_break_between(previous, cluster)
            {
                opportunity = Some(position);
            }
            let width = self.cluster_width(x, cluster);
            let hangs = is_blank(cluster) && previous.is_some_and(|p| !is_blank(p));
            if x + width > limit && position > row_start && !hangs {
                let at = opportunity.filter(|&at| at > row_start).unwrap_or(position);
                starts.push(at);
                row_start = at;
                position = at;
                x = indent;
                opportunity = None;
                previous = None;
                continue;
            }
            x += width;
            position += cluster.len();
            previous = Some(cluster);
        }
        Breaks { starts, indent }
    }
}

fn is_blank(cluster: &str) -> bool {
    matches!(cluster, " " | "\t")
}

/// Whether a wrapped line may break between two characters. Deliberately
/// simpler than the full Unicode algorithm: it has to suit code as well as
/// prose.
fn can_break_between(left: &str, right: &str) -> bool {
    let (Some(l), Some(r)) = (left.chars().next_back(), right.chars().next()) else {
        return false;
    };
    if l == ' ' || l == '\t' {
        return r != ' ' && r != '\t';
    }
    if r == ' ' || r == '\t' {
        return false;
    }
    if is_cjk(l) || is_cjk(r) {
        // Closing punctuation never starts a row, opening never ends one.
        return !"、。，．・：；？！゛゜ヽヾゝゞ々ー’”）〕］｝〉》」』】ぁぃぅぇぉっゃゅょァィゥェォッャュョ)]},.:;!?".contains(r)
            && !"‘“（〔［｛〈《「『【([{".contains(l);
    }
    "-/\\,;|&?!)]}>".contains(l) && r.is_alphanumeric()
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{2E80}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FFEF}' | '\u{20000}'..='\u{3FFFF}')
}

/// Row counts per line, in blocks so that an edit in the middle of a huge file
/// moves a few kilobytes instead of everything after it.
#[derive(Clone, Debug)]
struct RowIndex {
    blocks: Vec<Block>,
    total_lines: usize,
    total_rows: usize,
}

#[derive(Clone, Debug)]
struct Block {
    lines: usize,
    rows: usize,
    /// Empty when every line has exactly one row, which is the usual case and
    /// then costs nothing.
    counts: Vec<u32>,
}

const BLOCK: usize = 1024;

impl Block {
    fn new(counts: &[u32]) -> Self {
        let rows = counts.iter().map(|&count| count as usize).sum();
        let plain = counts.iter().all(|&count| count == 1);
        Self {
            lines: counts.len(),
            rows,
            counts: if plain { Vec::new() } else { counts.to_vec() },
        }
    }

    fn count(&self, line: usize) -> u32 {
        self.counts.get(line).copied().unwrap_or(1)
    }
}

impl RowIndex {
    fn uniform(lines: usize) -> Self {
        let blocks = (0..lines.div_ceil(BLOCK))
            .map(|index| {
                let lines = BLOCK.min(lines - index * BLOCK);
                Block {
                    lines,
                    rows: lines,
                    counts: Vec::new(),
                }
            })
            .collect();
        Self {
            blocks,
            total_lines: lines,
            total_rows: lines,
        }
    }

    /// The block holding `line`, with the line and row it starts at.
    fn find_line(&self, line: usize) -> (usize, usize, usize) {
        let (mut first_line, mut first_row) = (0, 0);
        for (index, block) in self.blocks.iter().enumerate() {
            if line < first_line + block.lines {
                return (index, first_line, first_row);
            }
            first_line += block.lines;
            first_row += block.rows;
        }
        (self.blocks.len(), first_line, first_row)
    }

    fn count(&self, line: usize) -> u32 {
        let (index, first_line, _) = self.find_line(line);
        self.blocks
            .get(index)
            .map_or(1, |block| block.count(line - first_line))
    }

    fn row_of_line(&self, line: usize) -> usize {
        let (index, first_line, first_row) = self.find_line(line);
        let Some(block) = self.blocks.get(index) else {
            return first_row;
        };
        let inside = line - first_line;
        if block.counts.is_empty() {
            return first_row + inside;
        }
        let before: usize = block.counts[..inside].iter().map(|&c| c as usize).sum();
        first_row + before
    }

    fn line_at_row(&self, row: usize) -> (usize, usize) {
        let (mut first_line, mut first_row) = (0, 0);
        for block in &self.blocks {
            if row < first_row + block.rows {
                let mut inside = row - first_row;
                if block.counts.is_empty() {
                    return (first_line + inside, 0);
                }
                for (line, &count) in block.counts.iter().enumerate() {
                    if inside < count as usize {
                        return (first_line + line, inside);
                    }
                    inside -= count as usize;
                }
            }
            first_line += block.lines;
            first_row += block.rows;
        }
        (self.total_lines.saturating_sub(1), 0)
    }

    fn splice(&mut self, first: usize, remove: usize, insert: &[u32]) {
        let (start, start_line, _) = self.find_line(first);
        let mut end = start;
        let mut end_line = start_line;
        while end < self.blocks.len() && end_line < first + remove {
            end_line += self.blocks[end].lines;
            end += 1;
        }
        // Inserting at the very end of the last block still needs a block.
        if start == end && end < self.blocks.len() {
            end_line += self.blocks[end].lines;
            end += 1;
        }

        let old: Vec<u32> = self.blocks[start..end]
            .iter()
            .flat_map(|block| (0..block.lines).map(|line| block.count(line)))
            .collect();
        let (head, tail) = (first - start_line, end_line - (first + remove));
        let mut counts = Vec::with_capacity(head + insert.len() + tail);
        counts.extend_from_slice(&old[..head]);
        counts.extend_from_slice(insert);
        counts.extend_from_slice(&old[old.len() - tail..]);

        let blocks: Vec<Block> = counts.chunks(BLOCK).map(Block::new).collect();
        self.blocks.splice(start..end, blocks);
        self.total_lines = self.total_lines - remove + insert.len();
        self.total_rows = self.blocks.iter().map(|block| block.rows).sum();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        change::{Edit, Transaction},
        testing::Rng,
    };

    fn map(source: &str, width: Option<f32>) -> (Text, DisplayMap) {
        let text = Text::from(source);
        let mut map = DisplayMap::new(&text, Arc::new(CellMetrics), 4);
        map.configure(&text, None, 4, width, WrapIndent::Aligned);
        (text, map)
    }

    fn shown(text: &Text, map: &DisplayMap) -> Vec<String> {
        map.rows(text, 0..map.row_count())
            .iter()
            .map(|row| {
                format!(
                    "{}{}",
                    " ".repeat(row.indent as usize),
                    text.slice(row.range.clone())
                )
            })
            .collect()
    }

    #[test]
    fn wraps_at_words_and_aligns_continuations() {
        let (text, map) = map("  the quick brown fox jumps\nshort", Some(14.0));
        assert_eq!(
            shown(&text, &map),
            ["  the quick ", "  brown fox ", "  jumps", "short"]
        );
    }

    #[test]
    fn breaks_inside_a_word_only_when_it_has_to() {
        let (text, map) = map("aaaaaaaaaaaa bb", Some(5.0));
        assert_eq!(shown(&text, &map), ["aaaaa", "aaaaa", "aa bb"]);
    }

    #[test]
    fn wide_characters_take_two_cells_and_respect_kinsoku() {
        let (text, map) = map("日本語、テスト。", Some(6.0));
        assert_eq!(shown(&text, &map), ["日本", "語、テ", "スト。"]);
    }

    #[test]
    fn tabs_reach_the_next_stop() {
        let (text, map) = map("a\tb\t\tc", None);
        assert_eq!(map.x_of(&text, 2), 4.0);
        assert_eq!(map.x_of(&text, 3), 5.0);
        assert_eq!(map.x_of(&text, 4), 8.0);
        assert_eq!(map.x_of(&text, 5), 12.0);
        let row = map.row(&text, 0);
        assert_eq!(map.offset_at(&text, &row, 4.4, Bias::Right), 2);
        assert_eq!(map.offset_at(&text, &row, 6.0, Bias::Left), 3);
        assert_eq!(map.offset_at(&text, &row, 99.0, Bias::Right), 6);
    }

    #[test]
    fn a_caret_at_a_wrap_point_belongs_to_the_next_row() {
        let (text, map) = map("hello world again", Some(6.0));
        assert_eq!(shown(&text, &map), ["hello ", "world ", "again"]);
        assert_eq!(map.row_of(&text, 5), 0);
        assert_eq!(map.row_of(&text, 6), 1);
        let first = map.row(&text, 0);
        assert_eq!(map.row_end(&text, &first), 5);
        assert_eq!(map.offset_at(&text, &first, 50.0, Bias::Right), 5);
    }

    #[test]
    fn folding_hides_lines_and_nests() {
        let (text, mut map) = map("0\n1\n2\n3\n4\n5", None);
        map.fold(
            &text,
            [Fold { first: 2, last: 3 }, Fold { first: 1, last: 4 }],
        );
        assert_eq!(shown(&text, &map), ["0", "1", "5"]);
        assert_eq!(map.rows(&text, 1..2)[0].folded, 3);
        assert_eq!(map.row_of(&text, text.line_start(3)), 1);
        assert_eq!(map.row_of_line(5), 2);
        assert!(map.unfold(&text, |fold| fold.first == 1));
        assert_eq!(shown(&text, &map), ["0", "1", "2", "4", "5"]);
        assert!(map.reveal(&text, 3));
        assert_eq!(map.row_count(), 6);
        assert!(!map.reveal(&text, 3));
    }

    #[test]
    fn folds_move_with_edits_above_and_open_for_edits_inside() {
        let (mut text, mut map) = map("0\n1\n2\n3\n4", None);
        map.fold(&text, [Fold { first: 1, last: 3 }]);
        let (_, changes) = Transaction::new(vec![Edit::insert(0, "x\ny\n")]).apply(&mut text);
        map.apply_change(&text, &changes);
        assert_eq!(map.folds(), [Fold { first: 3, last: 5 }]);
        assert_eq!(shown(&text, &map), ["x", "y", "0", "1", "4"]);

        // Typing on the visible line keeps the fold shut.
        let at = text.line_end(3);
        let (_, changes) = Transaction::new(vec![Edit::insert(at, "!")]).apply(&mut text);
        map.apply_change(&text, &changes);
        assert_eq!(map.row_count(), 5);

        let at = text.line_start(4);
        let (_, changes) = Transaction::new(vec![Edit::insert(at, "?")]).apply(&mut text);
        map.apply_change(&text, &changes);
        assert!(map.folds().is_empty());
        assert_eq!(map.row_count(), 7);
    }

    #[test]
    fn vertical_motion_keeps_its_goal_through_short_lines() {
        let (text, map) = map("abcdef\nx\nabcdef", None);
        let (offset, goal) = map.move_rows(&text, 5, None, 1);
        assert_eq!((offset, goal), (8, 5.0));
        let (offset, goal) = map.move_rows(&text, offset, Some(goal), 1);
        assert_eq!((offset, goal), (14, 5.0));
        assert_eq!(map.move_rows(&text, offset, Some(goal), 1).0, text.len());
        assert_eq!(map.move_rows(&text, 3, None, -1).0, 0);
    }

    /// After any sequence of random edits and folds, the incremental map must
    /// equal one built from scratch.
    #[test]
    fn incremental_updates_match_a_fresh_map() {
        let mut rng = Rng::new(11);
        let words = [
            "foo ",
            "barbaz ",
            "\n",
            "  ",
            "\t",
            "漢字",
            "x",
            "\r\n",
            "long-word/with,breaks ",
        ];
        for round in 0..60 {
            let source: String = (0..rng.below(400)).map(|_| *rng.pick(&words)).collect();
            let width = [None, Some(8.0), Some(21.0)][round % 3];
            let (mut text, mut map) = map(&source, width);
            for _ in 0..25 {
                if rng.below(4) == 0 && text.line_count() > 3 {
                    let first = rng.below(text.line_count() - 2);
                    let last = first + 1 + rng.below(4);
                    map.fold(&text, [Fold { first, last }]);
                }
                let a = text.clip(rng.below(text.len() + 1), Bias::Left);
                let b = text.clip((a + rng.below(12)).min(text.len()), Bias::Right);
                let insert: String = (0..rng.below(4)).map(|_| *rng.pick(&words)).collect();
                let (_, changes) = Transaction::single(a..b, insert).apply(&mut text);
                map.apply_change(&text, &changes);

                let mut fresh = DisplayMap::new(&text, Arc::new(CellMetrics), 4);
                fresh.configure(&text, None, 4, width, WrapIndent::Aligned);
                fresh.fold(&text, map.folds().to_vec());
                assert_eq!(map.folds(), fresh.folds());
                assert_eq!(map.row_count(), fresh.row_count());
                let rows = map.rows(&text, 0..map.row_count());
                assert_eq!(rows, fresh.rows(&text, 0..fresh.row_count()));
                for row in &rows {
                    assert_eq!(map.row_of(&text, row.range.start), row.index);
                    assert_eq!(map.line_at_row(row.index).0, row.line);
                }
            }
        }
    }

    #[test]
    fn a_million_lines_cost_next_to_nothing() {
        let mut index = RowIndex::uniform(1_000_000);
        assert_eq!(index.row_of_line(999_999), 999_999);
        index.splice(500_000, 1, &[3, 0, 2]);
        assert_eq!(index.total_lines, 1_000_002);
        assert_eq!(index.total_rows, 1_000_004);
        assert_eq!(index.line_at_row(500_004), (500_002, 1));
        assert_eq!(index.row_of_line(500_003), 500_005);
    }
}
