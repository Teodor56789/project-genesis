//! A shallow unsaturated store with finite drainage into the aquifer.
use crate::atmosphere::Gases;
use crate::karst::Solutes;
use crate::snow::{FREEZING_K, FUSION_J_M3};
use crate::world::{CELLS, GROUND, SURFACE, Tile, Water};

const SOIL_THICKNESS_M: f64 = 0.6;
const DRAINABLE_POROSITY: f64 = 0.12;
const MAX_PORE_STORAGE_M: f64 = SOIL_THICKNESS_M * DRAINABLE_POROSITY;
const SATURATED_DRAINAGE_M_PER_TICK: f64 = 0.0015;
const CRYOSCOPIC_K: f64 = 54.0;
const MAX_BRINE_SALT_KG_M3: f64 = 80.0;
const TRACER_CARRIER_M: f64 = 1e-6;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SoilCell {
    pub(crate) water: Water,
    pub(crate) ice_m: f64,
    pub(crate) gases: Gases,
    pub(crate) minerals: Solutes,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SoilWater {
    pub(crate) cells: Vec<SoilCell>,
    pub(crate) frozen: bool,
}

impl SoilWater {
    pub(crate) fn found() -> Self {
        Self {
            cells: vec![SoilCell::default(); CELLS],
            frozen: false,
        }
    }

    pub fn water(&self, cell: usize) -> Water {
        self.cells[cell].water
    }

    pub fn has_pore_ice(&self) -> bool {
        self.frozen
    }

    pub fn ice(&self, cell: usize) -> f64 {
        self.cells[cell].ice_m
    }

    pub fn ice_inventory(&self) -> f64 {
        self.cells.iter().map(|cell| cell.ice_m).sum()
    }

    pub(crate) fn latent_adjustment_j_m2(&self) -> f64 {
        -self.ice_inventory() * FUSION_J_M3
    }

    pub fn inventory(&self) -> Water {
        let mut total = Water::default();
        for cell in &self.cells {
            total.add(cell.water);
        }
        total
    }

    pub(crate) fn gas_inventory(&self) -> Gases {
        self.species_inventory(|cell| cell.gases)
    }

    pub(crate) fn mineral_inventory(&self) -> Solutes {
        self.species_inventory(|cell| cell.minerals)
    }

    fn species_inventory(&self, read: fn(&SoilCell) -> [f64; 3]) -> [f64; 3] {
        let mut total = [0.0; 3];
        for cell in &self.cells {
            for (sum, amount) in total.iter_mut().zip(read(cell)) {
                *sum += amount;
            }
        }
        total
    }
}

#[derive(Default)]
pub(crate) struct SoilExchange {
    pub(crate) recharge: Water,
    pub(crate) overflow: Water,
}

impl SoilCell {
    pub(crate) fn valid_water(water: Water, ice_m: f64) -> bool {
        ice_m.is_finite()
            && ice_m >= 0.0
            && water.depth + ice_m <= MAX_PORE_STORAGE_M + 1e-12
            && (water.depth > 0.0 || water == Water::default())
    }

    pub(crate) fn capacity(tile: Tile, ground: Water) -> f64 {
        (tile.bed - tile.ground_head(ground.depth)).clamp(0.0, SOIL_THICKNESS_M)
            * DRAINABLE_POROSITY
    }

    pub(crate) fn hydraulic_fraction(&self) -> f64 {
        (1.0 - self.ice_m / MAX_PORE_STORAGE_M)
            .clamp(0.0, 1.0)
            .powi(3)
    }

    /// Return the water-equivalent depth frozen, or a negative depth when thawing.
    pub(crate) fn adjust_phase(
        &mut self,
        temperature_k: &mut f64,
        heat_capacity_j_m2_k: f64,
    ) -> f64 {
        let total_m = self.water.depth + self.ice_m;
        if total_m == 0.0 || (self.ice_m == 0.0 && *temperature_k >= FREEZING_K) {
            return 0.0;
        }
        let phase_k_per_m = FUSION_J_M3 / heat_capacity_j_m2_k;
        let intercept_k = *temperature_k - FREEZING_K + phase_k_per_m * self.water.depth;
        let equilibrium_liquid_m = if self.water.salt > 0.0 {
            // Salt lowers the equilibrium point by 54 K per mass fraction.
            // Combining that curve with the sensible heat ledger gives a quadratic in liquid depth.
            let cryoscopic_k_m = CRYOSCOPIC_K * self.water.salt / 1000.0;
            let discriminant = (intercept_k.powi(2) + 4.0 * phase_k_per_m * cryoscopic_k_m).sqrt();
            if intercept_k >= 0.0 {
                (intercept_k + discriminant) / (2.0 * phase_k_per_m)
            } else {
                2.0 * cryoscopic_k_m / (discriminant - intercept_k)
            }
        } else {
            intercept_k / phase_k_per_m
        };
        let carries_tracers = self.water.salt > 0.0
            || self.water.nutrient > 0.0
            || self
                .gases
                .iter()
                .chain(&self.minerals)
                .any(|&value| value != 0.0);
        let tracer_floor_m = if carries_tracers {
            TRACER_CARRIER_M
        } else {
            0.0
        };
        let brine_floor_m = (self.water.salt / MAX_BRINE_SALT_KG_M3)
            .max(tracer_floor_m)
            .min(self.water.depth);
        let liquid_m = equilibrium_liquid_m.clamp(brine_floor_m, total_m);
        let frozen_m = self.water.depth - liquid_m;
        if frozen_m != 0.0 {
            self.water.depth = liquid_m;
            self.ice_m = total_m - liquid_m;
            *temperature_k += frozen_m * phase_k_per_m;
        }
        frozen_m
    }

    /// Only soil water carried into this tick can reach the water table.
    pub(crate) fn drain(
        &mut self,
        tile: Tile,
        layers: &mut [Water; 4],
        mut gases: Option<&mut [Gases; 4]>,
        mut minerals: Option<&mut [Solutes; 4]>,
    ) -> SoilExchange {
        if self.water.depth <= 0.0 {
            return SoilExchange::default();
        }
        let capacity = Self::capacity(tile, layers[GROUND]);
        let saturation = if capacity > 0.0 {
            (self.water.depth / capacity).min(1.0)
        } else {
            1.0
        };
        let slow = SATURATED_DRAINAGE_M_PER_TICK
            * tile.horizontal_conductivity_ratio()
            * saturation.powi(3)
            * self.hydraulic_fraction();
        let displaced = (self.water.depth - (capacity - self.ice_m).max(0.0)).max(0.0);
        let headroom = (tile.storage_for_ground_head(tile.bed) - layers[GROUND].depth).max(0.0);
        let recharge = self.release(
            slow.max(displaced).min(headroom),
            &mut layers[GROUND],
            gases.as_mut().map(|layers| &mut layers[GROUND]),
            minerals.as_mut().map(|layers| &mut layers[GROUND]),
        );
        // A rising water table shrinks unsaturated storage around immobile ice.
        // Excess liquid left after recharge returns locally to the surface.
        let liquid_room = (Self::capacity(tile, layers[GROUND]) - self.ice_m).max(0.0);
        let excess = (self.water.depth - liquid_room).max(0.0);
        let overflow = self.release(
            excess,
            &mut layers[SURFACE],
            gases.as_mut().map(|layers| &mut layers[SURFACE]),
            minerals.as_mut().map(|layers| &mut layers[SURFACE]),
        );
        SoilExchange { recharge, overflow }
    }

    pub(crate) fn capture(
        &mut self,
        request: f64,
        available: f64,
        surface: &mut Water,
        gases: Option<&mut Gases>,
        minerals: Option<&mut Solutes>,
    ) -> Water {
        let depth = request.min((available - self.water.depth - self.ice_m).max(0.0));
        if depth <= 0.0 {
            return Water::default();
        }
        let share = depth / surface.depth;
        let parcel = surface.parcel(depth);
        surface.remove(parcel);
        self.water.add(parcel);
        if let Some(gases) = gases {
            move_species(gases, &mut self.gases, share);
        }
        if let Some(minerals) = minerals {
            move_species(minerals, &mut self.minerals, share);
        }
        parcel
    }

    fn release(
        &mut self,
        request: f64,
        target: &mut Water,
        gases: Option<&mut Gases>,
        minerals: Option<&mut Solutes>,
    ) -> Water {
        let depth = request.min(self.water.depth);
        if depth <= 0.0 {
            return Water::default();
        }
        let share = depth / self.water.depth;
        let parcel = self.water.parcel(depth);
        self.water.remove(parcel);
        target.add(parcel);
        if let Some(gases) = gases {
            move_species(&mut self.gases, gases, share);
        }
        if let Some(minerals) = minerals {
            move_species(&mut self.minerals, minerals, share);
        }
        parcel
    }
}

fn move_species(source: &mut [f64; 3], target: &mut [f64; 3], share: f64) {
    for (stock, received) in source.iter_mut().zip(target) {
        let moved = *stock * share;
        *stock -= moved;
        *received += moved;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::World;

    #[test]
    fn pore_water_phase_changes_conserve_depth_and_enthalpy() {
        let depth = 0.02;
        let heat_capacity = 1.0e6;
        let mut soil = SoilCell::default();
        soil.water.depth = depth;
        let mut temperature = FREEZING_K - 4.0;
        let cold_heat = heat_capacity * temperature;
        let freeze = soil.adjust_phase(&mut temperature, heat_capacity);
        assert!(freeze > 0.0 && freeze < depth);
        assert!((temperature - FREEZING_K).abs() < 1e-12);
        assert!((soil.water.depth + soil.ice_m - depth).abs() < 1e-15);
        assert!((heat_capacity * temperature - FUSION_J_M3 * soil.ice_m - cold_heat).abs() < 1e-6);

        temperature += 6.0;
        let warm_heat = heat_capacity * temperature - FUSION_J_M3 * soil.ice_m;
        assert!((soil.adjust_phase(&mut temperature, heat_capacity) + freeze).abs() < 1e-15);
        assert_eq!(soil.ice_m, 0.0);
        assert!((soil.water.depth - depth).abs() < 1e-15);
        assert!((heat_capacity * temperature - warm_heat).abs() < 1e-6);
    }

    #[test]
    fn phase_changes_keep_salt_and_other_solutes_in_liquid_pores() {
        let heat_capacity = 1.0e6;
        let mut brine = SoilCell {
            water: Water {
                depth: 0.02,
                salt: 0.7,
                nutrient: 0.001,
            },
            gases: [0.2, 0.01, 0.04],
            minerals: [0.1, 0.04, -0.02],
            ..SoilCell::default()
        };
        let before = brine;
        let mut temperature = FREEZING_K - 1.0;
        assert_eq!(brine.adjust_phase(&mut temperature, heat_capacity), 0.0);
        temperature = FREEZING_K - 6.0;
        assert!(brine.adjust_phase(&mut temperature, heat_capacity) > 0.0);
        assert!(brine.water.salinity() > before.water.salinity());
        let liquid_freezing_k = FREEZING_K - CRYOSCOPIC_K * brine.water.salinity() / 1000.0;
        assert!((temperature - liquid_freezing_k).abs() < 1e-12);
        temperature = FREEZING_K - 30.0;
        brine.adjust_phase(&mut temperature, heat_capacity);
        assert!((brine.water.salinity() - MAX_BRINE_SALT_KG_M3).abs() < 1e-12);
        assert_eq!(brine.water.salt, before.water.salt);
        assert_eq!(brine.water.nutrient, before.water.nutrient);
        assert_eq!(brine.gases, before.gases);
        assert_eq!(brine.minerals, before.minerals);

        let mut fresh_with_solutes = before;
        fresh_with_solutes.water.salt = 0.0;
        temperature = FREEZING_K - 30.0;
        fresh_with_solutes.adjust_phase(&mut temperature, heat_capacity);
        assert_eq!(fresh_with_solutes.water.depth, TRACER_CARRIER_M);
        assert_eq!(fresh_with_solutes.gases, before.gases);
        assert_eq!(fresh_with_solutes.minerals, before.minerals);
    }

    #[test]
    fn ice_reduces_capture_and_drainage_and_stays_when_the_water_table_rises() {
        let world = World::new(0, false);
        let tile = world.terrain()[0];
        let mut layers = [Water::default(); 4];
        let mut unfrozen = SoilCell {
            water: Water {
                depth: 0.01,
                ..Water::default()
            },
            ..SoilCell::default()
        };
        let mut frozen = SoilCell {
            ice_m: 0.03,
            ..unfrozen
        };
        let mut surface = Water {
            depth: 0.08,
            ..Water::default()
        };
        let captured = frozen.capture(0.08, 0.05, &mut surface, None, None);
        assert!((captured.depth - 0.01).abs() < 1e-15);
        frozen.water.depth = unfrozen.water.depth;

        layers[GROUND].depth = tile.storage_for_ground_head(tile.bed - SOIL_THICKNESS_M - 0.1);
        let mut thawed_layers = layers;
        let warm = unfrozen
            .drain(tile, &mut thawed_layers, None, None)
            .recharge;
        let cold = frozen.drain(tile, &mut layers, None, None).recharge;
        assert!(cold.depth > 0.0 && cold.depth < warm.depth);
        assert!((cold.depth / warm.depth - frozen.hydraulic_fraction()).abs() < 1e-12);

        layers[GROUND].depth = tile.storage_for_ground_head(tile.bed + 0.1);
        let brine_left = frozen.water;
        let displaced = frozen.drain(tile, &mut layers, None, None);
        assert_eq!(displaced.recharge, Water::default());
        assert_eq!(displaced.overflow, brine_left);
        assert_eq!(frozen.water, Water::default());
        assert_eq!(frozen.ice_m, 0.03);
    }

    #[test]
    fn a_saturated_aquifer_displaces_stored_water_and_its_solutes() {
        let world = World::new(0, false);
        let tile = world.terrain()[0];
        let mut layers = [Water::default(); 4];
        let mut gases = [[0.0; 3]; 4];
        let mut minerals = [[0.0; 3]; 4];
        let mut soil = SoilCell {
            water: Water {
                depth: 0.01,
                salt: 0.02,
                nutrient: 0.003,
            },
            ice_m: 0.0,
            gases: [0.2, 0.01, 0.04],
            minerals: [0.1, 0.04, -0.02],
        };
        let before = soil;
        layers[GROUND].depth = tile.storage_for_ground_head(tile.bed + 0.1);
        let change = soil.drain(tile, &mut layers, Some(&mut gases), Some(&mut minerals));
        assert_eq!(change.recharge, Water::default());
        assert_eq!(change.overflow, before.water);
        assert_eq!(soil, SoilCell::default());
        assert_eq!(layers[SURFACE], before.water);
        assert_eq!(gases[SURFACE], before.gases);
        assert_eq!(minerals[SURFACE], before.minerals);
    }
}
