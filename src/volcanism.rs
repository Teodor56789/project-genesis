//! A seeded magma source and surface deposition in one watershed.

use crate::magma::{Geometry, Magma};
use crate::world::{CELL_METRES, HEIGHT, WIDTH, index, random};

const CO2_KG_PER_MOLE: f64 = 0.044_009_5;

#[derive(Clone, Debug, PartialEq)]
pub struct Volcanism {
    pub vent: usize,
    pub extrusion_steps: u64,
    pub last_extrusion_tick: u64,
    pub(crate) heat_input_w: f64,
    pub(crate) founding_rock_kg: f64,
    pub(crate) founding_volatile_kg: f64,
    pub(crate) founding_heat_j: f64,
    pub(crate) magma: Magma,
}

impl Volcanism {
    pub(crate) fn found(seed: u64, gravity: f64) -> Self {
        let mut geology = seed ^ 0xbd7d_898f_1604_c21a;
        let x = WIDTH / 8 + (random(&mut geology) * (WIDTH / 2) as f64) as usize;
        let y = HEIGHT / 8 + (random(&mut geology) * (3 * HEIGHT / 4) as f64) as usize;
        let rock = 1.0e9;
        let volatile = 8.0e5;
        let geometry = Geometry {
            depth_m: 1_200.0 + 1_500.0 * random(&mut geology),
            gravity,
            melt_storage_m3: 95_000.0 + 110_000.0 * random(&mut geology),
            effective_stiffness_pa: 20.0e9,
            fracture_strength_pa: 7.0e6 + 13.0e6 * random(&mut geology),
            vent_conductance_kg_per_pa_s: 0.00001,
            surrounding_temperature_k: 1_030.0,
            wall_conductance_w_per_k: 500_000.0,
        };
        let magma = Magma::new(
            geometry,
            rock,
            volatile,
            1_120.0 + 100.0 * random(&mut geology),
        )
        .expect("founding magma parameters are valid");
        Self {
            vent: index(x, y),
            extrusion_steps: 0,
            last_extrusion_tick: 0,
            heat_input_w: 45.0e6 + 285.0e6 * random(&mut geology),
            founding_rock_kg: rock,
            founding_volatile_kg: volatile,
            founding_heat_j: magma.tracked_heat_j(),
            magma,
        }
    }

    /// Advance the chamber and return the CO2 moved into the air column, in mol/m².
    pub(crate) fn advance_day(&mut self, tick: u64) -> f64 {
        let mut released = 0.0;
        for _ in 0..24 {
            if let Some(eruption) = self
                .magma
                .step(3_600.0, self.heat_input_w)
                .expect("the founding chamber remains within the hourly thermal solver limit")
            {
                self.extrusion_steps += 1;
                self.last_extrusion_tick = tick;
                released += eruption.volatile_kg;
            }
        }
        released / (CO2_KG_PER_MOLE * CELL_METRES.powi(2))
    }

    pub fn elevation_change(&self, cell: usize) -> f64 {
        if cell == self.vent {
            self.magma.deposit_volume_m3() / CELL_METRES.powi(2)
        } else {
            0.0
        }
    }

    pub fn magma(&self) -> &Magma {
        &self.magma
    }

    pub fn atmospheric_co2_moles_per_m2(&self) -> f64 {
        self.magma.extruded.volatile_kg / (CO2_KG_PER_MOLE * CELL_METRES.powi(2))
    }
}
