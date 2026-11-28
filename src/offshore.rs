//! A finite offshore reservoir with a two-constituent tidal head.

use std::f64::consts::TAU;

use crate::atmosphere::Gases;
use crate::world::{MINUTES_PER_TICK, Water};

const AREA_IN_CELL_AREAS: f64 = 12_800.0;
const FOUNDING_DEPTH_M: f64 = 100.0;
const SOLAR_PERIOD_S: u64 = 43_200;
const LUNAR_PERIOD_S: u64 = 45_180;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Offshore {
    pub water: Water,
    pub dissolved: Gases,
    pub gross_inflow: Water,
    pub gross_outflow: Water,
}

impl Offshore {
    pub(crate) fn founded(nutrients: bool) -> Self {
        let depth = AREA_IN_CELL_AREAS * FOUNDING_DEPTH_M;
        Self {
            water: Water {
                depth,
                salt: 35.0 * depth,
                nutrient: if nutrients { depth * 1.0e-5 } else { 0.0 },
            },
            dissolved: [0.0; 3],
            gross_inflow: Water::default(),
            gross_outflow: Water::default(),
        }
    }

    /// Offshore forcing referenced to the founding mean water level.
    pub fn head_m(self, tick: u64) -> f64 {
        self.water.depth / AREA_IN_CELL_AREAS - FOUNDING_DEPTH_M + tide_m(tick)
    }
}

pub fn tide_m(tick: u64) -> f64 {
    let phase = |period| {
        let second = ((tick % period) * MINUTES_PER_TICK * 60) % period;
        TAU * second as f64 / period as f64
    };
    0.78 * phase(LUNAR_PERIOD_S).sin() + 0.31 * phase(SOLAR_PERIOD_S).sin()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: u64) -> f64 {
        let day_ticks = 24 * 60 / MINUTES_PER_TICK;
        let (lo, hi) = (start..start + day_ticks)
            .map(tide_m)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), level| {
                (lo.min(level), hi.max(level))
            });
        hi - lo
    }

    #[test]
    fn superposed_orbital_constituents_produce_stronger_and_weaker_tides() {
        let day_ticks = 24 * 60 / MINUTES_PER_TICK;
        assert_eq!(tide_m(0), 0.0);
        assert!(span(0) > 1.9);
        assert!(span(6 * day_ticks) < 1.25);
        assert!(span(13 * day_ticks) > 1.9);
        assert!(tide_m(u64::MAX).abs() <= 1.1);
    }
}
