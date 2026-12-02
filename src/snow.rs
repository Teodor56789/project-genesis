//! Ground snow stored in water-equivalent metres per cell.

use crate::air_motion::AirMotion;
use crate::heat::{AIR_CAPACITY, HeatColumn};
use crate::ice_phase::FUSION_J_KG;
use crate::soil_heat::SnowInsulation;
use crate::world::{CELL_METRES, CELLS, HEIGHT, WIDTH, index};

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

/// Move each opening parcel along the lower-air velocity at its source cell.
/// The straight path holds that velocity fixed for the interval. Its endpoint
/// is clamped to the last cell centers in the closed domain and split between
/// their surrounding centers, without retransporting incoming snow.
pub(crate) fn drift_in_flight(
    snow_m: &mut [f64],
    before: &mut [f64; CELLS],
    seconds: f64,
    air: &AirMotion,
) {
    before.copy_from_slice(snow_m);
    if seconds == 0.0
        || air
            .columns
            .iter()
            .all(|column| column.east_momentum == 0.0 && column.south_momentum == 0.0)
    {
        return;
    }

    snow_m.fill(0.0);
    let cells_per_m_s = seconds / CELL_METRES;
    for (cell, &depth) in before.iter().enumerate() {
        if depth == 0.0 {
            continue;
        }
        let [east, south] = air.at(cell).velocity_m_s();
        let x = ((cell % WIDTH) as f64 + east * cells_per_m_s).clamp(0.0, (WIDTH - 1) as f64);
        let y = ((cell / WIDTH) as f64 + south * cells_per_m_s).clamp(0.0, (HEIGHT - 1) as f64);
        let west = x as usize;
        let north = y as usize;
        let east = (west + 1).min(WIDTH - 1);
        let south = (north + 1).min(HEIGHT - 1);
        let eastward = depth * (x - west as f64);
        let westward = depth - eastward;
        let south_fraction = y - north as f64;
        let southeast = eastward * south_fraction;
        let southwest = westward * south_fraction;
        snow_m[index(west, north)] += westward - southwest;
        snow_m[index(east, north)] += eastward - southeast;
        snow_m[index(west, south)] += southwest;
        snow_m[index(east, south)] += southeast;
    }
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
    fn resting_air_leaves_snow_and_its_opening_snapshot_unchanged() {
        let mut snow = [0.0; CELLS];
        snow[index(8, 8)] = 0.04;
        snow[index(10, 10)] = -0.0;
        let original = snow.map(f64::to_bits);
        let mut before = [1.0; CELLS];
        drift_in_flight(&mut snow, &mut before, 100.0, &AirMotion::resting());
        assert_eq!(snow.map(f64::to_bits), original);
        assert_eq!(before.map(f64::to_bits), original);
    }

    #[test]
    fn diagonal_wind_scatters_snow_by_fractional_displacement() {
        let mut snow = [0.0; CELLS];
        snow[index(2, 2)] = 0.125;
        let mut before = [0.0; CELLS];
        let mut air = AirMotion::resting();
        air.columns[0].east_momentum = air.columns[0].effective_depth_m * 0.5;
        air.columns[0].south_momentum = air.columns[0].effective_depth_m * 0.25;
        drift_in_flight(&mut snow, &mut before, 100.0, &air);
        assert_eq!(snow[index(2, 2)], 0.046875);
        assert_eq!(snow[index(3, 2)], 0.046875);
        assert_eq!(snow[index(2, 3)], 0.015625);
        assert_eq!(snow[index(3, 3)], 0.015625);
        assert_eq!(snow.iter().sum::<f64>(), 0.125);
    }

    #[test]
    fn opposing_parcels_use_their_own_opening_wind() {
        let mut snow = [0.0; CELLS];
        snow[index(7, 2)] = 0.125;
        snow[index(9, 2)] = 0.25;
        let mut before = [0.0; CELLS];
        let mut air = AirMotion::resting();
        air.columns[0].east_momentum = air.columns[0].effective_depth_m * 1.5;
        air.columns[1].east_momentum = air.columns[1].effective_depth_m * -1.5;
        drift_in_flight(&mut snow, &mut before, 100.0, &air);
        assert_eq!(snow[index(7, 2)], 0.125);
        assert_eq!(snow[index(8, 2)], 0.1875);
        assert_eq!(snow[index(9, 2)], 0.0625);
        assert_eq!(snow.iter().sum::<f64>(), 0.375);
    }

    #[test]
    fn snow_stays_inside_closed_boundaries_under_outward_wind() {
        let mut snow = [0.0; CELLS];
        let northwest = index(1, 1);
        let southeast = index(WIDTH - 2, HEIGHT - 2);
        snow[northwest] = 0.125;
        snow[southeast] = 0.25;
        let mut before = [0.0; CELLS];
        let mut air = AirMotion::resting();
        let last = air.columns.len() - 1;
        air.columns[0].east_momentum = air.columns[0].effective_depth_m * -20.0;
        air.columns[0].south_momentum = air.columns[0].effective_depth_m * -10.0;
        air.columns[last].east_momentum = air.columns[last].effective_depth_m * 20.0;
        air.columns[last].south_momentum = air.columns[last].effective_depth_m * 10.0;
        drift_in_flight(&mut snow, &mut before, 100.0, &air);
        assert_eq!(snow[index(0, 0)], 0.125);
        assert_eq!(snow[index(WIDTH - 1, HEIGHT - 1)], 0.25);
        assert_eq!(snow.iter().sum::<f64>(), 0.375);
    }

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
