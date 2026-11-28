//! Surface ice in water-equivalent metres, with salt excluded from the solid phase.

use crate::heat::HeatColumn;
use crate::ice_phase::{FUSION_J_KG, Layer};
use crate::world::{CELLS, Water};

const WATER_DENSITY: f64 = 1_000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Ice {
    pub(crate) depth_m: Vec<f64>,
    pub frozen_m: f64,
    pub melted_m: f64,
}

impl Ice {
    pub(crate) fn found() -> Self {
        Self {
            depth_m: vec![0.0; CELLS],
            frozen_m: 0.0,
            melted_m: 0.0,
        }
    }

    pub fn depth(&self, cell: usize) -> f64 {
        self.depth_m[cell]
    }

    pub fn inventory(&self) -> f64 {
        self.depth_m.iter().sum()
    }

    pub fn latent_adjustment_j_m2(&self) -> f64 {
        -self.inventory() * WATER_DENSITY * FUSION_J_KG
    }

    pub(crate) fn cover(&self, cell: usize) -> f64 {
        (self.depth(cell) / 0.03).min(1.0)
    }

    /// Returns the signed depth transferred from liquid into ice.
    pub(crate) fn equilibrate(
        &mut self,
        cell: usize,
        water: &mut Water,
        heat: &mut HeatColumn,
    ) -> f64 {
        let current_ice = self.depth_m[cell];
        let temperature = heat.soil.temperatures_k[0];
        if current_ice == 0.0 && (water.depth == 0.0 || temperature >= 273.15) {
            return 0.0;
        }
        let mass = (current_ice + water.depth) * WATER_DENSITY;
        let capacity = heat.soil.surface_heat_capacity();
        let parcel = Layer {
            water_kg: mass,
            salt_kg: water.salt,
            sensible_j_k: capacity,
            heat_j: capacity * (temperature - 273.15) + FUSION_J_KG * water.depth * WATER_DENSITY,
        };
        let Some(equilibrium) = parcel.equilibrium() else {
            return 0.0;
        };
        let changed =
            (equilibrium.ice_kg / WATER_DENSITY - current_ice).clamp(-current_ice, water.depth);
        if changed == 0.0 {
            return 0.0;
        }

        self.depth_m[cell] += changed;
        water.depth -= changed;
        // Exact latent energy for the amount that moved, including a numerically rounded endpoint.
        heat.soil.temperatures_k[0] += changed * FUSION_J_KG * WATER_DENSITY / capacity;
        self.frozen_m += changed.max(0.0);
        self.melted_m += (-changed).max(0.0);
        changed
    }
}
