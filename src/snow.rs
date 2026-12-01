//! Ground snow stored in water-equivalent metres per cell.

use crate::heat::{AIR_CAPACITY, HeatColumn};
use crate::ice_phase::FUSION_J_KG;
use crate::soil_heat::SnowInsulation;
use crate::world::CELLS;

pub(crate) const FREEZING_K: f64 = 273.15;
pub(crate) const FUSION_J_M3: f64 = 1_000.0 * FUSION_J_KG;
const PACK_DENSITY_KG_M3: f64 = 250.0;
const PACK_CONDUCTIVITY_W_M_K: f64 = 0.15;

pub(crate) fn freeze_precipitation(liquid_m: f64, air_k: &mut f64) -> f64 {
    let cold_content = (FREEZING_K - *air_k).max(0.0) * AIR_CAPACITY;
    let frozen = liquid_m.min(cold_content / FUSION_J_M3);
    *air_k += frozen * FUSION_J_M3 / AIR_CAPACITY;
    frozen
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snow {
    pub(crate) depth_m: Vec<f64>,
    pub fallen_m: f64,
    pub melted_m: f64,
    pub(crate) insulates: bool,
    pub(crate) falling_snow: bool,
}

impl Snow {
    pub(crate) fn found() -> Self {
        Self {
            depth_m: vec![0.0; CELLS],
            fallen_m: 0.0,
            melted_m: 0.0,
            insulates: false,
            falling_snow: false,
        }
    }

    pub fn depth(&self, cell: usize) -> f64 {
        self.depth_m[cell]
    }

    pub fn inventory(&self) -> f64 {
        self.depth_m.iter().sum()
    }

    pub(crate) fn latent_adjustment_j_m2(&self) -> f64 {
        -self.inventory() * FUSION_J_M3
    }

    /// Fractional snow cover in the current surface-albedo approximation.
    pub fn cover(&self, cell: usize) -> f64 {
        (self.depth(cell) / 0.025).min(1.0)
    }

    pub fn has_insulation(&self) -> bool {
        self.insulates
    }

    pub fn has_falling_snow(&self) -> bool {
        self.falling_snow
    }

    pub(crate) fn insulation(&self, cell: usize) -> Option<SnowInsulation> {
        let cover = self.cover(cell);
        (self.insulates && cover > 0.0).then(|| {
            let thickness_m = self.depth(cell) * 1_000.0 / (PACK_DENSITY_KG_M3 * cover);
            SnowInsulation {
                cover,
                resistance_m2_k_w: thickness_m / PACK_CONDUCTIVITY_W_M_K,
            }
        })
    }

    /// Partition precipitation arriving at ground level. When the lower-air
    /// column warms to freezing, any remaining precipitation stays liquid.
    pub(crate) fn deposit(&mut self, cell: usize, precipitation: f64, air_k: &mut f64) -> f64 {
        let solid = freeze_precipitation(precipitation, air_k);
        self.receive_solid(cell, solid);
        solid
    }

    pub(crate) fn receive_solid(&mut self, cell: usize, depth_m: f64) {
        self.depth_m[cell] += depth_m;
        self.fallen_m += depth_m;
    }

    /// Melt consumes surface sensible heat before water enters the liquid stores.
    pub(crate) fn melt(&mut self, cell: usize, column: &mut HeatColumn) -> f64 {
        let heat = column.soil.surface_heat_above(FREEZING_K);
        let melted = self.depth_m[cell].min(heat / FUSION_J_M3);
        self.depth_m[cell] -= melted;
        self.melted_m += melted;
        column.soil.temperatures_k[0] -= melted * FUSION_J_M3 / column.soil.surface_heat_capacity();
        melted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_precipitation_cannot_warm_the_air_above_freezing() {
        let mut snow = Snow::found();
        let mut air = FREEZING_K - 1.0;
        let deposited = snow.deposit(0, 0.01, &mut air);
        assert!(deposited > 0.0 && deposited < 0.01);
        assert_eq!(snow.depth(0), deposited);
        assert!((air - FREEZING_K).abs() < 1e-12);
        assert_eq!(snow.deposit(1, 0.01, &mut (FREEZING_K + 2.0)), 0.0);
    }
}
