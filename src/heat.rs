//! Surface, soil and lower-air enthalpy at the watershed scale.

use crate::air_motion::AirMotion;
use crate::meltwater::MeltwaterTrace;
use crate::snow::{FREEZING_K, FUSION_J_M3, Snow, drift_in_flight, freeze_precipitation};
use crate::soil_heat::{Boundary, LONGWAVE_EMISSIVITY, STEFAN_BOLTZMANN, Soil};
use crate::world::{AIR, CELLS, CellBudget, HEIGHT, MINUTES_PER_TICK, SURFACE, Tile, WIDTH, Water};

const SECONDS: f64 = (MINUTES_PER_TICK * 60) as f64;
pub(crate) const AIR_CAPACITY: f64 = 1.20e6;
const WATER_CAPACITY: f64 = 4.18e6;
pub(crate) const MAX_SURFACE_WATER_CAPACITY: f64 = 0.25 * WATER_CAPACITY;
const LATENT_J_PER_M3: f64 = 2.45e9;
const SUBLIMATION_J_PER_M3: f64 = LATENT_J_PER_M3 + FUSION_J_M3;
const FALL_DISTANCE_M: f64 = 1_000.0;
const RAIN_FALL_SECONDS: f64 = FALL_DISTANCE_M / 5.0;
const SNOW_FALL_SECONDS: f64 = FALL_DISTANCE_M / 1.0;
const PREVIOUS_SNOW_SECONDS: f64 = SNOW_FALL_SECONDS - SECONDS;
const _: () = {
    assert!(PREVIOUS_SNOW_SECONDS > 0.0);
    assert!(PREVIOUS_SNOW_SECONDS < RAIN_FALL_SECONDS);
    assert!(RAIN_FALL_SECONDS < SECONDS);
};
// Representative particle properties for finite exchange, independent of snowpack density.
const AGGREGATE_RADIUS_M: f64 = 0.0015;
const AGGREGATE_DENSITY_KG_M3: f64 = 140.0;
const AGGREGATE_VENTILATION: f64 = 1.5;
const VAPOR_DIFFUSIVITY_M2_S: f64 = 2.4e-5;
const MIX: f64 = 0.012;
const VENTILATION_SECONDS: f64 = 6.0 * 3600.0;
pub(crate) const UPPER_LAPSE_K: f64 = 6.5;
const UPPER_RETURN_FRACTION: f64 = 0.08;
const MIN_AIR_TEMPERATURE_K: f64 = 200.0;
const UPPER_RADIATION_SECONDS: f64 = 24.0 * 3600.0;
const CLOUD_RAIN_THRESHOLD_M: f64 = 0.0005;
const CLOUD_RAIN_FRACTION: f64 = 0.12;
const CLOUD_DROPLET_RADIUS_M: f64 = 10e-6;
const CLOUD_ALBEDO_SCALE: f64 = 8.0;
// The effective broadband coefficient is 0.15 m²/g of liquid water.
const CLOUD_INFRARED_PER_METRE: f64 = 150_000.0;
const REGIONAL_COLUMN_COUNT: f64 = (64 * CELLS) as f64;
const REGIONAL_MIX_FRACTION: f64 = 0.08;

pub(crate) struct SurfaceForcing {
    pub light: f64,
    pub surface_depth_m: f64,
    pub evaporated_m: f64,
    pub condensed_m: f64,
    pub condensation_heats_air: bool,
    pub ice_cover: f64,
    pub snow_cover: f64,
    pub snow_insulation: Option<crate::soil_heat::SnowInsulation>,
    pub extra_longwave_w_m2: f64,
}

pub(crate) struct Radiation {
    pub reflected_shortwave_j_m2: f64,
    pub cloud_longwave_j_m2: f64,
    pub sky_longwave_j_m2: f64,
}

struct Longwave {
    down_at_surface: f64,
    net_into_cloud: f64,
    net_from_sky: f64,
}

impl Longwave {
    fn exchange(sky: f64, surface_k: f64, cloud_k: f64, emissivity: f64) -> Self {
        let ground_emission = LONGWAVE_EMISSIVITY * STEFAN_BOLTZMANN * surface_k.powi(4);
        let cloud_emission = emissivity * STEFAN_BOLTZMANN * cloud_k.powi(4);
        let down_at_surface = (1.0 - emissivity) * sky + cloud_emission;
        let up_from_surface = ground_emission + (1.0 - LONGWAVE_EMISSIVITY) * down_at_surface;
        Self {
            down_at_surface,
            net_into_cloud: emissivity * (sky + up_from_surface) - 2.0 * cloud_emission,
            net_from_sky: sky - ((1.0 - emissivity) * up_from_surface + cloud_emission),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeatColumn {
    pub(crate) soil: Soil,
    pub air_k: f64,
    pub deep_k: f64,
    pub(crate) saturation: f64,
    pub(crate) surface_water_capacity: f64,
}

impl HeatColumn {
    pub fn soil_k(&self) -> [f64; 4] {
        self.soil.temperatures_k()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UpperCloud {
    pub temperature_k: f64,
    pub liquid_m: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RegionalAir {
    pub vapor_m: f64,
    pub cloud: UpperCloud,
}

impl RegionalAir {
    pub fn water_inventory(&self) -> f64 {
        (self.vapor_m + self.cloud.liquid_m) * REGIONAL_COLUMN_COUNT
    }

    fn heat_inventory(&self) -> f64 {
        (AIR_CAPACITY * self.cloud.temperature_k + LATENT_J_PER_M3 * self.vapor_m)
            * REGIONAL_COLUMN_COUNT
    }

    fn mix<const RECORD: bool>(
        &mut self,
        vapor: &mut [f64],
        clouds: &mut [UpperCloud],
        budget: &mut [CellBudget],
    ) {
        let mut delta = [0.0; 3];
        for i in (WIDTH - 1..vapor.len()).step_by(WIDTH) {
            let dv = REGIONAL_MIX_FRACTION * (self.vapor_m - vapor[i]);
            let dl = REGIONAL_MIX_FRACTION * (self.cloud.liquid_m - clouds[i].liquid_m);
            let dt = REGIONAL_MIX_FRACTION * (self.cloud.temperature_k - clouds[i].temperature_k);
            vapor[i] += dv;
            clouds[i].liquid_m += dl;
            clouds[i].temperature_k += dt;
            delta[0] += dv;
            delta[1] += dl;
            delta[2] += dt;
            if RECORD {
                budget[i].regional_vapor_m += dv;
                budget[i].regional_cloud_m += dl;
                budget[i].regional_sensible_j_m2 += dt * AIR_CAPACITY;
            }
        }
        self.vapor_m -= delta[0] / REGIONAL_COLUMN_COUNT;
        self.cloud.liquid_m -= delta[1] / REGIONAL_COLUMN_COUNT;
        self.cloud.temperature_k -= delta[2] / REGIONAL_COLUMN_COUNT;
        self.cloud.adjust_phase(&mut self.vapor_m);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Heat {
    pub(crate) finite_rain_evaporation: bool,
    pub(crate) columns: Vec<HeatColumn>,
    pub(crate) upper_vapor_m: Option<Vec<f64>>,
    pub(crate) clouds: Option<Vec<UpperCloud>>,
    pub(crate) snow_in_transit_m: Option<Vec<f64>>,
    pub(crate) snow_wind_drift: bool,
    pub(crate) rain_wind_drift: bool,
    pub(crate) rain_drop_diameter: Option<RainDropDiameter>,
    pub(crate) rain_drop_spectrum: bool,
    pub(crate) ground_precipitation_m: Option<Vec<[f32; 2]>>,
    pub(crate) cloud_shading: bool,
    pub(crate) cloud_infrared: bool,
    pub(crate) regional_air: Option<RegionalAir>,
    pub(crate) rain_recycling: bool,
    pub initial_j_m2: f64,
    pub external_j_m2: f64,
}

pub(crate) struct AirScratch {
    pub(crate) before: Box<[f64; CELLS]>,
    rain: Option<Box<[f64; CELLS]>>,
    rain_bins: Option<[Box<[f64; CELLS]>; 3]>,
}

/// Representative liquid drop diameter used by the finite evaporation model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RainDropDiameter(u16);

impl RainDropDiameter {
    pub fn new(micrometres: u64) -> Option<Self> {
        (1000..=2500)
            .contains(&micrometres)
            .then_some(Self(micrometres as u16))
    }

    pub fn micrometres(self) -> u16 {
        self.0
    }
}

#[derive(Clone, Copy)]
struct RainDrop {
    radius_m: f64,
    fall_seconds: f64,
}

impl RainDrop {
    const REFERENCE: Self = Self {
        radius_m: 0.0007,
        fall_seconds: RAIN_FALL_SECONDS,
    };

    fn for_diameter(diameter: RainDropDiameter) -> Self {
        let millimetres = f64::from(diameter.micrometres()) / 1000.0;
        // Atlas et al. (1973) terminal velocity fit, with diameter in millimetres.
        let fall_speed_m_s = 9.65 - 10.3 * (-0.6 * millimetres).exp();
        Self {
            radius_m: millimetres / 2000.0,
            fall_seconds: FALL_DISTANCE_M / fall_speed_m_s,
        }
    }

    fn spectrum() -> [Self; 3] {
        [2500, 1400, 1000].map(|diameter| Self::for_diameter(RainDropDiameter(diameter)))
    }
}

impl AirScratch {
    pub(crate) fn new(heat: &Heat) -> Self {
        Self {
            before: Box::new([0.0; CELLS]),
            rain: heat.rain_wind_drift.then(|| Box::new([0.0; CELLS])),
            rain_bins: (heat.rain_wind_drift && heat.rain_drop_spectrum)
                .then(|| std::array::from_fn(|_| Box::new([0.0; CELLS]))),
        }
    }
}

impl Heat {
    pub(crate) fn found(
        terrain: &[Tile],
        water: &[[Water; 4]],
        upper_air: bool,
        rain_recycling: bool,
        background_offset_k: i8,
    ) -> Self {
        let columns = terrain
            .iter()
            .zip(water)
            .map(|(&tile, reservoirs)| {
                let deep_k = 290.8 - 0.0065 * tile.founding_bed.max(0.0)
                    + f64::from(background_offset_k.clamp(-40, 40));
                let wetness = 0.15 + 0.80 * (reservoirs[0].depth / 0.06).min(1.0);
                let surface_water_capacity =
                    (reservoirs[0].depth * WATER_CAPACITY).min(MAX_SURFACE_WATER_CAPACITY);
                let mut soil = Soil::new(deep_k, wetness).expect("founding soil parameters");
                soil.add_surface_heat_capacity(surface_water_capacity);
                HeatColumn {
                    soil,
                    air_k: deep_k,
                    deep_k,
                    saturation: wetness,
                    surface_water_capacity,
                }
            })
            .collect();
        let mut heat = Self {
            finite_rain_evaporation: false,
            columns,
            upper_vapor_m: upper_air.then(|| vec![0.0; CELLS]),
            clouds: None,
            snow_in_transit_m: None,
            snow_wind_drift: false,
            rain_wind_drift: false,
            rain_drop_diameter: None,
            rain_drop_spectrum: false,
            ground_precipitation_m: None,
            cloud_shading: false,
            cloud_infrared: false,
            regional_air: None,
            rain_recycling,
            initial_j_m2: 0.0,
            external_j_m2: 0.0,
        };
        heat.initial_j_m2 = heat.inventory(water);
        heat
    }

    pub(crate) fn enable_clouds(&mut self, water: &[[Water; 4]]) {
        self.clouds = Some(
            self.columns
                .iter()
                .map(|column| UpperCloud {
                    temperature_k: column.deep_k - UPPER_LAPSE_K,
                    liquid_m: 0.0,
                })
                .collect(),
        );
        self.initial_j_m2 = self.inventory(water);
    }

    pub fn clouds(&self) -> Option<&[UpperCloud]> {
        self.clouds.as_deref()
    }

    pub(crate) fn enable_regional_air(&mut self, water: &[[Water; 4]], humidity_percent: u8) {
        let temperature_k = self.columns[WIDTH - 1].deep_k - UPPER_LAPSE_K;
        self.regional_air = Some(RegionalAir {
            vapor_m: (f64::from(humidity_percent.min(100)) / 100.0)
                * saturation_depth_m(temperature_k),
            cloud: UpperCloud {
                temperature_k,
                liquid_m: 0.0,
            },
        });
        self.initial_j_m2 = self.inventory(water);
    }

    pub fn regional_air(&self) -> Option<&RegionalAir> {
        self.regional_air.as_ref()
    }

    pub fn has_cloud_shading(&self) -> bool {
        self.cloud_shading
    }

    pub fn has_cloud_infrared(&self) -> bool {
        self.cloud_infrared
    }

    pub fn cloud_infrared_emissivity(&self, cell: usize) -> f64 {
        if !self.cloud_infrared {
            return 0.0;
        }
        let liquid = self
            .clouds
            .as_ref()
            .expect("cloud infrared uses cloud water")[cell]
            .liquid_m;
        -(-liquid * CLOUD_INFRARED_PER_METRE).exp_m1()
    }

    pub fn cloud_shortwave_transmission(&self, cell: usize) -> f64 {
        if !self.cloud_shading {
            return 1.0;
        }
        let liquid = self
            .clouds
            .as_ref()
            .expect("cloud shading uses cloud water")[cell]
            .liquid_m;
        let optical_depth = liquid * (1.5 / CLOUD_DROPLET_RADIUS_M);
        CLOUD_ALBEDO_SCALE / (CLOUD_ALBEDO_SCALE + optical_depth)
    }

    pub fn columns(&self) -> &[HeatColumn] {
        &self.columns
    }

    pub fn upper_vapor_m(&self) -> Option<&[f64]> {
        self.upper_vapor_m.as_deref()
    }

    pub fn snow_in_transit_m(&self) -> Option<&[f64]> {
        self.snow_in_transit_m.as_deref()
    }

    pub fn has_snow_wind_drift(&self) -> bool {
        self.snow_wind_drift
    }

    pub fn has_rain_wind_drift(&self) -> bool {
        self.rain_wind_drift
    }

    pub fn rain_drop_diameter_um(&self) -> Option<u16> {
        self.rain_drop_diameter.map(RainDropDiameter::micrometres)
    }

    pub fn has_rain_drop_spectrum(&self) -> bool {
        self.rain_drop_spectrum
    }

    /// Liquid rain and solid snow water equivalent at each cell in the last completed tick.
    pub fn ground_precipitation_m(&self) -> Option<&[[f32; 2]]> {
        self.ground_precipitation_m.as_deref()
    }

    pub fn has_rain_recycling(&self) -> bool {
        self.rain_recycling
    }

    pub fn has_finite_rain_evaporation(&self) -> bool {
        self.finite_rain_evaporation
    }

    pub fn inventory(&self, water: &[[Water; 4]]) -> f64 {
        let lower: f64 = self
            .columns
            .iter()
            .zip(water)
            .map(|(heat, water)| {
                heat.soil.energy_j_m2()
                    + AIR_CAPACITY * heat.air_k
                    + LATENT_J_PER_M3 * water[AIR].depth
            })
            .sum();
        let vapor = self.upper_vapor_m().map_or(lower, |upper| {
            lower + LATENT_J_PER_M3 * upper.iter().sum::<f64>()
        });
        let heat = self.clouds().map_or(vapor, |clouds| {
            vapor + AIR_CAPACITY * clouds.iter().map(|cloud| cloud.temperature_k).sum::<f64>()
        });
        let heat = self
            .regional_air()
            .map_or(heat, |air| heat + air.heat_inventory());
        self.snow_in_transit_m()
            .map_or(heat, |snow| heat - FUSION_J_M3 * snow.iter().sum::<f64>())
    }

    pub(crate) fn evaporation_limit_m(&self, cell: usize, vapor_m: f64) -> f64 {
        let soil = self.columns[cell].soil;
        let surface_k = soil.temperatures_k()[0];
        let saturation_m = saturation_depth_m(surface_k);
        let water_limit = (saturation_m - vapor_m).max(0.0) * 0.04;
        let energy_limit = soil.surface_heat_above(242.0) * 0.24 / LATENT_J_PER_M3;
        water_limit.min(energy_limit)
    }

    /// Saturation capacity of the lower air column in metres of liquid equivalent.
    pub fn air_saturation_m(&self, cell: usize) -> f64 {
        saturation_depth_m(self.columns[cell].air_k)
    }

    pub(crate) fn advance_column(&mut self, cell: usize, forcing: SurfaceForcing) -> Radiation {
        let incoming_shortwave = 730.0 * forcing.light;
        let transmitted_shortwave = incoming_shortwave * self.cloud_shortwave_transmission(cell);
        let clear_sky = 324.0 + forcing.extra_longwave_w_m2;
        let longwave = self.cloud_infrared.then(|| {
            let clouds = self
                .clouds
                .as_ref()
                .expect("cloud infrared uses cloud water");
            Longwave::exchange(
                clear_sky,
                self.columns[cell].soil_k()[0],
                clouds[cell].temperature_k,
                self.cloud_infrared_emissivity(cell),
            )
        });
        let column = &mut self.columns[cell];
        let air = column.air_k;
        let ground_albedo = 0.26 - 0.16 * (forcing.surface_depth_m / 0.08).clamp(0.0, 1.0);
        let albedo = ground_albedo + (0.62 - ground_albedo) * forcing.ice_cover;
        let albedo = albedo + (0.78 - albedo) * forcing.snow_cover;
        let boundary = Boundary {
            air_k: air,
            deep_ground_k: column.deep_k,
            incoming_shortwave_w_m2: transmitted_shortwave,
            incoming_longwave_w_m2: longwave
                .as_ref()
                .map_or(clear_sky, |flux| flux.down_at_surface),
            albedo,
            evaporated_kg_m2: 1_000.0 * forcing.evaporated_m,
        };
        let soil_air = column
            .soil
            .step_with_snow(boundary, SECONDS, forcing.snow_insulation)
            .unwrap_or_else(|| {
                panic!(
                    "soil heat step at cell {cell} with {boundary:?}, starting from {:?}",
                    column.soil.temperatures_k()
                )
            });
        // Exchange with the unresolved air above the column on a provisional mixing timescale.
        let exchange = if forcing.condensation_heats_air {
            AIR_CAPACITY / VENTILATION_SECONDS
        } else {
            5.0
        };
        let sky = if self.clouds.is_none() {
            exchange * (column.deep_k - air) * SECONDS
        } else {
            0.0
        };
        column.air_k += (-soil_air.sensible_j_m2 + sky) / AIR_CAPACITY;
        let latent = LATENT_J_PER_M3 * forcing.condensed_m;
        // Legacy rain condenses above the tracked layer. Local condensation warms that layer.
        let cloud_heat = if forcing.condensation_heats_air {
            column.air_k += latent / AIR_CAPACITY;
            0.0
        } else {
            latent
        };
        self.external_j_m2 +=
            soil_air.net_radiation_j_m2 + soil_air.deep_ground_j_m2 + sky - cloud_heat;
        let mut radiation = Radiation {
            reflected_shortwave_j_m2: (incoming_shortwave - transmitted_shortwave) * SECONDS,
            cloud_longwave_j_m2: 0.0,
            sky_longwave_j_m2: 0.0,
        };
        if let Some((flux, clouds)) = longwave.zip(self.clouds.as_mut()) {
            radiation.cloud_longwave_j_m2 = flux.net_into_cloud * SECONDS;
            radiation.sky_longwave_j_m2 = flux.net_from_sky * SECONDS;
            clouds[cell].temperature_k += radiation.cloud_longwave_j_m2 / AIR_CAPACITY;
            // The soil and cloud radiation terms together equal the net sky boundary flux.
            self.external_j_m2 += radiation.cloud_longwave_j_m2;
        }
        radiation
    }

    pub(crate) fn mix_air(&mut self, before: &mut [f64; CELLS]) {
        for (slot, column) in before.iter_mut().zip(&self.columns) {
            *slot = column.air_k;
        }
        for i in 0..CELLS {
            let east = (i % WIDTH < WIDTH - 1).then_some(i + 1);
            let south = (i / WIDTH < HEIGHT - 1).then_some(i + WIDTH);
            for j in [east, south].into_iter().flatten() {
                let change = MIX * (before[i] - before[j]);
                self.columns[i].air_k -= change;
                self.columns[j].air_k += change;
            }
        }
    }

    pub(crate) fn advance_upper_air<const RECORD: bool, const TRACE: bool>(
        &mut self,
        water: &mut [[Water; 4]],
        scratch: &mut AirScratch,
        circulation: Option<&AirMotion>,
        mut snow: Option<&mut Snow>,
        budget: &mut [CellBudget],
        mut trace: Option<&mut MeltwaterTrace>,
    ) -> f64 {
        let Some(upper) = &mut self.upper_vapor_m else {
            return 0.0;
        };
        let before = scratch.before.as_mut();
        let mut drifting_rain = scratch.rain.as_deref_mut().zip(circulation);
        let mut drifting_rain_bins = scratch.rain_bins.as_mut().filter(|_| circulation.is_some());
        let drop = self
            .rain_drop_diameter
            .map_or(RainDrop::REFERENCE, RainDrop::for_diameter);
        let spectrum = self.rain_drop_spectrum.then(RainDrop::spectrum);
        let flow = circulation.map(AirMotion::upper_flow);
        for (i, (vapor, stores)) in upper.iter_mut().zip(water.iter_mut()).enumerate() {
            let upward = (stores[AIR].depth - *vapor) * (SECONDS / VENTILATION_SECONDS);
            stores[AIR].depth -= upward;
            *vapor += upward;
            if RECORD {
                budget[i].upper_exchange_m += upward;
            }
        }
        before.copy_from_slice(upper);
        if let Some(flow) = &flow {
            flow.return_vapor::<RECORD>(upper, water, before, budget);
            if let Some(clouds) = &mut self.clouds {
                flow.return_clouds::<RECORD>(clouds, &mut self.columns, budget);
            }
        } else {
            for i in 0..CELLS {
                if i % WIDTH + 1 == WIDTH {
                    continue;
                }
                let eastward = before[i] * UPPER_RETURN_FRACTION;
                upper[i] -= eastward;
                upper[i + 1] += eastward;
                if RECORD {
                    budget[i].upper_routed_m -= eastward;
                    budget[i + 1].upper_routed_m += eastward;
                }
            }
        }
        if let Some((air, clouds)) = self.regional_air.as_mut().zip(self.clouds.as_mut()) {
            air.mix::<RECORD>(upper, clouds, budget);
        }
        let drift_wind = circulation.filter(|_| self.snow_wind_drift);
        // Move the previous cohort over the last segment before processing its arrival.
        if let Some((snow, wind)) = self.snow_in_transit_m.as_mut().zip(drift_wind) {
            drift_snow::<RECORD>(snow, before, PREVIOUS_SNOW_SECONDS, wind, budget);
        }
        let mut rain = 0.0;
        let mut upper_condensation = 0.0;
        let falling_snow = snow.as_ref().is_some_and(|pack| pack.falling_snow);
        for (i, (vapor, stores)) in upper.iter_mut().zip(water.iter_mut()).enumerate() {
            let (phase, falling, snow_formed) = if let Some(clouds) = &mut self.clouds {
                let column = &mut self.columns[i];
                let cloud = &mut clouds[i];
                let mixing = (column.air_k - UPPER_LAPSE_K - cloud.temperature_k)
                    * (SECONDS / VENTILATION_SECONDS);
                column.air_k -= mixing;
                cloud.temperature_k += mixing;
                let radiative = (column.deep_k - UPPER_LAPSE_K - cloud.temperature_k)
                    * (SECONDS / UPPER_RADIATION_SECONDS);
                cloud.temperature_k += radiative;
                self.external_j_m2 += radiative * AIR_CAPACITY;
                let phase = cloud.adjust_phase(vapor);
                let falling =
                    (cloud.liquid_m - CLOUD_RAIN_THRESHOLD_M).max(0.0) * CLOUD_RAIN_FRACTION;
                cloud.liquid_m -= falling;
                let snow_formed = if falling_snow {
                    freeze_precipitation(falling, &mut cloud.temperature_k)
                } else {
                    0.0
                };
                (phase, falling, snow_formed)
            } else {
                let capacity = saturation_depth_m(self.columns[i].deep_k - UPPER_LAPSE_K);
                let condensed = (*vapor - capacity).max(0.0) * 0.12;
                *vapor -= condensed;
                upper_condensation += condensed;
                (condensed, condensed, 0.0)
            };
            let air = &mut self.columns[i].air_k;
            let lower_vapor = &mut stores[AIR].depth;
            let (arrival, rain_bins) = if let Some(drops) = spectrum {
                let transit = self.snow_in_transit_m.as_mut().map(|snow| &mut snow[i]);
                let (arrival, bins) =
                    advance_rain_spectrum(falling, snow_formed, transit, drops, air, lower_vapor);
                (arrival, Some(bins))
            } else if let Some(transit) = &mut self.snow_in_transit_m
                && (snow_formed > 0.0 || transit[i] > 0.0)
            {
                let (arrival, remaining_m) = advance_snow_transit(
                    falling - snow_formed,
                    snow_formed,
                    transit[i],
                    drop,
                    air,
                    lower_vapor,
                );
                transit[i] = remaining_m;
                (arrival, None)
            } else {
                let arrival = instant_precipitation(
                    falling,
                    snow_formed,
                    falling_snow,
                    self.rain_recycling,
                    self.finite_rain_evaporation.then_some(drop),
                    air,
                    lower_vapor,
                );
                (arrival, None)
            };
            let liquid_at_ground = arrival.rain_m;
            let (ground_rain, snowfall) = if falling_snow {
                if let Some(pack) = snow.as_deref_mut() {
                    pack.receive_solid(i, arrival.snow.solid_m);
                }
                (liquid_at_ground, arrival.snow.solid_m)
            } else {
                let snowfall = snow
                    .as_deref_mut()
                    .map_or(0.0, |pack| pack.deposit(i, liquid_at_ground, air));
                (liquid_at_ground - snowfall, snowfall)
            };
            let rain_here =
                if let Some((fields, mut bins)) = drifting_rain_bins.as_mut().zip(rain_bins) {
                    if ground_rain < liquid_at_ground {
                        let fraction = ground_rain / liquid_at_ground;
                        bins[0] = (bins[0] * fraction).min(ground_rain);
                        let remaining = ground_rain - bins[0];
                        bins[1] = (bins[1] * fraction).min(remaining);
                        bins[2] = remaining - bins[1];
                    }
                    for (field, depth) in fields.iter_mut().zip(bins) {
                        field[i] = depth;
                    }
                    0.0
                } else if let Some((rain, _)) = &mut drifting_rain {
                    rain[i] = ground_rain;
                    0.0
                } else {
                    stores[SURFACE].depth += ground_rain;
                    ground_rain
                };
            if let Some(samples) = &mut self.ground_precipitation_m {
                samples[i] = [rain_here as f32, snowfall as f32];
            }
            if TRACE && let Some(trace) = &mut trace {
                trace.receive_ground_precipitation(i, rain_here, snowfall);
            }
            let ground_total = if falling_snow {
                ground_rain + snowfall
            } else {
                liquid_at_ground
            };
            rain += ground_total;
            if RECORD {
                budget[i].upper_rain_m += falling;
                budget[i].upper_vapor_to_liquid_m += phase;
                budget[i].upper_rain_evaporated_m += arrival.evaporated_m;
                budget[i].upper_snow_formed_m += snow_formed;
                budget[i].upper_snow_melted_m += arrival.snow.melted_m;
                budget[i].upper_snow_sublimated_m += arrival.snow.sublimated_m;
                budget[i].upper_snow_at_ground_m += arrival.snow.solid_m;
                budget[i].rain.depth += ground_total;
                budget[i].snowfall_m += snowfall;
            }
        }
        // Store the surviving new cohort at the end of its first descent segment.
        if let Some((snow, wind)) = self.snow_in_transit_m.as_mut().zip(drift_wind) {
            drift_snow::<RECORD>(snow, before, SECONDS, wind, budget);
        }
        if let Some((landed, wind)) = drifting_rain {
            if let Some((bins, drops)) = drifting_rain_bins.zip(spectrum) {
                landed.fill(0.0);
                for (bin, drop) in bins.iter_mut().zip(drops) {
                    drift_rain::<RECORD>(bin.as_mut(), before, drop.fall_seconds, wind, budget);
                    for (total, &depth) in landed.iter_mut().zip(bin.iter()) {
                        *total += depth;
                    }
                }
            } else {
                drift_rain::<RECORD>(landed, before, drop.fall_seconds, wind, budget);
            }
            for (i, (&depth, stores)) in landed.iter().zip(water).enumerate() {
                stores[SURFACE].depth += depth;
                if let Some(samples) = &mut self.ground_precipitation_m {
                    samples[i][0] = depth as f32;
                }
                if TRACE && let Some(trace) = &mut trace {
                    trace.receive_ground_precipitation(i, depth, 0.0);
                }
            }
        }
        self.external_j_m2 -= upper_condensation * LATENT_J_PER_M3;
        rain
    }

    pub(crate) fn transpire(&mut self, cell: usize, metres: f64) {
        self.columns[cell].air_k -= LATENT_J_PER_M3 * metres / AIR_CAPACITY;
    }
}

fn drift_rain<const RECORD: bool>(
    rain: &mut [f64; CELLS],
    before: &mut [f64; CELLS],
    seconds: f64,
    wind: &AirMotion,
    budget: &mut [CellBudget],
) {
    drift_in_flight(rain, before, seconds, wind);
    if RECORD {
        for ((cell, &after), &opening) in budget.iter_mut().zip(rain.iter()).zip(before.iter()) {
            let net_drift = after - opening;
            cell.rain.depth += net_drift;
            cell.upper_rain_drift_m += net_drift;
        }
    }
}

fn drift_snow<const RECORD: bool>(
    snow: &mut [f64],
    before: &mut [f64; CELLS],
    seconds: f64,
    wind: &AirMotion,
    budget: &mut [CellBudget],
) {
    drift_in_flight(snow, before, seconds, wind);
    if RECORD {
        for ((cell, &end), &start) in budget.iter_mut().zip(snow.iter()).zip(before.iter()) {
            cell.upper_snow_drift_m += end - start;
        }
    }
}

struct PrecipitationArrival {
    rain_m: f64,
    snow: SnowInFlight,
    evaporated_m: f64,
}

fn instant_precipitation(
    falling: f64,
    snow_formed: f64,
    falling_snow: bool,
    rain_recycling: bool,
    drop: Option<RainDrop>,
    air: &mut f64,
    vapor: &mut f64,
) -> PrecipitationArrival {
    let snow = if snow_formed > 0.0 {
        SnowInFlight::through_lower_air(snow_formed, air, vapor)
    } else {
        SnowInFlight::default()
    };
    let falling_rain = if falling_snow {
        falling - snow_formed + snow.melted_m
    } else {
        falling
    };
    let evaporated_m = if rain_recycling && falling_rain > 0.0 {
        let limit = if let Some(drop) = drop {
            falling_rain * drop_evaporation_fraction(*air, *vapor, drop, drop.fall_seconds)
        } else {
            falling_rain
        };
        let depth = rain_evaporation_m(*air, *vapor, limit);
        *air -= LATENT_J_PER_M3 * depth / AIR_CAPACITY;
        *vapor += depth;
        depth
    } else {
        0.0
    };
    PrecipitationArrival {
        rain_m: falling_rain - evaporated_m,
        snow,
        evaporated_m,
    }
}

#[derive(Default)]
struct SnowInFlight {
    solid_m: f64,
    melted_m: f64,
    sublimated_m: f64,
}

struct SnowTransit {
    rain_m: f64,
    new_snow_m: f64,
    arriving_snow_m: f64,
    evaporated_m: f64,
    melted_m: f64,
    sublimated_m: f64,
}

fn advance_snow_transit(
    rain_m: f64,
    new_snow_m: f64,
    arriving_snow_m: f64,
    drop: RainDrop,
    air_k: &mut f64,
    vapor_m: &mut f64,
) -> (PrecipitationArrival, f64) {
    let mut flight = SnowTransit {
        rain_m,
        new_snow_m,
        arriving_snow_m,
        evaporated_m: 0.0,
        melted_m: 0.0,
        sublimated_m: 0.0,
    };
    // Both cohorts begin this tick in the same column. The previous cohort
    // lands first, then rain, while new snow stays in flight until next tick.
    flight.expose(air_k, vapor_m, PREVIOUS_SNOW_SECONDS, drop);
    let ground_snow = std::mem::take(&mut flight.arriving_snow_m);
    flight.expose(
        air_k,
        vapor_m,
        drop.fall_seconds - PREVIOUS_SNOW_SECONDS,
        drop,
    );
    let ground_rain = std::mem::take(&mut flight.rain_m);
    flight.expose(air_k, vapor_m, SECONDS - drop.fall_seconds, drop);
    (
        PrecipitationArrival {
            rain_m: ground_rain + flight.rain_m,
            snow: SnowInFlight {
                solid_m: ground_snow,
                melted_m: flight.melted_m,
                sublimated_m: flight.sublimated_m,
            },
            evaporated_m: flight.evaporated_m,
        },
        flight.new_snow_m,
    )
}

fn advance_rain_spectrum(
    falling: f64,
    snow_formed: f64,
    transit: Option<&mut f64>,
    drops: [RainDrop; 3],
    air_k: &mut f64,
    vapor_m: &mut f64,
) -> (PrecipitationArrival, [f64; 3]) {
    let instant_snow = if transit.is_none() && snow_formed > 0.0 {
        SnowInFlight::through_lower_air(snow_formed, air_k, vapor_m)
    } else {
        SnowInFlight::default()
    };
    let mut flight = SnowTransit {
        rain_m: 0.0,
        new_snow_m: if transit.is_some() { snow_formed } else { 0.0 },
        arriving_snow_m: transit.as_deref().copied().unwrap_or_default(),
        evaporated_m: 0.0,
        melted_m: instant_snow.melted_m,
        sublimated_m: instant_snow.sublimated_m,
    };
    let liquid = falling - snow_formed + instant_snow.melted_m;
    let mut rain = [0.25 * liquid, 0.50 * liquid, 0.25 * liquid];
    let mut landed = [0.0; 3];
    let mut elapsed = 0.0;
    let mut ground_snow = instant_snow.solid_m;
    const MIDDLE_BIN: usize = 1;

    if flight.arriving_snow_m > 0.0 {
        elapsed = PREVIOUS_SNOW_SECONDS;
        let melted = flight.expose_rain_bins(&mut rain, drops, air_k, vapor_m, elapsed);
        rain[MIDDLE_BIN] += melted;
        ground_snow += std::mem::take(&mut flight.arriving_snow_m);
    }
    for (i, drop) in drops.iter().enumerate() {
        let seconds = drop.fall_seconds - elapsed;
        let melted = flight.expose_rain_bins(&mut rain, drops, air_k, vapor_m, seconds);
        // Melt joins the middle size until that size arrives. Later melt
        // reaches ground directly and uses the same representative drift.
        if i <= MIDDLE_BIN {
            rain[MIDDLE_BIN] += melted;
        } else {
            landed[MIDDLE_BIN] += melted;
        }
        landed[i] += std::mem::take(&mut rain[i]);
        elapsed = drop.fall_seconds;
    }
    if flight.new_snow_m > 0.0 {
        let (_, melted) = flight.expose_phases(air_k, vapor_m, SECONDS - elapsed, 0.0);
        landed[MIDDLE_BIN] += melted;
    }
    if let Some(transit) = transit {
        *transit = flight.new_snow_m;
    }

    (
        PrecipitationArrival {
            rain_m: landed.iter().sum(),
            snow: SnowInFlight {
                solid_m: ground_snow,
                melted_m: flight.melted_m,
                sublimated_m: flight.sublimated_m,
            },
            evaporated_m: flight.evaporated_m,
        },
        landed,
    )
}

impl SnowTransit {
    fn expose(&mut self, air_k: &mut f64, vapor_m: &mut f64, seconds: f64, drop: RainDrop) {
        if self.rain_m == 0.0 && self.new_snow_m == 0.0 && self.arriving_snow_m == 0.0 {
            return;
        }
        let rain_limit = if self.rain_m > 0.0 {
            self.rain_m * drop_evaporation_fraction(*air_k, *vapor_m, drop, seconds)
        } else {
            0.0
        };
        let (evaporated, melted) = self.expose_phases(air_k, vapor_m, seconds, rain_limit);
        self.rain_m = (self.rain_m - evaporated).max(0.0) + melted;
    }

    fn expose_phases(
        &mut self,
        air_k: &mut f64,
        vapor_m: &mut f64,
        seconds: f64,
        rain_limit: f64,
    ) -> (f64, f64) {
        let snow_m = self.new_snow_m + self.arriving_snow_m;
        let snow_limit = if snow_m > 0.0 {
            let deficit = (snow_saturation_depth_m(*air_k) - *vapor_m).max(0.0);
            let loss = 2.0 * VAPOR_DIFFUSIVITY_M2_S * AGGREGATE_VENTILATION * deficit * seconds
                / AGGREGATE_DENSITY_KG_M3;
            snow_m * particle_mass_loss(loss / AGGREGATE_RADIUS_M.powi(2))
        } else {
            0.0
        };
        let (shared_rain, sublimated) =
            share_precipitation_vapor(*air_k, *vapor_m, rain_limit, snow_limit);
        *air_k -=
            (LATENT_J_PER_M3 * shared_rain + SUBLIMATION_J_PER_M3 * sublimated) / AIR_CAPACITY;
        *vapor_m += shared_rain + sublimated;
        // Below freezing, droplets may still evaporate between ice and liquid saturation.
        let extra_rain = if rain_limit > shared_rain {
            rain_evaporation_m(*air_k, *vapor_m, rain_limit - shared_rain)
        } else {
            0.0
        };
        *air_k -= LATENT_J_PER_M3 * extra_rain / AIR_CAPACITY;
        *vapor_m += extra_rain;
        let evaporated = shared_rain + extra_rain;
        self.evaporated_m += evaporated;
        self.sublimated_m += sublimated;
        let melted = if snow_m > 0.0 {
            let unmelted = snow_m - sublimated;
            let melted = melt_aggregate(unmelted, *air_k, seconds);
            *air_k -= FUSION_J_M3 * melted / AIR_CAPACITY;
            self.melted_m += melted;
            let surviving = (unmelted - melted) / snow_m;
            self.arriving_snow_m *= surviving;
            self.new_snow_m *= surviving;
            melted
        } else {
            0.0
        };
        (evaporated, melted)
    }

    fn expose_rain_bins(
        &mut self,
        rain: &mut [f64; 3],
        drops: [RainDrop; 3],
        air_k: &mut f64,
        vapor_m: &mut f64,
        seconds: f64,
    ) -> f64 {
        if *rain == [0.0; 3] && self.new_snow_m == 0.0 && self.arriving_snow_m == 0.0 {
            return 0.0;
        }
        let deficit = (saturation_depth_m(*air_k) - *vapor_m).max(0.0);
        let limits: [f64; 3] =
            std::array::from_fn(|i| rain[i] * drop_mass_loss(deficit, drops[i], seconds));
        let rain_limit = limits.iter().sum::<f64>();
        let (evaporated, melted) = self.expose_phases(air_k, vapor_m, seconds, rain_limit);
        if rain_limit > 0.0 {
            let share = (evaporated / rain_limit).min(1.0);
            for (depth, limit) in rain.iter_mut().zip(limits) {
                *depth -= share * limit;
            }
        }
        melted
    }
}

fn share_precipitation_vapor(air_k: f64, vapor_m: f64, rain: f64, snow: f64) -> (f64, f64) {
    if snow == 0.0 {
        return (0.0, 0.0);
    }
    let total = rain + snow;
    let rain_share = rain / total;
    let latent_j_per_m3 = LATENT_J_PER_M3 * rain_share + SUBLIMATION_J_PER_M3 * (1.0 - rain_share);
    let transfer = precipitation_vaporization_m(
        air_k,
        vapor_m,
        total,
        latent_j_per_m3,
        snow_saturation_depth_m,
    );
    let liquid = (transfer * rain_share).min(rain);
    (liquid, (transfer - liquid).min(snow))
}

fn melt_aggregate(snow_m: f64, air_k: f64, seconds: f64) -> f64 {
    const AIR_CONDUCTIVITY_W_M_K: f64 = 0.024;
    let warmth = (air_k - FREEZING_K).max(0.0);
    let fusion_j_kg = FUSION_J_M3 / 1000.0;
    let radius_squared_loss =
        2.0 * AIR_CONDUCTIVITY_W_M_K * AGGREGATE_VENTILATION * warmth * seconds
            / (AGGREGATE_DENSITY_KG_M3 * fusion_j_kg);
    let kinetic_limit =
        snow_m * particle_mass_loss(radius_squared_loss / AGGREGATE_RADIUS_M.powi(2));
    kinetic_limit.min(warmth * AIR_CAPACITY / FUSION_J_M3)
}

impl SnowInFlight {
    fn through_lower_air(formed_m: f64, air_k: &mut f64, vapor_m: &mut f64) -> Self {
        // Sublimation cools dry air before its remaining heat can melt snow.
        let sublimated_m = precipitation_vaporization_m(
            *air_k,
            *vapor_m,
            formed_m,
            SUBLIMATION_J_PER_M3,
            snow_saturation_depth_m,
        );
        *air_k -= sublimated_m * SUBLIMATION_J_PER_M3 / AIR_CAPACITY;
        *vapor_m += sublimated_m;
        let remaining_m = formed_m - sublimated_m;
        let heat_above_freezing = (*air_k - FREEZING_K).max(0.0) * AIR_CAPACITY;
        let melted_m = remaining_m.min(heat_above_freezing / FUSION_J_M3);
        *air_k -= melted_m * FUSION_J_M3 / AIR_CAPACITY;
        Self {
            solid_m: remaining_m - melted_m,
            melted_m,
            sublimated_m,
        }
    }
}

impl UpperCloud {
    fn adjust_phase(&mut self, vapor: &mut f64) -> f64 {
        let excess = *vapor - saturation_depth_m(self.temperature_k);
        if excess == 0.0 || (excess < 0.0 && self.liquid_m == 0.0) {
            return 0.0;
        }
        let k_per_m = LATENT_J_PER_M3 / AIR_CAPACITY;
        let imbalance =
            |phase| *vapor - phase - saturation_depth_m(self.temperature_k + phase * k_per_m);
        // Bound evaporative cooling before evaluating saturation.
        let cooling_limit = (MIN_AIR_TEMPERATURE_K - self.temperature_k) / k_per_m;
        let limit = excess.max(-self.liquid_m).max(cooling_limit.min(0.0));
        let phase = if limit < 0.0 && imbalance(limit) <= 0.0 {
            limit
        } else {
            let mut low = limit.min(0.0);
            let mut high = limit.max(0.0);
            for _ in 0..14 {
                let mid = (low + high) * 0.5;
                if imbalance(mid) > 0.0 {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            (low + high) * 0.5
        };
        *vapor -= phase;
        self.liquid_m += phase;
        self.temperature_k += phase * k_per_m;
        phase
    }
}

fn drop_evaporation_fraction(air_k: f64, vapor_m: f64, drop: RainDrop, seconds: f64) -> f64 {
    let deficit = (saturation_depth_m(air_k) - vapor_m).max(0.0);
    drop_mass_loss(deficit, drop, seconds)
}

fn drop_mass_loss(deficit: f64, drop: RainDrop, seconds: f64) -> f64 {
    const VENTILATION: f64 = 6.0;
    const LIQUID_DENSITY_KG_M3: f64 = 1000.0;
    // Over the 1 km air column, a metre of water equivalent is numerically
    // a kilogram of vapor per cubic metre of air.
    let radius_squared_loss =
        2.0 * VAPOR_DIFFUSIVITY_M2_S * VENTILATION * deficit * seconds / LIQUID_DENSITY_KG_M3;
    particle_mass_loss(radius_squared_loss / drop.radius_m.powi(2))
}

fn particle_mass_loss(fractional_area_loss: f64) -> f64 {
    let remaining_area = (1.0 - fractional_area_loss).max(0.0);
    1.0 - remaining_area * remaining_area.sqrt()
}

fn rain_evaporation_m(air_k: f64, vapor_m: f64, rain_m: f64) -> f64 {
    precipitation_vaporization_m(air_k, vapor_m, rain_m, LATENT_J_PER_M3, saturation_depth_m)
}

fn precipitation_vaporization_m(
    air_k: f64,
    vapor_m: f64,
    precipitation_m: f64,
    latent_j_per_m3: f64,
    saturation_at: impl Fn(f64) -> f64,
) -> f64 {
    let k_per_m = latent_j_per_m3 / AIR_CAPACITY;
    let can_hold = |depth| vapor_m + depth <= saturation_at(air_k - k_per_m * depth);
    if !can_hold(0.0) {
        return 0.0;
    }
    let mut lower = 0.0;
    let mut upper = precipitation_m.min((air_k - MIN_AIR_TEMPERATURE_K).max(0.0) / k_per_m);
    if can_hold(upper) {
        return upper;
    }
    for _ in 0..16 {
        let mid = (lower + upper) * 0.5;
        if can_hold(mid) {
            lower = mid;
        } else {
            upper = mid;
        }
    }
    lower
}

fn snow_saturation_depth_m(temperature_k: f64) -> f64 {
    const VAPOR_GAS_CONSTANT: f64 = 461.5;
    if temperature_k >= FREEZING_K {
        return saturation_depth_m(temperature_k);
    }
    // Constant-latent-heat ice saturation, anchored to the liquid curve at 0 °C.
    let sublimation_j_per_kg = SUBLIMATION_J_PER_M3 / 1000.0;
    let exponent =
        sublimation_j_per_kg / VAPOR_GAS_CONSTANT * (1.0 / FREEZING_K - 1.0 / temperature_k);
    610.8 * exponent.exp() / (VAPOR_GAS_CONSTANT * temperature_k)
}

fn saturation_depth_m(temperature_k: f64) -> f64 {
    let celsius = temperature_k - 273.15;
    let saturated_vapor_pa = 610.8 * (17.27 * celsius / (celsius + 237.3)).exp();
    // Convert vapor density in a one-kilometre column to liquid water equivalent.
    saturated_vapor_pa / (461.5 * temperature_k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rain_spectrum_shares_vapor_capacity_and_loses_more_small_drops() {
        let initial_rain = 0.004;
        let drops = RainDrop::spectrum();
        assert!(PREVIOUS_SNOW_SECONDS < drops[0].fall_seconds);
        assert!(drops[0].fall_seconds < drops[1].fall_seconds);
        assert!(drops[1].fall_seconds < drops[2].fall_seconds);
        assert!(drops[2].fall_seconds < SECONDS);

        let mut saturated_air = 283.0;
        let mut saturated_vapor = saturation_depth_m(saturated_air);
        let (saturated, bins) = advance_rain_spectrum(
            initial_rain,
            0.0,
            None,
            drops,
            &mut saturated_air,
            &mut saturated_vapor,
        );
        assert_eq!(saturated.evaporated_m, 0.0);
        assert_eq!(bins, [0.001, 0.002, 0.001]);

        let initial_air = 283.0;
        let initial_vapor = 0.7 * saturation_depth_m(initial_air);
        let mut air = initial_air;
        let mut vapor = initial_vapor;
        let (arrival, bins) =
            advance_rain_spectrum(initial_rain, 0.0, None, drops, &mut air, &mut vapor);
        assert!(bins[0] > bins[1] / 2.0 && bins[1] / 2.0 > bins[2]);
        assert!((arrival.rain_m + vapor - initial_vapor - initial_rain).abs() < 1e-14);
        assert!(vapor <= saturation_depth_m(air) + 1e-14);
        let heat = AIR_CAPACITY * (air - initial_air) + LATENT_J_PER_M3 * (vapor - initial_vapor);
        assert!(heat.abs() < 1e-6);
    }

    #[test]
    fn rain_spectrum_conserves_water_and_heat_with_snow_in_flight() {
        let falling = 0.004;
        let snow_formed = 0.0012;
        let prior_snow = 0.002;
        let opening_air = 276.0;
        let opening_vapor = 0.8 * saturation_depth_m(opening_air);
        let mut transit = prior_snow;
        let mut air = opening_air;
        let mut vapor = opening_vapor;
        let (arrival, bins) = advance_rain_spectrum(
            falling,
            snow_formed,
            Some(&mut transit),
            RainDrop::spectrum(),
            &mut air,
            &mut vapor,
        );
        assert!(arrival.snow.melted_m > 0.0 && arrival.snow.sublimated_m > 0.0);
        assert!(bins.iter().all(|&depth| depth >= 0.0));
        let terminal_snow = transit + arrival.snow.solid_m;
        let water = arrival.rain_m + terminal_snow + vapor - falling - prior_snow - opening_vapor;
        let heat = AIR_CAPACITY * (air - opening_air) + LATENT_J_PER_M3 * (vapor - opening_vapor)
            - FUSION_J_M3 * (terminal_snow - prior_snow - snow_formed);
        assert!(water.abs() < 1e-14);
        assert!(heat.abs() < 1e-6);
    }

    #[test]
    fn smaller_rain_drops_fall_longer_and_lose_more_water() {
        let small = RainDrop::for_diameter(RainDropDiameter::new(1000).unwrap());
        let large = RainDrop::for_diameter(RainDropDiameter::new(2500).unwrap());
        assert!(PREVIOUS_SNOW_SECONDS < large.fall_seconds);
        assert!(large.fall_seconds < small.fall_seconds && small.fall_seconds < SECONDS);
        let temperature = 283.0;
        let vapor = 0.60 * saturation_depth_m(temperature);
        let small_loss = drop_evaporation_fraction(temperature, vapor, small, small.fall_seconds);
        let large_loss = drop_evaporation_fraction(temperature, vapor, large, large.fall_seconds);
        assert!(small_loss > large_loss && large_loss > 0.0);
    }

    #[test]
    fn formed_snow_partially_melts_in_warm_air_and_keeps_its_heat_budget() {
        let mut upper_k = FREEZING_K - 2.0;
        let mut lower_k = FREEZING_K + 0.5;
        let mut vapor_m = saturation_depth_m(lower_k);
        let precipitation_m = 0.01;
        let initial_heat = AIR_CAPACITY * (upper_k + lower_k) + LATENT_J_PER_M3 * vapor_m;
        let formed = freeze_precipitation(precipitation_m, &mut upper_k);
        let flight = SnowInFlight::through_lower_air(formed, &mut lower_k, &mut vapor_m);

        assert!(formed > 0.0 && formed < precipitation_m);
        assert!(flight.melted_m > 0.0 && flight.solid_m > 0.0);
        assert_eq!(flight.sublimated_m, 0.0);
        assert!((upper_k - FREEZING_K).abs() < 1e-12);
        assert!((lower_k - FREEZING_K).abs() < 1e-12);
        assert!((flight.melted_m + flight.solid_m - formed).abs() < 1e-14);
        let remaining_heat = AIR_CAPACITY * (upper_k + lower_k) + LATENT_J_PER_M3 * vapor_m
            - FUSION_J_M3 * flight.solid_m;
        assert!((remaining_heat - initial_heat).abs() < 1e-6);
    }

    #[test]
    fn falling_snow_sublimates_into_dry_air_until_ice_saturation_or_exhaustion() {
        let formed = 0.01;
        let initial_air_k = 265.0;
        let initial_vapor_m = 0.5 * snow_saturation_depth_m(initial_air_k);
        let mut air_k = initial_air_k;
        let mut vapor_m = initial_vapor_m;
        let flight = SnowInFlight::through_lower_air(formed, &mut air_k, &mut vapor_m);

        assert!(flight.sublimated_m > 0.0 && flight.solid_m > 0.0);
        assert_eq!(flight.melted_m, 0.0);
        assert!(air_k < initial_air_k);
        let ice_saturation = snow_saturation_depth_m(air_k);
        assert!(ice_saturation < saturation_depth_m(air_k));
        assert!((0.0..1e-6).contains(&(ice_saturation - vapor_m)));
        assert!((vapor_m + flight.solid_m - initial_vapor_m - formed).abs() < 1e-14);
        let initial_heat =
            AIR_CAPACITY * initial_air_k + LATENT_J_PER_M3 * initial_vapor_m - FUSION_J_M3 * formed;
        let remaining_heat =
            AIR_CAPACITY * air_k + LATENT_J_PER_M3 * vapor_m - FUSION_J_M3 * flight.solid_m;
        assert!((remaining_heat - initial_heat).abs() < 1e-6);

        let trace = SnowInFlight::through_lower_air(0.00001, &mut 265.0, &mut 0.0);
        assert_eq!(trace.sublimated_m, 0.00001);
        assert_eq!(trace.solid_m, 0.0);
    }

    #[test]
    fn new_snow_survives_until_the_next_tick_in_saturated_cold_air() {
        let mut air_k = 265.0;
        let mut vapor_m = snow_saturation_depth_m(air_k);
        let formed = 0.004;
        let (first, in_transit) = advance_snow_transit(
            0.0,
            formed,
            0.0,
            RainDrop::REFERENCE,
            &mut air_k,
            &mut vapor_m,
        );
        assert_eq!(first.snow.solid_m, 0.0);
        assert_eq!(first.snow.sublimated_m, 0.0);
        assert_eq!(first.snow.melted_m, 0.0);
        assert_eq!(in_transit, formed);

        let (second, in_transit) = advance_snow_transit(
            0.0,
            0.0,
            in_transit,
            RainDrop::REFERENCE,
            &mut air_k,
            &mut vapor_m,
        );
        assert_eq!(second.snow.solid_m, formed);
        assert_eq!(in_transit, 0.0);
        assert_eq!(air_k, 265.0);
    }

    #[test]
    fn finite_snow_exposure_increases_partial_losses() {
        let air_k = 265.0;
        let vapor_m = 0.5 * snow_saturation_depth_m(air_k);
        let initial_m = 0.003;
        let run = |new, prior| {
            advance_snow_transit(0.0, new, prior, RainDrop::REFERENCE, &mut { air_k }, &mut {
                vapor_m
            })
        };
        let (brief, _) = run(0.0, initial_m);
        let (long, pending) = run(initial_m, 0.0);
        assert!(brief.snow.sublimated_m > 0.0);
        assert!(long.snow.sublimated_m > brief.snow.sublimated_m);
        assert!(pending > 0.0);
        let brief_melt = melt_aggregate(initial_m, FREEZING_K + 0.5, 100.0);
        let long_melt = melt_aggregate(initial_m, FREEZING_K + 0.5, 800.0);
        assert!(0.0 < brief_melt && brief_melt < long_melt && long_melt < initial_m);
    }

    #[test]
    fn rain_and_snow_share_local_vapor_capacity_but_use_distinct_saturation() {
        let air_k = 265.0;
        let ice = snow_saturation_depth_m(air_k);
        let liquid = saturation_depth_m(air_k);
        let vapor_m = 0.5 * (ice + liquid);
        let (arrival, _) = advance_snow_transit(
            0.004,
            0.003,
            0.002,
            RainDrop::REFERENCE,
            &mut { air_k },
            &mut { vapor_m },
        );
        assert!(arrival.evaporated_m > 0.0);
        assert_eq!(arrival.snow.sublimated_m, 0.0);
        assert_eq!(arrival.snow.solid_m, 0.002);

        let vapor_m = ice - 0.0001;
        let (rain, snow) = share_precipitation_vapor(air_k, vapor_m, 0.001, 0.001);
        let (_, snow_alone) = share_precipitation_vapor(air_k, vapor_m, 0.0, 0.001);
        assert!(rain > 0.0 && snow > 0.0 && snow < snow_alone);
    }

    #[test]
    fn rain_and_both_snow_cohorts_conserve_water_and_enthalpy() {
        let initial_air_k = 274.8;
        let initial_vapor_m = 0.98 * saturation_depth_m(initial_air_k);
        let rain_m = 0.003;
        let new_snow_m = 0.005;
        let prior_snow_m = 0.003;
        let mut air_k = initial_air_k;
        let mut vapor_m = initial_vapor_m;
        let (arrival, pending) = advance_snow_transit(
            rain_m,
            new_snow_m,
            prior_snow_m,
            RainDrop::REFERENCE,
            &mut air_k,
            &mut vapor_m,
        );

        assert!(arrival.evaporated_m > 0.0);
        assert!(arrival.snow.sublimated_m > 0.0);
        assert!(arrival.snow.melted_m > 0.0);
        assert!(arrival.snow.solid_m > 0.0 && pending > 0.0);
        assert!(
            (vapor_m - initial_vapor_m - arrival.evaporated_m - arrival.snow.sublimated_m).abs()
                < 1e-14
        );
        let initial_water = rain_m + new_snow_m + prior_snow_m + initial_vapor_m;
        let remaining_water = arrival.rain_m + arrival.snow.solid_m + pending + vapor_m;
        assert!((remaining_water - initial_water).abs() < 1e-14);
        let initial_heat = AIR_CAPACITY * initial_air_k + LATENT_J_PER_M3 * initial_vapor_m
            - FUSION_J_M3 * (new_snow_m + prior_snow_m);
        let remaining_heat = AIR_CAPACITY * air_k + LATENT_J_PER_M3 * vapor_m
            - FUSION_J_M3 * (arrival.snow.solid_m + pending);
        assert!((remaining_heat - initial_heat).abs() < 1e-6);
    }

    #[test]
    fn a_finite_fall_allows_rain_to_reach_unsaturated_ground() {
        let temperature = 288.0;
        let saturated = saturation_depth_m(temperature);
        assert_eq!(
            drop_evaporation_fraction(
                temperature,
                saturated,
                RainDrop::REFERENCE,
                RAIN_FALL_SECONDS
            ),
            0.0
        );
        let moist = drop_evaporation_fraction(
            temperature,
            0.9 * saturated,
            RainDrop::REFERENCE,
            RAIN_FALL_SECONDS,
        );
        let dry = drop_evaporation_fraction(
            temperature,
            0.7 * saturated,
            RainDrop::REFERENCE,
            RAIN_FALL_SECONDS,
        );
        assert!(0.0 < moist && moist < dry && dry < 1.0);
        let vapor = 0.7 * saturated;
        let rain = 0.0004;
        assert_eq!(rain_evaporation_m(temperature, vapor, rain), rain);
        let evaporated = rain_evaporation_m(temperature, vapor, rain * dry);
        assert!(0.0 < evaporated && evaporated < rain);
        let cooled = temperature - LATENT_J_PER_M3 * evaporated / AIR_CAPACITY;
        assert!(vapor + evaporated < saturation_depth_m(cooled));
    }

    #[test]
    fn dry_regional_air_clears_coastal_cloud_and_conserves_water_and_heat() {
        let temperature_k = 284.0;
        let saturated = saturation_depth_m(temperature_k);
        let mut regional = RegionalAir {
            vapor_m: saturated * 0.5,
            cloud: UpperCloud {
                temperature_k,
                liquid_m: 0.0,
            },
        };
        let cloudy = UpperCloud {
            temperature_k,
            liquid_m: 0.00015,
        };
        let mut clouds = vec![cloudy.clone(); CELLS];
        let mut vapor = vec![saturated; CELLS];
        let mut budget = vec![CellBudget::default(); CELLS];
        let inventory = |air: &RegionalAir, clouds: &[UpperCloud], vapor: &[f64]| {
            let [water, heat] =
                clouds
                    .iter()
                    .zip(vapor)
                    .fold([0.0, 0.0], |[water, heat], (cloud, vapor)| {
                        [
                            water + vapor + cloud.liquid_m,
                            heat + cloud.temperature_k * AIR_CAPACITY + vapor * LATENT_J_PER_M3,
                        ]
                    });
            [water + air.water_inventory(), heat + air.heat_inventory()]
        };
        let [water, heat] = inventory(&regional, &clouds, &vapor);
        regional.mix::<true>(&mut vapor, &mut clouds, &mut budget);
        assert_eq!(clouds[0], cloudy);
        assert_eq!(vapor[0], saturated);
        assert!(budget[WIDTH - 1].regional_vapor_m < 0.0);
        assert!(budget[WIDTH - 1].regional_cloud_m < 0.0);
        assert!(clouds[WIDTH - 1].adjust_phase(&mut vapor[WIDTH - 1]) < 0.0);
        assert_eq!(clouds[WIDTH - 1].liquid_m, 0.0);
        let [water_after, heat_after] = inventory(&regional, &clouds, &vapor);
        assert!((water_after - water).abs() < 1e-8);
        assert!((heat_after - heat).abs() < 0.1);
    }

    #[test]
    fn cloud_longwave_exchange_balances_the_surface_cloud_and_sky() {
        let surface = 282.0_f64;
        let sky = 324.0;
        let cloudy = Longwave::exchange(sky, surface, 282.0, 0.8);
        let clear = Longwave::exchange(sky, surface, 282.0, 0.0);
        assert_eq!(clear.down_at_surface, sky);
        assert_eq!(clear.net_into_cloud, 0.0);
        assert!(cloudy.down_at_surface > clear.down_at_surface);
        assert!(cloudy.net_into_cloud < 0.0);
        let opaque = Longwave::exchange(sky, 302.0, 280.0, 1.0);
        assert!(opaque.net_into_cloud > 0.0);
        for (flux, surface_k) in [(clear, surface), (cloudy, surface), (opaque, 302.0)] {
            let surface_absorption =
                LONGWAVE_EMISSIVITY * (flux.down_at_surface - STEFAN_BOLTZMANN * surface_k.powi(4));
            assert!((flux.net_from_sky - flux.net_into_cloud - surface_absorption).abs() < 1e-10);
        }
    }

    #[test]
    fn cloud_shade_reduces_surface_heating_and_reconciles_incoming_sunlight() {
        let world = crate::world::World::new(42, false);
        let mut clear = Heat::found(world.terrain(), world.water(), true, true, 0);
        clear.enable_clouds(world.water());
        let mut shaded = clear.clone();
        shaded.cloud_shading = true;
        assert_eq!(shaded.cloud_shortwave_transmission(0), 1.0);
        shaded.clouds.as_mut().unwrap()[0].liquid_m = 0.0005;
        let transmission = shaded.cloud_shortwave_transmission(0);
        assert!((transmission - 8.0 / 83.0).abs() < 1e-14);
        let forcing = |light| SurfaceForcing {
            light,
            surface_depth_m: 0.05,
            evaporated_m: 0.0,
            condensed_m: 0.0,
            condensation_heats_air: true,
            ice_cover: 0.0,
            snow_cover: 0.0,
            snow_insulation: None,
            extra_longwave_w_m2: 0.0,
        };
        assert_eq!(
            clear
                .advance_column(0, forcing(1.0))
                .reflected_shortwave_j_m2,
            0.0
        );
        let reflection = shaded
            .advance_column(0, forcing(1.0))
            .reflected_shortwave_j_m2;
        assert!((reflection - 730.0 * SECONDS * (1.0 - transmission)).abs() < 1e-8);
        assert!(shaded.columns[0].soil_k()[0] < clear.columns[0].soil_k()[0]);
        for heat in [&clear, &shaded] {
            let residual = heat.inventory(world.water()) - heat.initial_j_m2 - heat.external_j_m2;
            assert!(residual.abs() < 0.01);
        }
        assert_eq!(
            shaded
                .advance_column(0, forcing(0.0))
                .reflected_shortwave_j_m2,
            0.0
        );
    }

    #[test]
    fn cloud_phase_changes_conserve_water_and_moist_enthalpy() {
        let mut cloud = UpperCloud {
            temperature_k: 281.0,
            liquid_m: 0.0,
        };
        let mut vapor = saturation_depth_m(cloud.temperature_k) + 0.001;
        let water = vapor;
        let energy = AIR_CAPACITY * cloud.temperature_k + LATENT_J_PER_M3 * vapor;
        assert!(cloud.adjust_phase(&mut vapor) > 0.0);
        assert!(cloud.temperature_k > 281.0 && cloud.liquid_m > 0.0);
        assert!((vapor - saturation_depth_m(cloud.temperature_k)).abs() < 1e-7);
        assert!((vapor + cloud.liquid_m - water).abs() < 1e-12);
        assert!(
            (AIR_CAPACITY * cloud.temperature_k + LATENT_J_PER_M3 * vapor - energy).abs() < 1e-6
        );

        // A warmer, undersaturated cloud column gives back its liquid water.
        cloud.temperature_k += 4.0;
        let energy = AIR_CAPACITY * cloud.temperature_k + LATENT_J_PER_M3 * vapor;
        assert!(cloud.adjust_phase(&mut vapor) < 0.0);
        assert_eq!(cloud.liquid_m, 0.0);
        assert!((vapor - water).abs() < 1e-12);
        assert!(
            (AIR_CAPACITY * cloud.temperature_k + LATENT_J_PER_M3 * vapor - energy).abs() < 1e-6
        );

        // Heavy cloud can saturate a hot column without evaporating to exhaustion.
        cloud.temperature_k = 350.0;
        cloud.liquid_m = 0.2;
        vapor = 0.0;
        assert!(cloud.adjust_phase(&mut vapor) < 0.0);
        assert!(cloud.liquid_m > 0.0 && cloud.temperature_k >= MIN_AIR_TEMPERATURE_K);
        assert!((vapor - saturation_depth_m(cloud.temperature_k)).abs() < 1e-5);
    }

    #[test]
    fn falling_rain_evaporates_until_the_air_is_saturated_or_rain_is_gone() {
        let temperature = 293.0;
        assert_eq!(
            rain_evaporation_m(temperature, saturation_depth_m(temperature), 0.005),
            0.0
        );
        assert_eq!(rain_evaporation_m(temperature, 0.001, 0.001), 0.001);
        let evaporated = rain_evaporation_m(temperature, 0.003, 0.02);
        let cooled = temperature - LATENT_J_PER_M3 * evaporated / AIR_CAPACITY;
        let deficit = saturation_depth_m(cooled) - (0.003 + evaporated);
        assert!(evaporated > 0.0 && evaporated < 0.02 && cooled < temperature);
        assert!((0.0..1e-6).contains(&deficit));
    }
}
