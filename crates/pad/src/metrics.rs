//! How wide text is in the font in use.

use std::sync::{Arc, PoisonError, RwLock};

use gpui::{Font, Pixels, TextRun, TextSystem, WindowTextSystem, black};
use pad_core::display::Metrics;
use rustc_hash::FxHashMap;

pub struct FontMetrics {
    text_system: Arc<TextSystem>,
    font: Font,
    size: Pixels,
    ascii: Option<f32>,
    /// The width of a digit, for measuring out space in characters.
    pub cell: f32,
    widths: RwLock<FxHashMap<Box<str>, f32>>,
}

impl FontMetrics {
    pub fn new(text_system: Arc<TextSystem>, font: Font, size: Pixels) -> Self {
        let mut metrics = Self {
            text_system,
            font,
            size,
            ascii: None,
            cell: 0.0,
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

    fn measure(&self, cluster: &str) -> f32 {
        let run = TextRun {
            len: cluster.len(),
            font: self.font.clone(),
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        WindowTextSystem::new(self.text_system.clone())
            .layout_line(cluster, self.size, &[run], None)
            .width
            .into()
    }
}

impl Metrics for FontMetrics {
    fn width(&self, cluster: &str) -> f32 {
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

    fn ascii_width(&self) -> Option<f32> {
        self.ascii
    }
}
