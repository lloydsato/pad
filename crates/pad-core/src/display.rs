//! From lines of text to rows on screen.
//!
//! A *line* is what the file contains; a *row* is what the editor draws. Soft
//! wrapping turns one line into several rows, folding and filtering turn lines
//! into none, and comparing two files adds rows that belong to no line.
//! [`DisplayMap`] converts between the two in both directions, and keeps up
//! with edits by looking only at the lines that changed.

use std::{cell::RefCell, ops::Range, sync::Arc};

use smallvec::SmallVec;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::{
    change::{ChangeSet, LineSpan},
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

/// Lines up the cells of a table without changing its text, by stretching the
/// space after each delimiter.
#[derive(Clone, Debug, PartialEq)]
pub struct Columns {
    pub delimiter: char,
    /// Delimiters between two of these are part of the cell.
    pub quote: Option<char>,
    /// Where the second, third, … cell of every line starts.
    pub starts: Arc<[f32]>,
}

/// Why the text after a [`Piece`] does not simply follow it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Tab,
    /// The cell with this number, counting from 1, starts there.
    Column(usize),
}

/// Part of a row that can be drawn in one go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// Byte range within the row's text. Does not include tabs.
    pub range: Range<usize>,
    /// What comes right after it, unless it is the last one.
    pub stop: Option<Stop>,
}

/// One row on screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub index: usize,
    /// For a filler, the line it is above.
    pub line: usize,
    /// Document offsets of the row's text, without the line ending.
    pub range: Range<usize>,
    /// Where the row's text starts, for continuation rows of a wrapped line.
    pub indent: f32,
    pub is_first: bool,
    pub is_last: bool,
    /// How many lines are folded away behind this row.
    pub folded: usize,
    /// Belongs to no line. It is there so that the lines below it sit next to
    /// their counterparts in another view.
    pub filler: bool,
}

pub struct DisplayMap {
    metrics: Arc<dyn Metrics>,
    tab_size: usize,
    wrap_width: Option<f32>,
    wrap_indent: WrapIndent,
    folds: Vec<Fold>,
    /// Which lines a filter lets through, as lines that have one row or none.
    filter: Option<RowIndex>,
    /// Empty rows above lines, by line. One past the last line puts them at the
    /// end.
    fillers: Vec<(usize, u32)>,
    columns: Option<Columns>,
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
            filter: None,
            fillers: Vec::new(),
            columns: None,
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
            self.rebuild(text);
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

    /// Starts over for a different text, dropping everything that was tied to
    /// its lines.
    pub fn reset(&mut self, text: &Text) {
        self.folds.clear();
        self.filter = None;
        self.fillers.clear();
        self.rebuild(text);
    }

    /// Follows an edit. `text` is the document after the change.
    pub fn apply_change(&mut self, text: &Text, changes: &ChangeSet) {
        if changes.is_empty() {
            return;
        }
        let spans = changes.spans();
        self.cache.borrow_mut().clear();
        for (line, _) in &mut self.fillers {
            *line = changes.map_line(*line);
        }

        let mut opened = Vec::new();
        self.folds.retain_mut(|fold| {
            let hidden = fold.first + 1..fold.last + 1;
            let moved = Fold {
                first: changes.map_line(fold.first),
                last: changes.map_line(fold.last),
            };
            let next = spans.partition_point(|span| span.old.end <= hidden.start);
            if spans
                .get(next)
                .is_some_and(|span| span.old.start < hidden.end)
            {
                // Something inside changed. Hiding the result would be a
                // surprise.
                opened.push(moved);
                return false;
            }
            *fold = moved;
            true
        });

        let stood_in = self.is_empty();
        // An edit the filter would hide stays in view until it is run again.
        if let Some(filter) = &mut self.filter {
            filter.splice_all(spans, |_, lines| vec![1; lines.len()]);
        }

        if spans.len() > REBUILD {
            self.rebuild(text);
            return;
        }
        let mut rows = std::mem::take(&mut self.rows);
        rows.splice_all(spans, |_, lines| {
            lines.map(|line| self.count_for(text, line)).collect()
        });
        self.rows = rows;
        for fold in opened {
            self.recount(text, fold.first..fold.last + 1);
        }
        if stood_in {
            self.recount(text, 0..1);
        }
    }

    // ----- filtering ---------------------------------------------------------

    /// Shows only the given lines, sorted ranges that do not overlap. Folds do
    /// not hide anything meanwhile. There is always at least one row, so if no
    /// line is let through, the first is there anyway: see [`Self::is_empty`].
    pub fn set_filter(&mut self, text: &Text, shown: Option<&[Range<usize>]>) {
        if shown.is_none() && self.filter.is_none() {
            return;
        }
        self.filter = shown.map(|shown| {
            let mut counts = vec![0; text.line_count()];
            for range in shown {
                counts[range.start..range.end.min(text.line_count())].fill(1);
            }
            RowIndex::from_counts(&counts)
        });
        self.rebuild(text);
    }

    pub fn is_filtered(&self) -> bool {
        self.filter.is_some()
    }

    pub fn is_hidden_by_filter(&self, line: usize) -> bool {
        self.filter
            .as_ref()
            .is_some_and(|filter| filter.count(line) == 0)
    }

    /// How many lines the filter lets through.
    pub fn filtered_lines(&self) -> Option<usize> {
        self.filter.as_ref().map(|filter| filter.total_rows)
    }

    /// Whether a filter hides everything.
    pub fn is_empty(&self) -> bool {
        self.filtered_lines() == Some(0)
    }

    /// The parts of a range that are not filtered out, with their line endings.
    /// What is folded counts as visible: it was put away, not left out.
    pub fn visible_ranges(&self, text: &Text, range: Range<usize>) -> Vec<Range<usize>> {
        let Some(filter) = self.filter.as_ref().filter(|_| !range.is_empty()) else {
            return vec![range];
        };
        let mut ranges: Vec<Range<usize>> = Vec::new();
        let first = text.line_of(range.start);
        let last = text.line_of(range.end);
        // Skips from one shown line to the next instead of asking every line.
        let mut row = filter.row_of_line(first);
        while row < filter.total_rows {
            let (line, _) = filter.line_at_row(row);
            if line > last {
                break;
            }
            let whole = text.line_range_with_ending(line);
            let part = whole.start.max(range.start)..whole.end.min(range.end);
            match ranges.last_mut() {
                Some(previous) if previous.end == part.start => previous.end = part.end,
                _ if part.is_empty() => {}
                _ => ranges.push(part),
            }
            row += 1;
        }
        ranges
    }

    // ----- fillers and columns -------------------------------------------------

    /// Puts empty rows above lines: pairs of line and count, sorted by line.
    pub fn set_fillers(&mut self, text: &Text, fillers: Vec<(usize, u32)>) {
        if self.fillers != fillers {
            self.fillers = fillers;
            self.rebuild(text);
        }
    }

    /// Sets how cells line up. Lines must not wrap meanwhile.
    pub fn set_columns(&mut self, columns: Option<Columns>) {
        self.columns = columns;
    }

    pub fn columns(&self) -> Option<&Columns> {
        self.columns.as_ref()
    }

    fn fillers_above(&self, line: usize) -> u32 {
        match self.fillers.binary_search_by_key(&line, |(line, _)| *line) {
            Ok(index) => self.fillers[index].1,
            Err(_) => 0,
        }
    }

    /// Filler rows above and below a line that is not hidden.
    fn fillers_around(&self, line: usize, line_count: usize) -> (u32, u32) {
        if self.fillers.is_empty() {
            return (0, 0);
        }
        let below = if line + 1 == line_count {
            self.fillers_above(line_count)
        } else {
            0
        };
        (self.fillers_above(line), below)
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
        (self.filter.is_some() || !self.folds.is_empty()) && self.rows.count(line) == 0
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
        if !self.is_hidden(line) {
            return false;
        }
        if let Some(filter) = &mut self.filter {
            filter.splice(line, 1, &[1]);
            self.recount(text, line..line + 1);
            // The stand-in for an empty result is not needed any more.
            self.recount(text, 0..1);
            return true;
        }
        self.unfold(text, |fold| fold.hides(line))
    }

    // ----- rows ----------------------------------------------------------------

    pub fn row_count(&self) -> usize {
        self.rows.total_rows
    }

    /// The first row of a line, or of whatever stands in for it while it is
    /// hidden.
    pub fn row_of_line(&self, line: usize) -> usize {
        let line = self.visible_line(line);
        self.rows.row_of_line(line) + self.fillers_above(line) as usize
    }

    /// The line itself, or if it is hidden the one it is folded behind or the
    /// closest one above, or failing that below, which a filter lets through.
    pub fn visible_line(&self, line: usize) -> usize {
        let line = line.min(self.rows.total_lines - 1);
        if !self.is_hidden(line) {
            return line;
        }
        let row = self.rows.row_of_line(line);
        self.rows.line_at_row(row.saturating_sub(1)).0
    }

    pub fn row_of(&self, text: &Text, offset: usize) -> usize {
        let line = text.line_of(offset);
        if self.is_hidden(line) {
            let visible = self.visible_line(line);
            if visible > line {
                return self.row_of_line(visible);
            }
            let (_, below) = self.fillers_around(visible, self.rows.total_lines);
            let end = self.rows.row_of_line(visible) + self.rows.count(visible) as usize;
            return end - below as usize - 1;
        }
        let first = self.row_of_line(line);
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
        let line_count = self.rows.total_lines;
        let (mut line, mut inside) = self.rows.line_at_row(range.start);
        let mut index = range.start;
        while index < end {
            let count = self.rows.count(line) as usize;
            if count == 0 {
                // A filter can hide a great many lines in a row.
                line = self.rows.line_at_row(index).0;
                continue;
            }
            let content = text.line_range(line);
            let breaks = self.breaks(text, line);
            let (above, below) = self.fillers_around(line, line_count);
            let (above, below) = (above as usize, below as usize);
            let folded = match self.fold_at(line) {
                Some(fold) if self.filter.is_none() => fold.last - fold.first,
                _ => 0,
            };
            while inside < count && index < end {
                let filler = inside < above || inside >= count - below;
                let sub_row = inside.wrapping_sub(above);
                rows.push(if filler {
                    Row {
                        index,
                        line: if inside < above { line } else { line_count },
                        range: content.start..content.start,
                        indent: 0.0,
                        is_first: false,
                        is_last: false,
                        folded: 0,
                        filler,
                    }
                } else {
                    let start = match sub_row {
                        0 => 0,
                        _ => breaks.starts[sub_row - 1],
                    };
                    let stop = breaks.starts.get(sub_row).copied();
                    let is_last = stop.is_none();
                    Row {
                        index,
                        line,
                        range: content.start + start..content.start + stop.unwrap_or(content.len()),
                        indent: if sub_row == 0 { 0.0 } else { breaks.indent },
                        is_first: sub_row == 0,
                        is_last,
                        folded: if is_last { folded } else { 0 },
                        filler,
                    }
                });
                inside += 1;
                index += 1;
            }
            inside = 0;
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
        if let Some(width) = self.uniform_width(&content) {
            let cells = (x - row.indent) / width;
            let cells = if bias == Bias::Left {
                cells.floor()
            } else {
                cells.round()
            };
            return row.range.start + (cells.max(0.0) as usize).min(limit);
        }
        let mut walk = Walk::new(self, row.indent);
        for (index, cluster) in content.grapheme_indices(true) {
            let start = walk.x;
            let drawn = walk.step(cluster);
            let edge = if bias == Bias::Left {
                walk.x
            } else {
                start + drawn / 2.0
            };
            if x < edge || index >= limit {
                return row.range.start + index.min(limit);
            }
        }
        row.range.start + limit
    }

    /// The last place a caret can sit on a row. The position after the final
    /// character of a wrapped row is also the start of the next row, so a
    /// wrapped row stops one short, which hides in the space it wrapped at.
    fn caret_limit(&self, row: &Row, content: &str) -> usize {
        if row.is_last || row.filler {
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
        let mut target = from as isize + delta;
        loop {
            if target < 0 {
                let first = self.visible_line(0);
                return (text.line_start(first), goal);
            }
            if target >= self.row_count() as isize {
                let last = self.visible_line(text.last_line());
                return (text.line_end(last), goal);
            }
            let row = self.row(text, target as usize);
            if !row.filler {
                return (self.offset_at(text, &row, goal, Bias::Right), goal);
            }
            target += if delta < 0 { -1 } else { 1 };
        }
    }

    /// The width every character of `content` has, if that is all there is to
    /// know about it.
    fn uniform_width(&self, content: &str) -> Option<f32> {
        self.metrics
            .ascii_width()
            .filter(|_| self.columns.is_none() && content.is_ascii() && !content.contains('\t'))
    }

    /// Where `content` ends when it starts at `x`, which has to be the start of
    /// a row if cells are being lined up.
    pub fn advance(&self, x: f32, content: &str) -> f32 {
        if let Some(width) = self.uniform_width(content) {
            return x + width * content.len() as f32;
        }
        let mut walk = Walk::new(self, x);
        for cluster in content.graphemes(true) {
            walk.step(cluster);
        }
        walk.x
    }

    /// Cuts a row's text wherever the next part does not simply follow.
    pub fn pieces(&self, content: &str) -> SmallVec<[Piece; 4]> {
        let mut pieces = SmallVec::new();
        let mut start = 0;
        let mut cells = Cells::default();
        for (index, c) in content.char_indices() {
            let stop = cells.stop(self.columns.as_ref(), c);
            let Some(stop) = stop else {
                continue;
            };
            let after = index + c.len_utf8();
            pieces.push(Piece {
                range: start..if c == '\t' { index } else { after },
                stop: Some(stop),
            });
            start = after;
        }
        pieces.push(Piece {
            range: start..content.len(),
            stop: None,
        });
        pieces
    }

    /// Where text continues after a stop that was reached at `x`.
    pub fn after_stop(&self, stop: Stop, x: f32) -> f32 {
        if let (Stop::Column(cell), Some(columns)) = (stop, &self.columns)
            && let Some(&start) = columns.starts.get(cell - 1)
            && start > x
        {
            return start;
        }
        if matches!(stop, Stop::Column(_)) && self.columns_split_at('\t').is_none() {
            return x;
        }
        let tab = self.tab_size as f32 * self.metrics.width(" ");
        // A hair of tolerance keeps a tab that starts exactly on a stop from
        // being swallowed by rounding.
        (((x + 0.01) / tab).floor() + 1.0) * tab
    }

    fn columns_split_at(&self, delimiter: char) -> Option<&Columns> {
        self.columns
            .as_ref()
            .filter(|columns| columns.delimiter == delimiter)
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
        let hidden = match &self.filter {
            Some(filter) => filter.count(line) == 0,
            None => self.folds.iter().any(|fold| fold.hides(line)),
        };
        if hidden && !self.stands_in(line) {
            return 0;
        }
        let content = match self.wrap_width {
            Some(_) => text.line(line),
            None => "".into(),
        };
        self.count_shown(&content, line, text.line_count())
    }

    /// Whether a line is shown only because a filter would leave nothing.
    fn stands_in(&self, line: usize) -> bool {
        line == 0 && self.is_empty()
    }

    fn count_shown(&self, content: &str, line: usize, line_count: usize) -> u32 {
        let (above, below) = self.fillers_around(line, line_count);
        let rows = match self.wrap_width {
            None => 1,
            Some(_) => self.break_line(content).starts.len() as u32 + 1,
        };
        above + rows + below
    }

    /// Works everything out again.
    fn rebuild(&mut self, text: &Text) {
        self.rows = RowIndex::uniform(text.line_count());
        let plain = self.wrap_width.is_none()
            && self.folds.is_empty()
            && self.filter.is_none()
            && self.fillers.is_empty();
        if plain {
            self.cache.borrow_mut().clear();
        } else {
            self.recount(text, 0..text.line_count());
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
        let line_count = text.line_count();
        let mut contents = text.lines_from(lines.start);
        let mut counts = Vec::with_capacity(lines.len());
        for line in lines.clone() {
            // Reading the text is the slow part, and only wrapping needs it.
            let content = match self.wrap_width {
                Some(_) => contents.next().unwrap_or_default(),
                None => "".into(),
            };
            let hidden = match &self.filter {
                Some(filter) => filter.count(line) == 0,
                None => line < hidden_until,
            };
            counts.push(if hidden && !self.stands_in(line) {
                0
            } else {
                self.count_shown(&content, line, line_count)
            });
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
            let width = match cluster {
                "\t" => self.after_stop(Stop::Tab, x) - x,
                _ => self.metrics.width(cluster),
            };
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

/// Steps through a row's text, keeping track of how far along it is.
struct Walk<'a> {
    map: &'a DisplayMap,
    x: f32,
    cells: Cells,
}

impl<'a> Walk<'a> {
    fn new(map: &'a DisplayMap, x: f32) -> Self {
        Self {
            map,
            x,
            cells: Cells::default(),
        }
    }

    /// Moves past a character and returns how wide the visible part of it is.
    fn step(&mut self, cluster: &str) -> f32 {
        let stop = match cluster.chars().next() {
            Some(c) => self.cells.stop(self.map.columns.as_ref(), c),
            None => None,
        };
        if cluster == "\t" {
            let start = self.x;
            self.x = self.map.after_stop(stop.unwrap_or(Stop::Tab), start);
            return self.x - start;
        }
        let drawn = self.map.metrics.width(cluster);
        self.x += drawn;
        if let Some(stop) = stop {
            self.x = self.map.after_stop(stop, self.x);
        }
        drawn
    }
}

/// Keeps count of the cells on a line of a table.
#[derive(Default)]
struct Cells {
    passed: usize,
    quoted: bool,
}

impl Cells {
    /// Whether something other than the next character follows `c`.
    fn stop(&mut self, columns: Option<&Columns>, c: char) -> Option<Stop> {
        if let Some(columns) = columns {
            if Some(c) == columns.quote {
                self.quoted = !self.quoted;
            } else if c == columns.delimiter && !self.quoted {
                self.passed += 1;
                return Some(Stop::Column(self.passed));
            }
        }
        (c == '\t').then_some(Stop::Tab)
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
#[derive(Clone, Debug, Default)]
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

/// With more edits than this in one go, starting over is quicker.
const REBUILD: usize = 64;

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

    fn from_counts(counts: &[u32]) -> Self {
        let blocks: Vec<Block> = counts.chunks(BLOCK).map(Block::new).collect();
        Self {
            total_lines: counts.len(),
            total_rows: blocks.iter().map(|block| block.rows).sum(),
            blocks,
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

    /// Replaces the lines of every span with the counts `fill` gives for the new
    /// ones.
    fn splice_all(
        &mut self,
        spans: &[LineSpan],
        mut fill: impl FnMut(&LineSpan, Range<usize>) -> Vec<u32>,
    ) {
        if spans.len() <= REBUILD {
            // From the back, so that the lines still to do stay where they are.
            for span in spans.iter().rev() {
                let counts = fill(span, span.new.clone());
                self.splice(span.old.start, span.old.len(), &counts);
            }
            return;
        }
        let mut old = self
            .blocks
            .iter()
            .flat_map(|block| (0..block.lines).map(|line| block.count(line)));
        let mut counts = Vec::with_capacity(self.total_lines);
        let mut line = 0;
        for span in spans {
            counts.extend(old.by_ref().take(span.old.start - line));
            counts.extend(fill(span, span.new.clone()));
            old.by_ref().take(span.old.len()).for_each(drop);
            line = span.old.end;
        }
        counts.extend(old);
        *self = Self::from_counts(&counts);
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

    #[test]
    fn a_filter_leaves_only_its_lines_whatever_is_folded() {
        let (text, mut map) = map("0\n1\n2\n3\n4\n5", None);
        map.fold(&text, [Fold { first: 1, last: 4 }]);
        map.set_filter(&text, Some(&[2..4, 5..6]));
        assert_eq!(shown(&text, &map), ["2", "3", "5"]);
        assert_eq!(map.filtered_lines(), Some(3));
        // Hidden lines stand on the closest shown one above, or else below.
        assert_eq!(map.row_of(&text, text.line_start(4)), 1);
        assert_eq!(map.row_of(&text, 0), 0);
        assert_eq!(map.visible_line(0), 2);
        let parts = map.visible_ranges(&text, 0..text.len());
        assert_eq!(parts, [4..8, 10..11]);
        assert_eq!(map.visible_ranges(&text, 5..11), [5..8, 10..11]);
        assert!(map.reveal(&text, 0));
        assert_eq!(shown(&text, &map), ["0", "2", "3", "5"]);
        map.set_filter(&text, None);
        assert_eq!(shown(&text, &map), ["0", "1", "5"]);
    }

    #[test]
    fn a_filter_without_a_match_still_has_somewhere_to_stand() {
        let (mut text, mut map) = map("a\nb\nc", None);
        map.set_filter(&text, Some(&[]));
        assert!(map.is_empty());
        assert_eq!(map.row_count(), 1);
        assert_eq!(map.row_of(&text, 4), 0);
        assert_eq!(map.move_rows(&text, 4, None, 1).0, 1);
        assert!(map.visible_ranges(&text, 0..5).is_empty());
        // What is typed stays in view, and the stand-in goes away.
        let (_, changes) = Transaction::single(2..3, "B").apply(&mut text);
        map.apply_change(&text, &changes);
        assert_eq!(shown(&text, &map), ["B"]);
    }

    #[test]
    fn fillers_take_up_rows_but_cannot_be_entered() {
        let (text, mut map) = map("a\nb\nc", None);
        map.set_fillers(&text, vec![(0, 1), (2, 2), (3, 1)]);
        assert_eq!(shown(&text, &map), ["", "a", "b", "", "", "c", ""]);
        let fillers: Vec<_> = map
            .rows(&text, 0..7)
            .iter()
            .map(|row| (row.filler, row.line))
            .collect();
        assert_eq!(
            fillers,
            [
                (true, 0),
                (false, 0),
                (false, 1),
                (true, 2),
                (true, 2),
                (false, 2),
                (true, 3)
            ]
        );
        assert_eq!(map.row_of(&text, 0), 1);
        assert_eq!(map.row_of_line(2), 5);
        assert_eq!(map.move_rows(&text, 2, None, 1).0, 4);
        assert_eq!(map.move_rows(&text, 4, None, -1).0, 2);
        assert_eq!(map.move_rows(&text, 0, None, -1).0, 0);
        assert_eq!(map.move_rows(&text, 4, None, 1).0, 5);
    }

    #[test]
    fn cells_line_up_without_touching_the_text() {
        let (text, mut map) = map("id,name,x\n1,\"a,b\",y\n1000,c,z", None);
        map.set_columns(Some(Columns {
            delimiter: ',',
            quote: Some('"'),
            starts: [6.0, 14.0].into(),
        }));
        let start_of = |line: usize, cell: &str| {
            let content = text.line(line);
            map.x_of(&text, text.line_start(line) + content.find(cell).unwrap())
        };
        assert_eq!(start_of(0, "name"), 6.0);
        assert_eq!(start_of(1, "\"a"), 6.0);
        assert_eq!(start_of(2, "c"), 6.0);
        assert_eq!(start_of(1, "y"), 14.0);
        // The comma stays with its cell; only the space after it grows.
        assert_eq!(start_of(1, ",\"a"), 1.0);
        let row = map.row(&text, 1);
        let at = text.line_start(1);
        assert_eq!(map.offset_at(&text, &row, 1.2, Bias::Right), at + 1);
        assert_eq!(map.offset_at(&text, &row, 1.8, Bias::Right), at + 2);
        assert_eq!(map.offset_at(&text, &row, 5.0, Bias::Right), at + 2);
        let pieces: Vec<_> = map
            .pieces(&text.line(1))
            .iter()
            .map(|piece| text.line(1)[piece.range.clone()].to_owned())
            .collect();
        assert_eq!(pieces, ["1,", "\"a,b\",", "y"]);
    }

    #[test]
    fn far_apart_edits_leave_what_is_between_them_folded() {
        let (mut text, mut map) = map("0\n1\n2\n3\n4\n5", None);
        map.fold(&text, [Fold { first: 1, last: 3 }]);
        let last = text.len();
        let edits = vec![Edit::insert(0, "x\n"), Edit::insert(last, "!")];
        let (_, changes) = Transaction::new(edits).apply(&mut text);
        map.apply_change(&text, &changes);
        assert_eq!(map.folds(), [Fold { first: 2, last: 4 }]);
        assert_eq!(shown(&text, &map), ["x", "0", "1", "4", "5!"]);
    }

    /// After any sequence of random edits, folds and filters, the incremental
    /// map must equal one built from scratch.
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
            let source: String = (0..rng.below(300)).map(|_| *rng.pick(&words)).collect();
            let width = [None, Some(8.0), Some(21.0)][round % 3];
            let (mut text, mut map) = map(&source, width);
            // Which lines the filter shows, followed by hand.
            let mut filter: Option<Vec<bool>> = None;
            for _ in 0..25 {
                if rng.below(4) == 0 && text.line_count() > 3 {
                    let first = rng.below(text.line_count() - 2);
                    let last = first + 1 + rng.below(4);
                    map.fold(&text, [Fold { first, last }]);
                }
                if rng.below(8) == 0 {
                    filter = (rng.below(3) > 0)
                        .then(|| (0..text.line_count()).map(|_| rng.below(3) == 0).collect());
                    map.set_filter(&text, filter.as_deref().map(ranges).as_deref());
                }
                if rng.below(8) == 0 {
                    let line = rng.below(text.line_count() + 1);
                    map.set_fillers(&text, vec![(line, 1 + rng.below(3) as u32)]);
                }
                let many = if rng.below(10) == 0 { REBUILD * 2 } else { 3 };
                let mut edits = Vec::new();
                let mut position = 0;
                for _ in 0..1 + rng.below(many) {
                    let a = position + rng.below((text.len() - position + 1).min(60));
                    let a = text.clip(a, Bias::Right);
                    let b = text.clip((a + rng.below(12)).min(text.len()), Bias::Right);
                    let insert: String = (0..rng.below(4)).map(|_| *rng.pick(&words)).collect();
                    edits.push(Edit::new(a..b, insert));
                    position = b;
                }
                let (_, changes) = Transaction::new(edits).apply(&mut text);
                map.apply_change(&text, &changes);
                if let Some(shown) = &mut filter {
                    for span in changes.spans().iter().rev() {
                        shown.splice(span.old.clone(), vec![true; span.new.len()]);
                    }
                }

                let mut fresh = DisplayMap::new(&text, Arc::new(CellMetrics), 4);
                fresh.configure(&text, None, 4, width, WrapIndent::Aligned);
                fresh.fold(&text, map.folds().to_vec());
                fresh.set_filter(&text, filter.as_deref().map(ranges).as_deref());
                fresh.set_fillers(&text, map.fillers.clone());
                assert_eq!(map.folds(), fresh.folds());
                assert_eq!(map.row_count(), fresh.row_count());
                let rows = map.rows(&text, 0..map.row_count());
                assert_eq!(rows, fresh.rows(&text, 0..fresh.row_count()));
                for row in rows.iter().filter(|row| !row.filler) {
                    assert_eq!(map.row_of(&text, row.range.start), row.index);
                    assert_eq!(map.line_at_row(row.index).0, row.line);
                    assert_eq!(map.row(&text, row.index), *row);
                }
                for line in 0..text.line_count() {
                    let row = map.row(&text, map.row_of(&text, text.line_start(line)));
                    assert_eq!(row.line, map.visible_line(line));
                    assert!(!row.filler);
                }
            }
        }
    }

    fn ranges(shown: &[bool]) -> Vec<Range<usize>> {
        (0..shown.len())
            .filter(|&line| shown[line])
            .map(|line| line..line + 1)
            .collect()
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
