//! How wide text is in the font in use.

use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use gpui::{Font, Pixels, TextRun, TextSystem, WindowTextSystem, black};
use openpad_core::{display::Metrics, inspect::sign};
use rustc_hash::FxHashMap;

pub struct FontMetrics {
    text_system: Arc<TextSystem>,
    font: Font,
    size: Pixels,
    ascii: Option<f64>,
    /// The width of a digit, for measuring out space in characters.
    pub cell: f64,
    /// Widths of ASCII characters, which are most of them.
    letters: [OnceLock<f64>; 128],
    /// And of everything else.
    widths: RwLock<FxHashMap<Box<str>, f64>>,
}

impl FontMetrics {
    pub fn new(text_system: Arc<TextSystem>, font: Font, size: Pixels) -> Self {
        let mut metrics = Self {
            text_system,
            font,
            size,
            ascii: None,
            cell: 0.0,
            letters: std::array::from_fn(|_| OnceLock::new()),
            widths: RwLock::default(),
        };
        let cell = metrics.measure("0");
        let is_fixed = ["i", "W", " ", "~", "@"]
            .iter()
            .all(|letter| (metrics.measure(letter) - cell).abs() < 0.01);
        metrics.cell = cell;
        metrics.ascii = is_fixed.then_some(cell);
        metrics
    }

    fn measure(&self, cluster: &str) -> f64 {
        if let Some(sign) = cluster.chars().next().and_then(sign) {
            // Whole cells, so that what comes after it stays in line.
            let width = self.measure_in(sign, sign_size(self.size)) + 6.0;
            return (width / self.cell).ceil() * self.cell;
        }
        self.measure_in(cluster, self.size)
    }

    fn measure_in(&self, cluster: &str, size: Pixels) -> f64 {
        let run = TextRun {
            len: cluster.len(),
            font: self.font.clone(),
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = WindowTextSystem::new(self.text_system.clone()).layout_line(
            cluster,
            size,
            &[run],
            None,
        );
        f64::from(f32::from(line.width))
    }
}

/// How large the letters of a sign for an invisible character are.
pub fn sign_size(size: Pixels) -> Pixels {
    (size * 0.62).round()
}

impl Metrics for FontMetrics {
    fn width(&self, cluster: &str) -> f64 {
        if let [byte] = cluster.as_bytes() {
            return *self.letters[usize::from(*byte)].get_or_init(|| self.measure(cluster));
        }
        let known = self.widths.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(width) = known.get(cluster) {
            return *width;
        }
        drop(known);
        let width = self.measure(cluster);
        self.widths
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(cluster.into(), width);
        width
    }

    fn ascii_width(&self) -> Option<f64> {
        self.ascii
    }
}
