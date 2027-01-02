//! Turns what a harbour station measured into the next high and low water.

use std::time::Duration;

use crate::station::{Reading, Station};

/// How far apart two readings may be before the curve has a gap.
const MAX_GAP: Duration = Duration::from_secs(15 * 60);

/// Whether the water is on its way up or down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    High,
    Low,
}

/// The moment the tide turns, and how high the water stands then.
#[derive(Clone, Debug)]
pub struct Tide {
    pub turn: Turn,
    pub minutes: u32,
    pub level: f64,
}

impl Tide {
    pub fn label(&self) -> String {
        let name = match self.turn {
            Turn::High => "High water",
            Turn::Low => "Low water",
        };
        format!("{name} at {:02}:{:02}", self.minutes / 60, self.minutes % 60)
    }
}

/// Finds every turn of the tide in a day of readings.
pub fn turns(station: &Station, readings: &[Reading]) -> Vec<Tide> {
    let smooth = smoothed(readings, station.window);
    let mut tides = Vec::new();
    for three in smooth.windows(3) {
        let [before, here, after] = three else { continue };
        if after.at - before.at > MAX_GAP * 2 {
            continue; // the station was offline
        }
        let turn = if here.level > before.level && here.level >= after.level {
            Turn::High
        } else if here.level < before.level && here.level <= after.level {
            Turn::Low
        } else {
            continue;
        };
        tides.push(Tide {
            turn,
            minutes: (here.at.as_secs() / 60) as u32,
            level: here.level + station.offset,
        });
    }
    tides
}

/// Waves are noise. The average of a few readings is the tide.
fn smoothed(readings: &[Reading], window: usize) -> Vec<Reading> {
    readings
        .windows(window.max(1))
        .map(|part| Reading {
            at: part[part.len() / 2].at,
            level: part.iter().map(|reading| reading.level).sum::<f64>() / part.len() as f64,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_calm_day_has_four_turns() {
        let station = Station::named("Norderney");
        let readings = station.sample_day();
        assert_eq!(turns(&station, &readings).len(), 4);
    }
}
