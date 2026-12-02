//! A passive diagnostic tag for the snow already on the ground at a saved tick.

use std::ops::RangeInclusive;

use crate::world::{CELLS, HEIGHT, WIDTH, World, index};

const STORES: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceStore {
    Snow,
    Surface,
    SurfaceIce,
    Soil,
    PoreIce,
    Ground,
    Cave,
}

type Location = (usize, TraceStore);

/// Sum of tagged water-equivalent depths across equal-area cells.
#[derive(Clone, Copy, Debug)]
pub struct MeltwaterTotals {
    /// Current stock in each store, indexed by `TraceStore as usize`.
    pub stores_m: [f64; STORES],
    pub initial_m: f64,
    /// Cumulative first exit to atmospheric vapor.
    pub evaporated_m: f64,
    /// Cumulative first exit across the offshore boundary.
    pub offshore_m: f64,
    /// Gross tagged transfers from shallow soil to the aquifer.
    pub soil_recharge_m: f64,
    /// Gross tagged transfers across lateral surface links.
    pub surface_routing_m: f64,
    pub balance_error_m: f64,
}

/// Observation-only state. Transfers use the same donor depth and water flux as the world.
pub struct MeltwaterTrace {
    tagged_m: Vec<[f64; STORES]>,
    prior_m: Vec<[f64; STORES]>,
    initial_m: f64,
    evaporated_m: f64,
    offshore_m: f64,
    soil_recharge_m: f64,
    surface_routing_m: f64,
}

impl MeltwaterTrace {
    /// Tag all existing pack water in the selected inclusive rectangle.
    pub fn from_snow(
        world: &World,
        x: RangeInclusive<usize>,
        y: RangeInclusive<usize>,
    ) -> Option<Self> {
        if x.is_empty() || y.is_empty() || *x.end() >= WIDTH || *y.end() >= HEIGHT {
            return None;
        }
        let snow = world.snow()?;
        let mut trace = Self {
            tagged_m: vec![[0.0; STORES]; CELLS],
            prior_m: vec![[0.0; STORES]; CELLS],
            initial_m: 0.0,
            evaporated_m: 0.0,
            offshore_m: 0.0,
            soil_recharge_m: 0.0,
            surface_routing_m: 0.0,
        };
        for row in y {
            for col in x.clone() {
                let cell = index(col, row);
                let depth = snow.depth(cell);
                trace.tagged_m[cell][TraceStore::Snow as usize] = depth;
                trace.initial_m += depth;
            }
        }
        Some(trace)
    }

    pub fn totals(&self) -> MeltwaterTotals {
        let mut stores_m = [0.0; STORES];
        for cell in &self.tagged_m {
            for (total, amount) in stores_m.iter_mut().zip(cell) {
                *total += *amount;
            }
        }
        MeltwaterTotals {
            stores_m,
            initial_m: self.initial_m,
            evaporated_m: self.evaporated_m,
            offshore_m: self.offshore_m,
            soil_recharge_m: self.soil_recharge_m,
            surface_routing_m: self.surface_routing_m,
            balance_error_m: stores_m.iter().sum::<f64>() + self.evaporated_m + self.offshore_m
                - self.initial_m,
        }
    }

    #[cfg(test)]
    pub(crate) fn is_within_water_inventory(&self, world: &World) -> bool {
        use crate::world::{CAVE, GROUND, SURFACE};

        self.tagged_m.iter().enumerate().all(|(cell, tags)| {
            let layers = &world.water()[cell];
            let physical_m = [
                world.snow().map_or(0.0, |snow| snow.depth(cell)),
                layers[SURFACE].depth,
                world.ice().map_or(0.0, |ice| ice.depth(cell)),
                world
                    .soil_water()
                    .map_or(0.0, |soil| soil.water(cell).depth),
                world.soil_water().map_or(0.0, |soil| soil.ice(cell)),
                layers[GROUND].depth,
                layers[CAVE].depth,
            ];
            tags.iter()
                .zip(physical_m)
                .all(|(&tag, depth)| tag >= 0.0 && tag <= depth + 1e-14)
        })
    }

    pub(crate) fn begin_routing(&mut self) {
        self.prior_m.copy_from_slice(&self.tagged_m);
    }

    pub(crate) fn transfer(&mut self, from: Location, to: Location, depth: f64, donor_depth: f64) {
        let amount = self.remove(from, depth, donor_depth);
        self.record_transfer(from, to, amount);
    }

    pub(crate) fn route(&mut self, from: Location, to: Location, depth: f64, donor_depth: f64) {
        // All links in a routing pass read the same donor concentration.
        let (cell, store) = from;
        let requested = tagged_parcel(self.prior_m[cell][store as usize], depth, donor_depth);
        let stock = &mut self.tagged_m[cell][store as usize];
        // Limit any roundoff on the final outgoing link to the remaining stock.
        let amount = requested.min(*stock);
        *stock -= amount;
        self.record_transfer(from, to, amount);
    }

    pub(crate) fn evaporate(&mut self, cell: usize, depth: f64, donor_depth: f64) {
        self.evaporated_m += self.remove((cell, TraceStore::Surface), depth, donor_depth);
    }

    pub(crate) fn export_offshore(&mut self, cell: usize, depth: f64, donor_depth: f64) {
        self.offshore_m += self.remove((cell, TraceStore::Surface), depth, donor_depth);
    }

    fn remove(&mut self, (cell, store): Location, depth: f64, donor_depth: f64) -> f64 {
        let stock = &mut self.tagged_m[cell][store as usize];
        let amount = tagged_parcel(*stock, depth, donor_depth);
        *stock -= amount;
        amount
    }

    fn record_transfer(&mut self, from: Location, to: Location, amount: f64) {
        self.tagged_m[to.0][to.1 as usize] += amount;
        match (from.1, to.1) {
            (TraceStore::Soil, TraceStore::Ground) => self.soil_recharge_m += amount,
            (TraceStore::Surface, TraceStore::Surface) if from.0 != to.0 => {
                self.surface_routing_m += amount;
            }
            _ => {}
        }
    }
}

fn tagged_parcel(stock: f64, depth: f64, donor_depth: f64) -> f64 {
    if stock == 0.0 || donor_depth <= 0.0 {
        return 0.0;
    }
    stock * (depth / donor_depth).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::Processes;

    fn found_trace() -> MeltwaterTrace {
        let world = World::with_processes(
            42,
            false,
            Processes {
                snowpack: true,
                ..Processes::default()
            },
        );
        let mut state = world.state().clone();
        let pack = state.snow.as_mut().unwrap();
        pack.receive_solid(0, 0.02);
        pack.receive_solid(1, 0.03);
        let world = World::from_state(state);
        MeltwaterTrace::from_snow(&world, 0..=0, 0..=0).unwrap()
    }

    #[test]
    fn phase_transfers_and_exits_preserve_tagged_water() {
        use TraceStore::*;

        let mut trace = found_trace();
        assert_eq!(trace.totals().initial_m, 0.02);
        trace.transfer((0, Snow), (0, Surface), 0.02, 0.02);
        trace.transfer((0, Surface), (0, SurfaceIce), 0.01, 0.04);
        trace.transfer((0, SurfaceIce), (0, Surface), 0.01, 0.01);
        trace.transfer((0, Surface), (0, Soil), 0.01, 0.04);
        trace.transfer((0, Soil), (0, PoreIce), 0.005, 0.01);
        trace.transfer((0, PoreIce), (0, Soil), 0.005, 0.005);
        trace.transfer((0, Soil), (0, Ground), 0.01, 0.01);
        trace.evaporate(0, 0.01, 0.03);
        trace.export_offshore(0, 0.01, 0.02);

        let totals = trace.totals();
        for observed in [
            totals.stores_m[Ground as usize],
            totals.stores_m[Surface as usize],
            totals.soil_recharge_m,
            totals.evaporated_m,
            totals.offshore_m,
        ] {
            assert!((observed - 0.005).abs() < 1e-15);
        }
        assert!(totals.balance_error_m.abs() < 1e-15);
    }

    #[test]
    fn routing_uses_the_opening_concentration_for_every_link() {
        use TraceStore::*;

        let mut trace = found_trace();
        trace.transfer((0, Snow), (0, Surface), 0.02, 0.02);
        trace.begin_routing();
        trace.route((0, Surface), (1, Surface), 0.01, 0.02);
        trace.route((1, Surface), (3, Surface), 0.01, 0.02);
        trace.route((0, Surface), (2, Surface), 0.01, 0.02);
        assert_eq!(trace.tagged_m[0][Surface as usize], 0.0);
        assert_eq!(trace.tagged_m[1][Surface as usize], 0.01);
        assert_eq!(trace.tagged_m[2][Surface as usize], 0.01);
        assert_eq!(trace.tagged_m[3][Surface as usize], 0.0);
        let totals = trace.totals();
        assert_eq!(totals.surface_routing_m, 0.02);
        assert_eq!(totals.balance_error_m, 0.0);
    }
}
