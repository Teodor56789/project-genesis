//! A closed watershed. Liquid reservoirs store water depth equivalents and salt mass per area.

use crate::air_motion::AirMotion;
use crate::atmosphere::{Atmosphere, FoundingAir, GasScratch};
use crate::canopy::{
    Canopy, CanopyField, Conditions, NUTRIENT_KG_PER_MOL, WATER_DEPTH_PER_MOL, rooted_habitat,
};
use crate::channel::{Face as ChannelFace, Reach, Section};
use crate::crust::Crust;
use crate::geomorphology::{Geomorphology, Scratch};
use crate::heat::{AirScratch, Heat, RainDropDiameter, SurfaceForcing};
use crate::ice::Ice;
use crate::karst::{Karst, Solutes};
use crate::lava::{LavaField, Parcel};
use crate::magma::Eruption;
use crate::meltwater::{MeltwaterTrace, TraceStore};
use crate::offshore::Offshore;
use crate::slope::{self, Landslides, Movement};
use crate::snow::Snow;
use crate::volcanism::Volcanism;

pub const WIDTH: usize = 64;
pub const HEIGHT: usize = 40;
pub const CELLS: usize = WIDTH * HEIGHT;
pub const CELL_METRES: f64 = 100.0;
pub const MINUTES_PER_TICK: u64 = 15;
pub const TICKS_PER_DAY: u64 = 24 * 60 / MINUTES_PER_TICK;
pub const SURFACE: usize = 0;
pub const GROUND: usize = 1;
pub const AIR: usize = 2;
pub const CAVE: usize = 3;
pub const SPRING_OUTLET: usize = index(47, 20);
const YIELD: f64 = 0.23;
const BEDROCK_DEPTH: f64 = 10.0;
const REFERENCE_GROUND_PERMEABILITY: f64 = 0.0004;
const REFERENCE_SATURATED_DEPTH: f64 = 1.60 / YIELD;
pub(crate) const CAVE_VOID_FRACTION: f64 = 0.24;
const CAVE_PRESSURE_STORAGE: f64 = 0.05;
pub const WET: f64 = 0.015;
const CHANNEL_BANKFULL_M: f64 = 0.5;
const ROUTE_DONOR_SHARE: f64 = 0.14;
pub const NUTRIENT_CAPACITY: f64 = 0.00012;
const BIRTH_NUTRIENT: f64 = 0.00010;
const PAIR_PARENT_ENERGY_COST: f64 = 0.625;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InsetChannelWidth(u8);

impl InsetChannelWidth {
    pub const STANDARD: Self = Self(10);

    pub fn new(metres: u64) -> Option<Self> {
        (1..=CELL_METRES as u64)
            .contains(&metres)
            .then_some(Self(metres as u8))
    }

    pub const fn metres(self) -> u8 {
        self.0
    }
}

pub fn gravity() -> f64 {
    let gravitational_constant = 6.67430e-11;
    let mass_kg = 0.63 * 5.9722e24;
    let radius_m: f64 = 0.85 * 6.371e6;
    gravitational_constant * mass_kg / radius_m.powi(2)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Water {
    pub depth: f64,
    pub salt: f64,
    pub nutrient: f64,
}

impl Water {
    pub fn salinity(self) -> f64 {
        // Numerically kg/m³, close to g/kg for dilute water.
        if self.depth > 0.0 {
            self.salt / self.depth
        } else {
            0.0
        }
    }

    pub(crate) fn add(&mut self, other: Self) {
        self.depth += other.depth;
        self.salt += other.salt;
        self.nutrient += other.nutrient;
    }

    pub(crate) fn remove(&mut self, other: Self) {
        self.depth -= other.depth;
        self.salt -= other.salt;
        self.nutrient -= other.nutrient;
    }

    pub(crate) fn parcel(self, depth: f64) -> Self {
        Self {
            depth,
            salt: self.salt * (depth / self.depth),
            nutrient: self.nutrient * (depth / self.depth),
        }
    }
}

/// Water carried through a surface face, per unit cell area.
#[derive(Clone, Debug, Default)]
pub struct SurfaceFlow {
    pub forward: Water,
    pub reverse: Water,
}

/// Exact transfers observed over a simulated day, per unit cell area.
#[derive(Clone, Debug, Default)]
pub struct CellBudget {
    pub initial: [Water; 4],
    pub final_water: [Water; 4],
    pub rain: Water,
    pub evaporation: Water,
    pub infiltration: Water,
    pub soil_initial: Water,
    pub soil_final: Water,
    pub soil_capture: Water,
    pub soil_recharge: Water,
    pub soil_overflow: Water,
    pub soil_ice_initial_m: f64,
    pub soil_ice_final_m: f64,
    pub soil_freeze_m: f64,
    pub soil_thaw_m: f64,
    pub seepage: Water,
    pub bank_seepage_in: Water,
    pub bank_seepage_out: Water,
    pub bank_storage_in: Water,
    pub bank_storage_out: Water,
    /// Signed water and solutes gained by the aquifer from the cave.
    pub cave_ground_exchange: Water,
    /// Pore water and solutes exported onto the surface by a slope failure.
    pub landslide_ground_export: Water,
    /// Forward is from this cell toward its east or south neighbor, respectively.
    pub surface_east: SurfaceFlow,
    pub surface_south: SurfaceFlow,
    /// Signed net transfer into each compartment from routing links, including salt mixing.
    pub routed: [Water; 4],
    pub biological_nutrient: f64,
    pub canopy_ground_exchange: Water,
    pub canopy_soil_exchange: Water,
    pub transpiration_depth: f64,
    pub offshore_exchange: Water,
    pub frozen_surface_m: f64,
    pub snow_initial_m: f64,
    pub snow_final_m: f64,
    pub snowfall_m: f64,
    pub snowmelt_m: f64,
    pub upper_initial_m: f64,
    pub upper_final_m: f64,
    pub upper_exchange_m: f64,
    pub upper_routed_m: f64,
    pub upper_vapor_to_liquid_m: f64,
    pub cloud_initial_m: f64,
    pub cloud_final_m: f64,
    pub cloud_routed_m: f64,
    pub cloud_reflected_shortwave_j_m2: f64,
    pub cloud_net_longwave_j_m2: f64,
    pub sky_net_longwave_j_m2: f64,
    pub regional_vapor_m: f64,
    pub regional_cloud_m: f64,
    pub regional_sensible_j_m2: f64,
    pub upper_rain_m: f64,
    pub upper_rain_evaporated_m: f64,
    pub upper_snow_formed_m: f64,
    pub upper_snow_melted_m: f64,
    pub upper_snow_sublimated_m: f64,
    pub upper_snow_at_ground_m: f64,
    pub upper_snow_transit_initial_m: f64,
    pub upper_snow_transit_final_m: f64,
    pub upper_snow_drift_m: f64,
    pub upper_rain_drift_m: f64,
    pub routed_sensible_heat_j_m2: f64,
    pub routed_dry_gas_mol_m2: crate::atmosphere::Gases,
    pub wind_vertical_vapor_m: f64,
}

impl CellBudget {
    pub fn soil_balance_error(&self) -> Water {
        let mut balance = self.soil_final;
        balance.remove(self.soil_initial);
        balance.remove(self.soil_capture);
        balance.add(self.soil_recharge);
        balance.add(self.soil_overflow);
        balance.remove(self.canopy_soil_exchange);
        balance.depth += self.soil_freeze_m - self.soil_thaw_m;
        balance
    }

    pub fn soil_ice_balance_error_m(&self) -> f64 {
        self.soil_ice_final_m - (self.soil_ice_initial_m + self.soil_freeze_m - self.soil_thaw_m)
    }

    /// Groundwater gained across adjacent aquifer faces, including solute mixing.
    pub fn lateral_ground_exchange(&self) -> Water {
        let mut exchange = self.routed[GROUND];
        exchange.remove(self.bank_storage_in);
        exchange.add(self.bank_seepage_out);
        exchange.remove(self.cave_ground_exchange);
        exchange.add(self.landslide_ground_export);
        exchange
    }

    pub fn balance_error(&self) -> [Water; 4] {
        let mut expected = self.initial;
        expected[SURFACE].add(self.rain);
        expected[SURFACE].add(self.seepage);
        expected[SURFACE].remove(self.evaporation);
        expected[SURFACE].remove(self.infiltration);
        expected[SURFACE].add(self.soil_recharge);
        expected[SURFACE].remove(self.soil_capture);
        expected[SURFACE].add(self.soil_overflow);
        expected[SURFACE].nutrient += self.biological_nutrient;
        expected[SURFACE].add(self.offshore_exchange);
        expected[SURFACE].depth -= self.frozen_surface_m;
        expected[SURFACE].depth += self.snowmelt_m - self.snowfall_m;
        expected[GROUND].add(self.infiltration);
        expected[GROUND].remove(self.seepage);
        expected[GROUND].add(self.canopy_ground_exchange);
        expected[AIR].add(self.evaporation);
        expected[AIR].remove(self.rain);
        expected[AIR].depth += self.transpiration_depth;
        // The ground precipitation budget includes rain and snow that survived the fall.
        expected[AIR].depth += self.upper_rain_m - self.upper_exchange_m;
        expected[AIR].depth += self.upper_snow_transit_initial_m - self.upper_snow_transit_final_m;
        expected[AIR].depth += self.upper_snow_drift_m;
        expected[AIR].depth += self.upper_rain_drift_m;

        let mut error = self.final_water;
        for layer in [SURFACE, GROUND, AIR, CAVE] {
            expected[layer].add(self.routed[layer]);
            error[layer].remove(expected[layer]);
        }
        error
    }

    pub fn upper_air_balance_error_m(&self) -> f64 {
        self.upper_final_m
            - (self.upper_initial_m + self.upper_exchange_m + self.upper_routed_m
                - self.upper_vapor_to_liquid_m
                + self.regional_vapor_m)
    }

    pub fn snow_balance_error_m(&self) -> f64 {
        self.snow_final_m - (self.snow_initial_m + self.snowfall_m - self.snowmelt_m)
    }

    pub fn falling_snow_balance_error_m(&self) -> f64 {
        self.upper_snow_transit_final_m
            - (self.upper_snow_transit_initial_m + self.upper_snow_formed_m
                - self.upper_snow_melted_m
                - self.upper_snow_sublimated_m
                - self.upper_snow_at_ground_m
                + self.upper_snow_drift_m)
    }

    pub fn cloud_balance_error_m(&self) -> f64 {
        self.cloud_final_m
            - (self.cloud_initial_m + self.cloud_routed_m + self.upper_vapor_to_liquid_m
                - self.upper_rain_m
                + self.regional_cloud_m)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Tile {
    pub bed: f64,
    pub founding_bed: f64,
    pub rock_offset: f64,
    pub lava_height: f64,
    pub permeability: f64,
    pub aquifer_thickness_m: f64,
    pub cave_floor: Option<f64>,
    pub cave_roof: Option<f64>,
    pub region: Region,
    pub inset_channel: bool,
    channel_width: InsetChannelWidth,
}

impl Tile {
    fn section(self) -> Option<Section> {
        self.inset_channel.then(|| {
            Section::new(
                self.bed,
                f64::from(self.channel_width.metres()),
                CHANNEL_BANKFULL_M,
            )
            .expect("channel geometry")
        })
    }

    pub fn surface_depth(self, storage: f64) -> f64 {
        self.section()
            .map_or(storage, |section| section.depth_m(storage))
    }

    fn surface_footprint(self, storage: f64) -> f64 {
        self.section()
            .map_or(1.0, |section| section.footprint_fraction(storage))
    }

    pub fn surface_wetted_fraction(self, storage: f64) -> f64 {
        if storage > 0.0 {
            self.surface_footprint(storage)
        } else {
            0.0
        }
    }

    pub fn aquifer_base(self) -> f64 {
        self.bed - self.aquifer_thickness_m
    }

    pub fn ground_head(self, storage: f64) -> f64 {
        let saturated = self.aquifer_thickness_m * YIELD;
        self.aquifer_base() + storage.min(saturated) / YIELD + (storage - saturated).max(0.0) / 0.10
    }

    pub fn saturated_ground_depth(self, storage: f64) -> f64 {
        (storage / YIELD).clamp(0.0, self.aquifer_thickness_m)
    }

    pub(crate) fn storage_for_ground_head(self, head: f64) -> f64 {
        ((head - self.bed + self.aquifer_thickness_m).clamp(0.0, self.aquifer_thickness_m) * YIELD)
            + (head - self.bed).max(0.0) * 0.10
    }

    fn root_water_depth(self, storage: f64) -> f64 {
        ((self.ground_head(storage) - self.bed + 3.0).clamp(0.0, 3.0) * YIELD).min(storage)
    }

    pub fn horizontal_conductivity_ratio(self) -> f64 {
        self.permeability / REFERENCE_GROUND_PERMEABILITY
    }

    pub fn cave_depth(self, storage: f64) -> Option<f64> {
        let clearance = self.cave_roof? - self.cave_floor?;
        Some((storage / CAVE_VOID_FRACTION).min(clearance))
    }

    pub fn cave_head(self, storage: f64) -> Option<f64> {
        let floor = self.cave_floor?;
        let clearance = self.cave_roof? - floor;
        let full = clearance * CAVE_VOID_FRACTION;
        Some(floor + self.cave_depth(storage)? + (storage - full).max(0.0) / CAVE_PRESSURE_STORAGE)
    }
}

fn aquifer_face(a: Tile, a_head: f64, b: Tile, b_head: f64) -> (f64, f64) {
    let base = a.aquifer_base().max(b.aquifer_base());
    let shared_depth = (a.bed.min(b.bed) - base).max(0.0);
    let thickness = |head: f64| (head - base).clamp(0.0, shared_depth);
    let mean_depth = (thickness(a_head) + thickness(b_head)) * 0.5;
    let ka = a.horizontal_conductivity_ratio();
    let kb = b.horizontal_conductivity_ratio();
    let conductivity = 2.0 * ka * kb / (ka + kb);
    (
        conductivity * mean_depth / REFERENCE_SATURATED_DEPTH,
        base + mean_depth * 0.5,
    )
}

fn aquifer_pressure_head(head: f64, face: f64, water: Water) -> f64 {
    // Reference seawater is about 2.5% denser at 35 kg/m³. Bound the
    // approximation before extrapolating into highly concentrated brines.
    let density_ratio = 1.0 + (0.025 / 35.0) * water.salinity().min(45.0);
    (head - face).max(0.0) * density_ratio
}

fn exposed_bank_flow(
    bank: Tile,
    head: f64,
    channel: Tile,
    stage: f64,
    conductance: f64,
    allow_storage: bool,
) -> f64 {
    let opening = channel.bed.max(bank.aquifer_base());
    if allow_storage && stage > head {
        let wet_face = (stage.min(bank.bed) - opening).max(0.0);
        let drop = (stage - head.max(opening)).max(0.0);
        return -conductance
            * bank.horizontal_conductivity_ratio()
            * (wet_face / REFERENCE_SATURATED_DEPTH)
            * drop;
    }
    let wet_face = (head.min(bank.bed) - opening).max(0.0);
    let drop = (head - stage.max(opening)).max(0.0);
    conductance
        * bank.horizontal_conductivity_ratio()
        * (wet_face / REFERENCE_SATURATED_DEPTH)
        * drop
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Region {
    Hills,
    River,
    Lake,
    Coast,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Genome {
    pub salt_optimum: f64,
    pub affinity: f64,
    pub motility: f64,
    pub pair_drive: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Organism {
    pub id: u64,
    pub parent: u64,
    pub other_parent: u64,
    pub generation: u64,
    pub cell: usize,
    pub energy: f64,
    pub nutrient: f64,
    pub age: u64,
    pub genome: Genome,
}

/// An observation of a material event in a completed simulation tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LifeEvent {
    Birth {
        child: Organism,
        parent_genome: Genome,
        mutated: bool,
    },
    Death {
        organism: Organism,
    },
}

#[repr(usize)]
#[derive(Clone, Copy, Debug)]
enum Flux {
    Runoff,
    GroundFlow,
    Vapor,
    Infiltration,
    Seepage,
    CaveExchange,
    CaveFlow,
    Spring,
    SpringBackflow,
    SoluteMixing,
    Evaporation,
    Rain,
    NutrientUptake,
    NutrientReturn,
    NutrientMineralization,
}

pub(crate) const SIMPLE_FLUX_COUNT: usize = Flux::Rain as usize + 1;

pub const FLUX_NAMES: [&str; 15] = [
    "runoff",
    "ground flow",
    "vapor transport",
    "infiltration",
    "seepage",
    "cave exchange",
    "cave flow",
    "spring discharge",
    "spring backflow",
    "salt mixing",
    "evaporation",
    "rain",
    "nutrient uptake",
    "nutrient detritus",
    "nutrient decay",
];

#[derive(Clone, Copy)]
struct Link {
    a: (usize, usize),
    b: (usize, usize),
    flux: Flux,
    conductance: f64,
    wind: f64,
    mixing: f64,
}

struct ChannelRouting {
    reach: Reach,
    cells: Vec<usize>,
    link_indices: Vec<usize>,
    water: Vec<Water>,
}

impl ChannelRouting {
    fn new(terrain: &[Tile], links: &[Link], face: ChannelFace) -> Self {
        let mut sections = Vec::new();
        let mut cells = Vec::new();
        let mut lookup = vec![None; terrain.len()];
        for (cell, tile) in terrain.iter().enumerate() {
            if let Some(section) = tile.section() {
                lookup[cell] = Some(sections.len());
                sections.push(section);
                cells.push(cell);
            }
        }
        let mut link_indices = Vec::new();
        let mut faces = Vec::new();
        for (index, link) in links.iter().enumerate() {
            if matches!(link.flux, Flux::Runoff)
                && let (Some(a), Some(b)) = (lookup[link.a.0], lookup[link.b.0])
            {
                link_indices.push(index);
                faces.push(([a, b], face));
            }
        }
        // World links visit ascending cells, east before south. Reach keeps
        // that same endpoint order, so each discharge maps to its original link.
        debug_assert!(faces.windows(2).all(|pair| pair[0].0 < pair[1].0));
        let water = vec![Water::default(); cells.len()];
        let reach = Reach::new(sections, faces).expect("unique inset links");
        Self {
            reach,
            cells,
            link_indices,
            water,
        }
    }

    fn plan(
        &mut self,
        terrain: &[Tile],
        previous: &[[Water; 4]],
    ) -> impl Iterator<Item = (usize, f64)> + '_ {
        for ((&cell, section), water) in self
            .cells
            .iter()
            .zip(self.reach.sections_mut())
            .zip(&mut self.water)
        {
            *section = terrain[cell].section().expect("inset reach cell");
            *water = previous[cell][SURFACE];
        }
        let transfers = self
            .reach
            .plan(
                &self.water,
                (MINUTES_PER_TICK * 60) as f64,
                ROUTE_DONOR_SHARE,
            )
            .expect("one water store per channel section");
        self.link_indices
            .iter()
            .copied()
            .zip(transfers.iter().copied())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub(crate) tick: u64,
    pub(crate) rng: u64,
    pub(crate) terrain_seed: Option<u64>,
    pub(crate) tributary_terrain: bool,
    pub(crate) estuary_terrain: bool,
    pub(crate) unconfined_groundwater: bool,
    pub(crate) density_groundwater: bool,
    pub(crate) seeded_aquifer: bool,
    pub(crate) bank_seepage: bool,
    pub(crate) bank_storage: bool,
    pub(crate) inset_channels: bool,
    pub(crate) shared_channel_flow: bool,
    pub(crate) channel_width: InsetChannelWidth,
    pub(crate) water: Vec<[Water; 4]>,
    pub(crate) population: Vec<Organism>,
    pub(crate) detritus: Option<Vec<f64>>,
    pub(crate) geomorphology: Option<Geomorphology>,
    pub(crate) atmosphere: Option<Atmosphere>,
    pub(crate) crust: Option<Crust>,
    pub(crate) volcanism: Option<Volcanism>,
    pub(crate) seasons: bool,
    pub(crate) landslides: Option<Landslides>,
    pub(crate) root_stability: bool,
    pub(crate) vegetation: Option<CanopyField>,
    pub(crate) lava: Option<LavaField>,
    pub(crate) offshore: Option<Offshore>,
    pub(crate) heat: Option<Heat>,
    pub(crate) air_motion: Option<AirMotion>,
    pub(crate) ice: Option<Ice>,
    pub(crate) snow: Option<Snow>,
    pub(crate) soil_water: Option<crate::soil_water::SoilWater>,
    pub(crate) paired_reproduction: bool,
    pub(crate) greenhouse: bool,
    pub(crate) weather: bool,
    pub(crate) thermal_condensation: bool,
    pub(crate) karst: Option<Karst>,
    pub(crate) next_id: u64,
    pub(crate) deaths: u64,
    pub(crate) births: u64,
    pub(crate) mutations: u64,
    pub(crate) flux: [Water; FLUX_NAMES.len()],
    pub(crate) initial: Water,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Processes {
    pub seeded_terrain: bool,
    pub tributary_terrain: bool,
    pub estuary_terrain: bool,
    pub unconfined_groundwater: bool,
    pub density_groundwater: bool,
    pub seeded_aquifer: bool,
    pub bank_seepage: bool,
    pub bank_storage: bool,
    pub inset_channels: bool,
    pub shared_channel_flow: bool,
    pub channel_width: Option<InsetChannelWidth>,
    pub nutrients: bool,
    pub geomorphology: bool,
    pub graded_sediment: bool,
    pub erodible_deposits: bool,
    pub atmosphere: Option<FoundingAir>,
    pub tectonics: bool,
    pub volcanism: bool,
    pub seasons: bool,
    pub landslides: bool,
    pub root_stability: bool,
    pub vegetation: bool,
    pub soil_root_uptake: bool,
    pub plant_dispersal: bool,
    pub lava_flow: bool,
    pub tides: bool,
    pub thermal: bool,
    pub air_momentum: bool,
    pub air_heat_transport: bool,
    pub air_gas_transport: bool,
    pub air_circulation: bool,
    pub warm_clouds: bool,
    pub cloud_shading: bool,
    pub cloud_infrared: bool,
    pub regional_air: bool,
    pub regional_air_humidity_percent: Option<u8>,
    pub ice: bool,
    pub snowpack: bool,
    pub snow_insulation: bool,
    pub falling_snow: bool,
    pub finite_snow_flight: bool,
    pub snow_wind_drift: bool,
    pub rain_wind_drift: bool,
    pub rain_drop_diameter: Option<RainDropDiameter>,
    pub rain_drop_spectrum: bool,
    pub soil_recharge: bool,
    pub frozen_soil: bool,
    pub paired_reproduction: bool,
    /// Shift the founding temperature and deep thermal boundary by up to 40 K.
    pub background_temperature_offset_k: i8,
    pub greenhouse: bool,
    pub weather: bool,
    pub thermal_condensation: bool,
    pub upper_air: bool,
    pub observe_precipitation: bool,
    pub rain_recycling: bool,
    pub finite_rain_evaporation: bool,
    pub karst: bool,
}

pub struct World {
    pub(crate) state: State,
    terrain: Vec<Tile>,
    links: Vec<Link>,
    channel_face: Option<ChannelFace>,
    channel_routing: Option<ChannelRouting>,
    neighbors: Vec<[Option<usize>; 4]>,
    previous: Vec<[Water; 4]>,
    heads: Vec<[f64; 4]>,
    occupied: Vec<bool>,
    sediment_scratch: Option<Scratch>,
    slope_movements: Vec<Movement>,
    lava_parcels: Vec<Parcel>,
    air_heat_scratch: Option<AirScratch>,
    karst_scratch: Option<Vec<[Solutes; 4]>>,
    gas_scratch: Option<GasScratch>,
}

pub const fn index(x: usize, y: usize) -> usize {
    y * WIDTH + x
}

struct TerrainLayout {
    bends: [f64; 4],
    lake_floor_shift_m: f64,
    valley_width: f64,
    coastal_depth: f64,
    permeability: f64,
    tributary: Option<Tributary>,
    estuary: Option<Estuary>,
    aquifer_controls: Option<[[f64; 3]; 3]>,
}

struct Tributary {
    join: usize,
    headwater_offset: f64,
    grade: f64,
    width: f64,
    permeability: f64,
}

struct Estuary {
    head: usize,
    bend: f64,
    mouth_halfwidth: f64,
    head_depth: f64,
}

impl TerrainLayout {
    fn founded(seed: u64, tributary: bool, estuary: bool, seeded_aquifer: bool) -> Self {
        let mut terrain_rng = seed ^ 0x9643_e7b1_43b0_a2ef;
        let mut estuary_rng = seed ^ 0x37dc_61e8_d55b_ae1c;
        let mut aquifer_rng = seed ^ 0xb57c_11a3_89cd_e679;
        Self {
            bends: std::array::from_fn(|_| 6.0 * random(&mut terrain_rng) - 3.0),
            lake_floor_shift_m: 2.4 * random(&mut terrain_rng) - 1.2,
            valley_width: 0.8 + 0.5 * random(&mut terrain_rng),
            coastal_depth: 0.85 + 0.3 * random(&mut terrain_rng),
            permeability: 0.75 + 0.5 * random(&mut terrain_rng),
            tributary: tributary.then(|| Tributary {
                join: 14 + (5.0 * random(&mut terrain_rng)) as usize,
                headwater_offset: 9.0 + 5.0 * random(&mut terrain_rng),
                grade: 0.10 + 0.18 * random(&mut terrain_rng),
                width: 0.55 + 0.4 * random(&mut terrain_rng),
                permeability: 0.55 + 1.10 * random(&mut terrain_rng),
            }),
            estuary: estuary.then(|| Estuary {
                head: 48 + (3.0 * random(&mut estuary_rng)) as usize,
                bend: 3.0 * random(&mut estuary_rng) - 1.5,
                mouth_halfwidth: 3.0 + 1.8 * random(&mut estuary_rng),
                head_depth: 0.30 + 0.21 * random(&mut estuary_rng),
            }),
            aquifer_controls: seeded_aquifer.then(|| {
                std::array::from_fn(|_| {
                    std::array::from_fn(|_| 4.0 + 12.0 * random(&mut aquifer_rng))
                })
            }),
        }
    }

    fn center(&self, x: usize) -> f64 {
        let [a, b, c, d] = self.bends;
        let knots = [(0, a), (12, b), (24, c), (30, 0.0), (39, d), (47, 0.0)];
        for pair in knots.windows(2) {
            let (x0, y0) = pair[0];
            let (x1, y1) = pair[1];
            if x <= x1 {
                return 20.0 + y0 + (y1 - y0) * ((x - x0) as f64 / (x1 - x0) as f64);
            }
        }
        20.0
    }

    fn tributary_valley(&self, x: usize, y: usize) -> Option<(f64, f64, f64)> {
        let branch = self.tributary.as_ref().filter(|branch| x < branch.join)?;
        let center = |x| {
            self.center(x) - branch.headwater_offset * (branch.join - x) as f64 / branch.join as f64
        };
        // A one-cell cross section covers the bend into the next column. The
        // two columns share a channel row even when the centerline shifts.
        let offset = distance_from_span(y as f64, center(x), center(x + 1));
        let rise = branch.grade * (branch.join - x) as f64
            + 1.35 * offset / branch.width
            + 0.016 * offset * offset;
        Some((rise, offset, branch.permeability))
    }

    fn estuary_bed(&self, x: usize, y: usize) -> Option<f64> {
        let inlet = self
            .estuary
            .as_ref()
            .filter(|inlet| (inlet.head..52).contains(&x))?;
        let reach = (x - inlet.head) as f64 / (52 - inlet.head) as f64;
        let center = 20.0 + inlet.bend * reach;
        let halfwidth = 1.0 + (inlet.mouth_halfwidth - 1.0) * reach;
        let depth = inlet.head_depth + (1.45 * self.coastal_depth - inlet.head_depth) * reach;
        let offset = (y as f64 - center).abs();
        let bed = depth * (offset / halfwidth - 1.0);
        (offset < halfwidth + 2.0).then_some(bed)
    }

    fn aquifer_thickness(&self, x: usize, y: usize) -> f64 {
        let Some(depths) = self.aquifer_controls.as_ref() else {
            return BEDROCK_DEPTH;
        };
        let (u, v) = (
            2.0 * x as f64 / (WIDTH - 1) as f64,
            2.0 * y as f64 / (HEIGHT - 1) as f64,
        );
        let (i, j) = ((u as usize).min(1), (v as usize).min(1));
        let (u, v) = (u - i as f64, v - j as f64);
        let along = |row: usize| depths[row][i] + u * (depths[row][i + 1] - depths[row][i]);
        along(j) + v * (along(j + 1) - along(j))
    }
}

fn distance_from_span(y: f64, a: f64, b: f64) -> f64 {
    (a.min(b) - y).max(y - a.max(b)).max(0.0)
}

fn terrain_at(x: usize, y: usize, layout: Option<&TerrainLayout>) -> Tile {
    let mut slope = match x {
        0..=18 => 42.0 - 1.5 * x as f64,
        19..=24 => 15.0 - (x - 18) as f64 * 1.2,
        25..=30 => 7.8 + (x - 24) as f64 * 0.85,
        31..=51 => 12.9 - (x - 30) as f64 * 0.66,
        _ => -1.45 - 0.25 * (x - 52) as f64 - 0.32 * (x - 52).pow(2) as f64,
    };
    let lake_weight = (1.0 - x.abs_diff(24) as f64 / 6.0).max(0.0);
    let mut offset = y.abs_diff(20) as f64;
    let mut width = 1.0;
    if let Some(layout) = layout {
        let center = layout.center(x);
        offset = if layout.tributary.is_some() || layout.estuary.is_some() {
            distance_from_span(y as f64, center, layout.center(x + 1))
        } else {
            (y as f64 - center).abs()
        };
        width = layout.valley_width;
        if x >= 52 {
            slope *= layout.coastal_depth;
        } else {
            slope += lake_weight * layout.lake_floor_shift_m;
        }
    }
    let valley = if x >= 52 {
        0.015 * offset
    } else {
        let broadening = 1.0 + 2.4 * (1.0 - x.abs_diff(24) as f64 / 7.0).max(0.0);
        offset * 1.35 / (broadening * width) + 0.016 * offset * offset
    };
    let (valley, offset, substrate) = layout
        .and_then(|layout| layout.tributary_valley(x, y))
        .filter(|&(rise, _, _)| rise < valley)
        .unwrap_or((valley, offset, 1.0));
    let inlet_bed = layout.and_then(|layout| layout.estuary_bed(x, y));
    let bed = inlet_bed.map_or(slope + valley, |inlet| inlet.min(slope + valley));
    let cave_floor = (y == 21 && (12..=34).contains(&x)).then(|| {
        let floor = if x <= 24 {
            14.5 - 9.7 * (x - 12) as f64 / 12.0
        } else {
            4.8 - 1.4 * (x - 24) as f64 / 10.0
        };
        floor
            + layout.map_or(0.0, |layout| {
                lake_weight * layout.lake_floor_shift_m.min(0.0)
            })
    });
    let cave_roof = cave_floor.map(|floor| (floor + 2.5).min(bed - 1.0));
    let lake_minimum_depth =
        if layout.is_some_and(|layout| layout.tributary.is_some() || layout.estuary.is_some()) {
            WET
        } else {
            0.0
        };
    let region = if x >= 52 || inlet_bed.is_some_and(|bed| bed <= -WET) {
        Region::Coast
    } else if (19..30).contains(&x) && bed < 13.0 && 13.0 - bed >= lake_minimum_depth {
        Region::Lake
    } else if offset <= 0.75 {
        Region::River
    } else {
        Region::Hills
    };
    let permeability = match region {
        Region::River => 0.00020,
        Region::Lake => 0.00010,
        Region::Coast => 0.00012,
        Region::Hills => 0.00040 + ((3 * x + y) % 8) as f64 * 0.00008,
    };
    Tile {
        bed,
        founding_bed: bed,
        rock_offset: 0.0,
        lava_height: 0.0,
        permeability: permeability * layout.map_or(1.0, |layout| layout.permeability) * substrate,
        aquifer_thickness_m: layout.map_or(BEDROCK_DEPTH, |layout| layout.aquifer_thickness(x, y)),
        cave_floor,
        cave_roof,
        region,
        inset_channel: false,
        channel_width: InsetChannelWidth::STANDARD,
    }
}

fn terrain_from_state(state: &State) -> Vec<Tile> {
    let layout = state.terrain_seed.map(|seed| {
        TerrainLayout::founded(
            seed,
            state.tributary_terrain,
            state.estuary_terrain,
            state.seeded_aquifer,
        )
    });
    let mut terrain: Vec<_> = (0..CELLS)
        .map(|i| terrain_at(i % WIDTH, i / WIDTH, layout.as_ref()))
        .collect();
    if state.inset_channels {
        for (i, tile) in terrain.iter_mut().enumerate() {
            tile.inset_channel = i % WIDTH < 30 && tile.region == Region::River;
            tile.channel_width = state.channel_width;
        }
    }
    if let Some(crust) = &state.crust {
        for (i, tile) in terrain.iter_mut().enumerate() {
            let offset = crust.vertical_offset(i % WIDTH, i / WIDTH);
            tile.rock_offset = offset;
            tile.bed += offset;
            tile.cave_floor = tile.cave_floor.map(|floor| floor + offset);
            tile.cave_roof = tile.cave_roof.map(|roof| roof + offset);
        }
    }
    if let Some(karst) = &state.karst {
        for (i, tile) in terrain.iter_mut().enumerate() {
            if let Some(roof) = &mut tile.cave_roof {
                *roof += karst.wall_volume_change_m3_per_m2(i) / CAVE_VOID_FRACTION;
            }
        }
    }
    if let Some(lava) = &state.lava {
        for (tile, cell) in terrain.iter_mut().zip(lava.cells()) {
            tile.lava_height = cell.thickness_m();
            tile.bed += tile.lava_height;
        }
    } else if let Some(volcanism) = &state.volcanism {
        let tile = &mut terrain[volcanism.vent];
        tile.lava_height = volcanism.elevation_change(volcanism.vent);
        tile.bed += tile.lava_height;
    }
    if let Some(sediment) = &state.geomorphology {
        sediment.rebuild_elevation(&mut terrain);
    }
    terrain
}

impl World {
    pub fn new(seed: u64, life: bool) -> Self {
        Self::with_processes(seed, life, Processes::default())
    }

    pub fn with_nutrient_cycle(seed: u64, life: bool) -> Self {
        Self::with_processes(
            seed,
            life,
            Processes {
                nutrients: true,
                ..Processes::default()
            },
        )
    }

    pub fn with_processes(seed: u64, life: bool, processes: Processes) -> Self {
        let vegetation = processes.vegetation
            || processes.root_stability
            || processes.plant_dispersal
            || processes.soil_root_uptake;
        let landslides = processes.landslides || processes.root_stability;
        let nutrient_cycle = processes.nutrients || vegetation;
        let regional_air =
            processes.regional_air || processes.regional_air_humidity_percent.is_some();
        let cloud_infrared = processes.cloud_infrared || regional_air;
        let cloud_shading = processes.cloud_shading || cloud_infrared;
        let finite_snow_flight = processes.finite_snow_flight || processes.snow_wind_drift;
        let falling_snow = processes.falling_snow || finite_snow_flight;
        let warm_clouds =
            processes.warm_clouds || cloud_shading || falling_snow || processes.rain_wind_drift;
        let air_circulation = processes.air_circulation || warm_clouds;
        let rain_drop_spectrum =
            processes.rain_drop_spectrum && processes.rain_drop_diameter.is_none();
        let rain_recycling = processes.rain_recycling
            || air_circulation
            || processes.finite_rain_evaporation
            || processes.rain_drop_diameter.is_some()
            || rain_drop_spectrum;
        let upper_air = processes.upper_air || rain_recycling || processes.observe_precipitation;
        let air_gas_transport = processes.air_gas_transport || air_circulation;
        let air_heat_transport = processes.air_heat_transport || air_gas_transport;
        let air_momentum = processes.air_momentum || air_heat_transport;
        let thermal_condensation = processes.thermal_condensation
            || processes.snowpack
            || processes.snow_insulation
            || upper_air;
        let terrain_seed = (processes.seeded_terrain
            || processes.tributary_terrain
            || processes.estuary_terrain
            || processes.seeded_aquifer)
            .then_some(seed);
        let layout = terrain_seed.map(|seed| {
            TerrainLayout::founded(
                seed,
                processes.tributary_terrain,
                processes.estuary_terrain,
                processes.seeded_aquifer,
            )
        });
        let mut state = State {
            tick: 0,
            rng: seed,
            terrain_seed,
            tributary_terrain: processes.tributary_terrain,
            estuary_terrain: processes.estuary_terrain,
            unconfined_groundwater: processes.unconfined_groundwater
                || processes.density_groundwater
                || processes.seeded_aquifer
                || processes.bank_seepage
                || processes.bank_storage,
            density_groundwater: processes.density_groundwater,
            seeded_aquifer: processes.seeded_aquifer,
            bank_seepage: processes.bank_seepage || processes.bank_storage,
            bank_storage: processes.bank_storage,
            inset_channels: processes.inset_channels
                || processes.shared_channel_flow
                || processes.channel_width.is_some(),
            shared_channel_flow: processes.shared_channel_flow,
            channel_width: processes
                .channel_width
                .unwrap_or(InsetChannelWidth::STANDARD),
            water: Vec::with_capacity(CELLS),
            population: Vec::with_capacity(if life { 2 * CELLS } else { 0 }),
            detritus: nutrient_cycle.then(|| vec![0.001; CELLS]),
            geomorphology: (processes.geomorphology
                || processes.graded_sediment
                || landslides
                || processes.erodible_deposits)
                .then(|| {
                    let mut landscape = Geomorphology::found();
                    landscape.erodible_deposits = processes.erodible_deposits;
                    if processes.graded_sediment {
                        landscape.enable_graded_sediment();
                    }
                    landscape
                }),
            atmosphere: None,
            crust: processes.tectonics.then(|| Crust::founded(seed, gravity())),
            volcanism: (processes.volcanism || processes.lava_flow)
                .then(|| Volcanism::found(seed, gravity())),
            seasons: processes.seasons,
            landslides: landslides.then(Landslides::default),
            root_stability: processes.root_stability,
            vegetation: None,
            lava: processes.lava_flow.then(LavaField::found),
            offshore: processes.tides.then(|| Offshore::founded(nutrient_cycle)),
            heat: None,
            air_motion: air_momentum.then(|| {
                let mut air = AirMotion::resting();
                air.transports_heat = air_heat_transport;
                air.transports_dry_gases = air_gas_transport;
                air.circulates_vapor = air_circulation;
                air
            }),
            ice: processes.ice.then(Ice::found),
            snow: (processes.snowpack || processes.snow_insulation || falling_snow).then(|| {
                let mut snow = Snow::found();
                snow.insulates = processes.snow_insulation;
                snow.falling_snow = falling_snow;
                snow
            }),
            soil_water: (processes.soil_recharge
                || processes.frozen_soil
                || processes.soil_root_uptake)
                .then(|| {
                    let mut soil = crate::soil_water::SoilWater::found();
                    soil.frozen = processes.frozen_soil;
                    soil
                }),
            paired_reproduction: processes.paired_reproduction,
            greenhouse: processes.greenhouse,
            weather: processes.weather && !air_momentum,
            thermal_condensation,
            karst: None,
            next_id: 1,
            deaths: 0,
            births: 0,
            mutations: 0,
            flux: [Water::default(); FLUX_NAMES.len()],
            initial: Water::default(),
        };
        for cell in 0..CELLS {
            let x = cell % WIDTH;
            let y = cell / WIDTH;
            let tile = terrain_at(x, y, layout.as_ref());
            let depth = match tile.region {
                Region::Coast => -tile.bed,
                Region::Lake => 13.0 - tile.bed,
                Region::River => {
                    if x < 30 {
                        0.40
                    } else {
                        0.56
                    }
                }
                Region::Hills => 0.0,
            };
            let sea = tile.region == Region::Coast;
            let groundwater = if sea {
                tile.storage_for_ground_head(0.0)
            } else if processes.seeded_aquifer {
                let reference_head = tile.bed - BEDROCK_DEPTH + 1.60 / YIELD;
                tile.storage_for_ground_head(reference_head)
            } else {
                1.60
            };
            state.water.push([
                Water {
                    depth,
                    salt: if sea { depth * 35.0 } else { 0.0 },
                    nutrient: if nutrient_cycle {
                        depth * if sea { 0.000008 } else { 0.000035 }
                    } else {
                        0.0
                    },
                },
                Water {
                    depth: groundwater,
                    salt: if sea { groundwater * 35.0 } else { 0.0 },
                    nutrient: if nutrient_cycle {
                        groundwater * 0.000025
                    } else {
                        0.0
                    },
                },
                Water {
                    depth: 0.016,
                    salt: 0.0,
                    nutrient: 0.0,
                },
                Water {
                    depth: if tile.cave_floor.is_some() { 0.12 } else { 0.0 },
                    salt: 0.0,
                    nutrient: 0.0,
                },
            ]);
        }
        if life {
            // The optional trait must not shift the founding draws shared by both modes.
            let mut pair_rng = seed ^ 0x91d4_ba6c_57e2_304f;
            for x in [5, 9, 14, 20, 23, 25, 27, 30, 36, 43, 50, 53, 56, 59] {
                let cell = index(
                    x,
                    layout
                        .as_ref()
                        .map_or(20, |layout| layout.center(x).round() as usize),
                );
                state.population.push(Organism {
                    id: state.next_id,
                    parent: 0,
                    other_parent: 0,
                    generation: 0,
                    cell,
                    age: 0,
                    energy: 1.30,
                    nutrient: if nutrient_cycle { 0.000085 } else { 0.0 },
                    genome: Genome {
                        salt_optimum: if state.water[cell][SURFACE].salt > 0.0 {
                            34.0
                        } else {
                            0.5
                        },
                        affinity: 0.85 + random(&mut state.rng) * 0.25,
                        motility: 0.35 + random(&mut state.rng) * 0.30,
                        pair_drive: if processes.paired_reproduction {
                            0.45 + random(&mut pair_rng) * 0.50
                        } else {
                            0.0
                        },
                    },
                });
                state.next_id += 1;
            }
        }
        if vegetation {
            let cells = state
                .water
                .iter()
                .enumerate()
                .map(|(i, water)| {
                    let tile = terrain_at(i % WIDTH, i / WIDTH, layout.as_ref());
                    let rooted =
                        life && matches!(tile.region, Region::Hills) && water[SURFACE].depth < WET;
                    Canopy {
                        live_moles_m2: if rooted { 0.25 } else { 0.0 },
                        litter_moles_m2: 0.0,
                    }
                })
                .collect();
            let mut canopy = CanopyField::found(cells);
            canopy.dispersal = processes.plant_dispersal;
            canopy.soil_root_uptake = processes.soil_root_uptake;
            state.vegetation = Some(canopy);
        }
        state.initial = total_inventory(&state);
        state.atmosphere = processes
            .atmosphere
            .or_else(|| {
                (state.volcanism.is_some()
                    || vegetation
                    || processes.greenhouse
                    || processes.karst
                    || air_gas_transport)
                    .then(FoundingAir::default)
            })
            .map(|initial| Atmosphere::found(&state.water, gravity(), initial));
        if let Some((pool, atmosphere)) = state.offshore.as_mut().zip(state.atmosphere.as_mut()) {
            let edge = index(WIDTH - 1, HEIGHT / 2);
            let scale = pool.water.depth / state.water[edge][SURFACE].depth;
            for species in 0..pool.dissolved.len() {
                pool.dissolved[species] =
                    atmosphere.cells[edge].dissolved[SURFACE][species] * scale;
                atmosphere.initial[species] += pool.dissolved[species];
            }
        }
        if processes.thermal
            || processes.frozen_soil
            || processes.background_temperature_offset_k != 0
            || air_momentum
            || processes.ice
            || processes.greenhouse
            || processes.weather
            || thermal_condensation
        {
            let mut heat = Heat::found(
                &terrain_from_state(&state),
                &state.water,
                upper_air,
                rain_recycling,
                processes.background_temperature_offset_k,
            );
            if warm_clouds {
                heat.enable_clouds(&state.water);
            }
            heat.cloud_shading = cloud_shading;
            heat.cloud_infrared = cloud_infrared;
            heat.finite_rain_evaporation = processes.finite_rain_evaporation
                || finite_snow_flight
                || processes.rain_wind_drift
                || processes.rain_drop_diameter.is_some()
                || rain_drop_spectrum;
            if finite_snow_flight {
                heat.snow_in_transit_m = Some(vec![0.0; CELLS]);
            }
            heat.snow_wind_drift = processes.snow_wind_drift;
            heat.rain_wind_drift = processes.rain_wind_drift;
            heat.rain_drop_diameter = processes.rain_drop_diameter;
            heat.rain_drop_spectrum = rain_drop_spectrum;
            if processes.observe_precipitation {
                heat.ground_precipitation_m = Some(vec![[0.0; 2]; CELLS]);
            }
            if regional_air {
                let humidity = processes.regional_air_humidity_percent.unwrap_or(50);
                heat.enable_regional_air(&state.water, humidity);
                state.initial.depth += heat.regional_air().unwrap().water_inventory();
            }
            state.heat = Some(heat);
        }
        if processes.karst {
            state.karst = Some(Karst::found(&terrain_from_state(&state)));
        }
        Self::from_state(state)
    }

    pub(crate) fn from_state(mut state: State) -> Self {
        if !state.population.is_empty() {
            state.population.reserve(2 * CELLS - state.population.len());
        }
        let terrain = terrain_from_state(&state);
        let air_heat_scratch = state.heat.as_ref().map(AirScratch::new);
        let karst_scratch = state.karst.as_ref().map(|karst| karst.liquid.clone());
        let sediment_scratch = state
            .geomorphology
            .as_ref()
            .map(|model| Scratch::new(gravity(), model.coarse_cells().is_some()));
        let gas_scratch = state
            .atmosphere
            .as_ref()
            .map(|air| GasScratch::new(air, gravity()));
        let mut links = Vec::new();
        let mut neighbors = Vec::with_capacity(CELLS);
        let gravity_factor = (gravity() / 9.80665).sqrt();
        for i in 0..CELLS {
            let x = i % WIDTH;
            let y = i / WIDTH;
            let west = (x > 0).then(|| i - 1);
            let east = (x + 1 < WIDTH).then_some(i + 1);
            let north = (y > 0).then(|| i - WIDTH);
            let south = (y + 1 < HEIGHT).then_some(i + WIDTH);
            neighbors.push([west, east, north, south]);
            for j in [east, south].into_iter().flatten() {
                links.push(Link {
                    a: (i, SURFACE),
                    b: (j, SURFACE),
                    flux: Flux::Runoff,
                    conductance: 0.045 * gravity_factor,
                    wind: 0.0,
                    mixing: if x >= 51 { 0.08 } else { 0.016 },
                });
                links.push(Link {
                    a: (i, GROUND),
                    b: (j, GROUND),
                    flux: Flux::GroundFlow,
                    conductance: 0.00085 * gravity_factor,
                    wind: 0.0,
                    mixing: 0.00005,
                });
                if state.bank_seepage {
                    for (bank, channel) in [(i, j), (j, i)] {
                        links.push(Link {
                            a: (bank, GROUND),
                            b: (channel, SURFACE),
                            flux: Flux::Seepage,
                            conductance: 0.00085 * gravity_factor,
                            wind: 0.0,
                            mixing: 0.0,
                        });
                    }
                }
                links.push(Link {
                    a: (i, AIR),
                    b: (j, AIR),
                    flux: Flux::Vapor,
                    conductance: 0.08,
                    wind: if east == Some(j) { 0.10 } else { 0.0 },
                    mixing: 0.0,
                });
                if terrain[i].cave_floor.is_some() && terrain[j].cave_floor.is_some() {
                    links.push(Link {
                        a: (i, CAVE),
                        b: (j, CAVE),
                        flux: Flux::CaveFlow,
                        // Limit explicit flow for the stiffer pressurized storage regime.
                        conductance: 0.010 * gravity_factor,
                        wind: 0.0,
                        mixing: 0.015,
                    });
                }
            }
            if terrain[i].cave_floor.is_some() {
                links.push(Link {
                    a: (i, GROUND),
                    b: (i, CAVE),
                    flux: Flux::CaveExchange,
                    conductance: 0.00045,
                    wind: 0.0,
                    mixing: 0.0,
                });
            }
        }
        links.push(Link {
            a: (index(34, 21), CAVE),
            b: (SPRING_OUTLET, SURFACE),
            flux: Flux::Spring,
            conductance: 0.012,
            wind: 0.0,
            mixing: 0.0,
        });
        let channel_face = state.inset_channels.then(|| {
            ChannelFace::new(
                f64::MIN,
                f64::from(state.channel_width.metres()),
                CELL_METRES,
                0.035,
            )
            .expect("channel face geometry")
        });
        let channel_routing = state.shared_channel_flow.then(|| {
            ChannelRouting::new(&terrain, &links, channel_face.expect("shared inset flow"))
        });
        Self {
            state,
            terrain,
            links,
            channel_face,
            channel_routing,
            neighbors,
            previous: vec![[Water::default(); 4]; CELLS],
            heads: vec![[0.0; 4]; CELLS],
            occupied: vec![false; CELLS],
            sediment_scratch,
            slope_movements: Vec::new(),
            lava_parcels: Vec::new(),
            air_heat_scratch,
            karst_scratch,
            gas_scratch,
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }
    pub fn tick(&self) -> u64 {
        self.state.tick
    }

    pub fn terrain_seed(&self) -> Option<u64> {
        self.state.terrain_seed
    }

    pub fn has_tributary_terrain(&self) -> bool {
        self.state.tributary_terrain
    }

    pub fn has_estuary_terrain(&self) -> bool {
        self.state.estuary_terrain
    }

    pub fn has_unconfined_groundwater(&self) -> bool {
        self.state.unconfined_groundwater
    }

    pub fn has_density_groundwater(&self) -> bool {
        self.state.density_groundwater
    }

    pub fn has_seeded_aquifer(&self) -> bool {
        self.state.seeded_aquifer
    }

    pub fn has_bank_seepage(&self) -> bool {
        self.state.bank_seepage
    }

    pub fn has_bank_storage(&self) -> bool {
        self.state.bank_storage
    }
    pub fn has_inset_channels(&self) -> bool {
        self.state.inset_channels
    }

    pub fn inset_channel_width(&self) -> Option<InsetChannelWidth> {
        self.state
            .inset_channels
            .then_some(self.state.channel_width)
    }

    pub fn has_shared_channel_flow(&self) -> bool {
        self.state.shared_channel_flow
    }
    pub fn terrain(&self) -> &[Tile] {
        &self.terrain
    }
    pub fn water(&self) -> &[[Water; 4]] {
        &self.state.water
    }
    pub fn population(&self) -> &[Organism] {
        &self.state.population
    }
    pub fn births(&self) -> u64 {
        self.state.births
    }
    pub fn deaths(&self) -> u64 {
        self.state.deaths
    }
    pub fn mutations(&self) -> u64 {
        self.state.mutations
    }
    pub fn volcanism(&self) -> Option<&Volcanism> {
        self.state.volcanism.as_ref()
    }

    pub fn crust(&self) -> Option<&Crust> {
        self.state.crust.as_ref()
    }

    pub fn atmosphere(&self) -> Option<&Atmosphere> {
        self.state.atmosphere.as_ref()
    }

    pub fn geomorphology(&self) -> Option<&Geomorphology> {
        self.state.geomorphology.as_ref()
    }

    /// Edge-adjacent grid cells in west, east, north, south order.
    pub fn neighbor_cells(&self) -> &[[Option<usize>; 4]] {
        &self.neighbors
    }

    pub fn has_nutrient_cycle(&self) -> bool {
        self.state.detritus.is_some()
    }

    pub fn fluxes(&self) -> &[Water] {
        if self.has_nutrient_cycle() {
            &self.state.flux
        } else {
            &self.state.flux[..SIMPLE_FLUX_COUNT]
        }
    }

    /// Cumulative transfers from the cave to the outlet and from the outlet to the cave.
    pub fn spring_exchange_totals(&self) -> (Water, Water) {
        (
            self.state.flux[Flux::Spring as usize],
            self.state.flux[Flux::SpringBackflow as usize],
        )
    }

    pub fn initial_inventory(&self) -> Water {
        self.state.initial
    }
    pub fn inventory(&self) -> Water {
        total_inventory(&self.state)
    }

    pub fn light(&self) -> f64 {
        if self.has_seasons() {
            return crate::solar::light(self.tick());
        }
        let solar_angle =
            std::f64::consts::TAU * (self.tick() % TICKS_PER_DAY) as f64 / TICKS_PER_DAY as f64;
        (-solar_angle.cos()).max(0.0)
    }

    pub fn has_seasons(&self) -> bool {
        self.state.seasons
    }

    pub fn landslides(&self) -> Option<Landslides> {
        self.state.landslides
    }

    pub fn has_root_stability(&self) -> bool {
        self.state.root_stability
    }

    pub fn vegetation(&self) -> Option<&CanopyField> {
        self.state.vegetation.as_ref()
    }

    pub fn lava(&self) -> Option<&LavaField> {
        self.state.lava.as_ref()
    }

    pub fn offshore(&self) -> Option<Offshore> {
        self.state.offshore
    }

    pub fn heat(&self) -> Option<&Heat> {
        self.state.heat.as_ref()
    }

    pub fn air_motion(&self) -> Option<&AirMotion> {
        self.state.air_motion.as_ref()
    }

    pub fn ice(&self) -> Option<&Ice> {
        self.state.ice.as_ref()
    }

    pub fn snow(&self) -> Option<&Snow> {
        self.state.snow.as_ref()
    }

    pub fn has_paired_reproduction(&self) -> bool {
        self.state.paired_reproduction
    }

    pub fn has_greenhouse(&self) -> bool {
        self.state.greenhouse
    }

    pub fn has_weather(&self) -> bool {
        self.state.weather
    }

    pub fn has_thermal_condensation(&self) -> bool {
        self.state.thermal_condensation
    }

    /// Signed fraction of the upwind vapor store transported per tick.
    pub fn vapor_drift(&self, from: usize, to: usize) -> Option<f64> {
        self.state.weather.then(|| {
            let columns = self.heat().expect("weather requires heat").columns();
            thermal_vapor_drift(columns[from].air_k, columns[to].air_k, to == from + 1)
        })
    }

    pub fn karst(&self) -> Option<&Karst> {
        self.state.karst.as_ref()
    }

    pub fn heat_inventory(&self) -> Option<f64> {
        let sensible = self.heat()?.inventory(self.water());
        Some(
            sensible
                + self.ice().map_or(0.0, Ice::latent_adjustment_j_m2)
                + self.snow().map_or(0.0, Snow::latent_adjustment_j_m2)
                + self
                    .soil_water()
                    .map_or(0.0, crate::soil_water::SoilWater::latent_adjustment_j_m2),
        )
    }

    pub fn gas_inventory(&self) -> Option<crate::atmosphere::Gases> {
        let mut inventory = self.atmosphere()?.inventory();
        if let Some(pool) = self.offshore() {
            for (total, offshore) in inventory.iter_mut().zip(pool.dissolved) {
                *total += offshore;
            }
        }
        if let Some(soil) = self.soil_water() {
            for (total, dissolved) in inventory.iter_mut().zip(soil.gas_inventory()) {
                *total += dissolved;
            }
        }
        Some(inventory)
    }

    pub fn soil_water(&self) -> Option<&crate::soil_water::SoilWater> {
        self.state.soil_water.as_ref()
    }

    pub fn mineral_solute_inventory(&self) -> Option<crate::karst::Solutes> {
        let mut inventory = self.karst()?.solute_inventory();
        if let Some(soil) = self.soil_water() {
            for (total, dissolved) in inventory.iter_mut().zip(soil.mineral_inventory()) {
                *total += dissolved;
            }
        }
        Some(inventory)
    }

    pub fn step(&mut self) {
        self.advance::<false, false>(&mut [], &mut Vec::new());
    }

    /// Advance one tick and replace the event buffer with the births and deaths from that tick.
    pub fn step_observing_life(&mut self, events: &mut Vec<LifeEvent>) {
        events.clear();
        self.advance::<false, true>(&mut [], events);
    }

    /// Replay one day with a water tracer initialized for this world.
    /// Returns false if the world cannot advance a full day.
    pub fn advance_meltwater_day(&mut self, trace: &mut MeltwaterTrace) -> bool {
        if self.tick().checked_add(TICKS_PER_DAY).is_none() {
            return false;
        }
        for _ in 0..TICKS_PER_DAY {
            self.advance_internal::<false, false, true>(&mut [], &mut Vec::new(), Some(trace));
        }
        true
    }

    /// Advance a diagnostic copy by one full day while recording each material transfer.
    pub fn measure_day(&mut self) -> Option<Vec<CellBudget>> {
        self.tick().checked_add(TICKS_PER_DAY)?;
        let mut cells: Vec<_> = self
            .state
            .water
            .iter()
            .map(|&initial| CellBudget {
                initial,
                ..CellBudget::default()
            })
            .collect();
        if let Some(soil) = self.soil_water() {
            for (i, cell) in cells.iter_mut().enumerate() {
                cell.soil_initial = soil.water(i);
                cell.soil_ice_initial_m = soil.ice(i);
            }
        }
        if let Some(snow) = self.snow() {
            for (i, cell) in cells.iter_mut().enumerate() {
                cell.snow_initial_m = snow.depth(i);
            }
        }
        if let Some(upper) = self.heat().and_then(Heat::upper_vapor_m) {
            for (cell, &depth) in cells.iter_mut().zip(upper) {
                cell.upper_initial_m = depth;
            }
        }
        if let Some(clouds) = self.heat().and_then(Heat::clouds) {
            for (cell, cloud) in cells.iter_mut().zip(clouds) {
                cell.cloud_initial_m = cloud.liquid_m;
            }
        }
        if let Some(transit) = self.heat().and_then(Heat::snow_in_transit_m) {
            for (cell, &depth) in cells.iter_mut().zip(transit) {
                cell.upper_snow_transit_initial_m = depth;
            }
        }
        for _ in 0..TICKS_PER_DAY {
            self.advance::<true, false>(&mut cells, &mut Vec::new());
        }
        for (cell, &water) in cells.iter_mut().zip(&self.state.water) {
            cell.final_water = water;
        }
        if let Some(soil) = self.soil_water() {
            for (i, cell) in cells.iter_mut().enumerate() {
                cell.soil_final = soil.water(i);
                cell.soil_ice_final_m = soil.ice(i);
            }
        }
        if let Some(snow) = self.snow() {
            for (i, cell) in cells.iter_mut().enumerate() {
                cell.snow_final_m = snow.depth(i);
            }
        }
        if let Some(upper) = self.heat().and_then(Heat::upper_vapor_m) {
            for (cell, &depth) in cells.iter_mut().zip(upper) {
                cell.upper_final_m = depth;
            }
        }
        if let Some(clouds) = self.heat().and_then(Heat::clouds) {
            for (cell, cloud) in cells.iter_mut().zip(clouds) {
                cell.cloud_final_m = cloud.liquid_m;
            }
        }
        if let Some(transit) = self.heat().and_then(Heat::snow_in_transit_m) {
            for (cell, &depth) in cells.iter_mut().zip(transit) {
                cell.upper_snow_transit_final_m = depth;
            }
        }
        Some(cells)
    }

    fn advance<const RECORD: bool, const OBSERVE: bool>(
        &mut self,
        budget: &mut [CellBudget],
        events: &mut Vec<LifeEvent>,
    ) {
        self.advance_internal::<RECORD, OBSERVE, false>(budget, events, None);
    }

    fn advance_internal<const RECORD: bool, const OBSERVE: bool, const TRACE: bool>(
        &mut self,
        budget: &mut [CellBudget],
        events: &mut Vec<LifeEvent>,
        mut trace: Option<&mut MeltwaterTrace>,
    ) {
        let light = self.light();
        self.climate_and_infiltration::<RECORD, TRACE>(light, budget, trace.as_deref_mut());
        if let Some((heat, scratch)) = self.state.heat.as_mut().zip(self.air_heat_scratch.as_mut())
        {
            heat.mix_air(&mut scratch.before);
            if heat.upper_vapor_m().is_some() {
                let circulation = self
                    .state
                    .air_motion
                    .as_ref()
                    .filter(|air| air.circulates_vapor());
                let precipitation_trace = if TRACE {
                    trace
                        .as_deref_mut()
                        .filter(|trace| trace.accepts_upper_precipitation(self.state.tick))
                } else {
                    None
                };
                let rain = heat.advance_upper_air::<RECORD, TRACE>(
                    &mut self.state.water,
                    scratch,
                    circulation,
                    self.state.snow.as_mut(),
                    budget,
                    precipitation_trace,
                );
                self.state.flux[Flux::Rain as usize].depth += rain;
            }
        }
        if let Some((motion, heat)) = self.state.air_motion.as_mut().zip(self.state.heat.as_mut()) {
            let vapor = motion.advance_with_heat::<RECORD>(
                heat,
                &mut self.state.water,
                self.state.atmosphere.as_mut(),
                budget,
            );
            self.state.flux[Flux::Vapor as usize].depth += vapor;
        }
        self.route::<RECORD, TRACE>(budget, trace.as_deref_mut());
        self.exchange_offshore::<RECORD, TRACE>(budget, trace.as_deref_mut());
        self.advance_snow::<RECORD, TRACE>(budget, trace.as_deref_mut());
        self.advance_ice::<RECORD, TRACE>(budget, trace.as_deref_mut());
        if let Some((model, scratch)) = self
            .state
            .atmosphere
            .as_mut()
            .zip(self.gas_scratch.as_ref())
        {
            let gravity = scratch.gravity();
            for (i, water) in self.state.water.iter().enumerate() {
                let open = (1.0 - self.state.ice.as_ref().map_or(0.0, |ice| ice.cover(i)))
                    * self.terrain[i].surface_footprint(water[SURFACE].depth);
                model.exchange(i, water, gravity, open);
            }
        }
        self.ecology::<RECORD, OBSERVE>(light, budget, events);
        self.state.tick += 1;
        if self.state.tick.is_multiple_of(TICKS_PER_DAY) {
            self.advance_geology();
            self.advance_slopes::<RECORD, TRACE>(budget, trace.as_deref_mut());
            self.advance_canopy::<RECORD>(budget, trace);
        }
        self.advance_lava();
    }

    fn advance_snow<const RECORD: bool, const TRACE: bool>(
        &mut self,
        budget: &mut [CellBudget],
        mut trace: Option<&mut MeltwaterTrace>,
    ) {
        let Some((snow, heat)) = self.state.snow.as_mut().zip(self.state.heat.as_mut()) else {
            return;
        };
        for (i, (water, column)) in self
            .state
            .water
            .iter_mut()
            .zip(&mut heat.columns)
            .enumerate()
        {
            let amount = snow.melt(i, column);
            if TRACE && let Some(trace) = &mut trace {
                trace.transfer(
                    (i, TraceStore::Snow),
                    (i, TraceStore::Surface),
                    amount,
                    snow.depth(i) + amount,
                );
            }
            water[SURFACE].depth += amount;
            if RECORD {
                budget[i].snowmelt_m += amount;
            }
        }
    }

    fn advance_ice<const RECORD: bool, const TRACE: bool>(
        &mut self,
        budget: &mut [CellBudget],
        mut trace: Option<&mut MeltwaterTrace>,
    ) {
        let Some((ice, heat)) = self.state.ice.as_mut().zip(self.state.heat.as_mut()) else {
            return;
        };
        for (i, (water, column)) in self
            .state
            .water
            .iter_mut()
            .zip(&mut heat.columns)
            .enumerate()
        {
            let before = if TRACE {
                (water[SURFACE].depth, ice.depth(i))
            } else {
                (0.0, 0.0)
            };
            let changed = ice.equilibrate(i, &mut water[SURFACE], column);
            if TRACE && let Some(trace) = &mut trace {
                if changed > 0.0 {
                    trace.transfer(
                        (i, TraceStore::Surface),
                        (i, TraceStore::SurfaceIce),
                        changed,
                        before.0,
                    );
                } else if changed < 0.0 {
                    trace.transfer(
                        (i, TraceStore::SurfaceIce),
                        (i, TraceStore::Surface),
                        -changed,
                        before.1,
                    );
                }
            }
            if RECORD {
                budget[i].frozen_surface_m += changed;
            }
        }
    }

    fn advance_geology(&mut self) {
        let mut changed = self
            .state
            .crust
            .as_mut()
            .is_some_and(|crust| crust.advance_day(self.state.tick));
        if let Some(volcanism) = &mut self.state.volcanism {
            let before = volcanism.extrusion_steps;
            let previously_extruded = volcanism.magma.extruded;
            let carbon = volcanism.advance_day(self.state.tick);
            self.state
                .atmosphere
                .as_mut()
                .expect("volcanism has an atmospheric sink")
                .receive_volcanic_co2(volcanism.vent, carbon);
            if volcanism.extrusion_steps != before {
                changed = true;
                if let Some(lava) = &mut self.state.lava {
                    let now = volcanism.magma.extruded;
                    lava.add(
                        volcanism.vent,
                        Eruption {
                            rock_kg: now.rock_kg - previously_extruded.rock_kg,
                            volatile_kg: 0.0,
                            heat_j: now.heat_j - previously_extruded.heat_j,
                        },
                    );
                }
            }
        }
        if let Some((karst, atmosphere)) = self
            .state
            .karst
            .as_mut()
            .zip(self.state.atmosphere.as_mut())
        {
            changed |= karst.advance_day(atmosphere, &self.state.water, &self.terrain);
        }
        if changed {
            self.terrain = terrain_from_state(&self.state);
        }
    }

    fn advance_lava(&mut self) {
        let Some(lava) = &mut self.state.lava else {
            return;
        };
        if self
            .state
            .volcanism
            .as_ref()
            .is_some_and(|source| source.extrusion_steps > 0)
            && lava.advance_tick(
                &self.terrain,
                &self.neighbors,
                gravity(),
                &mut self.lava_parcels,
            )
        {
            self.terrain = terrain_from_state(&self.state);
        }
    }

    fn exchange_offshore<const RECORD: bool, const TRACE: bool>(
        &mut self,
        budget: &mut [CellBudget],
        mut trace: Option<&mut MeltwaterTrace>,
    ) {
        let Some(offshore) = &mut self.state.offshore else {
            return;
        };
        let offshore_head = offshore.head_m(self.state.tick);
        let gravity_scale = (gravity() / 9.80665).sqrt();
        for y in 0..HEIGHT {
            let i = index(WIDTH - 1, y);
            let coast = &mut self.state.water[i][SURFACE];
            let coast_head = self.terrain[i].bed + coast.depth;
            let drop = offshore_head - coast_head;
            let from_offshore = drop > 0.0;
            let (source, destination, cumulative) = if from_offshore {
                (&mut offshore.water, coast, &mut offshore.gross_inflow)
            } else {
                (coast, &mut offshore.water, &mut offshore.gross_outflow)
            };
            let depth = (drop.abs() * 0.12 * gravity_scale).min(source.depth * 0.10);
            if depth == 0.0 {
                continue;
            }
            let proportion = depth / source.depth;
            if TRACE
                && !from_offshore
                && let Some(trace) = &mut trace
            {
                trace.export_offshore(i, depth, source.depth);
            }
            let parcel = source.parcel(depth);
            source.remove(parcel);
            destination.add(parcel);
            cumulative.add(parcel);
            if let Some(atmosphere) = &mut self.state.atmosphere {
                let coast_gases = &mut atmosphere.cells[i].dissolved[SURFACE];
                let (gas_source, gas_destination) = if from_offshore {
                    (&mut offshore.dissolved, coast_gases)
                } else {
                    (coast_gases, &mut offshore.dissolved)
                };
                for (old, new) in gas_source.iter_mut().zip(gas_destination) {
                    let moved = *old * proportion;
                    *old -= moved;
                    *new += moved;
                }
            }
            if let Some(karst) = &mut self.state.karst {
                karst.exchange_offshore(i, SURFACE, from_offshore, proportion);
            }
            if RECORD {
                if from_offshore {
                    budget[i].offshore_exchange.add(parcel);
                } else {
                    budget[i].offshore_exchange.remove(parcel);
                }
            }
        }
    }

    fn advance_slopes<const RECORD: bool, const TRACE: bool>(
        &mut self,
        budget: &mut [CellBudget],
        mut trace: Option<&mut MeltwaterTrace>,
    ) {
        let Some(statistics) = &mut self.state.landslides else {
            return;
        };
        let sediment = self.state.geomorphology.as_mut().expect("mobile soil");
        let roots = self
            .state
            .vegetation
            .as_ref()
            .filter(|_| self.state.root_stability);
        slope::movements(
            &self.terrain,
            sediment,
            &self.state.water,
            &self.neighbors,
            roots.map(CanopyField::cells),
            YIELD,
            &mut self.slope_movements,
        );
        if self.slope_movements.is_empty() {
            return;
        }
        let mut atmosphere = self
            .state
            .atmosphere
            .as_mut()
            .zip(self.gas_scratch.as_mut());
        if let Some((air, scratch)) = &mut atmosphere {
            scratch.begin(air);
        }
        for movement in &self.slope_movements {
            let Movement {
                from,
                to,
                sediment: moved,
                pore_water,
            } = *movement;
            sediment.move_bed(from, to, moved);
            statistics.transfers += 1;
            statistics.sediment_depth += moved;
            statistics.pore_water_depth += pore_water;
            if pore_water > 0.0 {
                let old = self.state.water[from][GROUND];
                let parcel = old.parcel(pore_water);
                if TRACE && let Some(trace) = &mut trace {
                    trace.transfer(
                        (from, TraceStore::Ground),
                        (to, TraceStore::Surface),
                        pore_water,
                        old.depth,
                    );
                }
                self.state.water[from][GROUND].remove(parcel);
                self.state.water[to][SURFACE].add(parcel);
                if let Some((air, scratch)) = &mut atmosphere {
                    air.route_liquid(
                        scratch,
                        (from, GROUND),
                        (to, SURFACE),
                        pore_water / old.depth,
                    );
                }
                if let Some(karst) = &mut self.state.karst {
                    karst.move_current((from, GROUND), (to, SURFACE), pore_water / old.depth);
                }
                if RECORD {
                    budget[from].routed[GROUND].remove(parcel);
                    budget[from].landslide_ground_export.add(parcel);
                    budget[to].routed[SURFACE].add(parcel);
                }
            }
        }
        self.terrain = terrain_from_state(&self.state);
    }

    fn advance_canopy<const RECORD: bool>(
        &mut self,
        budget: &mut [CellBudget],
        mut trace: Option<&mut MeltwaterTrace>,
    ) {
        let Some(vegetation) = &mut self.state.vegetation else {
            return;
        };
        let daylight = if self.state.seasons {
            let end = self.state.tick;
            ((end - TICKS_PER_DAY)..end)
                .map(crate::solar::light)
                .sum::<f64>()
                / TICKS_PER_DAY as f64
        } else {
            1.0 / std::f64::consts::PI
        };
        let air = self
            .state
            .atmosphere
            .as_mut()
            .expect("vegetation uses atmospheric gases");
        let mut root_soil = self
            .state
            .soil_water
            .as_mut()
            .filter(|_| vegetation.soil_root_uptake);
        for (i, (cover, stores)) in vegetation
            .cells
            .iter_mut()
            .zip(&mut self.state.water)
            .enumerate()
        {
            if cover.organic_moles_m2() == 0.0 {
                continue;
            }
            let tile = self.terrain[i];
            let root_storage = tile.root_water_depth(stores[GROUND].depth);
            let soil_cell = root_soil.as_deref_mut().map(|soil| &mut soil.cells[i]);
            let (supply, soil_supply) = if let Some(soil) = &soil_cell {
                root_water_supply(stores[GROUND], root_storage, soil.water)
            } else {
                (
                    Water {
                        depth: root_storage,
                        ..stores[GROUND]
                    },
                    Water::default(),
                )
            };
            let capacity = if self.state.thermal_condensation {
                self.state
                    .heat
                    .as_ref()
                    .expect("thermal condensation uses heat")
                    .air_saturation_m(i)
            } else {
                0.0165 + 0.006 * daylight - 0.00013 * tile.bed
            };
            let gases = &mut air.cells[i].air;
            let transfers = cover.advance_day(Conditions {
                daylight,
                water_moles_m2: supply.depth / WATER_DEPTH_PER_MOL,
                humidity_deficit_moles_m2: (capacity - stores[AIR].depth).max(0.0)
                    / WATER_DEPTH_PER_MOL,
                oxygen_moles_m2: gases[1],
                co2_moles_m2: gases[2],
                mineral_kg_m2: supply.nutrient,
                salinity_kg_m3: if soil_cell.is_some() {
                    supply.salinity()
                } else {
                    stores[GROUND].salinity()
                },
                flooded_fraction: (stores[SURFACE].depth / 0.25).min(1.0),
            });
            let net = transfers.fixed_moles_m2 - transfers.oxidized_moles_m2;
            let transpired = WATER_DEPTH_PER_MOL * transfers.transpired_moles_m2;
            let mut root_exchange = Water {
                depth: -net * WATER_DEPTH_PER_MOL - transpired,
                salt: 0.0,
                nutrient: -net * NUTRIENT_KG_PER_MOL,
            };
            // Only net withdrawal comes from the opening liquid stores. When litter
            // releases water, it offsets some or all of the canopy's liquid demand.
            let vapor_fraction = if trace.is_some() && root_exchange.depth < 0.0 {
                (transpired / -root_exchange.depth).min(1.0)
            } else {
                0.0
            };
            if let Some(soil) = soil_cell {
                let exchange = Water {
                    depth: split_root_withdrawal(
                        root_exchange.depth,
                        soil_supply.depth,
                        supply.depth,
                    ),
                    salt: 0.0,
                    nutrient: split_root_withdrawal(
                        root_exchange.nutrient,
                        soil_supply.nutrient,
                        supply.nutrient,
                    ),
                };
                if let Some(trace) = trace.as_deref_mut().filter(|_| exchange.depth < 0.0) {
                    trace.root_withdrawal(
                        (i, TraceStore::Soil),
                        -exchange.depth,
                        soil.water.depth,
                        vapor_fraction,
                    );
                }
                soil.water.add(exchange);
                root_exchange.remove(exchange);
                if RECORD {
                    budget[i].canopy_soil_exchange.add(exchange);
                }
            }
            root_exchange.depth = root_exchange.depth.max(-stores[GROUND].depth);
            root_exchange.nutrient = root_exchange.nutrient.max(-stores[GROUND].nutrient);
            if let Some(trace) = trace.as_deref_mut().filter(|_| root_exchange.depth < 0.0) {
                trace.root_withdrawal(
                    (i, TraceStore::Ground),
                    -root_exchange.depth,
                    stores[GROUND].depth,
                    vapor_fraction,
                );
            }
            stores[GROUND].add(root_exchange);
            stores[AIR].depth += transpired;
            if let Some(heat) = &mut self.state.heat {
                heat.transpire(i, transpired);
            }
            gases[1] += net;
            gases[2] -= net;
            if RECORD {
                budget[i].canopy_ground_exchange.add(root_exchange);
                budget[i].transpiration_depth += transpired;
            }
        }
        if vegetation.has_dispersal() {
            let habitat = self.terrain.iter().zip(&self.state.water).enumerate().map(
                |(i, (tile, stores))| {
                    let accessible = tile.root_water_depth(stores[GROUND].depth);
                    let (depth, salinity) = if let Some(soil) = &root_soil {
                        let (supply, _) =
                            root_water_supply(stores[GROUND], accessible, soil.water(i));
                        (supply.depth, supply.salinity())
                    } else {
                        (accessible, stores[GROUND].salinity())
                    };
                    rooted_habitat(
                        depth / WATER_DEPTH_PER_MOL,
                        salinity,
                        (stores[SURFACE].depth / 0.25).min(1.0),
                    )
                },
            );
            vegetation.disperse(&self.neighbors, habitat);
        }
    }

    fn climate_and_infiltration<const RECORD: bool, const TRACE: bool>(
        &mut self,
        light: f64,
        budget: &mut [CellBudget],
        mut trace: Option<&mut MeltwaterTrace>,
    ) {
        for (i, (tile, layers)) in self.terrain.iter().zip(&mut self.state.water).enumerate() {
            let elevation = if self.state.heat.is_some() {
                (tile.bed + tile.surface_depth(layers[SURFACE].depth)).max(0.0)
            } else {
                tile.bed
            };
            let surface_footprint = tile.surface_footprint(layers[SURFACE].depth);
            let saturation = 0.0165 + 0.006 * light - 0.00013 * elevation;
            let humidity_gap = saturation - layers[AIR].depth;
            let ice_cover = self.state.ice.as_ref().map_or(0.0, |ice| ice.cover(i));
            let (evaporation, condensation) = if self.state.thermal_condensation {
                let heat = self
                    .state
                    .heat
                    .as_ref()
                    .expect("thermal condensation uses heat");
                // Sample the column once so freshly evaporated water is available on the next tick.
                let vapor = layers[AIR].depth;
                let surface_limit = heat.evaporation_limit_m(i, vapor) * surface_footprint;
                let excess = (vapor - heat.air_saturation_m(i)).max(0.0);
                (
                    surface_limit.min(layers[SURFACE].depth) * (1.0 - ice_cover),
                    excess * 0.12,
                )
            } else if humidity_gap > 0.0 {
                let mut depth = (humidity_gap * (0.006 + light * 0.038) * surface_footprint)
                    .min(layers[SURFACE].depth);
                if let Some(heat) = &self.state.heat {
                    depth = depth
                        .min(heat.evaporation_limit_m(i, layers[AIR].depth) * surface_footprint)
                        * (1.0 - ice_cover);
                }
                (depth, 0.0)
            } else {
                (0.0, (-humidity_gap * 0.12).min(layers[AIR].depth))
            };
            if evaporation > 0.0 {
                if TRACE && let Some(trace) = &mut trace {
                    trace.evaporate(i, evaporation, layers[SURFACE].depth);
                }
                let parcel = Water {
                    depth: evaporation,
                    ..Water::default()
                };
                layers[SURFACE].remove(parcel);
                layers[AIR].add(parcel);
                self.state.flux[Flux::Evaporation as usize].add(parcel);
                if RECORD {
                    budget[i].evaporation.add(parcel);
                }
            }
            if condensation > 0.0 {
                let parcel = transfer_vertical(
                    layers,
                    AIR,
                    SURFACE,
                    condensation,
                    &mut self.state.flux[Flux::Rain as usize],
                );
                if RECORD {
                    budget[i].rain.add(parcel);
                }
            }
            if let Some(heat) = &mut self.state.heat {
                let snow_cover = self.state.snow.as_ref().map_or(0.0, |snow| snow.cover(i));
                let extra_longwave_w_m2 = self
                    .state
                    .atmosphere
                    .as_ref()
                    .filter(|_| self.state.greenhouse)
                    .map_or(0.0, |air| {
                        crate::greenhouse::longwave_adjustment_w_m2(air.cells[i].air)
                    });
                let radiation = heat.advance_column(
                    i,
                    SurfaceForcing {
                        light,
                        surface_depth_m: layers[SURFACE].depth,
                        evaporated_m: evaporation,
                        condensed_m: condensation,
                        condensation_heats_air: self.state.thermal_condensation,
                        ice_cover,
                        snow_cover,
                        snow_insulation: self
                            .state
                            .snow
                            .as_ref()
                            .and_then(|snow| snow.insulation(i)),
                        extra_longwave_w_m2,
                    },
                );
                if RECORD {
                    budget[i].cloud_reflected_shortwave_j_m2 += radiation.reflected_shortwave_j_m2;
                    budget[i].cloud_net_longwave_j_m2 += radiation.cloud_longwave_j_m2;
                    budget[i].sky_net_longwave_j_m2 += radiation.sky_longwave_j_m2;
                }
                if let Some(snow) = &mut self.state.snow {
                    let amount = snow.deposit(i, condensation, &mut heat.columns[i].air_k);
                    layers[SURFACE].depth -= amount;
                    if RECORD {
                        budget[i].snowfall_m += amount;
                    }
                }
            }

            if let Some(soil) = &mut self.state.soil_water {
                if soil.frozen {
                    let heat = self.state.heat.as_mut().expect("frozen soil requires heat");
                    let (temperature, capacity) = heat.columns[i].soil.pore_heat_node();
                    let cell = &mut soil.cells[i];
                    let before = if TRACE {
                        (cell.water.depth, cell.ice_m)
                    } else {
                        (0.0, 0.0)
                    };
                    let frozen = cell.adjust_phase(temperature, capacity);
                    if TRACE && let Some(trace) = &mut trace {
                        if frozen > 0.0 {
                            trace.transfer(
                                (i, TraceStore::Soil),
                                (i, TraceStore::PoreIce),
                                frozen,
                                before.0,
                            );
                        } else if frozen < 0.0 {
                            trace.transfer(
                                (i, TraceStore::PoreIce),
                                (i, TraceStore::Soil),
                                -frozen,
                                before.1,
                            );
                        }
                    }
                    if RECORD {
                        budget[i].soil_freeze_m += frozen.max(0.0);
                        budget[i].soil_thaw_m += (-frozen).max(0.0);
                    }
                }
                let gases = self
                    .state
                    .atmosphere
                    .as_mut()
                    .map(|air| &mut air.cells[i].dissolved);
                let minerals = self.state.karst.as_mut().map(|karst| &mut karst.liquid[i]);
                let before = if TRACE { soil.water(i).depth } else { 0.0 };
                let released = soil.cells[i].drain(*tile, layers, gases, minerals);
                if TRACE && let Some(trace) = &mut trace {
                    trace.transfer(
                        (i, TraceStore::Soil),
                        (i, TraceStore::Ground),
                        released.recharge.depth,
                        before,
                    );
                    trace.transfer(
                        (i, TraceStore::Soil),
                        (i, TraceStore::Surface),
                        released.overflow.depth,
                        before - released.recharge.depth,
                    );
                }
                self.state.flux[Flux::Infiltration as usize].add(released.recharge);
                if RECORD {
                    budget[i].infiltration.add(released.recharge);
                    budget[i].soil_recharge.add(released.recharge);
                    budget[i].soil_overflow.add(released.overflow);
                }
            }
            let surface_head = tile.bed + tile.surface_depth(layers[SURFACE].depth);
            let ground_head = tile.ground_head(layers[GROUND].depth);
            let gradient = surface_head - ground_head;
            let exchange_area = tile.surface_footprint(layers[SURFACE].depth);
            let pore_flow = self
                .state
                .soil_water
                .as_ref()
                .filter(|soil| soil.frozen)
                .map_or(1.0, |soil| soil.cells[i].hydraulic_fraction());
            if gradient >= 0.0 {
                let depth = (tile.permeability * gradient * exchange_area)
                    .min(layers[SURFACE].depth * 0.20)
                    * pore_flow;
                if let Some(soil) = &mut self.state.soil_water {
                    let capacity = crate::soil_water::SoilCell::capacity(*tile, layers[GROUND]);
                    if capacity > 0.0 {
                        let gases = self
                            .state
                            .atmosphere
                            .as_mut()
                            .map(|air| &mut air.cells[i].dissolved[SURFACE]);
                        let minerals = self
                            .state
                            .karst
                            .as_mut()
                            .map(|karst| &mut karst.liquid[i][SURFACE]);
                        let before = if TRACE { layers[SURFACE].depth } else { 0.0 };
                        let captured = soil.cells[i].capture(
                            depth,
                            capacity,
                            &mut layers[SURFACE],
                            gases,
                            minerals,
                        );
                        if TRACE && let Some(trace) = &mut trace {
                            trace.transfer(
                                (i, TraceStore::Surface),
                                (i, TraceStore::Soil),
                                captured.depth,
                                before,
                            );
                        }
                        if RECORD {
                            budget[i].soil_capture.add(captured);
                        }
                        continue;
                    }
                }
                if TRACE && let Some(trace) = &mut trace {
                    trace.transfer(
                        (i, TraceStore::Surface),
                        (i, TraceStore::Ground),
                        depth,
                        layers[SURFACE].depth,
                    );
                }
                let parcel = transfer_vertical(
                    layers,
                    SURFACE,
                    GROUND,
                    depth,
                    &mut self.state.flux[Flux::Infiltration as usize],
                );
                if parcel.depth > 0.0 {
                    let share = parcel.depth / (layers[SURFACE].depth + parcel.depth);
                    if let Some(model) = &mut self.state.atmosphere {
                        model.move_vertical(i, SURFACE, GROUND, share);
                    }
                    if let Some(karst) = &mut self.state.karst {
                        karst.move_current((i, SURFACE), (i, GROUND), share);
                    }
                }
                if RECORD {
                    budget[i].infiltration.add(parcel);
                }
            } else {
                let depth = (-tile.permeability * gradient * exchange_area)
                    .min(layers[GROUND].depth * 0.20)
                    * pore_flow;
                if TRACE && let Some(trace) = &mut trace {
                    trace.transfer(
                        (i, TraceStore::Ground),
                        (i, TraceStore::Surface),
                        depth,
                        layers[GROUND].depth,
                    );
                }
                let parcel = transfer_vertical(
                    layers,
                    GROUND,
                    SURFACE,
                    depth,
                    &mut self.state.flux[Flux::Seepage as usize],
                );
                if parcel.depth > 0.0 {
                    let share = parcel.depth / (layers[GROUND].depth + parcel.depth);
                    if let Some(model) = &mut self.state.atmosphere {
                        model.move_vertical(i, GROUND, SURFACE, share);
                    }
                    if let Some(karst) = &mut self.state.karst {
                        karst.move_current((i, GROUND), (i, SURFACE), share);
                    }
                }
                if RECORD {
                    budget[i].seepage.add(parcel);
                }
            }
        }
    }

    fn route<const RECORD: bool, const TRACE: bool>(
        &mut self,
        budget: &mut [CellBudget],
        trace: Option<&mut MeltwaterTrace>,
    ) {
        if self.state.weather {
            self.route_modes::<RECORD, true, TRACE>(budget, trace);
        } else {
            self.route_modes::<RECORD, false, TRACE>(budget, trace);
        }
    }

    fn route_modes<const RECORD: bool, const WEATHER: bool, const TRACE: bool>(
        &mut self,
        budget: &mut [CellBudget],
        trace: Option<&mut MeltwaterTrace>,
    ) {
        if self.state.karst.is_some() {
            if self.state.geomorphology.is_some() {
                self.route_fields::<RECORD, true, true, true, WEATHER, TRACE>(budget, trace);
            } else {
                self.route_fields::<RECORD, false, true, true, WEATHER, TRACE>(budget, trace);
            }
            return;
        }
        match (
            self.state.geomorphology.is_some(),
            self.state.atmosphere.is_some(),
        ) {
            (false, false) => {
                self.route_fields::<RECORD, false, false, false, WEATHER, TRACE>(budget, trace)
            }
            (true, false) => {
                self.route_fields::<RECORD, true, false, false, WEATHER, TRACE>(budget, trace)
            }
            (false, true) => {
                self.route_fields::<RECORD, false, true, false, WEATHER, TRACE>(budget, trace)
            }
            (true, true) => {
                self.route_fields::<RECORD, true, true, false, WEATHER, TRACE>(budget, trace)
            }
        }
    }

    fn route_fields<
        const RECORD: bool,
        const EROSION: bool,
        const AIR_CHEMISTRY: bool,
        const CARBONATE: bool,
        const WEATHER: bool,
        const TRACE: bool,
    >(
        &mut self,
        budget: &mut [CellBudget],
        mut trace: Option<&mut MeltwaterTrace>,
    ) {
        self.previous.copy_from_slice(&self.state.water);
        if TRACE && let Some(trace) = &mut trace {
            trace.begin_routing();
        }
        for ((heads, tile), layers) in self.heads.iter_mut().zip(&self.terrain).zip(&self.previous)
        {
            *heads = [
                tile.bed + tile.surface_depth(layers[SURFACE].depth),
                tile.ground_head(layers[GROUND].depth),
                layers[AIR].depth,
                tile.cave_head(layers[CAVE].depth).unwrap_or(0.0),
            ];
        }

        let mut sediment = if EROSION {
            self.state
                .geomorphology
                .as_mut()
                .zip(self.sediment_scratch.as_mut())
        } else {
            None
        };
        if let Some((model, scratch)) = &mut sediment {
            scratch.begin(model);
        }

        let mut gases = if AIR_CHEMISTRY {
            self.state
                .atmosphere
                .as_mut()
                .zip(self.gas_scratch.as_mut())
        } else {
            None
        };
        if let Some((model, scratch)) = &mut gases {
            scratch.begin(model);
        }
        let mut carbonate = if CARBONATE {
            self.state.karst.as_mut().zip(self.karst_scratch.as_mut())
        } else {
            None
        };
        if let Some((model, prior)) = &mut carbonate {
            prior.copy_from_slice(&model.liquid);
        }
        let weather_columns = if WEATHER {
            Some(
                self.state
                    .heat
                    .as_ref()
                    .expect("weather requires heat")
                    .columns(),
            )
        } else {
            None
        };

        let mut channel_transfers = self
            .channel_routing
            .as_mut()
            .map(|routing| routing.plan(&self.terrain, &self.previous).peekable());

        // Evaluate every link from one snapshot. The per-link limits keep the
        // sum of outgoing water and salt independently below the donor inventory.
        for (link_index, link) in self.links.iter().enumerate() {
            let (i, l) = link.a;
            let (j, r) = link.b;
            if l == AIR
                && r == AIR
                && let Some((model, scratch)) = &mut gases
            {
                model.mix_air(scratch, i, j);
            }
            let lateral_groundwater = l == GROUND && r == GROUND;
            let (aquifer_factor, face_elevation) =
                if self.state.unconfined_groundwater && lateral_groundwater {
                    aquifer_face(
                        self.terrain[i],
                        self.heads[i][l],
                        self.terrain[j],
                        self.heads[j][r],
                    )
                } else {
                    (1.0, 0.0)
                };
            let gradient = if self.state.density_groundwater && lateral_groundwater {
                aquifer_pressure_head(self.heads[i][l], face_elevation, self.previous[i][l])
                    - aquifer_pressure_head(self.heads[j][r], face_elevation, self.previous[j][r])
            } else {
                self.heads[i][l] - self.heads[j][r]
            };
            let conductance = if CARBONATE && l == CAVE && r == CAVE {
                carbonate.as_ref().map_or(link.conductance, |(model, _)| {
                    let factor = |cell: usize| {
                        let tile = self.terrain[cell];
                        let height = tile.cave_roof.unwrap_or(0.0) - tile.cave_floor.unwrap_or(0.0);
                        let change = model.wall_volume_change_m3_per_m2(cell) / CAVE_VOID_FRACTION;
                        (height / (height - change)).clamp(0.1, 3.0).powi(3)
                    };
                    2.0 * link.conductance / (factor(i).recip() + factor(j).recip())
                })
            } else {
                link.conductance * aquifer_factor
            };
            let bank = matches!(link.flux, Flux::Seepage);
            let surface_face = self.channel_face.filter(|_| l == SURFACE && r == SURFACE);
            let mut isolated_bank = false;
            let shared_flow = channel_transfers
                .as_mut()
                .and_then(|transfers| transfers.next_if(|(index, _)| *index == link_index));
            let flow = if let Some((_, depth)) = shared_flow {
                depth
            } else if bank {
                exposed_bank_flow(
                    self.terrain[i],
                    self.heads[i][l],
                    self.terrain[j],
                    self.heads[j][r],
                    conductance,
                    self.state.bank_storage,
                )
            } else if let Some(face) = surface_face {
                let a = self.terrain[i];
                let b = self.terrain[j];
                match (a.section(), b.section()) {
                    (Some(a), Some(b)) => face.request(
                        [a, b],
                        [
                            self.previous[i][SURFACE].depth,
                            self.previous[j][SURFACE].depth,
                        ],
                        (MINUTES_PER_TICK * 60) as f64,
                    ),
                    (Some(channel), None) if b.region == Region::Hills => {
                        let bank_crest = a.bed + CHANNEL_BANKFULL_M;
                        isolated_bank = self.heads[i][l].max(self.heads[j][r]) <= bank_crest;
                        if gradient > 0.0 {
                            let spill = (self.heads[i][l] - self.heads[j][r].max(bank_crest))
                                .max(0.0)
                                * conductance;
                            spill.min(
                                ((self.previous[i][l].depth - channel.storage_m(bank_crest))
                                    * 0.25)
                                    .max(0.0),
                            )
                        } else {
                            gradient * conductance
                        }
                    }
                    (None, Some(channel)) if a.region == Region::Hills => {
                        let bank_crest = b.bed + CHANNEL_BANKFULL_M;
                        isolated_bank = self.heads[i][l].max(self.heads[j][r]) <= bank_crest;
                        if gradient < 0.0 {
                            let spill = (self.heads[j][r] - self.heads[i][l].max(bank_crest))
                                .max(0.0)
                                * conductance;
                            -spill.min(
                                ((self.previous[j][r].depth - channel.storage_m(bank_crest))
                                    * 0.25)
                                    .max(0.0),
                            )
                        } else {
                            gradient * conductance
                        }
                    }
                    _ => gradient * conductance,
                }
            } else if l == AIR && self.state.air_motion.is_some() {
                gradient * conductance
            } else if l == AIR
                && let Some(columns) = weather_columns
            {
                let drift = thermal_vapor_drift(columns[i].air_k, columns[j].air_k, j == i + 1);
                let upwind = if drift >= 0.0 { i } else { j };
                gradient * conductance + drift * self.previous[upwind][AIR].depth
            } else {
                gradient * conductance - link.wind * self.previous[j][r].depth
            };
            let (from, to) = if flow >= 0.0 {
                (link.a, link.b)
            } else {
                (link.b, link.a)
            };
            let donor = self.previous[from.0][from.1];
            // Each liquid reservoir can donate to at most four bank faces,
            // in addition to its ordinary routing links.
            let donor_share = if bank { 0.04 } else { ROUTE_DONOR_SHARE };
            let depth = flow.abs().min(donor.depth * donor_share);
            if depth > 0.0 {
                let parcel = donor.parcel(depth);
                if TRACE && let Some(trace) = &mut trace {
                    const STORES: [Option<TraceStore>; 4] = [
                        Some(TraceStore::Surface),
                        Some(TraceStore::Ground),
                        None,
                        Some(TraceStore::Cave),
                    ];
                    if let Some((source, target)) = STORES[from.1].zip(STORES[to.1]) {
                        trace.route((from.0, source), (to.0, target), depth, donor.depth);
                    }
                }
                if l == SURFACE
                    && r == SURFACE
                    && let Some((model, scratch)) = &mut sediment
                {
                    model.route(scratch, from.0, to.0, depth, donor.depth, gradient.abs());
                }
                if l != AIR
                    && r != AIR
                    && let Some((model, scratch)) = &mut gases
                {
                    model.route_liquid(scratch, from, to, depth / donor.depth);
                }
                if l != AIR
                    && r != AIR
                    && let Some((model, prior)) = &mut carbonate
                {
                    model.move_from(prior[from.0][from.1], from, to, depth / donor.depth);
                }
                self.state.water[from.0][from.1].remove(parcel);
                self.state.water[to.0][to.1].add(parcel);
                let ledger = if bank && flow < 0.0 {
                    Flux::Infiltration
                } else if matches!(link.flux, Flux::Spring) && flow < 0.0 {
                    Flux::SpringBackflow
                } else {
                    link.flux
                };
                self.state.flux[ledger as usize].add(parcel);
                if RECORD {
                    budget[from.0].routed[from.1].remove(parcel);
                    budget[to.0].routed[to.1].add(parcel);
                    if bank && flow < 0.0 {
                        budget[from.0].bank_storage_out.add(parcel);
                        budget[to.0].bank_storage_in.add(parcel);
                    } else if bank {
                        budget[from.0].bank_seepage_out.add(parcel);
                        budget[to.0].bank_seepage_in.add(parcel);
                    } else if matches!(link.flux, Flux::CaveExchange) {
                        if from.1 == GROUND {
                            budget[from.0].cave_ground_exchange.remove(parcel);
                        } else {
                            budget[to.0].cave_ground_exchange.add(parcel);
                        }
                    } else if matches!(link.flux, Flux::Runoff) {
                        let face = if j == i + 1 {
                            &mut budget[i].surface_east
                        } else {
                            &mut budget[i].surface_south
                        };
                        if flow >= 0.0 {
                            face.forward.add(parcel);
                        } else {
                            face.reverse.add(parcel);
                        }
                    }
                }
            }
            let mixing = if isolated_bank {
                0.0
            } else {
                link.mixing * aquifer_factor.min(1.0)
            };
            if mixing > 0.0 {
                let (a, b) = (self.previous[i][l], self.previous[j][r]);
                let depth = a.depth.min(b.depth);
                if depth > 0.0 {
                    // This form avoids dividing a salt inventory by a nearly dry depth.
                    let salt = mixing * (a.salt * (depth / a.depth) - b.salt * (depth / b.depth));
                    self.state.water[i][l].salt -= salt;
                    self.state.water[j][r].salt += salt;
                    self.state.flux[Flux::SoluteMixing as usize].salt += salt.abs();
                    let nutrient =
                        mixing * (a.nutrient * (depth / a.depth) - b.nutrient * (depth / b.depth));
                    self.state.water[i][l].nutrient -= nutrient;
                    self.state.water[j][r].nutrient += nutrient;
                    self.state.flux[Flux::SoluteMixing as usize].nutrient += nutrient.abs();
                    if RECORD {
                        budget[i].routed[l].salt -= salt;
                        budget[j].routed[r].salt += salt;
                        budget[i].routed[l].nutrient -= nutrient;
                        budget[j].routed[r].nutrient += nutrient;
                    }
                }
            }
        }
        if let Some((model, scratch)) = sediment {
            let depths = self.state.water.iter().map(|water| water[SURFACE].depth);
            model.entrain_and_settle(&mut self.terrain, scratch, depths);
        }
    }

    fn ecology<const RECORD: bool, const OBSERVE: bool>(
        &mut self,
        light: f64,
        budget: &mut [CellBudget],
        events: &mut Vec<LifeEvent>,
    ) {
        let nutrient_cycle = self.state.detritus.is_some();
        if let Some(detritus) = &mut self.state.detritus {
            for (i, (detritus, layers)) in
                detritus.iter_mut().zip(&mut self.state.water).enumerate()
            {
                let surface = &mut layers[SURFACE];
                let dissolved = *detritus * (surface.depth / (surface.depth + 0.05)) * 0.00015;
                *detritus -= dissolved;
                surface.nutrient += dissolved;
                self.state.flux[Flux::NutrientMineralization as usize].nutrient += dissolved;
                if RECORD {
                    budget[i].biological_nutrient += dissolved;
                }
            }
        }

        if self.state.population.is_empty() {
            return;
        }

        self.occupied.fill(false);
        for organism in &self.state.population {
            self.occupied[organism.cell] = true;
        }
        let mut survivors = 0;
        let original_population = self.state.population.len();
        for i in 0..original_population {
            let mut organism = self.state.population[i];
            let genome = organism.genome;
            organism.age += 1;
            let current = habitat(
                self.state.water[organism.cell][SURFACE],
                self.terrain[organism.cell],
                genome,
            );
            let direction = (random(&mut self.state.rng) * 4.0) as usize;
            let destination = self.neighbors[organism.cell][direction];
            if random(&mut self.state.rng) < genome.motility
                && let Some(cell) = destination
                && !self.occupied[cell]
                && self.terrain[cell].surface_depth(self.state.water[cell][SURFACE].depth) >= WET
                && habitat(self.state.water[cell][SURFACE], self.terrain[cell], genome) + 0.15
                    >= current
            {
                self.occupied[organism.cell] = false;
                self.occupied[cell] = true;
                organism.cell = cell;
                organism.energy -= 0.018;
            }

            let tile = self.terrain[organism.cell];
            let suitability = habitat(self.state.water[organism.cell][SURFACE], tile, genome);
            let water = &mut self.state.water[organism.cell][SURFACE];
            if nutrient_cycle && tile.surface_depth(water.depth) >= WET {
                let concentration = water.nutrient / water.depth;
                let uptake = (0.0000036 * suitability * concentration / (concentration + 0.00002))
                    .min(water.nutrient)
                    .min((NUTRIENT_CAPACITY - organism.nutrient).max(0.0));
                water.nutrient -= uptake;
                organism.nutrient += uptake;
                self.state.flux[Flux::NutrientUptake as usize].nutrient += uptake;
                if RECORD {
                    budget[organism.cell].biological_nutrient -= uptake;
                }
            }
            let nutrient_potential = if nutrient_cycle {
                (organism.nutrient / (0.55 * NUTRIENT_CAPACITY)).min(1.0)
            } else {
                1.0
            };
            organism.energy = (organism.energy
                + light * suitability * genome.affinity * 0.19 * nutrient_potential
                - 0.014
                - 0.025 * (1.0 - suitability)
                - 0.003 * genome.affinity)
                .min(4.0);
            if organism.energy <= 0.0 {
                self.state.deaths += 1;
                if OBSERVE {
                    events.push(LifeEvent::Death { organism });
                }
                if let Some(detritus) = &mut self.state.detritus {
                    detritus[organism.cell] += organism.nutrient;
                    self.state.flux[Flux::NutrientReturn as usize].nutrient += organism.nutrient;
                }
                self.occupied[organism.cell] = false;
                continue;
            }

            if !self.state.paired_reproduction
                && organism.energy >= 2.5
                && (!nutrient_cycle || organism.nutrient >= BIRTH_NUTRIENT)
                && let Some(cell) = self.neighbors[organism.cell][direction]
                && !self.occupied[cell]
                && self.terrain[cell].surface_depth(self.state.water[cell][SURFACE].depth) >= WET
            {
                let offspring_genome = mutate_genome(genome, &mut self.state.rng, false);
                let mutated = offspring_genome != genome;
                self.state.mutations += u64::from(mutated);
                organism.energy -= 1.25;
                let inherited_nutrient = organism.nutrient * 0.5;
                organism.nutrient -= inherited_nutrient;
                self.occupied[cell] = true;
                let child = Organism {
                    id: self.state.next_id,
                    parent: organism.id,
                    other_parent: 0,
                    generation: organism.generation + 1,
                    cell,
                    energy: 1.25,
                    nutrient: inherited_nutrient,
                    age: 0,
                    genome: offspring_genome,
                };
                self.state.population.push(child);
                if OBSERVE {
                    events.push(LifeEvent::Birth {
                        child,
                        parent_genome: genome,
                        mutated,
                    });
                }
                self.state.next_id += 1;
                self.state.births += 1;
            }
            self.state.population[survivors] = organism;
            survivors += 1;
        }
        let total = self.state.population.len();
        self.state
            .population
            .copy_within(original_population..total, survivors);
        self.state
            .population
            .truncate(survivors + total - original_population);
        if self.state.paired_reproduction {
            self.pair_births::<OBSERVE>(nutrient_cycle, events);
        }
    }

    fn pair_births<const OBSERVE: bool>(&mut self, nutrients: bool, events: &mut Vec<LifeEvent>) {
        let mut residents = [None; CELLS];
        for (index, organism) in self.state.population.iter().enumerate() {
            residents[organism.cell] = Some(index);
        }
        for first in 0..self.state.population.len() {
            let primary = self.state.population[first];
            if residents[primary.cell].is_none() {
                continue;
            }
            let readiness = self.pair_readiness(primary, nutrients);
            if readiness == 0.0 {
                continue;
            }
            let direction = (random(&mut self.state.rng) * 4.0) as usize;
            let Some(second) =
                self.neighbors[primary.cell][direction].and_then(|cell| residents[cell])
            else {
                continue;
            };
            let secondary = self.state.population[second];
            if (primary.genome.salt_optimum - secondary.genome.salt_optimum).abs() > 8.0 {
                continue;
            }
            let willing = readiness * self.pair_readiness(secondary, nutrients);
            if willing == 0.0 || random(&mut self.state.rng) >= 0.16 * willing {
                continue;
            }
            let direction = (random(&mut self.state.rng) * 4.0) as usize;
            let Some(cell) = self.neighbors[primary.cell][direction] else {
                continue;
            };
            if self.occupied[cell] {
                continue;
            }
            let inherited = combine_genomes(primary.genome, secondary.genome, &mut self.state.rng);
            let genome = mutate_genome(inherited, &mut self.state.rng, true);
            if habitat(self.state.water[cell][SURFACE], self.terrain[cell], genome) < 0.30 {
                continue;
            }
            let mut inherited_nutrient = 0.0;
            for parent in [first, second] {
                let organism = &mut self.state.population[parent];
                organism.energy -= PAIR_PARENT_ENERGY_COST;
                let contribution = organism.nutrient * 0.25;
                organism.nutrient -= contribution;
                inherited_nutrient += contribution;
                residents[organism.cell] = None;
            }
            let child = Organism {
                id: self.state.next_id,
                parent: primary.id,
                other_parent: secondary.id,
                generation: primary.generation.max(secondary.generation) + 1,
                cell,
                energy: 2.0 * PAIR_PARENT_ENERGY_COST,
                nutrient: inherited_nutrient,
                age: 0,
                genome,
            };
            self.occupied[cell] = true;
            self.state.population.push(child);
            self.state.next_id += 1;
            self.state.births += 1;
            let mutated = genome != inherited;
            self.state.mutations += u64::from(mutated);
            if OBSERVE {
                events.push(LifeEvent::Birth {
                    child,
                    parent_genome: primary.genome,
                    mutated,
                });
            }
        }
    }

    fn pair_readiness(&self, organism: Organism, nutrients: bool) -> f64 {
        if organism.age < TICKS_PER_DAY / 2
            || organism.energy < 1.75
            || (nutrients && organism.nutrient < BIRTH_NUTRIENT)
        {
            return 0.0;
        }
        let habitat = habitat(
            self.state.water[organism.cell][SURFACE],
            self.terrain[organism.cell],
            organism.genome,
        );
        if habitat < 0.30 {
            0.0
        } else {
            habitat * organism.genome.pair_drive
        }
    }
}

fn mutate_genome(mut genome: Genome, rng: &mut u64, paired: bool) -> Genome {
    if random(rng) < 0.24 {
        let shift = random(rng) - 0.5;
        let traits = if paired { 4.0 } else { 3.0 };
        match (random(rng) * traits) as usize {
            0 => genome.salt_optimum = (genome.salt_optimum + 4.0 * shift).clamp(0.0, 55.0),
            1 => genome.affinity = (genome.affinity + 0.30 * shift).clamp(0.25, 1.5),
            2 => genome.motility = (genome.motility + 0.20 * shift).clamp(0.0, 1.0),
            _ => genome.pair_drive = (genome.pair_drive + 0.20 * shift).clamp(0.0, 1.0),
        }
    }
    genome
}

fn combine_genomes(primary: Genome, secondary: Genome, rng: &mut u64) -> Genome {
    let mut blend = |left, right| {
        let share = 0.20 + 0.60 * random(rng);
        left + (right - left) * share
    };
    Genome {
        salt_optimum: blend(primary.salt_optimum, secondary.salt_optimum),
        affinity: blend(primary.affinity, secondary.affinity),
        motility: blend(primary.motility, secondary.motility),
        pair_drive: blend(primary.pair_drive, secondary.pair_drive),
    }
}

fn transfer_vertical(
    layers: &mut [Water; 4],
    from: usize,
    to: usize,
    depth: f64,
    meter: &mut Water,
) -> Water {
    if depth <= 0.0 {
        return Water::default();
    }
    let parcel = layers[from].parcel(depth);
    layers[from].remove(parcel);
    layers[to].add(parcel);
    meter.add(parcel);
    parcel
}

fn thermal_vapor_drift(from_k: f64, to_k: f64, east_face: bool) -> f64 {
    // A weak regional onshore component supplies moisture from the coast.
    // Local temperature contrasts can reinforce it or turn the flow around.
    let background = if east_face { -0.08 } else { 0.0 };
    (background + 0.03 * (to_k - from_k)).clamp(-0.12, 0.12)
}

fn root_water_supply(ground: Water, accessible_ground_m: f64, shallow: Water) -> (Water, Water) {
    // Leave some liquid in the shallow soil as a carrier for excluded solutes.
    let soil = if shallow.depth > 0.0 {
        shallow.parcel((0.9 * shallow.depth).min((shallow.depth - 1e-6).max(0.0)))
    } else {
        Water::default()
    };
    let mut total = if ground.depth > 0.0 {
        ground.parcel(accessible_ground_m)
    } else {
        Water::default()
    };
    total.add(soil);
    (total, soil)
}

fn split_root_withdrawal(net: f64, soil: f64, total: f64) -> f64 {
    if net < 0.0 && total > 0.0 {
        // Net production and transpiration draw proportionally on the opening supplies.
        net * (soil / total)
    } else {
        0.0
    }
}

fn habitat(water: Water, tile: Tile, genome: Genome) -> f64 {
    let depth = tile.surface_depth(water.depth);
    if depth < WET {
        return 0.0;
    }
    let salt_stress = (water.salinity() - genome.salt_optimum).abs() / 21.0;
    let available_light = 1.0 / (1.0 + 0.09 * depth);
    (1.0 - salt_stress).max(0.0) * available_light
}

pub(crate) fn random(state: &mut u64) -> f64 {
    // SplitMix64, including a valid stream for seed zero.
    *state = state.wrapping_add(0x9e3779b97f4a7c15);
    let mut word = *state;
    word = (word ^ (word >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    word = (word ^ (word >> 27)).wrapping_mul(0x94d049bb133111eb);
    ((word ^ (word >> 31)) >> 11) as f64 * (1.0 / (1_u64 << 53) as f64)
}

fn total_inventory(state: &State) -> Water {
    let mut total = Water::default();
    for reservoir in state.water.iter().flatten() {
        total.add(*reservoir);
    }
    if let Some(detritus) = &state.detritus {
        total.nutrient += detritus.iter().sum::<f64>()
            + state
                .population
                .iter()
                .map(|organism| organism.nutrient)
                .sum::<f64>();
    }
    if let Some(vegetation) = &state.vegetation {
        let organic = vegetation.organic_inventory();
        total.depth += organic * WATER_DEPTH_PER_MOL;
        total.nutrient += organic * NUTRIENT_KG_PER_MOL;
    }
    if let Some(offshore) = &state.offshore {
        total.add(offshore.water);
    }
    if let Some(ice) = &state.ice {
        total.depth += ice.inventory();
    }
    if let Some(snow) = &state.snow {
        total.depth += snow.inventory();
    }
    if let Some(soil) = &state.soil_water {
        total.add(soil.inventory());
        if soil.has_pore_ice() {
            total.depth += soil.ice_inventory();
        }
    }
    if let Some(upper) = state.heat.as_ref().and_then(Heat::upper_vapor_m) {
        total.depth += upper.iter().sum::<f64>();
    }
    if let Some(clouds) = state.heat.as_ref().and_then(Heat::clouds) {
        total.depth += clouds.iter().map(|cloud| cloud.liquid_m).sum::<f64>();
    }
    if let Some(transit) = state.heat.as_ref().and_then(Heat::snow_in_transit_m) {
        total.depth += transit.iter().sum::<f64>();
    }
    if let Some(air) = state.heat.as_ref().and_then(Heat::regional_air) {
        total.depth += air.water_inventory();
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_birth_requires_two_ready_adults_and_preserves_contributions() {
        let mut world = World::with_processes(
            42,
            true,
            Processes {
                paired_reproduction: true,
                nutrients: true,
                ..Processes::default()
            },
        );
        let control = World::with_nutrient_cycle(42, true);
        for (paired, reference) in world.population().iter().zip(control.population()) {
            assert_eq!(paired.cell, reference.cell);
            assert_eq!(
                Genome {
                    pair_drive: 0.0,
                    ..paired.genome
                },
                reference.genome
            );
        }
        assert_eq!(world.state.rng, control.state.rng);
        world.state.population.truncate(2);
        world.occupied.fill(false);
        for (offset, parent) in world.state.population.iter_mut().enumerate() {
            parent.cell = index(23 + offset, 20);
            parent.age = if offset == 0 { TICKS_PER_DAY } else { 0 };
            parent.energy = 3.0;
            parent.nutrient = 0.00011;
            parent.genome.pair_drive = 1.0;
            parent.genome.affinity = if offset == 0 { 0.5 } else { 1.1 };
            world.occupied[parent.cell] = true;
        }
        let mut events = Vec::new();
        for _ in 0..96 {
            world.pair_births::<true>(true, &mut events);
        }
        assert!(events.is_empty());

        world.state.population[1].age = TICKS_PER_DAY;
        world.state.population[1].genome.salt_optimum = 11.0;
        for _ in 0..96 {
            world.pair_births::<true>(true, &mut events);
        }
        assert!(events.is_empty());

        world.state.population[1].genome.salt_optimum = 0.5;
        for _ in 0..1024 {
            world.pair_births::<true>(true, &mut events);
            if !events.is_empty() {
                break;
            }
        }
        let [LifeEvent::Birth { child, .. }] = events.as_slice() else {
            panic!("expected one paired birth");
        };
        let mut parents = [child.parent, child.other_parent];
        parents.sort_unstable();
        assert_eq!(parents, [1, 2]);
        assert!(child.genome.affinity > 0.5 && child.genome.affinity < 1.1);
        assert!(
            (world
                .population()
                .iter()
                .map(|organism| organism.energy)
                .sum::<f64>()
                - 6.0)
                .abs()
                < 1e-12
        );
        assert!(
            (world
                .population()
                .iter()
                .map(|organism| organism.nutrient)
                .sum::<f64>()
                - 0.00022)
                .abs()
                < 1e-12
        );
    }

    #[test]
    fn inset_channels_change_depth_and_flow_at_the_same_founding_inventory() {
        let reference = World::with_processes(73, false, Processes::default());
        let mut channel = World::with_processes(
            73,
            false,
            Processes {
                inset_channels: true,
                ..Processes::default()
            },
        );
        assert_eq!(channel.water(), reference.water());
        let cell = index(5, 20);
        let storage = channel.water()[cell][SURFACE].depth;
        assert!(channel.terrain()[cell].inset_channel);
        assert!((channel.terrain()[cell].surface_depth(storage) - 0.85).abs() < 1e-12);
        assert_eq!(channel.terrain()[cell].surface_wetted_fraction(0.001), 0.1);
        assert!(!channel.terrain()[index(40, 20)].inset_channel);
        let budgets = channel.measure_day().unwrap();
        assert!(
            budgets
                .iter()
                .any(|cell| cell.surface_east.forward.depth > 0.0)
        );
        for error in budgets.iter().flat_map(CellBudget::balance_error) {
            assert!(error.depth.abs() < 1e-10);
            assert!(error.salt.abs() < 1e-8);
        }
    }

    #[test]
    fn inset_channel_spills_only_water_above_its_bank_crest() {
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                inset_channels: true,
                ..Processes::default()
            },
        );
        let channel = index(5, 20);
        let bank = index(5, 19);
        assert!(world.terrain()[channel].inset_channel);
        world.terrain[bank].region = Region::Hills;
        world.terrain[bank].inset_channel = false;
        world.terrain[bank].bed = world.terrain[channel].bed;
        for (storage, spills) in [(0.049, false), (0.051, true)] {
            world.state.water.fill([Water::default(); 4]);
            world.state.water[channel][SURFACE].depth = storage;
            let mut budget = vec![CellBudget::default(); CELLS];
            world.route::<true, false>(&mut budget, None);
            let sent = budget[bank].surface_south.reverse.depth;
            assert_eq!(sent > 0.0, spills);
            assert!(sent <= 0.00025 + 1e-12);
        }
    }

    fn five_cell_channel(shared_channel_flow: bool) -> (World, usize, [usize; 4]) {
        let center = index(5, 20);
        let arms = [center - 1, center + 1, center - WIDTH, center + WIDTH];
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                inset_channels: true,
                shared_channel_flow,
                ..Processes::default()
            },
        );
        world.links.retain(|link| {
            matches!(link.flux, Flux::Runoff)
                && ((link.a.0 == center && arms.contains(&link.b.0))
                    || (link.b.0 == center && arms.contains(&link.a.0)))
        });
        assert_eq!(world.links.len(), 4);
        world.state.water.fill([Water::default(); 4]);
        for (cell, tile) in world.terrain.iter_mut().enumerate() {
            tile.inset_channel = cell == center || arms.contains(&cell);
            if tile.inset_channel {
                tile.bed = 0.0;
            }
        }
        world.channel_routing = shared_channel_flow.then(|| {
            ChannelRouting::new(&world.terrain, &world.links, world.channel_face.unwrap())
        });
        (world, center, arms)
    }

    #[test]
    fn shared_channels_limit_the_combined_flow_into_a_confluence() {
        for shared in [false, true] {
            let (mut world, center, arms) = five_cell_channel(shared);
            for cell in arms {
                world.state.water[cell][SURFACE] = Water {
                    depth: 0.050,
                    salt: 0.050,
                    nutrient: 0.0004,
                };
            }
            world.state.water[center][SURFACE].depth = 0.045;
            let before = world.inventory();
            let mut budgets = vec![CellBudget::default(); CELLS];
            world.route::<true, false>(&mut budgets, None);
            let after = world.inventory();
            assert!((after.depth - before.depth).abs() < 1e-12);
            assert!((after.salt - before.salt).abs() < 1e-12);
            assert!((after.nutrient - before.nutrient).abs() < 1e-12);
            let received = budgets[center].routed[SURFACE];
            assert!(received.depth > 0.0 && received.salt > 0.0 && received.nutrient > 0.0);
            let stage = |cell: usize| {
                world.terrain[cell]
                    .section()
                    .unwrap()
                    .stage_m(world.water()[cell][SURFACE].depth)
            };
            assert_eq!(
                arms.iter().all(|&cell| stage(center) <= stage(cell)),
                shared
            );
        }
    }

    #[test]
    fn shared_channels_rebuild_sections_after_a_bed_moves() {
        let (mut world, center, arms) = five_cell_channel(true);
        let high_arm = arms[1];
        // Add a new sill after constructing the reach. Other arms still draw
        // water, but their combined withdrawal must respect the active sill.
        world.terrain[high_arm].bed = 0.50;
        world.state.water[center][SURFACE].depth = 0.060;
        let mut budgets = vec![CellBudget::default(); CELLS];
        world.route::<true, false>(&mut budgets, None);
        assert!(world.water()[high_arm][SURFACE].depth > 0.0);
        assert!(world.water()[center][SURFACE].depth >= 0.050 - 1e-12);
        assert!(
            arms.into_iter()
                .all(|cell| budgets[cell].routed[SURFACE].depth > 0.0)
        );
    }

    use crate::geomorphology::FOUNDING_SOIL;

    #[test]
    fn exposed_bank_feeds_a_dry_channel_until_head_falls_below_stage() {
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                bank_seepage: true,
                nutrients: true,
                ..Processes::default()
            },
        );
        let bank = index(2, 2);
        let channel = index(3, 2);
        world.links.retain(|link| {
            matches!(link.flux, Flux::Seepage)
                && link.a == (bank, GROUND)
                && link.b == (channel, SURFACE)
        });
        assert_eq!(world.links.len(), 1);
        world.terrain[bank].bed = 10.0;
        world.terrain[channel].bed = 6.0;
        let groundwater = Water {
            depth: 1.6,
            salt: 0.8,
            nutrient: 0.004,
        };
        let mut budget = vec![CellBudget::default(); CELLS];
        world.state.water[bank][GROUND] = groundwater;
        world.state.water[channel][SURFACE] = Water::default();
        world.route::<true, false>(&mut budget, None);
        let received = world.water()[channel][SURFACE];
        assert!(received.depth > 0.0);
        assert!((received.salt / received.depth - 0.5).abs() < 1e-12);
        assert!((received.nutrient / received.depth - 0.0025).abs() < 1e-12);
        assert_eq!(budget[bank].bank_seepage_out, received);
        assert_eq!(budget[channel].bank_seepage_in, received);
        let mut recovered = world.water()[bank][GROUND];
        recovered.add(received);
        assert!((recovered.depth - groundwater.depth).abs() < 1e-12);
        assert!((recovered.salt - groundwater.salt).abs() < 1e-12);
        assert!((recovered.nutrient - groundwater.nutrient).abs() < 1e-12);

        for (ground_depth, surface_depth) in [(0.8, 0.0), (1.6, 1.5)] {
            world.state.water[bank][GROUND].depth = ground_depth;
            world.state.water[channel][SURFACE].depth = surface_depth;
            world.route::<false, false>(&mut [], None);
            assert_eq!(world.water()[bank][GROUND].depth, ground_depth);
            assert_eq!(world.water()[channel][SURFACE].depth, surface_depth);
        }
    }

    #[test]
    fn a_flood_recharges_the_bank_and_some_water_returns_after_drawdown() {
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                bank_storage: true,
                nutrients: true,
                ..Processes::default()
            },
        );
        let bank = index(2, 2);
        let channel = index(3, 2);
        world.links.retain(|link| {
            matches!(link.flux, Flux::Seepage)
                && link.a == (bank, GROUND)
                && link.b == (channel, SURFACE)
        });
        assert_eq!(world.links.len(), 1);
        world.terrain[bank].bed = 10.0;
        world.terrain[channel].bed = 6.0;
        world.state.water[bank][GROUND] = Water {
            depth: 1.35,
            ..Water::default()
        };
        world.state.water[channel][SURFACE] = Water::default();
        world.route::<false, false>(&mut [], None);
        assert_eq!(world.water()[channel][SURFACE], Water::default());

        let flood = Water {
            depth: 3.0,
            salt: 9.0,
            nutrient: 0.06,
        };
        world.state.water[channel][SURFACE] = flood;
        let mut budget = vec![CellBudget::default(); CELLS];
        for _ in 0..600 {
            world.route::<true, false>(&mut budget, None);
        }
        let stored = budget[bank].bank_storage_in;
        let after_flood = world.water()[bank][GROUND];
        assert_eq!(stored, budget[channel].bank_storage_out);
        assert!(after_flood.depth > world.terrain[bank].storage_for_ground_head(6.0));
        assert!((stored.salt - 3.0 * stored.depth).abs() < 1e-12);
        assert!((stored.nutrient - 0.02 * stored.depth).abs() < 1e-12);
        let drained = std::mem::take(&mut world.state.water[channel][SURFACE]);
        assert!((after_flood.depth + drained.depth - (1.35 + flood.depth)).abs() < 1e-12);
        assert!((after_flood.salt + drained.salt - flood.salt).abs() < 1e-12);
        assert!((after_flood.nutrient + drained.nutrient - flood.nutrient).abs() < 1e-12);

        world.route::<true, false>(&mut budget, None);
        let returned = world.water()[channel][SURFACE];
        assert!(returned.depth > 0.0 && returned.depth < stored.depth);
        assert!(returned.salt > 0.0 && returned.nutrient > 0.0);
        assert_eq!(returned, budget[channel].bank_seepage_in);
        assert_eq!(returned, budget[bank].bank_seepage_out);
        let remaining = world.water()[bank][GROUND];
        assert!((remaining.depth + returned.depth - after_flood.depth).abs() < 1e-12);
        assert!((remaining.salt + returned.salt - after_flood.salt).abs() < 1e-12);
        assert!((remaining.nutrient + returned.nutrient - after_flood.nutrient).abs() < 1e-12);
    }

    #[test]
    fn an_unconfined_face_rewets_a_dry_cell_and_blocks_disconnected_solute() {
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                unconfined_groundwater: true,
                ..Processes::default()
            },
        );
        let a = index(2, 2);
        let b = index(3, 2);
        world
            .links
            .retain(|link| matches!(link.flux, Flux::GroundFlow) && link.a.0 == a && link.b.0 == b);
        world.terrain[a].bed = 10.0;
        world.terrain[b].bed = 10.0;
        world.terrain[a].permeability = REFERENCE_GROUND_PERMEABILITY;
        world.terrain[b].permeability = REFERENCE_GROUND_PERMEABILITY;
        assert!(
            (aquifer_face(world.terrain[a], 1.60 / YIELD, world.terrain[b], 0.0).0 - 0.5).abs()
                < 1e-12
        );
        world.terrain[b].permeability *= 0.25;
        assert!(
            (aquifer_face(world.terrain[a], 1.60 / YIELD, world.terrain[b], 0.0).0 - 0.2).abs()
                < 1e-12
        );
        world.state.water[a][GROUND] = Water {
            depth: 1.6,
            salt: 0.8,
            ..Water::default()
        };
        world.state.water[b][GROUND] = Water::default();
        let before = world.inventory();
        world.route::<false, false>(&mut [], None);
        let wet = world.water()[b][GROUND];
        assert!(wet.depth > 0.0 && (wet.salt / wet.depth - 0.5).abs() < 1e-12);
        assert!((world.inventory().depth - before.depth).abs() < 1e-9);
        assert!((world.inventory().salt - before.salt).abs() < 1e-9);

        world.terrain[b].bed += 11.0;
        world.state.water[b][GROUND].salt += 1.0;
        let disconnected = [world.water()[a][GROUND], world.water()[b][GROUND]];
        world.route::<false, false>(&mut [], None);
        assert_eq!(
            [world.water()[a][GROUND], world.water()[b][GROUND]],
            disconnected
        );
    }

    #[test]
    fn seeded_aquifer_depth_changes_storage_and_overlap_at_the_same_founding_heads() {
        let reference = World::with_processes(
            17,
            false,
            Processes {
                seeded_terrain: true,
                ..Processes::default()
            },
        );
        let seeded = World::with_processes(
            17,
            false,
            Processes {
                seeded_aquifer: true,
                ..Processes::default()
            },
        );
        assert!(seeded.has_unconfined_groundwater());
        let mut shallow = false;
        let mut deep = false;
        for (i, tile) in seeded.terrain().iter().enumerate() {
            assert!((4.0..=16.0).contains(&tile.aquifer_thickness_m));
            shallow |= tile.aquifer_thickness_m < 9.0;
            deep |= tile.aquifer_thickness_m > 11.0;
            let reference_tile = reference.terrain()[i];
            assert_eq!(tile.bed, reference_tile.bed);
            let new_head = tile.ground_head(seeded.water()[i][GROUND].depth);
            let old_head = reference_tile.ground_head(reference.water()[i][GROUND].depth);
            assert!((new_head - old_head).abs() < 1e-11);
        }
        assert!(shallow && deep);
        assert_ne!(reference.initial_inventory(), seeded.initial_inventory());
        assert_eq!(seeded.initial_inventory(), seeded.inventory());

        let upper = Tile {
            bed: 10.0,
            aquifer_thickness_m: 4.0,
            ..seeded.terrain()[0]
        };
        let lower = Tile {
            bed: 5.0,
            aquifer_thickness_m: 10.0,
            ..seeded.terrain()[1]
        };
        assert_eq!(aquifer_face(upper, 10.0, lower, 5.0).0, 0.0);
        let connected = Tile {
            aquifer_thickness_m: 8.0,
            ..upper
        };
        assert!(aquifer_face(connected, 10.0, lower, 5.0).0 > 0.0);
    }

    #[test]
    fn saltier_groundwater_moves_at_equal_levels_and_freshwater_head_can_reverse_it() {
        let fresh = index(2, 2);
        let saline = index(3, 2);
        let route = |density_groundwater, fresh_depth| {
            let mut world = World::with_processes(
                42,
                false,
                Processes {
                    unconfined_groundwater: true,
                    density_groundwater,
                    ..Processes::default()
                },
            );
            world
                .links
                .retain(|link| link.a == (fresh, GROUND) && link.b == (saline, GROUND));
            assert_eq!(world.links.len(), 1);
            world.links[0].mixing = 0.0;
            world.terrain[fresh].bed = 10.0;
            world.terrain[saline].bed = 10.0;
            world.state.water[fresh][GROUND] = Water {
                depth: fresh_depth,
                ..Water::default()
            };
            world.state.water[saline][GROUND] = Water {
                depth: 1.6,
                salt: 56.0,
                ..Water::default()
            };
            world.route::<false, false>(&mut [], None);
            let a = world.water()[fresh][GROUND];
            let b = world.water()[saline][GROUND];
            assert!((a.depth + b.depth - fresh_depth - 1.6).abs() < 1e-12);
            assert!((a.salt + b.salt - 56.0).abs() < 1e-12);
            a
        };
        let control = route(false, 1.6);
        assert_eq!(control.depth, 1.6);
        assert_eq!(control.salt, 0.0);
        let intrusion = route(true, 1.6);
        assert!(intrusion.depth > 1.6);
        assert!((intrusion.salt - 35.0 * (intrusion.depth - 1.6)).abs() < 1e-12);
        let flushed = route(true, 1.63);
        assert!(flushed.depth < 1.63);
        assert_eq!(flushed.salt, 0.0);
    }

    #[test]
    fn seeded_terrain_varies_while_preserving_a_freshwater_path_to_the_coast() {
        let processes = Processes {
            seeded_terrain: true,
            ..Processes::default()
        };
        let first = World::with_processes(0, false, processes);
        let second = World::with_processes(1, false, processes);
        assert_ne!(
            first.terrain()[index(60, 20)].bed,
            second.terrain()[index(60, 20)].bed
        );
        for seed in 0..16 {
            let world = World::with_processes(seed, true, processes);
            let inlet = (0..HEIGHT)
                .map(|y| index(0, y))
                .find(|&cell| world.terrain()[cell].region == Region::River)
                .unwrap();
            let mut seen = vec![false; CELLS];
            seen[inlet] = true;
            let mut visit = vec![inlet];
            let mut i = 0;
            while let Some(&cell) = visit.get(i) {
                i += 1;
                for next in world.neighbor_cells()[cell].into_iter().flatten() {
                    if !seen[next] && world.water()[next][SURFACE].depth >= WET {
                        seen[next] = true;
                        visit.push(next);
                    }
                }
            }
            assert!(
                visit
                    .iter()
                    .any(|&cell| world.terrain()[cell].region == Region::Lake
                        && world.water()[cell][SURFACE].salt == 0.0),
                "seed {seed}: lake disconnected"
            );
            assert!(
                visit
                    .iter()
                    .any(|&cell| cell % WIDTH == WIDTH - 1
                        && world.water()[cell][SURFACE].salt > 0.0),
                "seed {seed}: coast disconnected"
            );
            assert!(
                world
                    .population()
                    .iter()
                    .all(|life| world.water()[life.cell][SURFACE].depth >= WET)
            );
        }
    }

    #[test]
    fn tributary_terrain_adds_a_second_headwater_connected_to_the_lake_and_coast() {
        let processes = Processes {
            tributary_terrain: true,
            ..Processes::default()
        };
        for seed in 0..128 {
            let world = World::with_processes(seed, true, processes);
            let headwaters: Vec<_> = (0..HEIGHT)
                .map(|y| index(0, y))
                .filter(|&cell| world.terrain()[cell].region == Region::River)
                .collect();
            let north = headwaters[0];
            let main = *headwaters.last().unwrap();
            assert!(
                main / WIDTH - north / WIDTH >= 6,
                "seed {seed}: headwater valleys overlap"
            );
            assert!(world.terrain()[north].bed > world.terrain()[main].bed);
            assert_eq!(world.water()[north][SURFACE].salt, 0.0);
            let mut seen = vec![false; CELLS];
            let mut pending = vec![north];
            seen[north] = true;
            while let Some(cell) = pending.pop() {
                for next in world.neighbor_cells()[cell].into_iter().flatten() {
                    if !seen[next] && world.water()[next][SURFACE].depth >= WET {
                        seen[next] = true;
                        pending.push(next);
                    }
                }
            }
            assert!(seen[main], "seed {seed}: tributary misses the main stem");
            assert!(
                world
                    .terrain()
                    .iter()
                    .zip(&seen)
                    .any(|(tile, &connected)| connected && tile.region == Region::Lake),
                "seed {seed}: tributary misses lake"
            );
            assert!(
                world
                    .terrain()
                    .iter()
                    .zip(&seen)
                    .any(|(tile, &connected)| connected && tile.region == Region::Coast),
                "seed {seed}: tributary misses coast"
            );
            assert!(
                world.population().iter().all(|life| seen[life.cell]),
                "seed {seed}: founding population outside the connected watershed"
            );
        }
    }

    #[test]
    fn seeded_estuaries_extend_the_coast_and_leave_the_lake_fresh() {
        let mut heads = [false; WIDTH];
        for seed in 0..128 {
            let world = World::with_processes(
                seed,
                true,
                Processes {
                    estuary_terrain: true,
                    tributary_terrain: seed % 2 == 0,
                    ..Processes::default()
                },
            );
            let site = index(WIDTH - 1, 20);
            let mut seen = vec![false; CELLS];
            let mut pending = vec![site];
            seen[site] = true;
            while let Some(cell) = pending.pop() {
                for next in world.neighbor_cells()[cell].into_iter().flatten() {
                    if !seen[next] && world.terrain()[next].region == Region::Coast {
                        seen[next] = true;
                        pending.push(next);
                    }
                }
            }
            let mut head = WIDTH;
            for (cell, tile) in world.terrain().iter().enumerate() {
                let water = world.water()[cell][SURFACE];
                if tile.region == Region::Coast {
                    head = head.min(cell % WIDTH);
                    assert!(
                        seen[cell] && water.depth >= WET && water.salinity() >= 34.9,
                        "seed {seed}: disconnected marine cell {cell}"
                    );
                } else if tile.region == Region::Lake {
                    assert_eq!(water.salt, 0.0);
                }
            }
            assert!((48..=50).contains(&head));
            assert_eq!(world.terrain()[SPRING_OUTLET].region, Region::River);
            heads[head] = true;
        }
        assert!(heads[48] && heads[49] && heads[50]);
    }

    #[test]
    fn founding_regional_humidity_changes_only_the_initial_reservoir() {
        let default = World::with_processes(
            17,
            false,
            Processes {
                regional_air: true,
                ..Processes::default()
            },
        );
        let founded = |humidity| {
            World::with_processes(
                17,
                false,
                Processes {
                    regional_air_humidity_percent: Some(humidity),
                    ..Processes::default()
                },
            )
        };
        assert_eq!(default.state(), founded(50).state());
        let mut dry = founded(0);
        let mut moist = founded(100);
        let outside = |world: &World| {
            world
                .heat()
                .unwrap()
                .regional_air()
                .unwrap()
                .water_inventory()
        };
        assert_eq!(outside(&dry), 0.0);
        assert_eq!(outside(&moist), 2.0 * outside(&default));
        assert_eq!(dry.water(), moist.water());
        assert!(
            (moist.initial_inventory().depth - dry.initial_inventory().depth - outside(&moist))
                .abs()
                < 1e-10
        );

        let dry_day = dry.measure_day().unwrap();
        let moist_day = moist.measure_day().unwrap();
        assert!(moist_day[WIDTH - 1].regional_vapor_m > dry_day[WIDTH - 1].regional_vapor_m);
        for world in [&dry, &moist] {
            let heat = world.heat().unwrap();
            let heat_error = heat.inventory(world.water()) - heat.initial_j_m2 - heat.external_j_m2;
            assert!(heat_error.abs() < 1e-10 * heat.initial_j_m2);
            assert!((world.inventory().depth - world.initial_inventory().depth).abs() < 1e-8);
        }
    }

    #[test]
    fn thermal_drift_transports_vapor_into_warm_air_and_reverses_when_it_cools() {
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                weather: true,
                ..Processes::default()
            },
        );
        let center = index(32, 20);
        let neighbor = center + 1;
        for cell in &mut world.state.water {
            cell[AIR].depth = 0.01;
        }
        let heat = world.state.heat.as_mut().unwrap();
        for column in &mut heat.columns {
            column.air_k = 290.0;
        }
        heat.columns[center].air_k = 292.0;
        let vapor = |world: &World| {
            world
                .water()
                .iter()
                .map(|cell| cell[AIR].depth)
                .sum::<f64>()
        };
        let before = vapor(&world);
        assert!(world.vapor_drift(center, neighbor).unwrap() < 0.0);
        world.route::<false, false>(&mut [], None);
        assert!(world.water()[center][AIR].depth > 0.01);
        assert!(world.water()[neighbor][AIR].depth < 0.01);
        assert!((vapor(&world) - before).abs() < 1e-12);
        world.state.heat.as_mut().unwrap().columns[center].air_k = 286.0;
        assert!(world.vapor_drift(center, neighbor).unwrap() > 0.0);
    }

    #[test]
    fn changing_only_initial_co2_changes_the_thermal_trajectory() {
        let build = |co2| {
            World::with_processes(
                42,
                false,
                Processes {
                    atmosphere: FoundingAir::new(100_000, 210_000, co2),
                    greenhouse: true,
                    ..Processes::default()
                },
            )
        };
        let mut lower = build(250);
        let mut higher = build(1000);
        for _ in 0..(2 * TICKS_PER_DAY) {
            lower.step();
            higher.step();
        }
        let sample = index(18, 10);
        let left = &lower.heat().unwrap().columns()[sample];
        let right = &higher.heat().unwrap().columns()[sample];
        assert!(right.soil_k()[0] > left.soil_k()[0] + 0.1);
        assert!(right.air_k > left.air_k);
        for world in [lower, higher] {
            let heat = world.heat().unwrap();
            let error = world.heat_inventory().unwrap() - heat.initial_j_m2 - heat.external_j_m2;
            assert!(error.abs() < 1e-9 * heat.initial_j_m2);
        }
    }

    #[test]
    fn temperature_freezes_freshwater_before_saltwater_and_the_ice_can_melt() {
        let mut world = World::with_processes(
            0,
            false,
            Processes {
                ice: true,
                ..Processes::default()
            },
        );
        let lake = index(24, 20);
        let sea = index(63, 20);
        let heat = world.state.heat.as_mut().unwrap();
        heat.columns[lake].soil.temperatures_k[0] = 272.15;
        heat.columns[sea].soil.temperatures_k[0] = 272.15;
        let salinity = world.water()[sea][SURFACE].salinity();
        let inventory = world.inventory();
        let energy = world.heat_inventory().unwrap();
        world.advance_ice::<false, false>(&mut [], None);
        assert!(world.ice().unwrap().depth(lake) > 0.0);
        assert_eq!(world.ice().unwrap().depth(sea), 0.0);
        assert_eq!(salinity, world.water()[sea][SURFACE].salinity());
        assert!((world.inventory().depth - inventory.depth).abs() < 1e-9);
        assert!((world.heat_inventory().unwrap() - energy).abs() < 0.01);

        world.state.heat.as_mut().unwrap().columns[lake]
            .soil
            .temperatures_k[0] = 280.0;
        let warm_energy = world.heat_inventory().unwrap();
        world.advance_ice::<false, false>(&mut [], None);
        assert!(world.ice().unwrap().depth(lake) < 1e-12);
        assert!((world.heat_inventory().unwrap() - warm_energy).abs() < 0.01);
        assert!((world.inventory().depth - inventory.depth).abs() < 1e-9);
    }

    #[test]
    fn roots_draw_water_and_nutrients_from_liquid_soil_but_leave_salt_and_ice() {
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                soil_root_uptake: true,
                frozen_soil: true,
                ..Processes::default()
            },
        );
        let wet = index(14, 17);
        let frozen = index(14, 7);
        let saline = index(15, 17);
        let canopy = world.state.vegetation.as_mut().unwrap();
        canopy.cells.fill(Canopy::default());
        for i in [wet, frozen, saline] {
            canopy.cells[i].live_moles_m2 = 4.0;
            let tile = world.terrain[i];
            world.state.water[i][GROUND].depth = tile.storage_for_ground_head(tile.bed - 4.0);
            world.state.water[i][SURFACE] = Water::default();
            world.state.water[i][AIR] = Water::default();
        }
        let soil = world.state.soil_water.as_mut().unwrap();
        soil.cells[wet].water = Water {
            depth: 0.015,
            salt: 0.0001,
            nutrient: 0.03,
        };
        soil.cells[frozen].ice_m = 0.015;
        soil.cells[saline].water = Water {
            salt: 0.015 * 25.0,
            ..soil.cells[wet].water
        };
        let opening = world.inventory();
        let old_soil = world.soil_water().unwrap().water(wet);
        let mut budget = vec![CellBudget::default(); CELLS];
        budget[wet].soil_initial = old_soil;
        world.advance_canopy::<true>(&mut budget, None);
        let moved = budget[wet].canopy_soil_exchange;
        assert!(moved.depth < 0.0 && moved.nutrient < 0.0);
        assert_eq!(moved.salt, 0.0);
        assert_eq!(budget[frozen].canopy_soil_exchange, Water::default());
        assert_eq!(world.soil_water().unwrap().ice(frozen), 0.015);
        let field = world.vegetation().unwrap();
        assert!(field.cells()[wet].live_moles_m2 > field.cells()[frozen].live_moles_m2);
        assert!(field.cells()[wet].live_moles_m2 > field.cells()[saline].live_moles_m2);
        assert!(moved.depth < budget[saline].canopy_soil_exchange.depth);
        budget[wet].soil_final = world.soil_water().unwrap().water(wet);
        assert!(budget[wet].soil_balance_error().depth.abs() < 1e-14);
        assert!(budget[wet].soil_balance_error().nutrient.abs() < 1e-14);
        let mut residual = world.inventory();
        residual.remove(opening);
        assert!(residual.depth.abs() < 1e-9 && residual.nutrient.abs() < 1e-9);
        assert_eq!(residual.salt, 0.0);
    }

    #[test]
    fn roots_trace_net_water_from_both_stores_without_counting_first_arrival_twice() {
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                soil_root_uptake: true,
                snowpack: true,
                ..Processes::default()
            },
        );
        let site = index(14, 17);
        let tile = world.terrain[site];
        let ground_depth = tile.storage_for_ground_head(tile.bed - 0.2);
        world.state.water[site][GROUND] = Water {
            depth: ground_depth,
            nutrient: 0.03,
            ..Water::default()
        };
        world.state.water[site][SURFACE] = Water::default();
        world.state.water[site][AIR] = Water::default();
        world.state.soil_water.as_mut().unwrap().cells[site].water = Water {
            depth: 0.015,
            nutrient: 0.03,
            ..Water::default()
        };
        world.state.vegetation.as_mut().unwrap().cells[site].live_moles_m2 = 4.0;
        let pack = world.state.snow.as_mut().unwrap();
        pack.receive_solid(site, 0.02);
        let mut trace = MeltwaterTrace::from_snow(&world, 14..=14, 17..=17).unwrap();
        let snow = (site, TraceStore::Snow);
        trace.transfer(snow, (site, TraceStore::Soil), 0.01, 0.02);
        trace.transfer(snow, (site, TraceStore::Ground), 0.01, 0.01);

        let mut budget = vec![CellBudget::default(); CELLS];
        world.advance_canopy::<true>(&mut budget, Some(&mut trace));
        let flux = &budget[site];
        let soil_tag = -flux.canopy_soil_exchange.depth * (0.01 / 0.015);
        let ground_tag = -flux.canopy_ground_exchange.depth * (0.01 / ground_depth);
        let root_water = -(flux.canopy_soil_exchange.depth + flux.canopy_ground_exchange.depth);
        let vapor_fraction = flux.transpiration_depth / root_water;
        assert!(soil_tag > 0.0 && ground_tag > 0.0);
        assert!((0.0..1.0).contains(&vapor_fraction) && vapor_fraction > 0.0);
        let totals = trace.totals();
        assert!((totals.canopy_uptake_from_soil_m - soil_tag).abs() < 1e-14);
        assert!((totals.canopy_uptake_from_groundwater_m - ground_tag).abs() < 1e-14);
        assert!((totals.transpired_m - (soil_tag + ground_tag) * vapor_fraction).abs() < 1e-14);
        assert!(
            (totals.canopy_retained_m - (soil_tag + ground_tag) * (1.0 - vapor_fraction)).abs()
                < 1e-14
        );
        assert!((totals.first_groundwater_exit_m - soil_tag).abs() < 1e-14);
        assert_eq!(totals.first_groundwater_m, 0.01);
        assert!(totals.balance_error_m.abs() < 1e-14);
        assert!(totals.first_groundwater_balance_error_m.abs() < 1e-14);
        assert!(trace.is_within_water_inventory(&world));

        // With nutrient limitation and some litter, net uptake only supplies vapor.
        world.state.water[site][GROUND].nutrient = 0.0;
        world.state.soil_water.as_mut().unwrap().cells[site]
            .water
            .nutrient = 0.0;
        world.advance_canopy::<false>(&mut [], Some(&mut trace));
        let decomposing = trace.totals();
        assert!(decomposing.transpired_m > totals.transpired_m);
        assert_eq!(decomposing.canopy_retained_m, totals.canopy_retained_m);

        // Enough litter can supply the transpiration flux and return water to the soil system.
        world.state.water[site][GROUND].nutrient = 0.0;
        world.state.vegetation.as_mut().unwrap().cells[site].litter_moles_m2 = 100_000.0;
        budget[site] = CellBudget::default();
        world.advance_canopy::<true>(&mut budget, Some(&mut trace));
        assert!(budget[site].transpiration_depth > 0.0);
        assert!(budget[site].canopy_ground_exchange.depth > 0.0);
        let recycling = trace.totals();
        assert_eq!(recycling.transpired_m, decomposing.transpired_m);
        assert_eq!(recycling.canopy_retained_m, decomposing.canopy_retained_m);
        assert_eq!(
            recycling.first_groundwater_exit_m,
            decomposing.first_groundwater_exit_m
        );
        assert!(recycling.balance_error_m.abs() < 1e-14);
        assert!(trace.is_within_water_inventory(&world));
    }

    #[test]
    fn roots_change_air_and_water_through_conserved_reactions() {
        let mut world = World::with_processes(
            0,
            true,
            Processes {
                vegetation: true,
                ..Processes::default()
            },
        );
        let wet = index(14, 17);
        let dry = index(14, 7);
        let field = world.state.vegetation.as_mut().unwrap();
        field.cells.fill(Canopy::default());
        for i in [wet, dry] {
            field.cells[i].live_moles_m2 = 0.25;
            world.state.water[i][SURFACE].depth = 0.0;
            world.state.water[i][AIR].depth = 0.0;
            world.state.water[i][GROUND].nutrient = 0.025;
            world.state.water[i][GROUND].salt = 0.0001;
        }
        world.state.water[wet][GROUND].depth = BEDROCK_DEPTH * YIELD;
        world.state.water[dry][GROUND].depth = 0.2;
        field.initial_organic = 0.5;
        let before = world.inventory();
        let initial_gases = world.atmosphere().unwrap().inventory();
        for _ in 0..55 {
            world.advance_canopy::<false>(&mut [], None);
        }
        let field = world.vegetation().unwrap();
        assert!(field.cells()[wet].cover() > 0.25);
        assert!(field.cells()[dry].cover() < 0.01);
        assert!(world.water()[wet][AIR].depth > 0.0);
        assert_eq!(world.water()[dry][AIR].depth, 0.0);
        let after = world.inventory();
        assert!((after.depth - before.depth).abs() < 1e-9);
        assert!((after.salt - before.salt).abs() < 1e-9);
        assert!((after.nutrient - before.nutrient).abs() < 1e-9);
        let gases = world.atmosphere().unwrap().inventory();
        let net = field.net_organic();
        assert!((gases[1] - initial_gases[1] - net).abs() < 1e-6);
        assert!((gases[2] - initial_gases[2] + net).abs() < 1e-8);
    }

    #[test]
    fn terrain_contains_a_connected_watershed_and_buried_cave() {
        let world = World::new(0, false);
        assert!((gravity() - 8.56).abs() < 0.01);
        assert_eq!(world.light(), 0.0);
        assert_eq!(world.terrain[index(24, 20)].region, Region::Lake);
        assert_eq!(world.terrain[index(51, 20)].region, Region::River);
        assert_eq!(world.terrain[index(52, 20)].region, Region::Coast);
        assert!(world.terrain[index(24, 20)].bed < world.terrain[index(30, 20)].bed);
        assert!(world.water()[index(24, 20)][SURFACE].depth > 4.0);
        assert!(world.water()[index(54, 20)][SURFACE].salinity() > 30.0);

        for x in 12..=34 {
            let tile = world.terrain[index(x, 21)];
            let floor = tile.cave_floor.unwrap();
            let roof = tile.cave_roof.unwrap();
            assert!(floor < roof && roof < tile.bed);
        }
        assert_eq!(
            world
                .links
                .iter()
                .filter(|link| matches!(link.flux, Flux::CaveFlow))
                .count(),
            22
        );
        assert!(
            world
                .links
                .iter()
                .any(|link| matches!(link.flux, Flux::Spring))
        );
    }

    #[test]
    fn pore_ice_slows_vertical_flow_even_with_a_saturated_aquifer() {
        let run = |ice_m, head_above_bed| {
            let mut world = World::with_processes(
                42,
                false,
                Processes {
                    frozen_soil: true,
                    background_temperature_offset_k: -28,
                    ..Processes::default()
                },
            );
            let site = index(5, 5);
            let tile = world.terrain[site];
            world.state.water[site][SURFACE].depth = 0.02;
            world.state.water[site][GROUND].depth =
                tile.storage_for_ground_head(tile.bed + head_above_bed);
            world.state.soil_water.as_mut().unwrap().cells[site].ice_m = ice_m;
            let mut budgets = vec![CellBudget::default(); CELLS];
            world.climate_and_infiltration::<true, false>(0.0, &mut budgets, None);
            assert_eq!(budgets[site].soil_capture.depth, 0.0);
            assert_eq!(world.soil_water().unwrap().ice(site), ice_m);
            (
                budgets[site].infiltration.depth,
                budgets[site].seepage.depth,
            )
        };

        let (open_infiltration, _) = run(0.0, 0.001);
        let (frozen_infiltration, _) = run(0.036, 0.001);
        assert!(open_infiltration > 0.0);
        assert!((frozen_infiltration / open_infiltration - 0.125).abs() < 1e-12);

        let (_, open_seepage) = run(0.0, 1.0);
        let (_, frozen_seepage) = run(0.036, 1.0);
        assert!(open_seepage > 0.0);
        assert!((frozen_seepage / open_seepage - 0.125).abs() < 1e-12);
    }

    #[test]
    fn a_thaw_reaches_the_aquifer_through_unsaturated_soil() {
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                soil_recharge: true,
                snowpack: true,
                ..Processes::default()
            },
        );
        world.links.clear();
        let site = index(5, 5);
        let tile = world.terrain[site];
        world.state.water[site] = [Water::default(); 4];
        world.state.water[site][GROUND].depth = tile.storage_for_ground_head(tile.bed - 4.0);
        let snow = world.state.snow.as_mut().unwrap();
        snow.depth_m[site] = 0.02;
        snow.fallen_m = 0.02;
        let heat = world.state.heat.as_mut().unwrap();
        heat.columns[site].soil.temperatures_k = [285.0; 4];
        heat.initial_j_m2 = heat.inventory(&world.state.water) + snow.latent_adjustment_j_m2();
        let starting_water = world.inventory().depth;

        let mut first = vec![CellBudget::default(); CELLS];
        world.advance::<true, false>(&mut first, &mut Vec::new());
        assert!(first[site].snowmelt_m > 0.0);
        assert_eq!(world.water()[site][SURFACE].depth, first[site].snowmelt_m);
        assert_eq!(world.soil_water().unwrap().water(site), Water::default());

        let thaw = &world.measure_day().unwrap()[site];
        assert!(thaw.soil_capture.depth > 0.0);
        assert!(thaw.soil_recharge.depth > 0.0);
        assert!(thaw.final_water[GROUND].depth > thaw.initial[GROUND].depth);
        assert!(thaw.soil_balance_error().depth.abs() < 1e-12);
        assert!((world.inventory().depth - starting_water).abs() < 1e-8);
        let heat = world.heat().unwrap();
        let energy_error = world.heat_inventory().unwrap() - heat.initial_j_m2 - heat.external_j_m2;
        assert!(energy_error.abs() < 1e-8 * heat.initial_j_m2);
    }

    #[test]
    fn a_local_rain_pulse_recharges_and_drains_across_an_aquifer_face() {
        let wet_cell = index(5, 5);
        let receiver = index(6, 5);
        let setup = |extra_vapor, soil_recharge| {
            let mut world = World::with_processes(
                42,
                false,
                Processes {
                    unconfined_groundwater: true,
                    nutrients: true,
                    soil_recharge,
                    ..Processes::default()
                },
            );
            world
                .links
                .retain(|link| link.a == (wet_cell, GROUND) && link.b == (receiver, GROUND));
            assert_eq!(world.links.len(), 1);
            for site in [wet_cell, receiver] {
                let tile = &mut world.terrain[site];
                tile.bed = 20.0;
                tile.permeability = REFERENCE_GROUND_PERMEABILITY;
                tile.aquifer_thickness_m = 10.0;
                let depth = tile.storage_for_ground_head(18.0);
                world.state.water[site] = [Water::default(); 4];
                world.state.water[site][GROUND].depth = depth;
                world.state.water[site][AIR].depth = 0.0165 - 0.00013 * tile.bed;
            }
            // Same antecedent surface water and solutes in both controls.
            world.state.water[wet_cell][SURFACE] = Water {
                depth: 0.001,
                salt: 0.0002,
                nutrient: 0.00002,
            };
            world.state.water[wet_cell][AIR].depth += extra_vapor;
            world
        };
        let mut wet = setup(0.08, false);
        let mut dry = setup(0.0, false);
        let wet_budget = wet.measure_day().unwrap();
        let dry_budget = dry.measure_day().unwrap();
        let rain = &wet_budget[wet_cell];
        let nearby = &wet_budget[receiver];
        assert!(rain.rain.depth > dry_budget[wet_cell].rain.depth);
        assert!(rain.infiltration.depth > dry_budget[wet_cell].infiltration.depth);
        assert!(
            nearby.lateral_ground_exchange().depth
                > dry_budget[receiver].lateral_ground_exchange().depth
        );
        assert!(nearby.lateral_ground_exchange().salt > 0.0);
        assert!(nearby.lateral_ground_exchange().nutrient > 0.0);
        for cell in [rain, nearby] {
            let closure = cell.balance_error()[GROUND];
            assert!(closure.depth.abs() < 1e-12);
            assert!(closure.salt.abs() < 1e-12);
            assert!(closure.nutrient.abs() < 1e-12);
        }
        let donor = rain.lateral_ground_exchange();
        let recipient = nearby.lateral_ground_exchange();
        assert_eq!(donor.depth, -recipient.depth);
        assert_eq!(donor.salt, -recipient.salt);
        assert_eq!(donor.nutrient, -recipient.nutrient);

        let mut delayed = setup(0.08, true);
        let mut first_tick = vec![CellBudget::default(); CELLS];
        delayed.advance::<true, false>(&mut first_tick, &mut Vec::new());
        assert!(first_tick[wet_cell].soil_capture.depth > 0.0);
        assert_eq!(first_tick[wet_cell].infiltration, Water::default());
        assert_eq!(
            first_tick[receiver].lateral_ground_exchange(),
            Water::default()
        );
        let later = delayed.measure_day().unwrap();
        let rain = &later[wet_cell];
        assert!(rain.soil_recharge.depth > 0.0);
        assert!(rain.soil_recharge.salt > 0.0);
        assert!(rain.soil_recharge.nutrient > 0.0);
        assert!(later[receiver].lateral_ground_exchange().depth > 0.0);
        for error in rain
            .balance_error()
            .into_iter()
            .chain([rain.soil_balance_error()])
        {
            assert!(error.depth.abs() < 1e-12);
            assert!(error.salt.abs() < 1e-12);
            assert!(error.nutrient.abs() < 1e-12);
        }
    }

    #[test]
    fn cave_exchange_is_reported_as_a_signed_groundwater_transfer() {
        let mut world = World::with_nutrient_cycle(0, false);
        let site = index(23, 21);
        world
            .links
            .retain(|link| matches!(link.flux, Flux::CaveExchange) && link.a.0 == site);
        let tile = world.terrain[site];
        let mut budget = vec![CellBudget::default(); CELLS];
        for expected_sign in [-1.0, 1.0] {
            let cave = Water {
                depth: 0.8,
                salt: 0.4,
                nutrient: 0.2,
            };
            let cave_head = tile.cave_head(cave.depth).unwrap();
            world.state.water[site][CAVE] = cave;
            world.state.water[site][GROUND] = Water {
                depth: tile.storage_for_ground_head(cave_head - expected_sign * 1.0),
                salt: 0.25,
                nutrient: 0.1,
            };
            budget[site] = CellBudget::default();
            world.route::<true, false>(&mut budget, None);
            let exchange = budget[site].cave_ground_exchange;
            assert!(exchange.depth * expected_sign > 0.0);
            assert!(exchange.salt * expected_sign > 0.0);
            assert!(exchange.nutrient * expected_sign > 0.0);
            assert_eq!(exchange, budget[site].routed[GROUND]);
            assert_eq!(budget[site].lateral_ground_exchange(), Water::default());
        }
    }

    #[test]
    fn spring_totals_keep_discharge_and_backflow_separate() {
        let mut world = World::with_nutrient_cycle(0, false);
        world.links.retain(|link| matches!(link.flux, Flux::Spring));
        let cave = world.links[0].a.0;
        let cave_water = Water {
            depth: 0.8,
            salt: 0.4,
            nutrient: 0.2,
        };
        let river_water = Water {
            depth: 1.0,
            salt: 0.1,
            nutrient: 0.02,
        };
        world.state.water[cave][CAVE] = cave_water;
        let cave_head = world.terrain[cave].cave_head(cave_water.depth).unwrap();
        world.terrain[SPRING_OUTLET].bed = cave_head - 3.0;
        world.state.water[SPRING_OUTLET][SURFACE] = river_water;
        world.route::<false, false>(&mut [], None);

        let (discharge, backflow) = world.spring_exchange_totals();
        assert!(discharge.depth > 0.0);
        assert_eq!(discharge, cave_water.parcel(discharge.depth));
        assert_eq!(backflow, Water::default());

        let river_donor = world.state.water[SPRING_OUTLET][SURFACE];
        world.terrain[SPRING_OUTLET].bed = cave_head + 2.0;
        world.route::<false, false>(&mut [], None);
        let (later_discharge, backflow) = world.spring_exchange_totals();
        assert_eq!(later_discharge, discharge);
        assert!(backflow.depth > 0.0);
        assert_eq!(backflow, river_donor.parcel(backflow.depth));
    }

    #[test]
    fn pressurized_conduit_relaxes_without_reversing_the_head_gradient() {
        let mut world = World::new(0, false);
        let a = index(23, 21);
        let b = index(24, 21);
        world
            .links
            .retain(|link| link.a == (a, CAVE) && link.b == (b, CAVE));
        let head = |world: &World, i: usize| {
            world.terrain()[i]
                .cave_head(world.water()[i][CAVE].depth)
                .unwrap()
        };
        world.state.water[a][CAVE].depth = 0.85;
        world.state.water[b][CAVE].depth = 0.71;
        let mut gap = head(&world, a) - head(&world, b);
        assert!(gap > 0.0);
        for _ in 0..12 {
            world.route::<false, false>(&mut [], None);
            let next = head(&world, a) - head(&world, b);
            assert!(next >= 0.0 && next < gap);
            gap = next;
        }
        let tile = world.terrain()[a];
        assert!(
            tile.cave_depth(0.85).unwrap() <= tile.cave_roof.unwrap() - tile.cave_floor.unwrap()
        );
    }

    #[test]
    fn sunlight_increases_evaporation_without_carrying_salt() {
        let mut day = World::new(0, false);
        let mut night = World::new(0, false);
        day.climate_and_infiltration::<false, false>(1.0, &mut [], None);
        night.climate_and_infiltration::<false, false>(0.0, &mut [], None);

        let day_flux = day.state.flux[Flux::Evaporation as usize];
        let night_flux = night.state.flux[Flux::Evaporation as usize];
        assert!(day_flux.depth > night_flux.depth && night_flux.depth > 0.0);
        assert_eq!(day_flux.salt, 0.0);
        assert_eq!(night_flux.salt, 0.0);
        assert!(
            day.state.flux[Flux::Rain as usize].depth < night.state.flux[Flux::Rain as usize].depth
        );
    }

    #[test]
    fn daily_cycle_lifts_fresh_water_and_climate_stores_exchange_water() {
        let mut world = World::new(0, false);
        for _ in 0..TICKS_PER_DAY / 2 {
            world.step();
        }
        assert!((world.light() - 1.0).abs() < 1e-12);
        for _ in 0..TICKS_PER_DAY / 2 {
            world.step();
        }
        assert_eq!(world.light(), 0.0);
        for _ in 0..(5 * TICKS_PER_DAY) {
            world.step();
        }
        for flux in [
            Flux::Runoff,
            Flux::GroundFlow,
            Flux::Vapor,
            Flux::Infiltration,
            Flux::Seepage,
            Flux::CaveExchange,
            Flux::CaveFlow,
            Flux::Spring,
            Flux::Evaporation,
            Flux::Rain,
        ] {
            assert!(world.state.flux[flux as usize].depth > 0.0, "{flux:?}");
        }
        assert!(world.state.flux[Flux::SoluteMixing as usize].salt > 0.0);
        for flux in [Flux::Vapor, Flux::Evaporation, Flux::Rain] {
            assert_eq!(world.state.flux[flux as usize].salt, 0.0);
        }
    }

    #[test]
    fn long_run_conserves_material_and_leaves_fresh_and_saltwater_habitats() {
        let mut world = World::with_nutrient_cycle(42, true);
        let mut baseline = World::new(42, true);
        for _ in 0..12_000 {
            baseline.step();
            world.step();
        }
        for (simple, expanded) in baseline
            .water()
            .iter()
            .flatten()
            .zip(world.water().iter().flatten())
        {
            assert_eq!((simple.depth, simple.salt), (expanded.depth, expanded.salt));
        }
        let initial = world.initial_inventory();
        let current = world.inventory();
        assert!((current.depth / initial.depth - 1.0).abs() < 1e-11);
        assert!((current.salt / initial.salt - 1.0).abs() < 1e-11);
        assert!((current.nutrient / initial.nutrient - 1.0).abs() < 1e-11);
        for fate in [
            Flux::NutrientUptake,
            Flux::NutrientReturn,
            Flux::NutrientMineralization,
        ] {
            assert!(world.state.flux[fate as usize].nutrient > 0.0, "{fate:?}");
        }
        for layers in world.water() {
            assert_eq!(layers[AIR].salt, 0.0);
            assert_eq!(layers[AIR].nutrient, 0.0);
            assert!(
                layers
                    .iter()
                    .all(|water| water.depth >= 0.0 && water.salt >= 0.0 && water.nutrient >= 0.0)
            );
        }
        assert!(world.water()[index(24, 20)][SURFACE].salinity() < 0.5);
        assert!(world.water()[index(52, 20)][SURFACE].salinity() > 20.0);
        assert!(world.water()[index(16, 20)][SURFACE].depth > WET);
        assert!(world.water()[index(24, 20)][SURFACE].depth > 4.0);
        assert!(world.births() > world.mutations() && world.mutations() > 0 && world.deaths() > 0);
        assert!(world.population().iter().any(|o| o.generation >= 3));
    }

    #[test]
    fn evaporating_upper_rain_appears_in_both_column_budgets() {
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                rain_recycling: true,
                ..Processes::default()
            },
        );
        let cell = index(24, 20);
        world.state.water[cell][AIR].depth = 0.001;
        world
            .state
            .heat
            .as_mut()
            .unwrap()
            .upper_vapor_m
            .as_mut()
            .unwrap()[cell] = 0.060;
        let water_before = world.inventory().depth;
        let heat_before = world.heat_inventory().unwrap();
        let budget = world.measure_day().unwrap();
        let upstream = &budget[cell];
        assert!(upstream.upper_rain_evaporated_m > 0.0);
        assert!(upstream.upper_rain_evaporated_m <= upstream.upper_rain_m);
        assert!(upstream.balance_error()[AIR].depth.abs() < 1e-12);
        assert!(upstream.upper_air_balance_error_m().abs() < 1e-12);
        assert!((world.inventory().depth - water_before).abs() < 1e-8);
        let heat = world.heat().unwrap();
        assert!((world.heat_inventory().unwrap() - heat_before - heat.external_j_m2).abs() < 0.05);
    }

    #[test]
    fn upper_air_returns_moisture_and_reconciles_each_cell() {
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                upper_air: true,
                ..Processes::default()
            },
        );
        let cell = index(24, 20);
        world
            .state
            .heat
            .as_mut()
            .unwrap()
            .upper_vapor_m
            .as_mut()
            .unwrap()[cell] = 0.060;
        let before_water = world.inventory().depth;
        let before_heat = world.heat_inventory().unwrap();
        let budgets = world.measure_day().unwrap();
        assert!(budgets[cell].upper_rain_m > 0.0);
        assert!(budgets[cell + 1].upper_routed_m > 0.0);
        for budget in budgets {
            assert!(budget.upper_air_balance_error_m().abs() < 1e-12);
            assert!(
                budget
                    .balance_error()
                    .iter()
                    .all(|store| store.depth.abs() < 1e-10)
            );
        }
        assert!((world.inventory().depth - before_water).abs() < 1e-8);
        let heat = world.heat().unwrap();
        let error = world.heat_inventory().unwrap() - before_heat - heat.external_j_m2;
        assert!(error.abs() < 0.05, "energy balance error {error}");
    }

    #[test]
    fn cooler_lower_air_condenses_vapor_and_balances_water_and_energy() {
        fn trial(temperature: f64) -> CellBudget {
            let mut world = World::with_processes(
                42,
                false,
                Processes {
                    thermal_condensation: true,
                    ..Processes::default()
                },
            );
            let cell = index(24, 20);
            world.state.heat.as_mut().unwrap().columns[cell].air_k = temperature;
            world.state.water[cell][AIR].depth = 0.012;
            let water_before = world.inventory().depth;
            let heat_before = world.heat_inventory().unwrap();
            let mut budget = vec![CellBudget::default(); CELLS];
            world.climate_and_infiltration::<true, false>(0.5, &mut budget, None);
            assert!((world.inventory().depth - water_before).abs() < 1e-8);
            let heat = world.heat().unwrap();
            let error = world.heat_inventory().unwrap() - heat_before - heat.external_j_m2;
            assert!(error.abs() < 0.05, "energy balance error {error}");
            std::mem::take(&mut budget[cell])
        }
        let cool = trial(280.0);
        assert!(cool.rain.depth > 0.0 && cool.evaporation.depth > 0.0);
        assert_eq!(trial(300.0).rain.depth, 0.0);
    }

    #[test]
    fn live_roots_stabilize_a_marginal_slope_and_can_be_overcome() {
        fn trial(drop_metres: f64, saturated: bool, biomass: f64) -> Landslides {
            let mut world = World::with_processes(
                42,
                false,
                Processes {
                    root_stability: true,
                    ..Processes::default()
                },
            );
            let hill = index(7, 7);
            for tile in &mut world.terrain {
                tile.bed = 100.0;
            }
            world.terrain[hill].bed += drop_metres;
            world.state.geomorphology.as_mut().unwrap().cells[hill].bed = 1.0;
            world.state.vegetation.as_mut().unwrap().cells[hill].live_moles_m2 = biomass;
            world.state.water[hill][GROUND].depth = if saturated {
                BEDROCK_DEPTH * YIELD
            } else {
                0.75
            };
            let before = world.inventory();
            let soil = world.geomorphology().unwrap().inventory();
            world.advance_slopes::<false, false>(&mut [], None);
            let after = world.inventory();
            assert!((after.depth - before.depth).abs() < 1e-9);
            assert!((after.salt - before.salt).abs() < 1e-9);
            assert!((after.nutrient - before.nutrient).abs() < 1e-9);
            assert!((world.geomorphology().unwrap().inventory() - soil).abs() < 1e-9);
            world.landslides().unwrap()
        }
        assert_eq!(trial(31.0, false, 0.0).transfers, 0);
        assert_eq!(trial(31.0, true, 0.0).transfers, 1);
        assert_eq!(trial(31.0, true, 60.0).transfers, 0);
        assert_eq!(trial(65.0, true, 60.0).transfers, 1);
    }

    #[test]
    fn groundwater_unseats_soil_and_carries_its_solutes_to_the_deposit() {
        fn trial(saturated: bool) -> (World, Vec<CellBudget>) {
            let mut world = World::with_processes(
                42,
                false,
                Processes {
                    landslides: true,
                    nutrients: true,
                    atmosphere: Some(FoundingAir::default()),
                    ..Processes::default()
                },
            );
            let hill = index(7, 7);
            for tile in &mut world.terrain {
                tile.bed = 105.0;
            }
            world.terrain[hill].bed = 150.0;
            world.state.water[hill][GROUND] = Water {
                depth: if saturated {
                    BEDROCK_DEPTH * YIELD
                } else {
                    0.75
                },
                salt: 0.50,
                nutrient: 0.05,
            };
            let mut budget: Vec<_> = world
                .water()
                .iter()
                .map(|&initial| CellBudget {
                    initial,
                    ..CellBudget::default()
                })
                .collect();
            let initial = world.inventory();
            let atmospheric_inventory = world.atmosphere().unwrap().inventory();
            world.advance_slopes::<true, false>(&mut budget, None);
            for (record, &stores) in budget.iter_mut().zip(world.water()) {
                record.final_water = stores;
                assert_eq!(record.balance_error(), [Water::default(); 4]);
            }
            assert!((world.inventory().depth - initial.depth).abs() < 1e-9);
            assert!((world.inventory().salt - initial.salt).abs() < 1e-9);
            assert!((world.inventory().nutrient - initial.nutrient).abs() < 1e-9);
            assert!(
                world
                    .atmosphere()
                    .unwrap()
                    .inventory()
                    .into_iter()
                    .zip(atmospheric_inventory)
                    .all(|(actual, expected)| (actual - expected).abs() < 1e-9 * expected)
            );
            assert!(
                (world.geomorphology().unwrap().inventory() - FOUNDING_SOIL * CELLS as f64).abs()
                    < 1e-9
            );
            (world, budget)
        }

        let (dry, _) = trial(false);
        let (wet, budget) = trial(true);
        assert_eq!(dry.landslides().unwrap().transfers, 0);
        assert_eq!(wet.landslides().unwrap().transfers, 1);
        let from = index(7, 7);
        let (to, received) = budget
            .iter()
            .enumerate()
            .find(|(_, record)| record.routed[SURFACE].depth > 0.0)
            .unwrap();
        assert!(wet.neighbors[from].contains(&Some(to)));
        let wet_soil = wet.geomorphology().unwrap().cells();
        assert!(wet_soil[from].bed < FOUNDING_SOIL && wet_soil[to].bed > FOUNDING_SOIL);
        assert_eq!(
            received.routed[SURFACE].depth,
            -budget[from].routed[GROUND].depth
        );
        assert_eq!(
            received.routed[SURFACE].salt,
            -budget[from].routed[GROUND].salt
        );
        assert_eq!(
            received.routed[SURFACE].nutrient,
            -budget[from].routed[GROUND].nutrient
        );
        assert_eq!(
            budget[from].landslide_ground_export,
            received.routed[SURFACE]
        );
        assert_eq!(budget[from].lateral_ground_exchange(), Water::default());
    }

    #[test]
    fn local_flows_reshape_the_bed_and_conserve_sediment_water_and_salt() {
        let processes = Processes {
            geomorphology: true,
            ..Processes::default()
        };
        let mut world = World::with_processes(42, false, processes);
        let initial = world.inventory();
        let solids = world.geomorphology().unwrap().inventory();
        for _ in 0..6000 {
            world.step();
        }

        let landscape = world.geomorphology().unwrap();
        assert!(landscape.eroded > 0.0 && landscape.deposited > 0.0 && landscape.transported > 0.0);
        assert!(
            world
                .terrain()
                .iter()
                .any(|tile| tile.bed < tile.founding_bed)
        );
        assert!(
            world
                .terrain()
                .iter()
                .any(|tile| tile.bed > tile.founding_bed)
        );
        assert!(
            landscape
                .cells()
                .iter()
                .all(|cell| cell.bed >= 0.0 && cell.suspended >= 0.0)
        );
        assert!((landscape.inventory() / solids - 1.0).abs() < 1e-11);
        assert!((world.inventory().depth / initial.depth - 1.0).abs() < 1e-11);
        assert!((world.inventory().salt / initial.salt - 1.0).abs() < 1e-11);
    }

    #[test]
    fn deposited_sediment_impounds_water_and_a_breach_releases_it_downstream() {
        let processes = Processes {
            geomorphology: true,
            ..Processes::default()
        };
        let mut open = World::with_processes(0, false, processes);
        let pond = index(2, 2);
        let outlet = index(3, 2);
        let downstream = index(4, 2);
        for (cell, bed, water) in [
            (pond, 0.0, 0.21),
            (outlet, 0.04, 0.0),
            (downstream, -0.25, 0.0),
        ] {
            open.terrain[cell].bed = bed;
            open.terrain[cell].founding_bed = bed;
            open.state.water[cell][SURFACE] = Water {
                depth: water,
                salt: 0.5 * water,
                ..Water::default()
            };
        }
        open.links.retain(|link| {
            let ids = (link.a.0, link.b.0);
            matches!(link.flux, Flux::Runoff)
                && (ids == (pond, outlet) || ids == (outlet, downstream))
        });
        let mut blocked = World::from_state(open.state().clone());
        blocked.terrain.clone_from(&open.terrain);
        blocked.links.clone_from(&open.links);

        // An incoming pulse of mobile material is deposited by the local settling rule.
        let sediment = blocked.state.geomorphology.as_mut().unwrap();
        sediment.cells[index(2, 3)].bed -= 0.50;
        sediment.cells[outlet].suspended += 0.50;
        let initial_solids = sediment.inventory();
        let initial_water = blocked.inventory();
        for _ in 0..160 {
            open.route::<false, false>(&mut [], None);
            blocked.route::<false, false>(&mut [], None);
        }

        assert!(open.water()[pond][SURFACE].depth < 0.075);
        assert!(blocked.water()[pond][SURFACE].depth > 0.15);
        assert!(blocked.terrain()[outlet].bed > 0.20);
        assert!((blocked.geomorphology().unwrap().inventory() - initial_solids).abs() < 1e-9);

        // Cut the sill and keep the displaced sediment in the neighboring deposit.
        let removed = blocked.terrain[outlet].bed + 0.05;
        let sediment = blocked.state.geomorphology.as_mut().unwrap();
        sediment.cells[outlet].bed -= removed;
        sediment.cells[index(3, 3)].bed += removed;
        blocked.terrain[outlet].bed -= removed;
        let downstream_before = blocked.water()[downstream][SURFACE];
        for _ in 0..320 {
            blocked.route::<false, false>(&mut [], None);
        }
        let downstream_after = blocked.water()[downstream][SURFACE];
        assert!(blocked.water()[pond][SURFACE].depth < 0.075);
        assert!(downstream_after.depth - downstream_before.depth > 0.10);
        assert!(downstream_after.salt - downstream_before.salt > 0.05);
        assert!((blocked.inventory().depth - initial_water.depth).abs() < 1e-9);
        assert!((blocked.inventory().salt - initial_water.salt).abs() < 1e-9);
        assert!((blocked.geomorphology().unwrap().inventory() - initial_solids).abs() < 1e-9);
    }

    #[test]
    fn overtopping_scours_an_erodible_sill_while_a_dry_sill_holds() {
        let sill = index(24, 20);
        let floor = index(0, 20);
        let prepare = |erodible_deposits, depth| {
            let mut world = World::with_processes(
                0,
                false,
                Processes {
                    geomorphology: true,
                    erodible_deposits,
                    ..Processes::default()
                },
            );
            let landscape = world.state.geomorphology.as_mut().unwrap();
            landscape.cells[index(24, 21)].bed -= 0.36;
            landscape.cells[sill].bed += 0.36;
            for x in 0..WIDTH {
                let cell = floor + x;
                let bed = if cell > sill { -8.0 } else { 0.0 };
                world.terrain[cell].bed = bed;
                world.terrain[cell].founding_bed = bed;
                world.state.water[cell][SURFACE] = if cell < sill {
                    Water {
                        depth,
                        salt: 0.5 * depth,
                        ..Water::default()
                    }
                } else {
                    Water::default()
                };
            }
            world.terrain[sill].bed = 0.36;
            world.links.retain(|link| {
                matches!(link.flux, Flux::Runoff) && link.a.0 >= floor && link.b.0 < floor + WIDTH
            });
            world
        };
        let mut loose = prepare(true, 1.6);
        let mut reference = prepare(false, 1.6);
        let mut quiet = prepare(true, 0.3);
        let water = loose.inventory();
        let solids = loose.geomorphology().unwrap().inventory();
        for _ in 0..2400 {
            loose.route::<false, false>(&mut [], None);
            reference.route::<false, false>(&mut [], None);
            quiet.route::<false, false>(&mut [], None);
        }
        assert!((quiet.terrain()[sill].bed - 0.36).abs() < 1e-12);
        assert!(loose.terrain()[sill].bed < reference.terrain()[sill].bed - 0.05);
        let retained = |world: &World| -> f64 {
            world.water()[floor..sill]
                .iter()
                .map(|layers| layers[SURFACE].depth)
                .sum()
        };
        assert!(retained(&loose) < retained(&reference) - 0.5);
        assert!((loose.inventory().depth - water.depth).abs() < 1e-9);
        assert!((loose.inventory().salt - water.salt).abs() < 1e-9);
        assert!((loose.geomorphology().unwrap().inventory() - solids).abs() < 1e-9);
    }

    #[test]
    fn gas_exchange_changes_mole_fractions_and_conserves_each_species() {
        let mut world = World::with_processes(
            42,
            false,
            Processes {
                atmosphere: Some(FoundingAir::default()),
                ..Processes::default()
            },
        );
        let mut control = World::new(42, false);
        let site = index(52, 20);
        let gas = world.state.atmosphere.as_mut().unwrap();
        let initial = gas.inventory();
        let old_air = gas.air_inventory();
        // Transfer CO2 from this air column into water to test supersaturation and outgassing.
        gas.cells[site].air[2] -= 1.0;
        gas.cells[site].dissolved[SURFACE][2] += 1.0;
        for _ in 0..4000 {
            world.step();
            control.step();
        }
        let gas = world.atmosphere().unwrap();
        assert!(gas.absorbed.into_iter().all(|amount| amount > 0.0));
        assert!(gas.released[2] > 0.0);
        assert_ne!(gas.air_inventory(), old_air);
        for (current, initial) in gas.inventory().into_iter().zip(initial) {
            assert!((current / initial - 1.0).abs() < 1e-10);
        }
        let reading = gas.reading(site, world.water()[site][AIR].depth);
        assert!(
            (reading.wet_fraction.iter().sum::<f64>() + reading.vapor_fraction - 1.0).abs() < 1e-12
        );
        assert!(reading.pressure_pa > 90_000.0);
        assert_eq!(world.water(), control.water());
    }

    #[test]
    fn observed_day_reconciles_every_cell_and_matches_unobserved_ticks() {
        let mut observed = World::with_nutrient_cycle(42, true);
        for _ in 0..311 {
            observed.step();
        }
        let initial_runoff = observed.state.flux[Flux::Runoff as usize];
        let mut control = World::from_state(observed.state().clone());
        let budgets = observed.measure_day().unwrap();
        for _ in 0..TICKS_PER_DAY {
            control.step();
        }

        assert_eq!(observed.state(), control.state());
        assert!(budgets.iter().any(|cell| cell.rain.depth > 0.0));
        let mut observed_runoff = Water::default();
        for cell in &budgets {
            for face in [&cell.surface_east, &cell.surface_south] {
                observed_runoff.add(face.forward);
                observed_runoff.add(face.reverse);
            }
            for error in cell.balance_error() {
                assert!(
                    error.depth.abs() < 1e-11
                        && error.salt.abs() < 1e-8
                        && error.nutrient.abs() < 1e-12,
                    "{error:?}"
                );
            }
        }
        let mut ledger_runoff = observed.state.flux[Flux::Runoff as usize];
        ledger_runoff.remove(initial_runoff);
        observed_runoff.remove(ledger_runoff);
        assert!(observed_runoff.depth.abs() < 1e-9);
        assert!(observed_runoff.salt.abs() < 1e-8);
        assert!(observed_runoff.nutrient.abs() < 1e-12);
    }

    #[test]
    fn observed_surface_faces_keep_opposing_water_and_salt_separate() {
        let cell = index(2, 2);
        for neighbor in [index(3, 2), index(2, 3)] {
            let mut world = World::new(42, false);
            world.links.retain(|link| {
                matches!(link.flux, Flux::Runoff)
                    && link.a == (cell, SURFACE)
                    && link.b == (neighbor, SURFACE)
            });
            assert_eq!(world.links.len(), 1);
            world.terrain[cell].bed = 10.0;
            world.terrain[neighbor].bed = 10.0;
            let deep = Water {
                depth: 2.0,
                salt: 3.0,
                nutrient: 0.004,
            };
            let shallow = Water {
                depth: 0.5,
                salt: 0.1,
                nutrient: 0.0,
            };
            let mut budget = vec![CellBudget::default(); CELLS];
            for (a, b) in [(deep, shallow), (shallow, deep)] {
                world.state.water[cell][SURFACE] = a;
                world.state.water[neighbor][SURFACE] = b;
                world.route::<true, false>(&mut budget, None);
            }
            let (crossed, unused) = if neighbor == cell + 1 {
                (&budget[cell].surface_east, &budget[cell].surface_south)
            } else {
                (&budget[cell].surface_south, &budget[cell].surface_east)
            };
            assert!(crossed.forward.depth > 0.0);
            assert_eq!(crossed.forward, crossed.reverse);
            assert!((crossed.forward.salinity() - deep.salinity()).abs() < 1e-12);
            assert_eq!(unused.forward, Water::default());
            assert_eq!(unused.reverse, Water::default());
        }
    }

    #[test]
    fn life_events_account_for_births_deaths_and_mutations_without_altering_ticks() {
        let mut observed = World::with_nutrient_cycle(42, true);
        let mut control = World::from_state(observed.state().clone());
        let mut events = Vec::new();
        let (mut births, mut deaths, mut mutations) = (0, 0, 0);
        for _ in 0..400 {
            observed.step_observing_life(&mut events);
            control.step();
            for event in &events {
                match event {
                    LifeEvent::Birth {
                        child,
                        parent_genome,
                        mutated,
                    } => {
                        births += 1;
                        assert_eq!(*mutated, child.genome != *parent_genome);
                        mutations += u64::from(*mutated);
                        assert!(child.parent > 0 && child.age == 0);
                    }
                    LifeEvent::Death { organism } => {
                        deaths += 1;
                        assert!(organism.energy <= 0.0);
                    }
                }
            }
        }
        assert_eq!(observed.state(), control.state());
        assert!(births > 0 && deaths > 0 && mutations > 0);
        assert_eq!(
            (births, deaths, mutations),
            (control.births(), control.deaths(), control.mutations())
        );
    }

    #[test]
    fn offspring_copy_or_mutate_one_trait_and_record_parent() {
        let mut world = World::new(42, true);
        let mut copies = 0;
        let mut mutants = 0;
        for _ in 0..500 {
            world.step();
            for child in world.population().iter().filter(|o| o.age == 0) {
                let parent = world
                    .population()
                    .iter()
                    .find(|o| o.id == child.parent)
                    .unwrap();
                assert_eq!(child.generation, parent.generation + 1);
                let differences = [
                    child.genome.salt_optimum != parent.genome.salt_optimum,
                    child.genome.affinity != parent.genome.affinity,
                    child.genome.motility != parent.genome.motility,
                ]
                .into_iter()
                .filter(|changed| *changed)
                .count();
                match differences {
                    0 => copies += 1,
                    1 => mutants += 1,
                    _ => panic!("more than one trait changed at birth"),
                }
            }
        }
        assert!(copies > 0 && mutants > 0);
    }
}
