//! Watershed-scale sheet flow and cooling of surface lava.

use crate::magma::{Eruption, LIQUIDUS_K, SOLID_DENSITY, SOLIDUS_K, SPECIFIC_HEAT, phase_for_heat};
use crate::world::{CELL_METRES, CELLS, MINUTES_PER_TICK, Tile};

const REFERENCE_AIR_K: f64 = 291.0;
const STEFAN_BOLTZMANN: f64 = 5.670_374_419e-8;
const SURFACE_EMISSIVITY: f64 = 0.82;
const SUBSTEPS: usize = 6;
const SECONDS: f64 = (MINUTES_PER_TICK * 60) as f64 / SUBSTEPS as f64;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LavaCell {
    pub mass_kg_m2: f64,
    pub heat_j_m2: f64,
}

impl LavaCell {
    pub fn thickness_m(self) -> f64 {
        self.mass_kg_m2 / SOLID_DENSITY
    }

    pub fn temperature(self) -> Option<f64> {
        (self.mass_kg_m2 > 0.0)
            .then(|| phase_for_heat(self.heat_j_m2 / self.mass_kg_m2).temperature_k)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LavaField {
    pub(crate) cells: Vec<LavaCell>,
    pub(crate) exported_heat_j_m2: f64,
    pub(crate) moved_kg_m2: f64,
}

impl LavaField {
    pub(crate) fn found() -> Self {
        Self {
            cells: vec![LavaCell::default(); CELLS],
            exported_heat_j_m2: 0.0,
            moved_kg_m2: 0.0,
        }
    }

    pub fn cells(&self) -> &[LavaCell] {
        &self.cells
    }

    pub fn closed_heat_j(&self) -> f64 {
        (self.cells.iter().map(|cell| cell.heat_j_m2).sum::<f64>() + self.exported_heat_j_m2)
            * CELL_METRES.powi(2)
    }

    pub fn mass_kg(&self) -> f64 {
        self.cells.iter().map(|cell| cell.mass_kg_m2).sum::<f64>() * CELL_METRES.powi(2)
    }

    pub fn moved_kg(&self) -> f64 {
        self.moved_kg_m2 * CELL_METRES.powi(2)
    }

    pub fn exported_heat_j(&self) -> f64 {
        self.exported_heat_j_m2 * CELL_METRES.powi(2)
    }

    pub(crate) fn add(&mut self, vent: usize, eruption: Eruption) {
        let area = CELL_METRES.powi(2);
        self.cells[vent].mass_kg_m2 += eruption.rock_kg / area;
        self.cells[vent].heat_j_m2 += eruption.heat_j / area;
    }

    /// Returns whether the geometry moved. The terrain input is held fixed below each deposit.
    pub(crate) fn advance_tick(
        &mut self,
        terrain: &[Tile],
        neighbors: &[[Option<usize>; 4]],
        gravity: f64,
        scratch: &mut Vec<Parcel>,
    ) -> bool {
        let mut terrain_changed = false;
        for _ in 0..SUBSTEPS {
            scratch.clear();
            for (i, source) in self.cells.iter().copied().enumerate() {
                let Some(temp) = source.temperature() else {
                    continue;
                };
                if temp <= SOLIDUS_K {
                    continue;
                }
                let head = |j: usize| {
                    (terrain[j].bed - terrain[j].lava_height) + self.cells[j].thickness_m()
                };
                let melt = ((temp - SOLIDUS_K) / (LIQUIDUS_K - SOLIDUS_K)).min(1.0);
                let viscosity =
                    120.0 * (7000.0 * (1.0 / temp - 1.0 / LIQUIDUS_K)).exp() / melt.powi(3);
                let mobility =
                    SOLID_DENSITY * gravity * source.thickness_m().powi(3) / (3.0 * viscosity);
                for &j in neighbors[i].iter().flatten() {
                    let drop = head(i) - head(j);
                    if drop <= 0.0 {
                        continue;
                    }
                    // Keep outgoing flux bounded when the coarse-grid slope is steep.
                    let depth = (mobility * SECONDS * drop / CELL_METRES.powi(2))
                        .min(source.thickness_m() * 0.10)
                        .min(drop * 0.10);
                    if depth > 0.0 {
                        let rock = depth * SOLID_DENSITY;
                        scratch.push(Parcel {
                            from: i,
                            to: j,
                            rock,
                            heat: (rock / source.mass_kg_m2) * source.heat_j_m2,
                        });
                    }
                }
            }
            for flow in scratch.iter() {
                self.cells[flow.from].mass_kg_m2 -= flow.rock;
                self.cells[flow.to].mass_kg_m2 += flow.rock;
                self.cells[flow.from].heat_j_m2 -= flow.heat;
                self.cells[flow.to].heat_j_m2 += flow.heat;
                self.moved_kg_m2 += flow.rock;
            }
            terrain_changed |= !scratch.is_empty();

            for cell in &mut self.cells {
                let Some(temp) = cell.temperature() else {
                    continue;
                };
                if temp <= REFERENCE_AIR_K {
                    continue;
                }
                let radiation = SURFACE_EMISSIVITY
                    * STEFAN_BOLTZMANN
                    * (temp.powi(4) - REFERENCE_AIR_K.powi(4));
                let conduction = 20.0 * (temp - REFERENCE_AIR_K);
                let exposed = (cell.thickness_m() / 0.35).min(1.0);
                let available = cell.heat_j_m2 - cell.mass_kg_m2 * SPECIFIC_HEAT * REFERENCE_AIR_K;
                let heat = ((radiation + conduction) * SECONDS * exposed).min(available.max(0.0));
                cell.heat_j_m2 -= heat;
                self.exported_heat_j_m2 += heat;
            }
        }
        terrain_changed
    }
}

pub(crate) struct Parcel {
    from: usize,
    to: usize,
    rock: f64,
    heat: f64,
}
