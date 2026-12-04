//! Passive diagnostic tags for existing snow and cloud precipitation reaching the ground.

use std::ops::{Range, RangeInclusive};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrecipitationPhase {
    Rain,
    Snow,
    Both,
}

struct UpperPrecipitationSource {
    x: RangeInclusive<usize>,
    y: RangeInclusive<usize>,
    ticks: Range<u64>,
    phase: PrecipitationPhase,
}

type Location = (usize, TraceStore);

#[derive(Clone, Copy, Default)]
struct TaggedWater {
    depth_m: f64,
    waiting_m: f64,
}

impl TaggedWater {
    fn unvisited(depth_m: f64) -> Self {
        Self {
            depth_m,
            waiting_m: depth_m,
        }
    }

    fn parcel(self, depth: f64, donor_depth: f64) -> Self {
        if self.depth_m == 0.0 || donor_depth <= 0.0 {
            return Self::default();
        }
        let fraction = (depth / donor_depth).clamp(0.0, 1.0);
        Self {
            depth_m: self.depth_m * fraction,
            waiting_m: self.waiting_m * fraction,
        }
    }

    fn take(&mut self, requested: Self) -> Self {
        let taken = Self {
            depth_m: requested.depth_m.min(self.depth_m),
            waiting_m: requested.waiting_m.min(self.waiting_m),
        };
        self.depth_m -= taken.depth_m;
        self.waiting_m -= taken.waiting_m;
        taken
    }

    fn add(&mut self, other: Self) {
        self.depth_m += other.depth_m;
        self.waiting_m += other.waiting_m;
    }
}

/// Sum of tagged water-equivalent depths across equal-area cells.
#[derive(Clone, Copy, Debug)]
pub struct MeltwaterTotals {
    /// Current stock in each store, indexed by `TraceStore as usize`.
    pub stores_m: [f64; STORES],
    pub initial_m: f64,
    /// Cumulative cloud-origin liquid precipitation admitted at the ground.
    pub input_rain_m: f64,
    /// Cumulative cloud-origin solid precipitation admitted to ground snow.
    pub input_snow_m: f64,
    /// Cumulative first exit to atmospheric vapor.
    pub evaporated_m: f64,
    /// Part of the vapor exit supplied by net withdrawal through roots.
    pub transpired_m: f64,
    /// Cumulative exit into net organic production.
    pub canopy_retained_m: f64,
    /// Cumulative net withdrawal by roots from shallow liquid soil.
    pub canopy_uptake_from_soil_m: f64,
    /// Cumulative net withdrawal by roots from groundwater.
    pub canopy_uptake_from_groundwater_m: f64,
    /// Cumulative first exit across the offshore boundary.
    pub offshore_m: f64,
    /// Gross tagged transfers from shallow soil to the aquifer.
    pub soil_recharge_m: f64,
    /// Gross tagged transfers across lateral surface links.
    pub surface_routing_m: f64,
    pub balance_error_m: f64,
    /// Unique depth of tagged snow water that has entered the aquifer.
    pub first_groundwater_m: f64,
    /// Subset of first arrivals delivered by shallow soil drainage.
    pub first_groundwater_via_soil_m: f64,
    /// Resident tagged water that has yet to reach the aquifer.
    pub waiting_for_groundwater_m: f64,
    /// Vapor, net organic production and offshore exits before first aquifer arrival.
    pub first_groundwater_exit_m: f64,
    pub first_groundwater_balance_error_m: f64,
}

/// Observation-only state. Transfers use the same donor depth and water flux as the world.
pub struct MeltwaterTrace {
    tagged: Vec<[TaggedWater; STORES]>,
    prior: Vec<[TaggedWater; STORES]>,
    upper_precipitation: Option<UpperPrecipitationSource>,
    initial_m: f64,
    input_rain_m: f64,
    input_snow_m: f64,
    evaporated_m: f64,
    transpired_m: f64,
    canopy_retained_m: f64,
    canopy_uptake_from_soil_m: f64,
    canopy_uptake_from_groundwater_m: f64,
    offshore_m: f64,
    soil_recharge_m: f64,
    surface_routing_m: f64,
    first_groundwater_m: f64,
    first_groundwater_via_soil_m: f64,
    first_groundwater_exit_m: f64,
}

impl MeltwaterTrace {
    /// Tag all existing pack water in the selected inclusive rectangle.
    pub fn from_snow(
        world: &World,
        x: RangeInclusive<usize>,
        y: RangeInclusive<usize>,
    ) -> Option<Self> {
        if !valid_source_area(&x, &y) {
            return None;
        }
        let snow = world.snow()?;
        let mut trace = Self::empty(None);
        for row in y {
            for col in x.clone() {
                let cell = index(col, row);
                let depth = snow.depth(cell);
                trace.tagged[cell][TraceStore::Snow as usize] = TaggedWater::unvisited(depth);
                trace.initial_m += depth;
            }
        }
        Some(trace)
    }

    /// Tag cloud precipitation at ground arrival in the rectangle during ticks `[start, end)`.
    pub fn from_upper_precipitation(
        world: &World,
        x: RangeInclusive<usize>,
        y: RangeInclusive<usize>,
        start_tick: u64,
        end_tick: u64,
        phase: PrecipitationPhase,
    ) -> Option<Self> {
        if !valid_source_area(&x, &y) || start_tick < world.tick() || end_tick <= start_tick {
            return None;
        }
        world.heat()?.upper_vapor_m()?;
        Some(Self::empty(Some(UpperPrecipitationSource {
            x,
            y,
            ticks: start_tick..end_tick,
            phase,
        })))
    }

    fn empty(upper_precipitation: Option<UpperPrecipitationSource>) -> Self {
        Self {
            tagged: vec![[TaggedWater::default(); STORES]; CELLS],
            prior: vec![[TaggedWater::default(); STORES]; CELLS],
            upper_precipitation,
            initial_m: 0.0,
            input_rain_m: 0.0,
            input_snow_m: 0.0,
            evaporated_m: 0.0,
            transpired_m: 0.0,
            canopy_retained_m: 0.0,
            canopy_uptake_from_soil_m: 0.0,
            canopy_uptake_from_groundwater_m: 0.0,
            offshore_m: 0.0,
            soil_recharge_m: 0.0,
            surface_routing_m: 0.0,
            first_groundwater_m: 0.0,
            first_groundwater_via_soil_m: 0.0,
            first_groundwater_exit_m: 0.0,
        }
    }

    pub(crate) fn accepts_upper_precipitation(&self, tick: u64) -> bool {
        self.upper_precipitation
            .as_ref()
            .is_some_and(|source| source.ticks.contains(&tick))
    }

    pub(crate) fn receive_ground_precipitation(&mut self, cell: usize, rain_m: f64, snow_m: f64) {
        let Some(source) = &self.upper_precipitation else {
            return;
        };
        if !source.x.contains(&(cell % WIDTH)) || !source.y.contains(&(cell / WIDTH)) {
            return;
        }
        if matches!(
            source.phase,
            PrecipitationPhase::Rain | PrecipitationPhase::Both
        ) {
            self.tagged[cell][TraceStore::Surface as usize].add(TaggedWater::unvisited(rain_m));
            self.input_rain_m += rain_m;
        }
        if matches!(
            source.phase,
            PrecipitationPhase::Snow | PrecipitationPhase::Both
        ) {
            self.tagged[cell][TraceStore::Snow as usize].add(TaggedWater::unvisited(snow_m));
            self.input_snow_m += snow_m;
        }
    }

    pub fn totals(&self) -> MeltwaterTotals {
        let mut stores_m = [0.0; STORES];
        let mut waiting_for_groundwater_m = 0.0;
        for cell in &self.tagged {
            for (total, amount) in stores_m.iter_mut().zip(cell) {
                *total += amount.depth_m;
                waiting_for_groundwater_m += amount.waiting_m;
            }
        }
        let supplied_m = self.initial_m + self.input_rain_m + self.input_snow_m;
        MeltwaterTotals {
            stores_m,
            initial_m: self.initial_m,
            input_rain_m: self.input_rain_m,
            input_snow_m: self.input_snow_m,
            evaporated_m: self.evaporated_m,
            transpired_m: self.transpired_m,
            canopy_retained_m: self.canopy_retained_m,
            canopy_uptake_from_soil_m: self.canopy_uptake_from_soil_m,
            canopy_uptake_from_groundwater_m: self.canopy_uptake_from_groundwater_m,
            offshore_m: self.offshore_m,
            soil_recharge_m: self.soil_recharge_m,
            surface_routing_m: self.surface_routing_m,
            balance_error_m: stores_m.iter().sum::<f64>()
                + self.evaporated_m
                + self.offshore_m
                + self.canopy_retained_m
                - supplied_m,
            first_groundwater_m: self.first_groundwater_m,
            first_groundwater_via_soil_m: self.first_groundwater_via_soil_m,
            waiting_for_groundwater_m,
            first_groundwater_exit_m: self.first_groundwater_exit_m,
            first_groundwater_balance_error_m: waiting_for_groundwater_m
                + self.first_groundwater_m
                + self.first_groundwater_exit_m
                - supplied_m,
        }
    }

    #[cfg(test)]
    pub(crate) fn is_within_water_inventory(&self, world: &World) -> bool {
        use crate::world::{CAVE, GROUND, SURFACE};

        self.tagged.iter().enumerate().all(|(cell, tags)| {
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
            tags.iter().zip(physical_m).all(|(tag, depth)| {
                tag.depth_m >= 0.0
                    && tag.depth_m <= depth + 1e-14
                    && tag.waiting_m >= 0.0
                    && tag.waiting_m <= tag.depth_m + 1e-14
            })
        })
    }

    pub(crate) fn begin_routing(&mut self) {
        self.prior.copy_from_slice(&self.tagged);
    }

    pub(crate) fn transfer(&mut self, from: Location, to: Location, depth: f64, donor_depth: f64) {
        let amount = self.remove(from, depth, donor_depth);
        self.record_transfer(from, to, amount);
    }

    pub(crate) fn route(&mut self, from: Location, to: Location, depth: f64, donor_depth: f64) {
        // All links in a routing pass read the same donor concentration.
        let (cell, store) = from;
        let requested = self.prior[cell][store as usize].parcel(depth, donor_depth);
        let stock = &mut self.tagged[cell][store as usize];
        // Limit any roundoff on the final outgoing link to the remaining stock.
        let amount = stock.take(requested);
        self.record_transfer(from, to, amount);
    }

    pub(crate) fn evaporate(&mut self, cell: usize, depth: f64, donor_depth: f64) {
        let amount = self.remove((cell, TraceStore::Surface), depth, donor_depth);
        self.evaporated_m += amount.depth_m;
        self.first_groundwater_exit_m += amount.waiting_m;
    }

    pub(crate) fn root_withdrawal(
        &mut self,
        from: Location,
        depth: f64,
        donor_depth: f64,
        vapor_fraction: f64,
    ) {
        debug_assert!(matches!(from.1, TraceStore::Soil | TraceStore::Ground));
        let amount = self.remove(from, depth, donor_depth);
        if from.1 == TraceStore::Soil {
            self.canopy_uptake_from_soil_m += amount.depth_m;
        } else {
            self.canopy_uptake_from_groundwater_m += amount.depth_m;
        }
        let vapor = amount.depth_m * vapor_fraction;
        self.evaporated_m += vapor;
        self.transpired_m += vapor;
        self.canopy_retained_m += amount.depth_m - vapor;
        self.first_groundwater_exit_m += amount.waiting_m;
    }

    pub(crate) fn export_offshore(&mut self, cell: usize, depth: f64, donor_depth: f64) {
        let amount = self.remove((cell, TraceStore::Surface), depth, donor_depth);
        self.offshore_m += amount.depth_m;
        self.first_groundwater_exit_m += amount.waiting_m;
    }

    fn remove(&mut self, (cell, store): Location, depth: f64, donor_depth: f64) -> TaggedWater {
        let stock = &mut self.tagged[cell][store as usize];
        stock.take(stock.parcel(depth, donor_depth))
    }

    fn record_transfer(&mut self, from: Location, to: Location, mut amount: TaggedWater) {
        if to.1 == TraceStore::Ground && from.1 != TraceStore::Ground {
            self.first_groundwater_m += amount.waiting_m;
            if from.1 == TraceStore::Soil {
                self.first_groundwater_via_soil_m += amount.waiting_m;
            }
            amount.waiting_m = 0.0;
        }
        self.tagged[to.0][to.1 as usize].add(amount);
        match (from.1, to.1) {
            (TraceStore::Soil, TraceStore::Ground) => self.soil_recharge_m += amount.depth_m,
            (TraceStore::Surface, TraceStore::Surface) if from.0 != to.0 => {
                self.surface_routing_m += amount.depth_m;
            }
            _ => {}
        }
    }
}

fn valid_source_area(x: &RangeInclusive<usize>, y: &RangeInclusive<usize>) -> bool {
    !x.is_empty() && !y.is_empty() && *x.end() < WIDTH && *y.end() < HEIGHT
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
            totals.first_groundwater_m,
            totals.first_groundwater_via_soil_m,
            totals.waiting_for_groundwater_m,
        ] {
            assert!((observed - 0.005).abs() < 1e-15);
        }
        assert!((totals.first_groundwater_exit_m - 0.01).abs() < 1e-15);
        assert!(totals.balance_error_m.abs() < 1e-15);
        assert!(totals.first_groundwater_balance_error_m.abs() < 1e-15);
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
        assert_eq!(trace.tagged[0][Surface as usize].depth_m, 0.0);
        assert_eq!(trace.tagged[1][Surface as usize].depth_m, 0.01);
        assert_eq!(trace.tagged[2][Surface as usize].depth_m, 0.01);
        assert_eq!(trace.tagged[3][Surface as usize].depth_m, 0.0);
        let totals = trace.totals();
        assert_eq!(totals.surface_routing_m, 0.02);
        assert_eq!(totals.balance_error_m, 0.0);
    }

    #[test]
    fn return_and_recharge_count_only_the_unvisited_cohort() {
        use TraceStore::*;

        let mut trace = found_trace();
        trace.transfer((0, Snow), (0, Surface), 0.02, 0.02);
        trace.transfer((0, Surface), (0, Soil), 0.01, 0.02);
        trace.transfer((0, Soil), (0, Ground), 0.01, 0.01);
        trace.transfer((0, Ground), (0, Surface), 0.01, 0.01);
        trace.transfer((0, Surface), (0, Soil), 0.02, 0.02);
        trace.transfer((0, Soil), (0, Ground), 0.02, 0.02);
        trace.transfer((0, Ground), (0, Surface), 0.02, 0.02);
        trace.evaporate(0, 0.02, 0.02);

        let totals = trace.totals();
        assert_eq!(totals.soil_recharge_m, 0.03);
        assert_eq!(totals.first_groundwater_m, 0.02);
        assert_eq!(totals.first_groundwater_via_soil_m, 0.02);
        assert_eq!(totals.waiting_for_groundwater_m, 0.0);
        assert_eq!(totals.evaporated_m, 0.02);
        assert_eq!(totals.first_groundwater_exit_m, 0.0);
        assert_eq!(totals.first_groundwater_balance_error_m, 0.0);
    }

    #[test]
    fn simultaneous_routing_classifies_only_the_opening_donor_cohort() {
        use TraceStore::*;

        let mut trace = found_trace();
        trace.transfer((0, Snow), (0, Surface), 0.02, 0.02);
        trace.begin_routing();
        trace.route((0, Surface), (1, Surface), 0.01, 0.02);
        trace.route((1, Surface), (1, Ground), 0.01, 0.02);
        trace.route((0, Surface), (2, Ground), 0.01, 0.02);

        let totals = trace.totals();
        assert_eq!(totals.first_groundwater_m, 0.01);
        assert_eq!(totals.first_groundwater_via_soil_m, 0.0);
        assert_eq!(totals.waiting_for_groundwater_m, 0.01);

        trace.begin_routing();
        trace.route((1, Surface), (1, Ground), 0.01, 0.01);
        trace.route((2, Ground), (1, Ground), 0.01, 0.01);
        let totals = trace.totals();
        assert_eq!(totals.first_groundwater_m, 0.02);
        assert_eq!(totals.stores_m[Ground as usize], 0.02);
        assert_eq!(totals.waiting_for_groundwater_m, 0.0);
        assert_eq!(totals.first_groundwater_balance_error_m, 0.0);
    }

    #[test]
    fn precipitation_input_admits_only_the_selected_area_and_phase() {
        use PrecipitationPhase::*;

        let world = World::with_processes(
            42,
            false,
            Processes {
                upper_air: true,
                ..Processes::default()
            },
        );
        for (phase, rain_m, snow_m) in [(Rain, 0.01, 0.0), (Snow, 0.0, 0.02), (Both, 0.01, 0.02)] {
            let mut trace =
                MeltwaterTrace::from_upper_precipitation(&world, 2..=3, 3..=4, 2, 4, phase)
                    .unwrap();
            assert!(!trace.accepts_upper_precipitation(1));
            assert!(trace.accepts_upper_precipitation(2));
            assert!(trace.accepts_upper_precipitation(3));
            assert!(!trace.accepts_upper_precipitation(4));

            let included = index(3, 4);
            trace.receive_ground_precipitation(index(4, 4), 1.0, 1.0);
            trace.receive_ground_precipitation(index(3, 5), 1.0, 1.0);
            trace.receive_ground_precipitation(included, 0.01, 0.02);
            let totals = trace.totals();
            assert_eq!(totals.initial_m, 0.0);
            assert_eq!(totals.input_rain_m, rain_m);
            assert_eq!(totals.input_snow_m, snow_m);
            assert_eq!(totals.stores_m[TraceStore::Surface as usize], rain_m);
            assert_eq!(totals.stores_m[TraceStore::Snow as usize], snow_m);
            assert_eq!(totals.waiting_for_groundwater_m, rain_m + snow_m);

            trace.transfer(
                (included, TraceStore::Surface),
                (included, TraceStore::Ground),
                0.01,
                0.01,
            );
            let totals = trace.totals();
            assert_eq!(totals.first_groundwater_m, rain_m);
            assert_eq!(totals.balance_error_m, 0.0);
            assert_eq!(totals.first_groundwater_balance_error_m, 0.0);
        }
    }

    #[test]
    fn precipitation_source_rejects_missing_upper_air_and_invalid_bounds() {
        let unsupported = World::new(42, false);
        let from = MeltwaterTrace::from_upper_precipitation;
        let phase = PrecipitationPhase::Both;
        assert!(from(&unsupported, 0..=0, 0..=0, 0, 1, phase).is_none());

        let mut world = World::with_processes(
            42,
            false,
            Processes {
                upper_air: true,
                ..Processes::default()
            },
        );
        world.step();
        assert!(from(&world, 0..=WIDTH, 0..=0, 1, 2, phase).is_none());
        assert!(from(&world, 0..=0, 0..=HEIGHT, 1, 2, phase).is_none());
        assert!(from(&world, 0..=0, 0..=0, 1, 1, phase).is_none());
        assert!(from(&world, 0..=0, 0..=0, 0, 2, phase).is_none());
        assert!(from(&world, 0..=0, 0..=0, 1, 2, phase).is_some());
    }
}
