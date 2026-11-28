//! A calcite reservoir and transported dissolved carbonate products.

use crate::atmosphere::Atmosphere;
use crate::carbonate::{Batch, Reading};
use crate::world::{CAVE, CAVE_VOID_FRACTION, CELLS, Tile, Water};

const CALCITE_M3_PER_MOL: f64 = 0.100_087 / 2_710.0;
const WALL_MINERAL_MOL_M2: f64 = 27_100.0;
const MAX_REACTION_MOL_M2_DAY: f64 = 0.02;

// Aqueous carbon beyond molecular CO₂, calcium and alkalinity, in mol/m².
pub type Solutes = [f64; 3];

#[derive(Clone, Debug, PartialEq)]
pub struct Karst {
    pub(crate) wall_calcite: Vec<f64>,
    pub(crate) liquid: Vec<[Solutes; 4]>,
    pub(crate) offshore: Solutes,
    pub initial_calcite_mol_m2: f64,
    pub dissolved_mol_m2: f64,
    pub precipitated_mol_m2: f64,
}

impl Karst {
    pub(crate) fn found(terrain: &[Tile]) -> Self {
        let wall_calcite: Vec<_> = terrain
            .iter()
            .map(|cell| {
                if cell.cave_floor.is_some() {
                    WALL_MINERAL_MOL_M2
                } else {
                    0.0
                }
            })
            .collect();
        let initial_calcite_mol_m2 = wall_calcite.iter().sum();
        Self {
            wall_calcite,
            liquid: vec![[[0.0; 3]; 4]; CELLS],
            offshore: [0.0; 3],
            initial_calcite_mol_m2,
            dissolved_mol_m2: 0.0,
            precipitated_mol_m2: 0.0,
        }
    }

    pub fn wall_volume_change_m3_per_m2(&self, cell: usize) -> f64 {
        (WALL_MINERAL_MOL_M2 - self.wall_calcite[cell]) * CALCITE_M3_PER_MOL
    }

    pub fn carbon_stock(&self) -> f64 {
        self.wall_stock() + self.solute_inventory()[0]
    }

    pub fn wall_stock(&self) -> f64 {
        self.wall_calcite.iter().sum()
    }

    pub fn solute_inventory(&self) -> Solutes {
        let mut total = self.offshore;
        for parcel in self.liquid.iter().flatten() {
            for (stock, &amount) in total.iter_mut().zip(parcel) {
                *stock += amount;
            }
        }
        total
    }

    pub fn dissolved_at(&self, cell: usize, store: usize) -> Solutes {
        self.liquid[cell][store]
    }

    pub fn cave_water_reading(
        &self,
        cell: usize,
        depth_m: f64,
        co2_mol_m2: f64,
    ) -> Option<Reading> {
        self.cave_batch(cell, depth_m * 1_000.0, co2_mol_m2)
            .reading()
    }

    fn cave_batch(&self, cell: usize, litres: f64, co2_mol_m2: f64) -> Batch {
        let [carbon, calcium, alkalinity] = self.liquid[cell][CAVE];
        Batch {
            water_l: litres,
            inorganic_carbon_mol: co2_mol_m2 + carbon,
            calcium_mol: calcium,
            alkalinity_mol_equiv: alkalinity,
            calcite_mol: self.wall_calcite[cell],
        }
    }

    pub(crate) fn advance_day(
        &mut self,
        atmosphere: &mut Atmosphere,
        water: &[[Water; 4]],
        terrain: &[Tile],
    ) -> bool {
        let mut moved_rock = false;
        for (i, tile) in terrain.iter().enumerate() {
            let litres = water[i][CAVE].depth * 1_000.0;
            let Some((floor, roof)) = tile.cave_floor.zip(tile.cave_roof) else {
                continue;
            };
            if litres < 0.1 {
                continue;
            }
            let co2 = &mut atmosphere.cells[i].dissolved[CAVE][2];
            let mut batch = self.cave_batch(i, litres, *co2);
            let open_volume_m3_m2 = (roof - floor - 0.01).max(0.0) * CAVE_VOID_FRACTION;
            let precipitation_limit = 0.5 * open_volume_m3_m2 / CALCITE_M3_PER_MOL;
            let Some(change) = batch.react(MAX_REACTION_MOL_M2_DAY.min(precipitation_limit)) else {
                continue;
            };
            let Some(equilibrium) = batch.reading() else {
                continue;
            };
            *co2 = (equilibrium.co2_mol_l * litres).min(batch.inorganic_carbon_mol);
            self.liquid[i][CAVE] = [
                batch.inorganic_carbon_mol - *co2,
                batch.calcium_mol,
                batch.alkalinity_mol_equiv,
            ];
            self.wall_calcite[i] = batch.calcite_mol;
            self.dissolved_mol_m2 += change.max(0.0);
            self.precipitated_mol_m2 += (-change).max(0.0);
            moved_rock |= change != 0.0;
        }
        moved_rock
    }

    pub(crate) fn move_current(&mut self, from: (usize, usize), to: (usize, usize), share: f64) {
        let source = self.liquid[from.0][from.1];
        self.move_from(source, from, to, share);
    }

    pub(crate) fn move_from(
        &mut self,
        source: Solutes,
        from: (usize, usize),
        to: (usize, usize),
        share: f64,
    ) {
        for (species, amount) in source.into_iter().enumerate() {
            let moved = amount * share;
            self.liquid[from.0][from.1][species] -= moved;
            self.liquid[to.0][to.1][species] += moved;
        }
    }

    pub(crate) fn exchange_offshore(
        &mut self,
        cell: usize,
        store: usize,
        inflow: bool,
        share: f64,
    ) {
        let local = &mut self.liquid[cell][store];
        let (from, to) = if inflow {
            (&mut self.offshore, local)
        } else {
            (local, &mut self.offshore)
        };
        for (old, new) in from.iter_mut().zip(to) {
            let moved = *old * share;
            *old -= moved;
            *new += moved;
        }
    }
}
