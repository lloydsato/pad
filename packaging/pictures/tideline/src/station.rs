use std::time::Duration;

/// One measurement of the water level, in metres above chart datum.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub at: Duration,
    pub level: f64,
}

#[derive(Clone, Debug)]
pub struct Station {
    pub name: String,
    /// What to add to get from the gauge to chart datum.
    pub offset: f64,
    /// How many readings to average.
    pub window: usize,
}

impl Station {
    pub fn named(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            offset: 0.42,
            window: 5,
        }
    }

    /// A day as it would be without wind.
    pub fn sample_day(&self) -> Vec<Reading> {
        (0..288)
            .map(|step| {
                let at = Duration::from_secs(step * 300);
                let phase = at.as_secs_f64() / 44_712.0 * std::f64::consts::TAU;
                Reading { at, level: 1.2 * phase.cos() }
            })
            .collect()
    }
}
