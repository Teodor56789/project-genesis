//! Conserved dry gases and reversible air–water exchange at a reference temperature.
use crate::world::{AIR, CELLS, MINUTES_PER_TICK, SURFACE, Water};

pub const GAS_NAMES: [&str; 3] = ["N2", "O2", "CO2"];
const MOLAR_MASS: [f64; 3] = [0.028_013_4, 0.031_998_8, 0.044_009_5];
const WATER_MOLAR_MASS: f64 = 0.018_015_28;
// Henry solubilities in mol/(kg·bar) for pure water near 25 °C.
const SOLUBILITY: [f64; 3] = [0.00060, 0.00130, 0.03400];
const TRANSFER_VELOCITY: f64 = 1.0e-5; // m/s

pub type Gases = [f64; GAS_NAMES.len()];

/// Initial conditions for a simplified atmosphere. Fractions are parts per million by mole.
#[derive(Clone, Copy, Debug)]
pub struct FoundingAir {
    pub(crate) dry_pressure_pa: u32,
    pub(crate) dry_ppm: [u32; 3],
}

impl FoundingAir {
    pub const REFERENCE_PRESSURE_PA: u32 = 100_000;
    pub const REFERENCE_O2_PPM: u32 = 210_000;
    pub const REFERENCE_CO2_PPM: u32 = 500;

    pub fn new(dry_pressure_pa: u32, oxygen_ppm: u32, carbon_dioxide_ppm: u32) -> Option<Self> {
        if dry_pressure_pa == 0 {
            return None;
        }
        let nitrogen = 1_000_000_u32.checked_sub(oxygen_ppm.checked_add(carbon_dioxide_ppm)?)?;
        Some(Self {
            dry_pressure_pa,
            dry_ppm: [nitrogen, oxygen_ppm, carbon_dioxide_ppm],
        })
    }
}

impl Default for FoundingAir {
    fn default() -> Self {
        Self::new(
            Self::REFERENCE_PRESSURE_PA,
            Self::REFERENCE_O2_PPM,
            Self::REFERENCE_CO2_PPM,
        )
        .expect("the reference atmosphere is valid")
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GasCell {
    pub air: Gases,
    pub dissolved: [Gases; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct AirReading {
    pub pressure_pa: f64,
    pub wet_fraction: Gases,
    pub vapor_fraction: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Atmosphere {
    pub(crate) cells: Vec<GasCell>,
    pub(crate) initial: Gases,
    pub absorbed: Gases,
    pub released: Gases,
}

pub(crate) struct GasScratch {
    previous: Vec<GasCell>,
    gravity: f64,
}

impl Atmosphere {
    pub(crate) fn found(water: &[[Water; 4]], gravity: f64, initial: FoundingAir) -> Self {
        // Simplified founding atmosphere. Fractions are inputs only at world creation.
        let founding_fraction = initial.dry_ppm.map(|ppm| f64::from(ppm) / 1_000_000.0);
        let mixture_mass = dot(founding_fraction, MOLAR_MASS);
        let founding_moles = f64::from(initial.dry_pressure_pa) / (gravity * mixture_mass);
        let air = founding_fraction.map(|fraction| fraction * founding_moles);
        let cells = water
            .iter()
            .map(|layers| {
                let reading = read_air(air, layers[AIR].depth, gravity);
                let mut dissolved = [[0.0; 3]; 4];
                for (layer, water) in layers.iter().enumerate() {
                    if layer == AIR {
                        continue;
                    }
                    dissolved[layer] =
                        std::array::from_fn(|gas| equilibrium(reading, gas) * water.depth * 0.55);
                }
                GasCell { air, dissolved }
            })
            .collect();
        let mut model = Self {
            cells,
            initial: [0.0; 3],
            absorbed: [0.0; 3],
            released: [0.0; 3],
        };
        model.initial = model.inventory();
        model
    }

    pub fn cell(&self, cell: usize) -> GasCell {
        self.cells[cell]
    }

    pub fn reading(&self, cell: usize, vapor: f64) -> AirReading {
        read_air(self.cells[cell].air, vapor, crate::world::gravity())
    }

    pub fn inventory(&self) -> Gases {
        let mut total = self.air_inventory();
        for cell in &self.cells {
            for layer in cell.dissolved {
                for (sum, value) in total.iter_mut().zip(layer) {
                    *sum += value;
                }
            }
        }
        total
    }

    pub(crate) fn receive_volcanic_co2(&mut self, cell: usize, moles_per_m2: f64) {
        self.cells[cell].air[2] += moles_per_m2;
    }

    pub fn air_inventory(&self) -> Gases {
        let mut total = [0.0; 3];
        for cell in &self.cells {
            for (sum, value) in total.iter_mut().zip(cell.air) {
                *sum += value;
            }
        }
        total
    }

    pub fn founding_inventory(&self) -> Gases {
        self.initial
    }

    pub(crate) fn exchange(
        &mut self,
        index: usize,
        water: &[Water; 4],
        gravity: f64,
        open_fraction: f64,
    ) {
        let surface_depth = water[SURFACE].depth;
        let cell = &mut self.cells[index];
        if surface_depth <= 0.0 {
            // A dry surface cannot keep an aqueous gas inventory.
            for (gas, amount) in cell.dissolved[SURFACE].into_iter().enumerate() {
                cell.air[gas] += amount;
                self.released[gas] += amount;
            }
            cell.dissolved[SURFACE] = [0.0; 3];
            return;
        }
        let reading = read_air(cell.air, water[AIR].depth, gravity);
        let exchange_depth = (TRANSFER_VELOCITY * (MINUTES_PER_TICK * 60) as f64)
            .min(surface_depth * 0.10)
            * open_fraction;
        for (gas, (air, aqueous)) in cell
            .air
            .iter_mut()
            .zip(&mut cell.dissolved[SURFACE])
            .enumerate()
        {
            let delta = ((equilibrium(reading, gas) - *aqueous / surface_depth) * exchange_depth)
                .clamp(-*aqueous, *air);
            *air -= delta;
            *aqueous += delta;
            self.absorbed[gas] += delta.max(0.0);
            self.released[gas] += (-delta).max(0.0);
        }
    }

    pub(crate) fn move_vertical(&mut self, cell: usize, from: usize, to: usize, fraction: f64) {
        let layers = &mut self.cells[cell].dissolved;
        for (gas, amount) in layers[from].into_iter().enumerate() {
            let moved = amount * fraction;
            layers[from][gas] -= moved;
            layers[to][gas] += moved;
        }
    }

    pub(crate) fn route_liquid(
        &mut self,
        old: &GasScratch,
        from: (usize, usize),
        to: (usize, usize),
        fraction: f64,
    ) {
        for (gas, stored) in old.previous[from.0].dissolved[from.1]
            .into_iter()
            .enumerate()
        {
            let moved = stored * fraction;
            self.cells[from.0].dissolved[from.1][gas] -= moved;
            self.cells[to.0].dissolved[to.1][gas] += moved;
        }
    }

    pub(crate) fn mix_air(&mut self, old: &GasScratch, a: usize, b: usize) {
        for (gas, (left, right)) in old.previous[a]
            .air
            .into_iter()
            .zip(old.previous[b].air)
            .enumerate()
        {
            let moved = 0.055 * (left - right);
            self.cells[a].air[gas] -= moved;
            self.cells[b].air[gas] += moved;
        }
    }
}

impl GasScratch {
    pub(crate) fn new(model: &Atmosphere, gravity: f64) -> Self {
        assert_eq!(model.cells.len(), CELLS);
        Self {
            previous: model.cells.clone(),
            gravity,
        }
    }

    pub(crate) fn begin(&mut self, model: &Atmosphere) {
        self.previous.copy_from_slice(&model.cells);
    }

    pub(crate) fn gravity(&self) -> f64 {
        self.gravity
    }
}

fn read_air(dry: Gases, water_depth: f64, gravity: f64) -> AirReading {
    let vapor_mass = water_depth * 1_000.0;
    let vapor_moles = vapor_mass / WATER_MOLAR_MASS;
    let total_moles = dry.iter().sum::<f64>() + vapor_moles;
    AirReading {
        pressure_pa: gravity * (dot(dry, MOLAR_MASS) + vapor_mass),
        wet_fraction: dry.map(|gas| gas / total_moles),
        vapor_fraction: vapor_moles / total_moles,
    }
}

fn equilibrium(reading: AirReading, gas: usize) -> f64 {
    let partial_bar = reading.pressure_pa * reading.wet_fraction[gas] / 100_000.0;
    SOLUBILITY[gas] * partial_bar * 1_000.0
}

fn dot(a: Gases, b: Gases) -> f64 {
    a.into_iter().zip(b).map(|(a, b)| a * b).sum()
}
