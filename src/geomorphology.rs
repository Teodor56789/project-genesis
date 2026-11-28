//! Mobile sediment in solid-equivalent metres per unit cell area.

use crate::world::{CELL_METRES, CELLS, MINUTES_PER_TICK, Tile};

pub const FOUNDING_SOIL: f64 = 0.75;
pub(crate) const FOUNDING_COARSE_SOIL: f64 = FOUNDING_SOIL * 0.25;
const WATER_DENSITY: f64 = 1_000.0;
const CRITICAL_SHEAR_PA: f64 = 2.0;
const EROSION_METRES_PER_PA_TICK: f64 = 5.0e-10;
const DEPOSIT_EROSION_METRES_PER_PA_TICK: f64 = 5.0e-5;
const SETTLING_METRES_PER_SECOND: f64 = 5.0e-5;
const COARSE_CRITICAL_SHEAR_PA: f64 = 6.0;
const COARSE_SETTLING_METRES_PER_SECOND: f64 = 0.003;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sediment {
    pub bed: f64,
    pub suspended: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Geomorphology {
    pub(crate) cells: Vec<Sediment>,
    pub(crate) coarse_cells: Option<Vec<Sediment>>,
    pub(crate) erodible_deposits: bool,
    pub eroded: f64,
    pub deposited: f64,
    pub transported: f64,
}

impl Geomorphology {
    pub(crate) fn found() -> Self {
        Self {
            cells: vec![
                Sediment {
                    bed: FOUNDING_SOIL,
                    suspended: 0.0
                };
                CELLS
            ],
            coarse_cells: None,
            erodible_deposits: false,
            eroded: 0.0,
            deposited: 0.0,
            transported: 0.0,
        }
    }

    /// The fine bed and suspended stores when grading is active, otherwise the whole sediment store.
    pub fn cells(&self) -> &[Sediment] {
        &self.cells
    }

    pub(crate) fn enable_graded_sediment(&mut self) {
        for cell in &mut self.cells {
            cell.bed -= FOUNDING_COARSE_SOIL;
        }
        self.coarse_cells = Some(vec![
            Sediment {
                bed: FOUNDING_COARSE_SOIL,
                suspended: 0.0
            };
            CELLS
        ]);
    }

    pub fn coarse_cells(&self) -> Option<&[Sediment]> {
        self.coarse_cells.as_deref()
    }

    pub fn total_at(&self, i: usize) -> Sediment {
        let fine = self.cells[i];
        self.coarse_cells().map_or(fine, |coarse| Sediment {
            bed: fine.bed + coarse[i].bed,
            suspended: fine.suspended + coarse[i].suspended,
        })
    }

    pub(crate) fn move_bed(&mut self, from: usize, to: usize, volume: f64) {
        let mut fine = volume;
        if let Some(coarse) = &mut self.coarse_cells {
            let fraction = volume / (self.cells[from].bed + coarse[from].bed);
            let moved = coarse[from].bed * fraction;
            coarse[from].bed -= moved;
            coarse[to].bed += moved;
            fine = self.cells[from].bed * fraction;
        }
        self.cells[from].bed -= fine;
        self.cells[to].bed += fine;
    }

    pub fn has_erodible_deposits(&self) -> bool {
        self.erodible_deposits
    }

    pub fn inventory(&self) -> f64 {
        self.cells
            .iter()
            .chain(self.coarse_cells.iter().flatten())
            .map(|cell| cell.bed + cell.suspended)
            .sum()
    }

    pub(crate) fn rebuild_elevation(&self, terrain: &mut [Tile]) {
        for (i, tile) in terrain.iter_mut().enumerate() {
            tile.bed += self.total_at(i).bed - FOUNDING_SOIL;
        }
    }

    pub(crate) fn entrain_and_settle(
        &mut self,
        terrain: &mut [Tile],
        scratch: &Scratch,
        depths: impl Iterator<Item = f64>,
    ) {
        let fine_founding = if self.coarse_cells.is_some() {
            FOUNDING_SOIL - FOUNDING_COARSE_SOIL
        } else {
            FOUNDING_SOIL
        };
        for (i, (((tile, sediment), &shear), depth)) in terrain
            .iter_mut()
            .zip(&mut self.cells)
            .zip(&scratch.shear)
            .zip(depths)
            .enumerate()
        {
            let (eroded, deposited) = exchange(
                sediment,
                depth,
                shear,
                fine_founding,
                false,
                self.erodible_deposits,
            );
            self.eroded += eroded;
            self.deposited += deposited;
            let mut bed = sediment.bed;
            if let Some(coarse) = &mut self.coarse_cells {
                let (eroded, deposited) = exchange(
                    &mut coarse[i],
                    depth,
                    shear,
                    FOUNDING_COARSE_SOIL,
                    true,
                    self.erodible_deposits,
                );
                self.eroded += eroded;
                self.deposited += deposited;
                bed += coarse[i].bed;
            }
            tile.bed =
                (tile.founding_bed + tile.rock_offset + tile.lava_height) + (bed - FOUNDING_SOIL);
        }
    }

    pub(crate) fn route(
        &mut self,
        scratch: &mut Scratch,
        from: usize,
        to: usize,
        water: f64,
        depth: f64,
        head_drop: f64,
    ) {
        let transported = scratch.before[from] * (water / depth);
        self.cells[from].suspended -= transported;
        self.cells[to].suspended += transported;
        self.transported += transported;
        if let Some((coarse, previous)) = self
            .coarse_cells
            .as_mut()
            .zip(scratch.before_coarse.as_ref())
        {
            let transported = previous[from] * (water / depth);
            coarse[from].suspended -= transported;
            coarse[to].suspended += transported;
            self.transported += transported;
        }

        let shear = WATER_DENSITY * scratch.gravity * depth * head_drop / CELL_METRES;
        scratch.shear[from] = scratch.shear[from].max(shear);
    }
}

fn exchange(
    sediment: &mut Sediment,
    depth: f64,
    shear: f64,
    founding: f64,
    coarse: bool,
    loose_deposits: bool,
) -> (f64, f64) {
    let critical_shear = if coarse {
        COARSE_CRITICAL_SHEAR_PA
    } else {
        CRITICAL_SHEAR_PA
    };
    let excess = (shear - critical_shear).max(0.0);
    let capacity = depth * (excess * 0.00015).min(0.02);
    if sediment.suspended < capacity {
        let erosion = if loose_deposits {
            let deposit = (sediment.bed - founding).max(0.0);
            let fast = excess * DEPOSIT_EROSION_METRES_PER_PA_TICK;
            let stripped = deposit.min(fast);
            let remaining = if fast > 0.0 {
                1.0 - stripped / fast
            } else {
                0.0
            };
            stripped + remaining * excess * EROSION_METRES_PER_PA_TICK
        } else {
            excess * EROSION_METRES_PER_PA_TICK
        };
        let eroded = erosion.min(sediment.bed).min(capacity - sediment.suspended);
        sediment.bed -= eroded;
        sediment.suspended += eroded;
        (eroded, 0.0)
    } else {
        let seconds = (MINUTES_PER_TICK * 60) as f64;
        let settling_fraction = if depth == 0.0 {
            1.0
        } else if coarse {
            -(-COARSE_SETTLING_METRES_PER_SECOND * seconds / depth).exp_m1()
        } else {
            (SETTLING_METRES_PER_SECOND * seconds / depth).min(0.25)
        };
        let deposited = (sediment.suspended - capacity) * settling_fraction;
        sediment.suspended -= deposited;
        sediment.bed += deposited;
        (0.0, deposited)
    }
}

pub(crate) struct Scratch {
    before: Vec<f64>,
    before_coarse: Option<Vec<f64>>,
    shear: Vec<f64>,
    gravity: f64,
}

impl Scratch {
    pub(crate) fn new(gravity: f64, graded: bool) -> Self {
        Self {
            before: vec![0.0; CELLS],
            before_coarse: graded.then(|| vec![0.0; CELLS]),
            shear: vec![0.0; CELLS],
            gravity,
        }
    }

    pub(crate) fn begin(&mut self, model: &Geomorphology) {
        self.shear.fill(0.0);
        for (slot, cell) in self.before.iter_mut().zip(model.cells()) {
            *slot = cell.suspended;
        }
        if let Some((previous, coarse)) = self.before_coarse.as_mut().zip(model.coarse_cells()) {
            for (slot, cell) in previous.iter_mut().zip(coarse) {
                *slot = cell.suspended;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn momentum_thresholds_and_settling_sort_the_two_sediment_classes() {
        let mut fine = Sediment {
            bed: FOUNDING_SOIL - FOUNDING_COARSE_SOIL,
            suspended: 0.0,
        };
        let mut coarse = Sediment {
            bed: FOUNDING_COARSE_SOIL,
            suspended: 0.0,
        };
        assert!(exchange(&mut fine, 1.0, 4.0, 0.5625, false, false).0 > 0.0);
        assert_eq!(exchange(&mut coarse, 1.0, 4.0, 0.1875, true, false).0, 0.0);
        assert!(exchange(&mut coarse, 1.0, 8.0, 0.1875, true, false).0 > 0.0);

        for sediment in [&mut fine, &mut coarse] {
            sediment.bed -= 0.01;
            sediment.suspended = 0.01;
        }
        let fine_deposition = exchange(&mut fine, 2.0, 0.0, 0.5625, false, false).1;
        let coarse_deposition = exchange(&mut coarse, 2.0, 0.0, 0.1875, true, false).1;
        assert!(coarse_deposition > 10.0 * fine_deposition);
    }

    #[test]
    fn both_fractions_follow_runoff_and_sliding_soil() {
        let mut model = Geomorphology::found();
        model.enable_graded_sediment();
        model.move_bed(0, 1, 0.2);
        assert!((model.cells[1].bed - 0.7125).abs() < 1e-12);
        assert!((model.coarse_cells().unwrap()[1].bed - 0.2375).abs() < 1e-12);
        model.cells[0].suspended = 0.04;
        model.coarse_cells.as_mut().unwrap()[0].suspended = 0.02;
        let original = model.inventory();
        let mut scratch = Scratch::new(9.0, true);
        scratch.begin(&model);
        model.route(&mut scratch, 0, 1, 0.25, 1.0, 0.1);
        assert_eq!(model.cells[1].suspended, 0.01);
        assert_eq!(model.coarse_cells().unwrap()[1].suspended, 0.005);
        assert!((model.inventory() - original).abs() < 1e-12);
    }
}
