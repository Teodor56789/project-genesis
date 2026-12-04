//! Versioned, checksummed checkpoints. A session exclusively owns writes to one destination.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::air_motion::{AirCell, AirMotion, COLUMNS};
use crate::atmosphere::{Atmosphere, GasCell, Gases};
use crate::canopy::{Canopy, CanopyField};
use crate::crust::{Crust, PATCH_COUNT};
use crate::fault::Patch;
use crate::geomorphology::{FOUNDING_COARSE_SOIL, FOUNDING_SOIL, Geomorphology, Sediment};
use crate::heat::{
    Heat, HeatColumn, MAX_SURFACE_WATER_CAPACITY, RainDropDiameter, RegionalAir, UpperCloud,
};
use crate::ice::Ice;
use crate::karst::{Karst, Solutes};
use crate::lava::{LavaCell, LavaField};
use crate::magma::{Eruption, Geometry, Magma};
use crate::offshore::Offshore;
use crate::slope::Landslides;
use crate::snow::Snow;
use crate::soil_heat::Soil;
use crate::soil_water::{SoilCell, SoilWater};
use crate::volcanism::Volcanism;
use crate::world::{
    AIR, CAVE, CELLS, FLUX_NAMES, Genome, InsetChannelWidth, NUTRIENT_CAPACITY, Organism,
    SIMPLE_FLUX_COUNT, State, TICKS_PER_DAY, WIDTH, Water, World,
};

const MAGIC: &[u8; 8] = b"GENESIS\x04";
const NUTRIENT_MAGIC: &[u8; 8] = b"GENESIS\x21";
const GEO_MAGIC: &[u8; 8] = b"GENESIS\x30";
const GEO_NUTRIENT_MAGIC: &[u8; 8] = b"GENESIS\x31";
const EXTENDED_MAGIC: &[u8; 8] = b"GENESIS\x70";
const ROOT_STABILITY_MAGIC: &[u8; 8] = b"GENESIS\x71";
const THERMAL_CONDENSATION_MAGIC: &[u8; 8] = b"GENESIS\x72";
const UPPER_AIR_MAGIC: &[u8; 8] = b"GENESIS\x73";
const RAIN_RECYCLING_MAGIC: &[u8; 8] = b"GENESIS\x74";
const AIR_MOMENTUM_MAGIC: &[u8; 8] = b"GENESIS\x75";
const AIR_HEAT_TRANSPORT_MAGIC: &[u8; 8] = b"GENESIS\x76";
const AIR_GAS_TRANSPORT_MAGIC: &[u8; 8] = b"GENESIS\x77";
const AIR_CIRCULATION_MAGIC: &[u8; 8] = b"GENESIS\x78";
const WARM_CLOUDS_MAGIC: &[u8; 8] = b"GENESIS\x79";
const CLOUD_SHADING_MAGIC: &[u8; 8] = b"GENESIS\x7a";
const CLOUD_INFRARED_MAGIC: &[u8; 8] = b"GENESIS\x7b";
const REGIONAL_AIR_MAGIC: &[u8; 8] = b"GENESIS\x7c";
const ERODIBLE_DEPOSITS_MAGIC: &[u8; 8] = b"GENESIS\x7d";
const SEEDED_TERRAIN_MAGIC: &[u8; 8] = b"GENESIS\x7e";
const UNCONFINED_GROUNDWATER_MAGIC: &[u8; 8] = b"GENESIS\x7f";
const BANK_SEEPAGE_MAGIC: &[u8; 8] = b"GENESIS\x6f";
const BANK_STORAGE_MAGIC: &[u8; 8] = b"GENESIS\x6e";
const TRIBUTARY_TERRAIN_MAGIC: &[u8; 8] = b"GENESIS\x6d";
const ESTUARY_TERRAIN_MAGIC: &[u8; 8] = b"GENESIS\x6b";
// This extended-header bit versions the rain step. Older readers reject it.
const FINITE_RAIN_FLAG: u64 = 1 << 19;
const DENSITY_GROUNDWATER_FLAG: u64 = 1 << 20;
const SEEDED_AQUIFER_FLAG: u64 = 1 << 21;
const GRADED_SEDIMENT_FLAG: u64 = 1 << 22;
const PLANT_DISPERSAL_FLAG: u64 = 1 << 23;
const INSET_CHANNELS_FLAG: u64 = 1 << 24;
const SHARED_CHANNEL_FLOW_FLAG: u64 = 1 << 25;
const CHANNEL_WIDTH_FLAG: u64 = 1 << 26;
const SNOWPACK_FLAG: u64 = 1 << 27;
const PAIRED_REPRODUCTION_FLAG: u64 = 1 << 28;
const SOIL_RECHARGE_FLAG: u64 = 1 << 29;
const SNOW_INSULATION_FLAG: u64 = 1 << 30;
const FALLING_SNOW_FLAG: u64 = 1 << 31;
const FINITE_SNOW_FLIGHT_FLAG: u64 = 1 << 32;
const FROZEN_SOIL_FLAG: u64 = 1 << 33;
const PRECIPITATION_SAMPLE_FLAG: u64 = 1 << 34;
const SNOW_WIND_DRIFT_FLAG: u64 = 1 << 35;
const RAIN_WIND_DRIFT_FLAG: u64 = 1 << 36;
const RAIN_DROP_DIAMETER_FLAG: u64 = 1 << 37;
const RAIN_DROP_SPECTRUM_FLAG: u64 = 1 << 38;
const SOIL_ROOT_UPTAKE_FLAG: u64 = 1 << 39;
const MAX_BYTES: u64 = 2 * 1024 * 1024;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub struct Session {
    path: PathBuf,
    _lock: File,
}

impl Session {
    pub fn open(path: &Path) -> io::Result<Self> {
        let path = absolute_destination(path)?;
        if path
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_symlink())
        {
            return Err(invalid("checkpoint destination is a symlink"));
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(sidecar(&path, ".lock"))?;
        lock.try_lock().map_err(|err| match err {
            fs::TryLockError::WouldBlock => {
                io::Error::new(io::ErrorKind::WouldBlock, "checkpoint already has a writer")
            }
            fs::TryLockError::Error(err) => err,
        })?;
        Ok(Self { path, _lock: lock })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn create(&self, world: &World) -> io::Result<()> {
        write_atomically(&self.path, &encode(world.state()), false)
    }

    pub fn save(&self, world: &World) -> io::Result<()> {
        atomic_write(&self.path, &encode(world.state()))
    }
}

/// Flush a same-directory staging file before publishing it as the destination.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomically(path, bytes, true)
}

fn write_atomically(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let (temporary, mut file) = loop {
        let serial = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let name = format!(".pending.{}.{serial}", std::process::id());
        let path = sidecar(path, &name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => break (path, file),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    };

    let saved = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = saved.and_then(|()| {
        if replace {
            publish(&temporary, path)
        } else {
            publish_new(&temporary, path)
        }
    });
    if result.is_err() || (!replace && !cfg!(windows)) {
        let _ = fs::remove_file(&temporary);
    }
    result?;
    #[cfg(unix)]
    File::open(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?
    .sync_all()?;
    Ok(())
}

fn publish(staged: &Path, destination: &Path) -> io::Result<()> {
    // Windows can report access denied when an external reader opens the destination
    // without delete sharing. Keep the previous save while giving the reader time to close.
    #[cfg(windows)]
    for delay_ms in [10, 25, 50, 100, 200, 400] {
        match fs::rename(staged, destination) {
            Err(err) if matches!(err.raw_os_error(), Some(5 | 32 | 33)) => {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
            result => return result,
        }
    }
    fs::rename(staged, destination)
}

#[cfg(windows)]
fn publish_new(staged: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }

    const WRITE_THROUGH: u32 = 0x08;
    let wide_path = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let existing = wide_path(staged);
    let new = wide_path(destination);
    // The two UTF-16 paths remain alive during the call. Omitting replace preserves an existing target.
    if unsafe { MoveFileExW(existing.as_ptr(), new.as_ptr(), WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish_new(staged: &Path, destination: &Path) -> io::Result<()> {
    fs::hard_link(staged, destination)
}

pub fn request_pause(checkpoint: &Path) -> io::Result<()> {
    match Session::open(checkpoint) {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "checkpoint has no running worker",
        )),
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
            let path = control_path(checkpoint, ".pause")?;
            atomic_write(&path, b"pause")
        }
        Err(err) => Err(err),
    }
}

pub fn control_path(path: &Path, suffix: &str) -> io::Result<PathBuf> {
    Ok(sidecar(&absolute_destination(path)?, suffix))
}

pub fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn absolute_destination(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| invalid("checkpoint needs a file name"))?;
    let name_key = name.to_string_lossy().to_ascii_lowercase();
    if name_key.ends_with(".lock")
        || name_key.ends_with(".pause")
        || name_key.ends_with(".cpu")
        || name_key.contains(".pending.")
    {
        return Err(invalid("checkpoint name uses a reserved sidecar suffix"));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok(parent.canonicalize()?.join(name))
}

pub fn load(path: &Path) -> io::Result<World> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid("checkpoint exceeds format limit"));
    }
    decode(&bytes)
}

fn encode(state: &State) -> Vec<u8> {
    let nutrients = state.detritus.is_some();
    let cell_bytes = if nutrients { 104 } else { 64 };
    let organism_bytes = if nutrients { 80 } else { 72 };
    let geomorphology = state.geomorphology.is_some();
    let graded_sediment = state
        .geomorphology
        .as_ref()
        .and_then(Geomorphology::coarse_cells)
        .is_some();
    let plant_dispersal = state
        .vegetation
        .as_ref()
        .is_some_and(CanopyField::has_dispersal);
    let atmosphere = state.atmosphere.is_some();
    let cell_bytes = cell_bytes
        + 16 * (usize::from(geomorphology) + usize::from(graded_sediment))
        + if atmosphere { 120 } else { 0 };
    let mut bytes =
        Vec::with_capacity(480 + CELLS * cell_bytes + state.population.len() * organism_bytes);
    if state.lava.is_some()
        || state.offshore.is_some()
        || state.heat.is_some()
        || state.karst.is_some()
        || state.root_stability
        || state.density_groundwater
        || state.seeded_aquifer
        || graded_sediment
        || plant_dispersal
        || state.inset_channels
        || state.paired_reproduction
        || state.soil_water.is_some()
    {
        let finite_rain = state
            .heat
            .as_ref()
            .is_some_and(Heat::has_finite_rain_evaporation);
        let flags = u64::from(nutrients)
            | (u64::from(geomorphology) << 1)
            | (u64::from(atmosphere) << 2)
            | (u64::from(state.crust.is_some()) << 3)
            | (u64::from(state.volcanism.is_some()) << 4)
            | (u64::from(state.seasons) << 5)
            | (u64::from(state.landslides.is_some()) << 6)
            | (u64::from(state.vegetation.is_some()) << 7)
            | (u64::from(state.lava.is_some()) << 8)
            | (u64::from(state.offshore.is_some()) << 9)
            | (u64::from(state.heat.is_some()) << 10)
            | (u64::from(state.ice.is_some()) << 11)
            | (u64::from(state.greenhouse) << 12)
            | (u64::from(state.karst.is_some()) << 13)
            | (u64::from(state.weather) << 14)
            | (u64::from(
                (state.thermal_condensation || state.air_motion.is_some()) && state.root_stability,
            ) << 15)
            | (u64::from(state.air_motion.is_some() && state.thermal_condensation) << 16)
            | (u64::from(
                state.air_motion.is_some()
                    && state.heat.as_ref().and_then(Heat::upper_vapor_m).is_some(),
            ) << 17)
            | (u64::from(
                state.air_motion.is_some()
                    && state.heat.as_ref().is_some_and(Heat::has_rain_recycling),
            ) << 18)
            | if finite_rain { FINITE_RAIN_FLAG } else { 0 }
            | if state.density_groundwater {
                DENSITY_GROUNDWATER_FLAG
            } else {
                0
            }
            | if state.seeded_aquifer {
                SEEDED_AQUIFER_FLAG
            } else {
                0
            }
            | if graded_sediment {
                GRADED_SEDIMENT_FLAG
            } else {
                0
            }
            | if plant_dispersal {
                PLANT_DISPERSAL_FLAG
            } else {
                0
            }
            | if state.inset_channels {
                INSET_CHANNELS_FLAG
            } else {
                0
            }
            | if state.shared_channel_flow {
                SHARED_CHANNEL_FLOW_FLAG
            } else {
                0
            };
        bytes.extend(
            if state.heat.as_ref().and_then(Heat::regional_air).is_some() {
                REGIONAL_AIR_MAGIC
            } else if state.heat.as_ref().is_some_and(Heat::has_cloud_infrared) {
                CLOUD_INFRARED_MAGIC
            } else if state.heat.as_ref().is_some_and(Heat::has_cloud_shading) {
                CLOUD_SHADING_MAGIC
            } else if state.heat.as_ref().and_then(Heat::clouds).is_some() {
                WARM_CLOUDS_MAGIC
            } else if state
                .air_motion
                .as_ref()
                .is_some_and(AirMotion::circulates_vapor)
            {
                AIR_CIRCULATION_MAGIC
            } else if state
                .air_motion
                .as_ref()
                .is_some_and(AirMotion::transports_dry_gases)
            {
                AIR_GAS_TRANSPORT_MAGIC
            } else if state
                .air_motion
                .as_ref()
                .is_some_and(AirMotion::transports_heat)
            {
                AIR_HEAT_TRANSPORT_MAGIC
            } else if state.air_motion.is_some() {
                AIR_MOMENTUM_MAGIC
            } else if state.heat.as_ref().is_some_and(Heat::has_rain_recycling) {
                RAIN_RECYCLING_MAGIC
            } else if state.heat.as_ref().and_then(Heat::upper_vapor_m).is_some() {
                UPPER_AIR_MAGIC
            } else if state.thermal_condensation {
                THERMAL_CONDENSATION_MAGIC
            } else if state.root_stability {
                ROOT_STABILITY_MAGIC
            } else {
                EXTENDED_MAGIC
            },
        );
        let custom_width = state.channel_width != InsetChannelWidth::STANDARD;
        put_integer(
            &mut bytes,
            flags
                | if custom_width { CHANNEL_WIDTH_FLAG } else { 0 }
                | if state.snow.is_some() {
                    SNOWPACK_FLAG
                } else {
                    0
                }
                | if state.paired_reproduction {
                    PAIRED_REPRODUCTION_FLAG
                } else {
                    0
                }
                | if state.soil_water.is_some() {
                    SOIL_RECHARGE_FLAG
                } else {
                    0
                }
                | if state.snow.as_ref().is_some_and(Snow::has_insulation) {
                    SNOW_INSULATION_FLAG
                } else {
                    0
                }
                | if state.snow.as_ref().is_some_and(|snow| snow.falling_snow) {
                    FALLING_SNOW_FLAG
                } else {
                    0
                }
                | if state
                    .heat
                    .as_ref()
                    .and_then(Heat::snow_in_transit_m)
                    .is_some()
                {
                    FINITE_SNOW_FLIGHT_FLAG
                } else {
                    0
                }
                | if state.soil_water.as_ref().is_some_and(|soil| soil.frozen) {
                    FROZEN_SOIL_FLAG
                } else {
                    0
                }
                | if state
                    .heat
                    .as_ref()
                    .and_then(Heat::ground_precipitation_m)
                    .is_some()
                {
                    PRECIPITATION_SAMPLE_FLAG
                } else {
                    0
                }
                | if state.heat.as_ref().is_some_and(Heat::has_snow_wind_drift) {
                    SNOW_WIND_DRIFT_FLAG
                } else {
                    0
                }
                | if state.heat.as_ref().is_some_and(Heat::has_rain_wind_drift) {
                    RAIN_WIND_DRIFT_FLAG
                } else {
                    0
                }
                | if state
                    .heat
                    .as_ref()
                    .and_then(Heat::rain_drop_diameter_um)
                    .is_some()
                {
                    RAIN_DROP_DIAMETER_FLAG
                } else {
                    0
                }
                | if state
                    .heat
                    .as_ref()
                    .is_some_and(Heat::has_rain_drop_spectrum)
                {
                    RAIN_DROP_SPECTRUM_FLAG
                } else {
                    0
                }
                | if state
                    .vegetation
                    .as_ref()
                    .is_some_and(CanopyField::has_soil_root_uptake)
                {
                    SOIL_ROOT_UPTAKE_FLAG
                } else {
                    0
                },
        );
        if custom_width {
            put_integer(&mut bytes, u64::from(state.channel_width.metres()));
        }
        if let Some(diameter) = state.heat.as_ref().and_then(Heat::rain_drop_diameter_um) {
            put_integer(&mut bytes, u64::from(diameter));
        }
    } else if state.vegetation.is_some() {
        let flags = u8::from(geomorphology)
            | (u8::from(state.crust.is_some()) << 1)
            | (u8::from(state.volcanism.is_some()) << 2)
            | (u8::from(state.seasons) << 3)
            | (u8::from(state.landslides.is_some()) << 4);
        bytes.extend(b"GENESIS");
        bytes.push(0xe0 | flags);
    } else if state.seasons || state.landslides.is_some() {
        let flags = u8::from(nutrients)
            | (u8::from(geomorphology) << 1)
            | (u8::from(atmosphere) << 2)
            | (u8::from(state.crust.is_some()) << 3)
            | (u8::from(state.volcanism.is_some()) << 4);
        bytes.extend(b"GENESIS");
        let version = match (state.seasons, state.landslides.is_some()) {
            (true, true) => 0xc0,
            (false, true) => 0xa0,
            _ => 0x80,
        };
        bytes.push(version | flags);
    } else if state.volcanism.is_some() {
        let flags = u8::from(nutrients)
            | (u8::from(geomorphology) << 1)
            | (u8::from(state.crust.is_some()) << 2);
        bytes.extend(b"GENESIS");
        bytes.push(0x60 | flags);
    } else if state.crust.is_some() {
        let flags =
            u8::from(nutrients) | (u8::from(geomorphology) << 1) | (u8::from(atmosphere) << 2);
        bytes.extend(b"GENESIS");
        bytes.push(0x50 | flags);
    } else if atmosphere {
        let flags = u8::from(nutrients) | (u8::from(geomorphology) << 1);
        bytes.extend(b"GENESIS");
        bytes.push(0x40 | flags);
    } else {
        bytes.extend(match (nutrients, geomorphology) {
            (false, false) => MAGIC,
            (true, false) => NUTRIENT_MAGIC,
            (false, true) => GEO_MAGIC,
            (true, true) => GEO_NUTRIENT_MAGIC,
        });
    }
    for integer in [
        state.tick,
        state.rng,
        state.next_id,
        state.births,
        state.deaths,
        state.mutations,
        state.population.len() as u64,
    ] {
        put_integer(&mut bytes, integer);
    }
    put_water(&mut bytes, state.initial, nutrients);
    let flux_count = if nutrients {
        FLUX_NAMES.len()
    } else {
        SIMPLE_FLUX_COUNT
    };
    for &flux in &state.flux[..flux_count] {
        put_water(&mut bytes, flux, nutrients);
    }
    for &reservoir in state.water.iter().flatten() {
        put_water(&mut bytes, reservoir, nutrients);
    }
    if let Some(detritus) = &state.detritus {
        for &value in detritus {
            put_integer(&mut bytes, value.to_bits());
        }
    }
    for organism in &state.population {
        for integer in [
            organism.id,
            organism.parent,
            organism.generation,
            organism.cell as u64,
            organism.age,
        ] {
            put_integer(&mut bytes, integer);
        }
        put_integer(&mut bytes, organism.energy.to_bits());
        if nutrients {
            put_integer(&mut bytes, organism.nutrient.to_bits());
        }
        for value in [
            organism.genome.salt_optimum,
            organism.genome.affinity,
            organism.genome.motility,
        ] {
            put_integer(&mut bytes, value.to_bits());
        }
        if state.paired_reproduction {
            put_integer(&mut bytes, organism.other_parent);
            put_integer(&mut bytes, organism.genome.pair_drive.to_bits());
        }
    }
    if let Some(geo) = &state.geomorphology {
        for value in [geo.eroded, geo.deposited, geo.transported] {
            put_integer(&mut bytes, value.to_bits());
        }
        for sediment in geo
            .cells()
            .iter()
            .chain(geo.coarse_cells().into_iter().flatten())
        {
            put_integer(&mut bytes, sediment.bed.to_bits());
            put_integer(&mut bytes, sediment.suspended.to_bits());
        }
    }
    if let Some(air) = &state.atmosphere {
        for amounts in [air.initial, air.absorbed, air.released] {
            put_gases(&mut bytes, amounts);
        }
        for cell in &air.cells {
            put_gases(&mut bytes, cell.air);
            for layer in cell.dissolved {
                put_gases(&mut bytes, layer);
            }
        }
    }
    if let Some(crust) = &state.crust {
        for integer in [
            crust.trace_x as u64,
            crust.rupture_count,
            crust.last_rupture_tick,
        ] {
            put_integer(&mut bytes, integer);
        }
        put_integer(&mut bytes, crust.scalar_moment_nm.to_bits());
        for patch in crust.fault.patches() {
            for value in [
                patch.normal_pa,
                patch.pore_pressure_pa,
                patch.load_pa_per_day,
                patch.relaxation_per_day,
                patch.static_friction,
                patch.sliding_friction,
                patch.shear_pa,
                patch.total_slip_m,
            ] {
                put_integer(&mut bytes, value.to_bits());
            }
        }
    }
    if let Some(volcanism) = &state.volcanism {
        put_volcanism(&mut bytes, volcanism);
    }
    if let Some(slope) = state.landslides {
        put_integer(&mut bytes, slope.transfers);
        put_integer(&mut bytes, slope.sediment_depth.to_bits());
        put_integer(&mut bytes, slope.pore_water_depth.to_bits());
    }
    if let Some(vegetation) = &state.vegetation {
        put_integer(&mut bytes, vegetation.initial_organic.to_bits());
        for plant in vegetation.cells() {
            put_integer(&mut bytes, plant.live_moles_m2.to_bits());
            put_integer(&mut bytes, plant.litter_moles_m2.to_bits());
        }
    }
    if let Some(lava) = &state.lava {
        put_integer(&mut bytes, lava.exported_heat_j_m2.to_bits());
        put_integer(&mut bytes, lava.moved_kg_m2.to_bits());
        for cell in lava.cells() {
            put_integer(&mut bytes, cell.mass_kg_m2.to_bits());
            put_integer(&mut bytes, cell.heat_j_m2.to_bits());
        }
    }
    if let Some(offshore) = state.offshore {
        for stock in [
            offshore.water,
            offshore.gross_inflow,
            offshore.gross_outflow,
        ] {
            put_water(&mut bytes, stock, nutrients);
        }
        if atmosphere {
            put_gases(&mut bytes, offshore.dissolved);
        }
    }
    if let Some(heat) = &state.heat {
        put_integer(&mut bytes, heat.initial_j_m2.to_bits());
        put_integer(&mut bytes, heat.external_j_m2.to_bits());
        for column in heat.columns() {
            for value in [
                column.air_k,
                column.deep_k,
                column.saturation,
                column.surface_water_capacity,
            ] {
                put_integer(&mut bytes, value.to_bits());
            }
            for value in column.soil_k() {
                put_integer(&mut bytes, value.to_bits());
            }
        }
        if let Some(upper) = heat.upper_vapor_m() {
            for depth in upper {
                put_integer(&mut bytes, depth.to_bits());
            }
        }
        if let Some(clouds) = heat.clouds() {
            for cloud in clouds {
                put_integer(&mut bytes, cloud.temperature_k.to_bits());
                put_integer(&mut bytes, cloud.liquid_m.to_bits());
            }
        }
        if let Some(air) = heat.regional_air() {
            for value in [air.vapor_m, air.cloud.liquid_m, air.cloud.temperature_k] {
                put_integer(&mut bytes, value.to_bits());
            }
        }
        if let Some(snow) = heat.snow_in_transit_m() {
            for &depth in snow {
                put_integer(&mut bytes, depth.to_bits());
            }
        }
        if let Some(samples) = heat.ground_precipitation_m() {
            for &[rain, snow] in samples {
                put_integer(
                    &mut bytes,
                    u64::from(rain.to_bits()) | (u64::from(snow.to_bits()) << 32),
                );
            }
        }
    }
    if let Some(ice) = &state.ice {
        for amount in [ice.frozen_m, ice.melted_m] {
            put_integer(&mut bytes, amount.to_bits());
        }
        for &amount in &ice.depth_m {
            put_integer(&mut bytes, amount.to_bits());
        }
    }
    if let Some(snow) = &state.snow {
        for amount in [snow.fallen_m, snow.melted_m] {
            put_integer(&mut bytes, amount.to_bits());
        }
        for &amount in &snow.depth_m {
            put_integer(&mut bytes, amount.to_bits());
        }
    }
    if let Some(soil) = &state.soil_water {
        for cell in &soil.cells {
            put_water(&mut bytes, cell.water, nutrients);
            if atmosphere {
                put_gases(&mut bytes, cell.gases);
            }
            if state.karst.is_some() {
                put_gases(&mut bytes, cell.minerals);
            }
            if soil.frozen {
                put_integer(&mut bytes, cell.ice_m.to_bits());
            }
        }
    }
    if let Some(karst) = &state.karst {
        for value in [
            karst.initial_calcite_mol_m2,
            karst.dissolved_mol_m2,
            karst.precipitated_mol_m2,
        ] {
            put_integer(&mut bytes, value.to_bits());
        }
        put_gases(&mut bytes, karst.offshore);
        for (&wall, solution) in karst.wall_calcite.iter().zip(&karst.liquid) {
            put_integer(&mut bytes, wall.to_bits());
            for parcel in solution {
                put_gases(&mut bytes, *parcel);
            }
        }
    }
    if let Some(air) = &state.air_motion {
        for cell in air.columns {
            for value in [
                cell.effective_depth_m,
                cell.east_momentum,
                cell.south_momentum,
            ] {
                put_integer(&mut bytes, value.to_bits());
            }
        }
    }
    let erodible_deposits = state
        .geomorphology
        .as_ref()
        .is_some_and(Geomorphology::has_erodible_deposits);
    if let Some(seed) = state
        .terrain_seed
        .filter(|_| state.tributary_terrain || state.estuary_terrain)
    {
        let flags = u8::from(erodible_deposits)
            | (u8::from(state.unconfined_groundwater) << 1)
            | (u8::from(state.bank_seepage) << 2)
            | (u8::from(state.bank_storage) << 3)
            | (u8::from(state.estuary_terrain && state.tributary_terrain) << 4);
        let extension = [bytes[7], flags].into_iter().chain(seed.to_le_bytes());
        bytes[..8].copy_from_slice(if state.estuary_terrain {
            ESTUARY_TERRAIN_MAGIC
        } else {
            TRIBUTARY_TERRAIN_MAGIC
        });
        bytes.splice(8..8, extension);
    } else if state.unconfined_groundwater {
        let flags = u8::from(erodible_deposits) | (u8::from(state.terrain_seed.is_some()) << 1);
        let extension = [bytes[7], flags]
            .into_iter()
            .chain(state.terrain_seed.into_iter().flat_map(u64::to_le_bytes));
        bytes[..8].copy_from_slice(if state.bank_storage {
            BANK_STORAGE_MAGIC
        } else if state.bank_seepage {
            BANK_SEEPAGE_MAGIC
        } else {
            UNCONFINED_GROUNDWATER_MAGIC
        });
        bytes.splice(8..8, extension);
    } else if let Some(seed) = state.terrain_seed {
        let extension = [bytes[7], u8::from(erodible_deposits)]
            .into_iter()
            .chain(seed.to_le_bytes());
        bytes[..8].copy_from_slice(SEEDED_TERRAIN_MAGIC);
        bytes.splice(8..8, extension);
    } else if erodible_deposits {
        // Keep the existing layout tag so the erosion mode can coexist with any process set.
        let layout = bytes[7];
        bytes[..8].copy_from_slice(ERODIBLE_DEPOSITS_MAGIC);
        bytes.insert(8, layout);
    }
    let hash = checksum(&bytes);
    put_integer(&mut bytes, hash);
    bytes
}

fn decode(bytes: &[u8]) -> io::Result<World> {
    let tributary_header = bytes.starts_with(TRIBUTARY_TERRAIN_MAGIC);
    let estuary_terrain = bytes.starts_with(ESTUARY_TERRAIN_MAGIC);
    let custom_layout = tributary_header || estuary_terrain;
    let custom_flags = if custom_layout {
        let flags = *bytes
            .get(9)
            .ok_or_else(|| invalid("missing custom terrain flags"))?;
        // Bank storage implies seepage, and seepage implies unconfined groundwater.
        if flags > if estuary_terrain { 31 } else { 15 }
            || (flags & 8 != 0 && flags & 4 == 0)
            || (flags & 4 != 0 && flags & 2 == 0)
        {
            return Err(invalid("invalid custom terrain flags"));
        }
        flags
    } else {
        0
    };
    let tributary_terrain = tributary_header || custom_flags & 16 != 0;
    let bank_storage = bytes.starts_with(BANK_STORAGE_MAGIC) || custom_flags & 8 != 0;
    let bank_seepage =
        bank_storage || bytes.starts_with(BANK_SEEPAGE_MAGIC) || custom_flags & 4 != 0;
    let unconfined_groundwater =
        bank_seepage || bytes.starts_with(UNCONFINED_GROUNDWATER_MAGIC) || custom_flags & 2 != 0;
    let seeded_terrain = bytes.starts_with(SEEDED_TERRAIN_MAGIC) || custom_layout;
    let (terrain_seed, erodible_deposits, header_len) = if unconfined_groundwater || seeded_terrain
    {
        let flags = *bytes
            .get(9)
            .ok_or_else(|| invalid("missing terrain flags"))?;
        if !custom_layout && flags > if unconfined_groundwater { 3 } else { 1 } {
            return Err(invalid("unknown terrain flags"));
        }
        let terrain_seed = if seeded_terrain || flags & 2 != 0 {
            Some(integer(
                &mut bytes
                    .get(10..18)
                    .ok_or_else(|| invalid("missing terrain seed"))?,
            )?)
        } else {
            None
        };
        (
            terrain_seed,
            flags & 1 != 0,
            if terrain_seed.is_some() { 18 } else { 10 },
        )
    } else if bytes.starts_with(ERODIBLE_DEPOSITS_MAGIC) {
        (None, true, 9)
    } else {
        (None, false, 8)
    };
    let mut layout = *MAGIC;
    let header = if header_len > MAGIC.len() {
        layout[7] = *bytes
            .get(8)
            .ok_or_else(|| invalid("missing checkpoint layout tag"))?;
        &layout[..]
    } else {
        bytes
    };
    let code = header.get(7).copied().unwrap_or_default();
    let genesis = header.starts_with(b"GENESIS");
    let regional_air = header.starts_with(REGIONAL_AIR_MAGIC);
    let cloud_infrared = header.starts_with(CLOUD_INFRARED_MAGIC) || regional_air;
    let cloud_shading = header.starts_with(CLOUD_SHADING_MAGIC) || cloud_infrared;
    let warm_clouds = header.starts_with(WARM_CLOUDS_MAGIC) || cloud_shading;
    let air_circulation = header.starts_with(AIR_CIRCULATION_MAGIC) || warm_clouds;
    let air_gas_transport = header.starts_with(AIR_GAS_TRANSPORT_MAGIC) || air_circulation;
    let air_heat_transport = header.starts_with(AIR_HEAT_TRANSPORT_MAGIC) || air_gas_transport;
    let momentum = header.starts_with(AIR_MOMENTUM_MAGIC) || air_heat_transport;
    let rain_header = header.starts_with(RAIN_RECYCLING_MAGIC);
    let upper_header = header.starts_with(UPPER_AIR_MAGIC) || rain_header;
    let condensation_header = header.starts_with(THERMAL_CONDENSATION_MAGIC) || upper_header;
    let rooted_header = header.starts_with(ROOT_STABILITY_MAGIC);
    let extended =
        header.starts_with(EXTENDED_MAGIC) || rooted_header || condensation_header || momentum;
    let flags = if extended {
        integer(&mut &bytes[header_len..])?
    } else {
        0
    };
    let lava_enabled = flags & 256 != 0;
    let tides_enabled = flags & 512 != 0;
    let thermal_enabled = flags & 1024 != 0;
    let ice_enabled = flags & 2048 != 0;
    let greenhouse = flags & 4096 != 0;
    let karst_enabled = flags & 8192 != 0;
    let weather = flags & 16384 != 0;
    let rain_recycling = rain_header || (momentum && flags & (1 << 18) != 0);
    let finite_rain_evaporation = flags & FINITE_RAIN_FLAG != 0;
    let density_groundwater = flags & DENSITY_GROUNDWATER_FLAG != 0;
    let seeded_aquifer = flags & SEEDED_AQUIFER_FLAG != 0;
    let graded_sediment = flags & GRADED_SEDIMENT_FLAG != 0;
    let plant_dispersal = flags & PLANT_DISPERSAL_FLAG != 0;
    let inset_channels = flags & INSET_CHANNELS_FLAG != 0;
    let shared_channel_flow = flags & SHARED_CHANNEL_FLOW_FLAG != 0;
    let custom_channel_width = flags & CHANNEL_WIDTH_FLAG != 0;
    let snowpack = flags & SNOWPACK_FLAG != 0;
    let paired_reproduction = flags & PAIRED_REPRODUCTION_FLAG != 0;
    let soil_recharge = flags & SOIL_RECHARGE_FLAG != 0;
    let snow_insulation = flags & SNOW_INSULATION_FLAG != 0;
    let falling_snow = flags & FALLING_SNOW_FLAG != 0;
    let finite_snow_flight = flags & FINITE_SNOW_FLIGHT_FLAG != 0;
    let frozen_soil = flags & FROZEN_SOIL_FLAG != 0;
    let precipitation_sample = flags & PRECIPITATION_SAMPLE_FLAG != 0;
    let snow_wind_drift = flags & SNOW_WIND_DRIFT_FLAG != 0;
    let rain_wind_drift = flags & RAIN_WIND_DRIFT_FLAG != 0;
    let custom_rain_drop_diameter = flags & RAIN_DROP_DIAMETER_FLAG != 0;
    let rain_drop_spectrum = flags & RAIN_DROP_SPECTRUM_FLAG != 0;
    let soil_root_uptake = flags & SOIL_ROOT_UPTAKE_FLAG != 0;
    let upper_air = upper_header || (momentum && flags & (1 << 17) != 0);
    let thermal_condensation = condensation_header || (momentum && flags & (1 << 16) != 0);
    let root_stability = rooted_header || ((condensation_header || momentum) && flags & 32768 != 0);
    let known_flags = if momentum {
        0x7ffff
    } else if condensation_header {
        0xffff
    } else {
        0x7fff
    } | if rain_recycling { FINITE_RAIN_FLAG } else { 0 }
        | if unconfined_groundwater {
            DENSITY_GROUNDWATER_FLAG
        } else {
            0
        }
        | if unconfined_groundwater && terrain_seed.is_some() {
            SEEDED_AQUIFER_FLAG
        } else {
            0
        }
        | GRADED_SEDIMENT_FLAG
        | PLANT_DISPERSAL_FLAG
        | INSET_CHANNELS_FLAG
        | SHARED_CHANNEL_FLOW_FLAG
        | CHANNEL_WIDTH_FLAG
        | SNOWPACK_FLAG
        | PAIRED_REPRODUCTION_FLAG
        | SOIL_RECHARGE_FLAG
        | SNOW_INSULATION_FLAG
        | FALLING_SNOW_FLAG
        | FINITE_SNOW_FLIGHT_FLAG
        | FROZEN_SOIL_FLAG
        | PRECIPITATION_SAMPLE_FLAG
        | SNOW_WIND_DRIFT_FLAG
        | RAIN_WIND_DRIFT_FLAG
        | RAIN_DROP_DIAMETER_FLAG
        | RAIN_DROP_SPECTRUM_FLAG
        | SOIL_ROOT_UPTAKE_FLAG;
    let vegetation_header = genesis && code & 0xe0 == 0xe0;
    let vegetation_enabled = vegetation_header || flags & 128 != 0;
    let orbit_header = genesis && matches!(code & 0xe0, 0x80 | 0xc0);
    let slope_header = genesis && matches!(code & 0xe0, 0xa0 | 0xc0);
    let physical_header = orbit_header || slope_header;
    let seasons = orbit_header || (vegetation_header && code & 8 != 0) || flags & 32 != 0;
    let slope_enabled = slope_header || (vegetation_header && code & 16 != 0) || flags & 64 != 0;
    let volcano_header = genesis && (0x60..=0x67).contains(&code);
    let volcanism_enabled = volcano_header
        || (physical_header && code & 16 != 0)
        || (vegetation_header && code & 4 != 0)
        || flags & 16 != 0;
    let crust_header = genesis && (0x50..=0x57).contains(&code);
    let crust_enabled = crust_header
        || (volcano_header && code & 4 != 0)
        || (physical_header && code & 8 != 0)
        || (vegetation_header && code & 2 != 0)
        || flags & 8 != 0;
    let air_header = genesis && (0x40..=0x43).contains(&code);
    let atmosphere = air_header
        || volcano_header
        || ((crust_header || physical_header) && code & 4 != 0)
        || vegetation_header
        || flags & 4 != 0;
    let combined = header.starts_with(GEO_NUTRIENT_MAGIC);
    let extended_header = air_header || crust_header || volcano_header || physical_header;
    let nutrients = combined
        || header.starts_with(NUTRIENT_MAGIC)
        || (extended_header && code & 1 != 0)
        || vegetation_header
        || flags & 1 != 0;
    let geology = combined
        || header.starts_with(GEO_MAGIC)
        || (extended_header && code & 2 != 0)
        || (vegetation_header && code & 1 != 0)
        || flags & 2 != 0;
    if (extended
        && (flags & !known_flags != 0
            || !(lava_enabled
                || tides_enabled
                || thermal_enabled
                || karst_enabled
                || root_stability
                || density_groundwater
                || seeded_aquifer
                || graded_sediment
                || plant_dispersal
                || inset_channels
                || paired_reproduction
                || soil_recharge)))
        || ((shared_channel_flow || custom_channel_width) && !inset_channels)
        || (snowpack && !thermal_condensation)
        || (snow_insulation && !snowpack)
        || (falling_snow && !(snowpack && warm_clouds))
        || (finite_snow_flight && !(falling_snow && finite_rain_evaporation))
        || (frozen_soil && !(soil_recharge && thermal_enabled))
        || (precipitation_sample && !(upper_air && thermal_enabled))
        || (snow_wind_drift && !(finite_snow_flight && air_circulation))
        || (rain_wind_drift && !(finite_rain_evaporation && air_circulation))
        || (custom_rain_drop_diameter && !finite_rain_evaporation)
        || (rain_drop_spectrum && (!finite_rain_evaporation || custom_rain_drop_diameter))
        || (soil_root_uptake && !(soil_recharge && vegetation_enabled))
        || (graded_sediment && !geology)
        || (plant_dispersal && !vegetation_enabled)
        || (root_stability && !(slope_enabled && vegetation_enabled))
        || (thermal_condensation && !thermal_enabled)
        || (momentum && (!thermal_enabled || weather))
        || (air_gas_transport && !atmosphere)
        || (air_circulation && !rain_recycling)
        || (rain_recycling && !upper_air)
        || (upper_air && !thermal_condensation)
        || (ice_enabled && !thermal_enabled)
        || (weather && !thermal_enabled)
        || (greenhouse && !(thermal_enabled && atmosphere))
        || (karst_enabled && !atmosphere)
        || (lava_enabled && !volcanism_enabled)
        || (volcanism_enabled && !atmosphere)
        || (vegetation_enabled && !(atmosphere && nutrients))
        || (slope_enabled && !geology)
        || (erodible_deposits && !geology)
        || (!extended && !extended_header && !nutrients && !geology && !header.starts_with(MAGIC))
        || bytes.len() < header_len + 8
    {
        return Err(invalid("unknown or truncated checkpoint header"));
    }
    let (content, hash) = bytes.split_at(bytes.len() - 8);
    if checksum(content).to_le_bytes() != hash {
        return Err(invalid("checkpoint checksum mismatch"));
    }
    let mut input = &content[header_len..];
    if extended {
        integer(&mut input)?;
    }
    let channel_width = if custom_channel_width {
        InsetChannelWidth::new(integer(&mut input)?)
            .filter(|width| *width != InsetChannelWidth::STANDARD)
            .ok_or_else(|| invalid("invalid custom channel width"))?
    } else {
        InsetChannelWidth::STANDARD
    };
    let rain_drop_diameter = if custom_rain_drop_diameter {
        Some(
            RainDropDiameter::new(integer(&mut input)?)
                .ok_or_else(|| invalid("invalid rain drop diameter"))?,
        )
    } else {
        None
    };
    let tick = integer(&mut input)?;
    let rng = integer(&mut input)?;
    let next_id = integer(&mut input)?;
    let births = integer(&mut input)?;
    let deaths = integer(&mut input)?;
    let mutations = integer(&mut input)?;
    let count = integer(&mut input)?;
    if count > CELLS as u64
        || next_id == 0
        || mutations > births
        || births
            .checked_add(1)
            .is_none_or(|minimum| next_id < minimum)
        || deaths.checked_add(count) != Some(next_id - 1)
    {
        return Err(invalid("invalid population counters"));
    }
    let initial = water(&mut input, nutrients)?;
    let mut flux = [Water::default(); FLUX_NAMES.len()];
    let flux_count = if nutrients {
        FLUX_NAMES.len()
    } else {
        SIMPLE_FLUX_COUNT
    };
    for entry in &mut flux[..flux_count] {
        *entry = water(&mut input, nutrients)?;
    }

    let mut reservoirs = vec![[Water::default(); 4]; CELLS];
    for layers in &mut reservoirs {
        for entry in layers.iter_mut() {
            *entry = water(&mut input, nutrients)?;
        }
        if layers[AIR].salt != 0.0 || layers[AIR].nutrient != 0.0 {
            return Err(invalid("vapor contains salt"));
        }
    }

    let detritus = if nutrients {
        Some(
            (0..CELLS)
                .map(|_| finite_nonnegative(&mut input))
                .collect::<io::Result<Vec<_>>>()?,
        )
    } else {
        None
    };
    let mut population = Vec::with_capacity(count as usize);
    let mut occupied = [false; CELLS];
    let mut previous_id = 0;
    for _ in 0..count {
        let id = integer(&mut input)?;
        let parent = integer(&mut input)?;
        let generation = integer(&mut input)?;
        let location = integer(&mut input)?;
        let age = integer(&mut input)?;
        let energy = finite_nonnegative(&mut input)?;
        let nutrient = if nutrients {
            finite_nonnegative(&mut input)?
        } else {
            0.0
        };
        let mut genome = Genome {
            salt_optimum: finite_nonnegative(&mut input)?,
            affinity: finite_nonnegative(&mut input)?,
            motility: finite_nonnegative(&mut input)?,
            pair_drive: 0.0,
        };
        let other_parent = if paired_reproduction {
            let other = integer(&mut input)?;
            genome.pair_drive = finite_nonnegative(&mut input)?;
            other
        } else {
            0
        };
        if id <= previous_id
            || id >= next_id
            || parent >= id
            || other_parent >= id
            || (paired_reproduction
                && ((other_parent == 0) != (parent == 0)
                    || (other_parent != 0 && other_parent == parent)))
            || generation > tick
            || age > tick
            || (parent == 0) != (generation == 0)
            || location >= CELLS as u64
            || !(0.0 < energy && energy <= 4.0)
            || nutrient > NUTRIENT_CAPACITY
            || !(0.25..=1.5).contains(&genome.affinity)
            || genome.salt_optimum > 55.0
            || genome.motility > 1.0
            || genome.pair_drive > 1.0
            || occupied[location as usize]
        {
            return Err(invalid("invalid organism"));
        }
        previous_id = id;
        occupied[location as usize] = true;
        population.push(Organism {
            id,
            parent,
            other_parent,
            generation,
            cell: location as usize,
            age,
            energy,
            nutrient,
            genome,
        });
    }
    let geomorphology = if geology {
        let eroded = finite_nonnegative(&mut input)?;
        let deposited = finite_nonnegative(&mut input)?;
        let transported = finite_nonnegative(&mut input)?;
        let mut read_cells = || {
            (0..CELLS)
                .map(|_| {
                    Ok(Sediment {
                        bed: finite_nonnegative(&mut input)?,
                        suspended: finite_nonnegative(&mut input)?,
                    })
                })
                .collect::<io::Result<Vec<_>>>()
        };
        let cells = read_cells()?;
        let coarse_cells = graded_sediment.then(&mut read_cells).transpose()?;
        let geo = Geomorphology {
            cells,
            coarse_cells,
            erodible_deposits,
            eroded,
            deposited,
            transported,
        };
        let founding = FOUNDING_SOIL * CELLS as f64;
        if (geo.inventory() - founding).abs() > 1e-8 * founding {
            return Err(invalid("sediment inventory does not balance"));
        }
        if let Some(coarse) = geo.coarse_cells() {
            let coarse_stock = coarse
                .iter()
                .map(|cell| cell.bed + cell.suspended)
                .sum::<f64>();
            if (coarse_stock - FOUNDING_COARSE_SOIL * CELLS as f64).abs() > 1e-8 * founding {
                return Err(invalid("coarse sediment inventory does not balance"));
            }
        }
        Some(geo)
    } else {
        None
    };
    let atmosphere = if atmosphere {
        let initial = read_gases(&mut input)?;
        let absorbed = read_gases(&mut input)?;
        let released = read_gases(&mut input)?;
        let mut cells = Vec::with_capacity(CELLS);
        for _ in 0..CELLS {
            let air = read_gases(&mut input)?;
            let mut dissolved = [[0.0; 3]; 4];
            for layer in &mut dissolved {
                *layer = read_gases(&mut input)?;
            }
            if air.iter().sum::<f64>() <= 0.0 || dissolved[AIR] != [0.0; 3] {
                return Err(invalid("invalid gas compartments"));
            }
            cells.push(GasCell { air, dissolved });
        }
        let model = Atmosphere {
            cells,
            initial,
            absorbed,
            released,
        };
        Some(model)
    } else {
        None
    };
    let crust = if crust_enabled {
        let trace = integer(&mut input)?;
        let rupture_count = integer(&mut input)?;
        let last_rupture_tick = integer(&mut input)?;
        let scalar_moment_nm = finite_nonnegative(&mut input)?;
        if trace == 0
            || trace >= WIDTH as u64
            || last_rupture_tick > tick
            || !last_rupture_tick.is_multiple_of(TICKS_PER_DAY)
            || (rupture_count == 0) != (last_rupture_tick == 0)
            || (rupture_count == 0) != (scalar_moment_nm == 0.0)
        {
            return Err(invalid("invalid fault metadata"));
        }
        let mut patches = Vec::with_capacity(PATCH_COUNT);
        for _ in 0..PATCH_COUNT {
            patches.push(Patch {
                normal_pa: finite_nonnegative(&mut input)?,
                pore_pressure_pa: finite_nonnegative(&mut input)?,
                load_pa_per_day: finite_nonnegative(&mut input)?,
                relaxation_per_day: finite_nonnegative(&mut input)?,
                static_friction: finite_nonnegative(&mut input)?,
                sliding_friction: finite_nonnegative(&mut input)?,
                shear_pa: finite_nonnegative(&mut input)?,
                total_slip_m: finite_nonnegative(&mut input)?,
            });
        }
        let fault = Crust::restore_fault(patches).ok_or_else(|| invalid("invalid fault patch"))?;
        Some(Crust {
            trace_x: trace as usize,
            rupture_count,
            last_rupture_tick,
            scalar_moment_nm,
            fault,
        })
    } else {
        None
    };
    let volcanism = if volcanism_enabled {
        Some(read_volcanism(&mut input, tick)?)
    } else {
        None
    };
    let landslides = if slope_enabled {
        let transfers = integer(&mut input)?;
        let sediment_depth = finite_nonnegative(&mut input)?;
        let pore_water_depth = finite_nonnegative(&mut input)?;
        if transfers > (tick / TICKS_PER_DAY).saturating_mul(CELLS as u64)
            || (transfers == 0) != (sediment_depth == 0.0)
            || pore_water_depth > sediment_depth * (1.0 + 1e-8)
        {
            return Err(invalid("invalid landslide totals"));
        }
        Some(Landslides {
            transfers,
            sediment_depth,
            pore_water_depth,
        })
    } else {
        None
    };
    let vegetation = if vegetation_enabled {
        let initial_organic = finite_nonnegative(&mut input)?;
        let mut cells = Vec::with_capacity(CELLS);
        for _ in 0..CELLS {
            cells.push(Canopy {
                live_moles_m2: finite_nonnegative(&mut input)?,
                litter_moles_m2: finite_nonnegative(&mut input)?,
            });
        }
        Some(CanopyField {
            soil_root_uptake,
            cells,
            initial_organic,
            dispersal: plant_dispersal,
        })
    } else {
        None
    };
    let lava = if lava_enabled {
        let exported_heat_j_m2 = finite_nonnegative(&mut input)?;
        let moved_kg_m2 = finite_nonnegative(&mut input)?;
        let mut cells = Vec::with_capacity(CELLS);
        for _ in 0..CELLS {
            let mass_kg_m2 = finite_nonnegative(&mut input)?;
            let heat_j_m2 = finite_nonnegative(&mut input)?;
            if mass_kg_m2 == 0.0 && heat_j_m2 != 0.0 {
                return Err(invalid("heat without a lava deposit"));
            }
            cells.push(LavaCell {
                mass_kg_m2,
                heat_j_m2,
            });
        }
        let field = LavaField {
            cells,
            exported_heat_j_m2,
            moved_kg_m2,
        };
        let source = volcanism
            .as_ref()
            .expect("lava flow requires a magma source")
            .magma
            .extruded;
        if (field.mass_kg() - source.rock_kg).abs() > 1e-8 * source.rock_kg
            || (field.closed_heat_j() - source.heat_j).abs() > 1e-8 * source.heat_j
        {
            return Err(invalid("surface lava does not balance against the chamber"));
        }
        Some(field)
    } else {
        None
    };
    let offshore = if tides_enabled {
        let pool = Offshore {
            water: water(&mut input, nutrients)?,
            gross_inflow: water(&mut input, nutrients)?,
            gross_outflow: water(&mut input, nutrients)?,
            dissolved: if atmosphere.is_some() {
                read_gases(&mut input)?
            } else {
                [0.0; 3]
            },
        };
        let initial_pool = Offshore::founded(nutrients).water;
        for (available, initial, inflow, outflow) in [
            (
                pool.water.depth,
                initial_pool.depth,
                pool.gross_inflow.depth,
                pool.gross_outflow.depth,
            ),
            (
                pool.water.salt,
                initial_pool.salt,
                pool.gross_inflow.salt,
                pool.gross_outflow.salt,
            ),
            (
                pool.water.nutrient,
                initial_pool.nutrient,
                pool.gross_inflow.nutrient,
                pool.gross_outflow.nutrient,
            ),
        ] {
            if (available + inflow - outflow - initial).abs() > 1e-8 * (initial + inflow + outflow)
            {
                return Err(invalid("offshore transfer totals do not balance"));
            }
        }
        Some(pool)
    } else {
        None
    };
    let heat = if thermal_enabled {
        let initial_j_m2 = finite_nonnegative(&mut input)?;
        let external_j_m2 = f64::from_bits(integer(&mut input)?);
        if !external_j_m2.is_finite() {
            return Err(invalid("invalid external heat"));
        }
        let mut columns = Vec::with_capacity(CELLS);
        for _ in 0..CELLS {
            let air_k = finite_nonnegative(&mut input)?;
            let deep_k = finite_nonnegative(&mut input)?;
            let saturation = finite_nonnegative(&mut input)?;
            let surface_water_capacity = finite_nonnegative(&mut input)?;
            let mut soil =
                Soil::new(deep_k, saturation).ok_or_else(|| invalid("invalid soil properties"))?;
            if !(200.0..=350.0).contains(&air_k) {
                return Err(invalid("invalid air temperature"));
            }
            if surface_water_capacity > MAX_SURFACE_WATER_CAPACITY {
                return Err(invalid("invalid surface heat capacity"));
            }
            soil.add_surface_heat_capacity(surface_water_capacity);
            for temperature in &mut soil.temperatures_k {
                *temperature = finite_nonnegative(&mut input)?;
                if !(160.0..=380.0).contains(temperature) {
                    return Err(invalid("invalid ground temperature"));
                }
            }
            columns.push(HeatColumn {
                soil,
                air_k,
                deep_k,
                saturation,
                surface_water_capacity,
            });
        }
        Some(Heat {
            finite_rain_evaporation,
            columns,
            rain_recycling,
            cloud_shading,
            cloud_infrared,
            upper_vapor_m: if upper_air {
                Some(
                    (0..CELLS)
                        .map(|_| finite_nonnegative(&mut input))
                        .collect::<io::Result<Vec<_>>>()?,
                )
            } else {
                None
            },
            clouds: if warm_clouds {
                let mut clouds = Vec::with_capacity(CELLS);
                for _ in 0..CELLS {
                    let temperature_k = finite_nonnegative(&mut input)?;
                    let liquid_m = finite_nonnegative(&mut input)?;
                    if !(200.0..=350.0).contains(&temperature_k) {
                        return Err(invalid("invalid upper-air temperature"));
                    }
                    clouds.push(UpperCloud {
                        temperature_k,
                        liquid_m,
                    });
                }
                Some(clouds)
            } else {
                None
            },
            regional_air: if regional_air {
                let vapor_m = finite_nonnegative(&mut input)?;
                let liquid_m = finite_nonnegative(&mut input)?;
                let temperature_k = finite_nonnegative(&mut input)?;
                if !(200.0..=350.0).contains(&temperature_k) {
                    return Err(invalid("invalid regional-air temperature"));
                }
                Some(RegionalAir {
                    vapor_m,
                    cloud: UpperCloud {
                        liquid_m,
                        temperature_k,
                    },
                })
            } else {
                None
            },
            snow_in_transit_m: if finite_snow_flight {
                Some(
                    (0..CELLS)
                        .map(|_| finite_nonnegative(&mut input))
                        .collect::<io::Result<Vec<_>>>()?,
                )
            } else {
                None
            },
            snow_wind_drift,
            rain_wind_drift,
            rain_drop_diameter,
            rain_drop_spectrum,
            ground_precipitation_m: if precipitation_sample {
                Some(
                    (0..CELLS)
                        .map(|_| {
                            let bits = integer(&mut input)?;
                            let sample = [
                                f32::from_bits(bits as u32),
                                f32::from_bits((bits >> 32) as u32),
                            ];
                            if sample
                                .into_iter()
                                .any(|depth| !depth.is_finite() || depth < 0.0)
                            {
                                return Err(invalid("invalid ground precipitation sample"));
                            }
                            Ok(sample)
                        })
                        .collect::<io::Result<Vec<_>>>()?,
                )
            } else {
                None
            },
            initial_j_m2,
            external_j_m2,
        })
    } else {
        None
    };
    let ice = if ice_enabled {
        let frozen_m = finite_nonnegative(&mut input)?;
        let melted_m = finite_nonnegative(&mut input)?;
        let depth_m = (0..CELLS)
            .map(|_| finite_nonnegative(&mut input))
            .collect::<io::Result<Vec<_>>>()?;
        let ice = Ice {
            depth_m,
            frozen_m,
            melted_m,
        };
        if (ice.inventory() - frozen_m + melted_m).abs() > 1e-8 * (frozen_m + melted_m) {
            return Err(invalid("surface ice does not balance"));
        }
        Some(ice)
    } else {
        None
    };
    let snow = if snowpack {
        let fallen_m = finite_nonnegative(&mut input)?;
        let melted_m = finite_nonnegative(&mut input)?;
        let depth_m = (0..CELLS)
            .map(|_| finite_nonnegative(&mut input))
            .collect::<io::Result<Vec<_>>>()?;
        let snow = Snow {
            depth_m,
            fallen_m,
            melted_m,
            insulates: snow_insulation,
            falling_snow,
        };
        if (snow.inventory() - fallen_m + melted_m).abs() > 1e-8 * (fallen_m + melted_m) {
            return Err(invalid("snowpack does not balance"));
        }
        Some(snow)
    } else {
        None
    };
    let soil_water = if soil_recharge {
        let mut cells = Vec::with_capacity(CELLS);
        for _ in 0..CELLS {
            let parcel = water(&mut input, nutrients)?;
            let gases = if atmosphere.is_some() {
                read_gases(&mut input)?
            } else {
                [0.0; 3]
            };
            let minerals = if karst_enabled {
                read_carbonate_solutes(&mut input)?
            } else {
                [0.0; 3]
            };
            let ice_m = if frozen_soil {
                finite_nonnegative(&mut input)?
            } else {
                0.0
            };
            if !SoilCell::valid_water(parcel, ice_m)
                || (parcel.depth == 0.0 && (gases != [0.0; 3] || minerals != [0.0; 3]))
            {
                return Err(invalid("invalid unsaturated soil inventory"));
            }
            cells.push(SoilCell {
                water: parcel,
                gases,
                minerals,
                ice_m,
            });
        }
        Some(SoilWater {
            cells,
            frozen: frozen_soil,
        })
    } else {
        None
    };
    if let Some(field) = &heat {
        let energy = field.inventory(&reservoirs)
            + ice.as_ref().map_or(0.0, Ice::latent_adjustment_j_m2)
            + snow.as_ref().map_or(0.0, Snow::latent_adjustment_j_m2)
            + soil_water
                .as_ref()
                .map_or(0.0, SoilWater::latent_adjustment_j_m2);
        if (energy - field.initial_j_m2 - field.external_j_m2).abs() > 1e-8 * field.initial_j_m2 {
            return Err(invalid("heat inventory does not balance"));
        }
    }
    let soil_minerals = soil_water
        .as_ref()
        .map_or([0.0; 3], SoilWater::mineral_inventory);
    let karst = if karst_enabled {
        let initial_calcite_mol_m2 = finite_nonnegative(&mut input)?;
        let dissolved_mol_m2 = finite_nonnegative(&mut input)?;
        let precipitated_mol_m2 = finite_nonnegative(&mut input)?;
        let offshore = read_carbonate_solutes(&mut input)?;
        let mut wall_calcite = Vec::with_capacity(CELLS);
        let mut liquid = Vec::with_capacity(CELLS);
        for _ in 0..CELLS {
            wall_calcite.push(finite_nonnegative(&mut input)?);
            let mut solution = [[0.0; 3]; 4];
            for parcel in &mut solution {
                *parcel = read_carbonate_solutes(&mut input)?;
            }
            if solution[AIR] != [0.0; 3] {
                return Err(invalid("vapor contains dissolved mineral"));
            }
            liquid.push(solution);
        }
        let field = Karst {
            wall_calcite,
            liquid,
            offshore,
            initial_calcite_mol_m2,
            dissolved_mol_m2,
            precipitated_mol_m2,
        };
        let rock = field.wall_stock();
        let [_, calcium, alkalinity] = field.solute_inventory();
        let error_limit = initial_calcite_mol_m2 * 1e-8;
        if (rock + (calcium + soil_minerals[1]) - initial_calcite_mol_m2).abs() > error_limit
            || (2.0 * rock + (alkalinity + soil_minerals[2]) - 2.0 * initial_calcite_mol_m2).abs()
                > 2.0 * error_limit
            || (rock - initial_calcite_mol_m2 + dissolved_mol_m2 - precipitated_mol_m2).abs()
                > error_limit
        {
            return Err(invalid("calcite and dissolved mineral do not balance"));
        }
        Some(field)
    } else {
        None
    };
    if let Some(air) = &atmosphere {
        let mut expected = air.initial;
        if let Some(volcano) = &volcanism {
            expected[2] += volcano.atmospheric_co2_moles_per_m2();
        }
        if let Some(canopy) = &vegetation {
            let net = canopy.net_organic();
            expected[1] += net;
            expected[2] -= net;
        }
        let mut current = air.inventory();
        if let Some(pool) = offshore {
            for (total, dissolved) in current.iter_mut().zip(pool.dissolved) {
                *total += dissolved;
            }
        }
        if let Some(soil) = &soil_water {
            for (total, dissolved) in current.iter_mut().zip(soil.gas_inventory()) {
                *total += dissolved;
            }
        }
        if let Some(field) = &karst {
            expected[2] += field.initial_calcite_mol_m2;
            current[2] += field.carbon_stock() + soil_minerals[0];
        }
        if current
            .into_iter()
            .zip(expected)
            .any(|(current, prior)| (current - prior).abs() > prior * 1e-8)
        {
            return Err(invalid("gas inventory does not balance"));
        }
    }
    let air_motion = if momentum {
        let mut air = AirMotion::resting();
        air.transports_heat = air_heat_transport;
        air.transports_dry_gases = air_gas_transport;
        air.circulates_vapor = air_circulation;
        for cell in &mut air.columns {
            *cell = AirCell {
                effective_depth_m: finite_nonnegative(&mut input)?,
                east_momentum: f64::from_bits(integer(&mut input)?),
                south_momentum: f64::from_bits(integer(&mut input)?),
            };
            if !cell.valid() {
                return Err(invalid("invalid momentum column"));
            }
        }
        let depth: f64 = air
            .columns
            .iter()
            .map(|column| column.effective_depth_m)
            .sum();
        let initial: f64 = AirMotion::resting().columns[0].effective_depth_m * COLUMNS as f64;
        if (depth - initial).abs() > 1e-8 * initial {
            return Err(invalid("momentum column mass does not balance"));
        }
        Some(air)
    } else {
        None
    };
    if !input.is_empty() {
        return Err(invalid("trailing checkpoint data"));
    }

    let world = World::from_state(State {
        tick,
        rng,
        terrain_seed,
        tributary_terrain,
        estuary_terrain,
        unconfined_groundwater,
        density_groundwater,
        seeded_aquifer,
        bank_seepage,
        bank_storage,
        inset_channels,
        shared_channel_flow,
        channel_width,
        water: reservoirs,
        population,
        detritus,
        geomorphology,
        atmosphere,
        crust,
        volcanism,
        seasons,
        landslides,
        root_stability,
        vegetation,
        lava,
        offshore,
        heat,
        air_motion,
        ice,
        snow,
        soil_water,
        paired_reproduction,
        greenhouse,
        weather,
        thermal_condensation,
        karst,
        next_id,
        births,
        deaths,
        mutations,
        flux,
        initial,
    });
    let inventory = world.inventory();
    if let Some(field) = world.karst() {
        let founding = Karst::found(world.terrain()).initial_calcite_mol_m2;
        let invalid_cave = world.terrain().iter().enumerate().any(|(cell, tile)| {
            match tile.cave_floor.zip(tile.cave_roof) {
                Some((floor, roof)) => roof <= floor,
                None => field.wall_calcite[cell] != 0.0 || field.liquid[cell][CAVE] != [0.0; 3],
            }
        });
        if field.initial_calcite_mol_m2 != founding || invalid_cave {
            return Err(invalid("invalid carbonate geometry"));
        }
    }
    if world
        .terrain()
        .iter()
        .zip(world.water())
        .any(|(tile, layers)| tile.cave_floor.is_none() && layers[CAVE] != Water::default())
        || (inventory.depth - initial.depth).abs() > 1e-6 * initial.depth
        || (inventory.salt - initial.salt).abs() > 1e-6 * initial.salt
        || (inventory.nutrient - initial.nutrient).abs() > 1e-6 * initial.nutrient
    {
        return Err(invalid("invalid watershed inventory"));
    }
    Ok(world)
}

fn put_volcanism(bytes: &mut Vec<u8>, volcano: &Volcanism) {
    for flag in [
        volcano.vent as u64,
        volcano.extrusion_steps,
        volcano.last_extrusion_tick,
        u64::from(volcano.magma.vent_open),
    ] {
        put_integer(bytes, flag);
    }
    let magma = &volcano.magma;
    let geometry = magma.geometry;
    for amount in [
        volcano.heat_input_w,
        volcano.founding_rock_kg,
        volcano.founding_volatile_kg,
        volcano.founding_heat_j,
        geometry.depth_m,
        geometry.gravity,
        geometry.melt_storage_m3,
        geometry.effective_stiffness_pa,
        geometry.fracture_strength_pa,
        geometry.vent_conductance_kg_per_pa_s,
        geometry.surrounding_temperature_k,
        geometry.wall_conductance_w_per_k,
        magma.reserve_rock_kg,
        magma.reserve_volatile_kg,
        magma.chamber_heat_j,
        magma.extruded.rock_kg,
        magma.extruded.volatile_kg,
        magma.extruded.heat_j,
        magma.external_heat_j,
    ] {
        put_integer(bytes, amount.to_bits());
    }
}

fn read_volcanism(input: &mut &[u8], tick: u64) -> io::Result<Volcanism> {
    let vent = integer(input)?;
    let extrusion_steps = integer(input)?;
    let last_extrusion_tick = integer(input)?;
    let open = integer(input)?;
    if vent >= CELLS as u64
        || open > 1
        || last_extrusion_tick > tick
        || !last_extrusion_tick.is_multiple_of(TICKS_PER_DAY)
        || (extrusion_steps == 0) != (last_extrusion_tick == 0)
    {
        return Err(invalid("invalid volcanic metadata"));
    }
    let heat_input_w = finite_nonnegative(input)?;
    let founding_rock_kg = finite_nonnegative(input)?;
    let founding_volatile_kg = finite_nonnegative(input)?;
    let founding_heat_j = finite_nonnegative(input)?;
    let geometry = Geometry {
        depth_m: finite_nonnegative(input)?,
        gravity: finite_nonnegative(input)?,
        melt_storage_m3: finite_nonnegative(input)?,
        effective_stiffness_pa: finite_nonnegative(input)?,
        fracture_strength_pa: finite_nonnegative(input)?,
        vent_conductance_kg_per_pa_s: finite_nonnegative(input)?,
        surrounding_temperature_k: finite_nonnegative(input)?,
        wall_conductance_w_per_k: finite_nonnegative(input)?,
    };
    let reserve_rock_kg = finite_nonnegative(input)?;
    let reserve_volatile_kg = finite_nonnegative(input)?;
    let chamber_heat_j = finite_nonnegative(input)?;
    let extruded = Eruption {
        rock_kg: finite_nonnegative(input)?,
        volatile_kg: finite_nonnegative(input)?,
        heat_j: finite_nonnegative(input)?,
    };
    let external_heat_j = f64::from_bits(integer(input)?);
    let mut magma = Magma::new(geometry, reserve_rock_kg, reserve_volatile_kg, 1_200.0)
        .ok_or_else(|| invalid("invalid magma geometry or inventory"))?;
    magma.chamber_heat_j = chamber_heat_j;
    magma.vent_open = open != 0;
    magma.extruded = extruded;
    magma.external_heat_j = external_heat_j;
    let balances = [
        (magma.total_rock_kg(), founding_rock_kg),
        (magma.total_volatiles_kg(), founding_volatile_kg),
        (magma.tracked_heat_j() - external_heat_j, founding_heat_j),
    ];
    if (extrusion_steps == 0) != (magma.extruded.rock_kg == 0.0)
        || balances.into_iter().any(|(actual, original)| {
            !actual.is_finite() || (actual - original).abs() > original * 1e-8
        })
    {
        return Err(invalid("volcanic material or energy does not balance"));
    }
    Ok(Volcanism {
        vent: vent as usize,
        extrusion_steps,
        last_extrusion_tick,
        heat_input_w,
        founding_rock_kg,
        founding_volatile_kg,
        founding_heat_j,
        magma,
    })
}

fn put_gases(bytes: &mut Vec<u8>, gases: Gases) {
    for value in gases {
        put_integer(bytes, value.to_bits());
    }
}

fn read_gases(input: &mut &[u8]) -> io::Result<Gases> {
    let mut gases = [0.0; 3];
    for amount in &mut gases {
        *amount = finite_nonnegative(input)?;
    }
    Ok(gases)
}

fn put_integer(bytes: &mut Vec<u8>, integer: u64) {
    bytes.extend(integer.to_le_bytes());
}

fn put_water(bytes: &mut Vec<u8>, water: Water, nutrients: bool) {
    put_integer(bytes, water.depth.to_bits());
    put_integer(bytes, water.salt.to_bits());
    if nutrients {
        put_integer(bytes, water.nutrient.to_bits());
    }
}

fn integer(input: &mut &[u8]) -> io::Result<u64> {
    let mut bytes = [0; 8];
    input.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

fn finite_nonnegative(input: &mut &[u8]) -> io::Result<f64> {
    let value = f64::from_bits(integer(input)?);
    if !value.is_finite() || value < 0.0 {
        return Err(invalid("checkpoint contains an invalid quantity"));
    }
    Ok(value)
}

fn read_carbonate_solutes(input: &mut &[u8]) -> io::Result<Solutes> {
    let carbon = finite_nonnegative(input)?;
    let calcium = finite_nonnegative(input)?;
    let alkalinity = f64::from_bits(integer(input)?);
    if !alkalinity.is_finite() {
        return Err(invalid("invalid carbonate alkalinity"));
    }
    Ok([carbon, calcium, alkalinity])
}

fn water(input: &mut &[u8], nutrients: bool) -> io::Result<Water> {
    Ok(Water {
        depth: finite_nonnegative(input)?,
        salt: finite_nonnegative(input)?,
        nutrient: if nutrients {
            finite_nonnegative(input)?
        } else {
            0.0
        },
    })
}

fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    })
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soil_recharge_alone_is_a_valid_extended_checkpoint() {
        let mut world = World::with_processes(
            42,
            false,
            crate::world::Processes {
                soil_recharge: true,
                ..crate::world::Processes::default()
            },
        );
        for _ in 0..96 {
            world.step();
        }
        let encoded = encode(world.state());
        assert!(encoded.starts_with(EXTENDED_MAGIC));
        let restored = decode(&encoded).unwrap();
        assert!(!restored.soil_water().unwrap().frozen);
        assert_eq!(encoded, encode(restored.state()));
    }

    #[test]
    fn frozen_soil_checkpoint_preserves_ice_and_brine_midway() {
        use crate::world::{Processes, index};

        let world = World::with_processes(
            42,
            false,
            Processes {
                frozen_soil: true,
                nutrients: true,
                background_temperature_offset_k: -28,
                ..Processes::default()
            },
        );
        let mut controlled = world.state().clone();
        let cell = index(5, 5);
        let liquid = Water {
            depth: 0.02,
            salt: 0.05,
            nutrient: 0.003,
        };
        controlled.soil_water.as_mut().unwrap().cells[cell].water = liquid;
        controlled.initial.add(liquid);
        let mut continuous = World::from_state(controlled);
        let opening_water = continuous.inventory();
        for _ in 0..7 {
            continuous.step();
        }
        let soil = continuous.soil_water().unwrap();
        assert!(soil.cells[cell].ice_m > 0.0);
        assert!(soil.water(cell).depth > 0.0);
        assert!(soil.water(cell).salinity() > liquid.salinity());

        let saved = encode(continuous.state());
        let mut resumed = decode(&saved).unwrap();
        assert!(resumed.soil_water().unwrap().frozen);
        assert_eq!(resumed.soil_water().unwrap(), soil);
        assert_eq!(encode(resumed.state()), saved);

        let budget = resumed.measure_day().unwrap();
        assert!(budget.iter().all(|cell| {
            let error = cell.soil_balance_error();
            error.depth.abs() < 1e-12
                && error.salt.abs() < 1e-11
                && error.nutrient.abs() < 1e-12
                && cell.soil_ice_balance_error_m().abs() < 1e-12
        }));
        for _ in 0..TICKS_PER_DAY {
            continuous.step();
        }
        let final_checkpoint = encode(resumed.state());
        assert_eq!(final_checkpoint, encode(continuous.state()));
        assert!(decode(&final_checkpoint).is_ok());
        let mut drift = resumed.inventory();
        drift.remove(opening_water);
        assert!(drift.depth.abs() < 1e-8 && drift.salt.abs() < 1e-8 && drift.nutrient.abs() < 1e-8);
        let heat = resumed.heat().unwrap();
        let energy_residual =
            resumed.heat_inventory().unwrap() - heat.initial_j_m2 - heat.external_j_m2;
        assert!(energy_residual.abs() < 1e-11 * heat.initial_j_m2);
    }

    #[test]
    fn snowmelt_trace_follows_recharge_and_vegetation_without_changing_checkpoint_bytes() {
        use crate::meltwater::{MeltwaterTrace, TraceStore};
        use crate::world::{GROUND, Processes, index};

        let site = index(5, 5);
        let original = World::with_processes(
            42,
            false,
            Processes {
                frozen_soil: true,
                snowpack: true,
                ice: true,
                soil_root_uptake: true,
                ..Processes::default()
            },
        );
        let mut state = original.state().clone();
        let tile = original.terrain()[site];
        state.water[site][GROUND].depth = tile.storage_for_ground_head(tile.bed - 4.0);
        state.vegetation.as_mut().unwrap().cells[site].live_moles_m2 = 4.0;
        state.snow.as_mut().unwrap().depth_m[site] = 0.02;
        state.snow.as_mut().unwrap().fallen_m = 0.02;
        state.heat.as_mut().unwrap().columns[site]
            .soil
            .temperatures_k = [285.0; 4];

        let mut ordinary = World::from_state(state.clone());
        let mut traced = World::from_state(state);
        let mut trace = MeltwaterTrace::from_snow(&traced, 5..=5, 5..=5).unwrap();
        assert!(trace.is_within_water_inventory(&traced));
        assert!(traced.advance_meltwater_day(&mut trace));
        assert!(trace.is_within_water_inventory(&traced));
        for _ in 0..TICKS_PER_DAY {
            ordinary.step();
        }

        let totals = trace.totals();
        assert_eq!(totals.initial_m, 0.02);
        assert!(totals.stores_m[TraceStore::Ground as usize] > 0.0);
        assert!(totals.soil_recharge_m > 0.0);
        assert!(totals.surface_routing_m > 0.0);
        assert!(totals.balance_error_m.abs() < 1e-14);
        assert!(totals.first_groundwater_via_soil_m > 0.0);
        assert!(totals.first_groundwater_via_soil_m <= totals.soil_recharge_m + 1e-14);
        assert!(totals.stores_m[TraceStore::Ground as usize] <= totals.first_groundwater_m + 1e-14);
        assert!(totals.first_groundwater_m <= totals.initial_m);
        assert!(totals.first_groundwater_balance_error_m.abs() < 1e-14);
        assert_eq!(encode(traced.state()), encode(ordinary.state()));
    }

    #[test]
    fn frozen_soil_checkpoint_rejects_invalid_ice_depth() {
        let world = World::with_processes(
            42,
            false,
            crate::world::Processes {
                frozen_soil: true,
                ..crate::world::Processes::default()
            },
        );
        let mut malformed = world.state().clone();
        for (invalid_depth, expected) in [
            (-0.001, "checkpoint contains an invalid quantity"),
            (f64::NAN, "checkpoint contains an invalid quantity"),
            (0.08, "invalid unsaturated soil inventory"),
        ] {
            malformed.soil_water.as_mut().unwrap().cells[0].ice_m = invalid_depth;
            let Err(error) = decode(&encode(&malformed)) else {
                panic!("checkpoint accepted an invalid depth of pore ice");
            };
            assert_eq!(error.to_string(), expected);
        }
    }

    #[test]
    fn delayed_soil_recharge_replays_with_cave_chemistry_and_dissolved_gases() {
        let mut world = World::with_processes(
            73,
            true,
            crate::world::Processes {
                soil_recharge: true,
                tributary_terrain: true,
                bank_storage: true,
                nutrients: true,
                vegetation: true,
                karst: true,
                regional_air: true,
                finite_rain_evaporation: true,
                snowpack: true,
                ..crate::world::Processes::default()
            },
        );
        for _ in 0..211 {
            world.step();
        }
        let soil = world.soil_water().unwrap();
        assert!(soil.inventory().depth > 0.0);
        assert!(soil.inventory().nutrient > 0.0);
        assert!(soil.gas_inventory().into_iter().all(|amount| amount > 0.0));
        let encoded = encode(world.state());
        let mut resumed = decode(&encoded).unwrap();
        assert_eq!(resumed.soil_water(), world.soil_water());
        for _ in 0..229 {
            world.step();
            resumed.step();
        }
        assert_eq!(encode(world.state()), encode(resumed.state()));
        for cell in resumed.measure_day().unwrap() {
            for error in cell
                .balance_error()
                .into_iter()
                .chain([cell.soil_balance_error()])
            {
                assert!(error.depth.abs() < 1e-12);
                assert!(error.salt.abs() < 1e-11);
                assert!(error.nutrient.abs() < 1e-12);
            }
        }
        assert!(decode(&encode(resumed.state())).is_ok());
    }

    #[test]
    fn carbonate_dissolution_widens_a_cave_and_replays_mineral_transport() {
        let mut world = World::with_processes(
            42,
            false,
            crate::world::Processes {
                karst: true,
                ..crate::world::Processes::default()
            },
        );
        let near_spring = crate::world::index(34, 21);
        let roof = world.terrain()[near_spring].cave_roof.unwrap();
        let air = world.state.atmosphere.as_mut().unwrap();
        air.cells[near_spring].dissolved[CAVE][2] += 0.4;
        air.initial[2] += 0.4;
        for _ in 0..TICKS_PER_DAY * 2 + 7 {
            world.step();
        }
        let mut restarted = decode(&encode(world.state())).unwrap();
        for _ in 0..TICKS_PER_DAY * 6 {
            world.step();
            restarted.step();
        }
        let state = encode(world.state());
        assert_eq!(state, encode(restarted.state()));
        assert!(decode(&state).is_ok());
        let karst = restarted.karst().unwrap();
        assert!(karst.dissolved_mol_m2 > 0.0);
        assert!(restarted.terrain()[near_spring].cave_roof.unwrap() > roof);
        assert!(karst.dissolved_at(crate::world::SPRING_OUTLET, crate::world::SURFACE)[1] > 0.0);
    }

    #[test]
    fn offshore_replay_preserves_both_flow_directions_and_budget() {
        let mut world = World::with_processes(
            42,
            false,
            crate::world::Processes {
                tides: true,
                nutrients: true,
                atmosphere: Some(crate::atmosphere::FoundingAir::default()),
                ..crate::world::Processes::default()
            },
        );
        for _ in 0..173 {
            world.step();
        }
        let mut copy = decode(&encode(world.state())).unwrap();
        let budgets = copy.measure_day().unwrap();
        for _ in 0..TICKS_PER_DAY {
            world.step();
        }
        assert_eq!(encode(copy.state()), encode(world.state()));
        let result = decode(&encode(copy.state())).unwrap();
        let offshore = result.offshore().unwrap();
        assert!(offshore.gross_inflow.depth > 0.0 && offshore.gross_outflow.depth > 0.0);
        assert!(
            budgets
                .into_iter()
                .flat_map(|cell| cell.balance_error())
                .all(|w| w.depth.abs() < 1e-10 && w.salt.abs() < 1e-9 && w.nutrient.abs() < 1e-13)
        );
    }

    #[test]
    fn a_saturated_slope_replays_across_failure() {
        let mut world = World::with_processes(
            0,
            false,
            crate::world::Processes {
                landslides: true,
                ..crate::world::Processes::default()
            },
        );
        let source = crate::world::index(25, 5);
        let day = TICKS_PER_DAY;
        let geo = world.state.geomorphology.as_mut().unwrap();
        for cell in 0..60 {
            geo.cells[cell].bed -= FOUNDING_SOIL;
            geo.cells[source].bed += FOUNDING_SOIL;
        }
        world.state.water[source][crate::world::GROUND].depth = 3.0;
        world.state.initial = world.inventory();
        world.state.tick = day - 1;
        let before = encode(world.state());
        let mut continuous = World::from_state(world.state);
        let mut resumed = decode(&before).unwrap();
        for _ in 0..(2 * day + 1) {
            continuous.step();
            resumed.step();
        }
        let final_bytes = encode(resumed.state());
        assert_eq!(final_bytes, encode(continuous.state()));
        let saved = decode(&final_bytes).unwrap();
        let slide = saved.landslides().unwrap();
        assert!(slide.transfers > 0 && slide.pore_water_depth > 0.0);
        assert!(saved.geomorphology().unwrap().cells()[source].bed < 45.0 + FOUNDING_SOIL);
    }

    #[test]
    fn root_stability_has_its_own_replay_version() {
        use crate::world::Processes;
        let mut world = World::with_processes(
            42,
            true,
            Processes {
                root_stability: true,
                ..Processes::default()
            },
        );
        for _ in 0..TICKS_PER_DAY - 1 {
            world.step();
        }
        let before = encode(world.state());
        assert!(before.starts_with(ROOT_STABILITY_MAGIC));
        let mut resumed = decode(&before).unwrap();
        assert!(resumed.has_root_stability());
        assert!(resumed.vegetation().is_some() && resumed.landslides().is_some());
        for _ in 0..2 * TICKS_PER_DAY {
            world.step();
            resumed.step();
        }
        assert_eq!(encode(world.state()), encode(resumed.state()));

        let legacy = World::with_processes(
            42,
            true,
            Processes {
                vegetation: true,
                landslides: true,
                ..Processes::default()
            },
        );
        let bytes = encode(legacy.state());
        let decoded = decode(&bytes).unwrap();
        assert!(!decoded.has_root_stability());
        assert_eq!(bytes, encode(decoded.state()));
    }

    #[test]
    fn inset_channels_replay_as_the_only_extended_option() {
        let mut world = World::with_processes(
            42,
            true,
            crate::world::Processes {
                inset_channels: true,
                ..crate::world::Processes::default()
            },
        );
        for _ in 0..7 {
            world.step();
        }
        let bytes = encode(world.state());
        let mut restarted = decode(&bytes).unwrap();
        assert!(restarted.has_inset_channels());
        assert!(!restarted.has_shared_channel_flow());
        assert_eq!(encode(restarted.state()), bytes);
        for _ in 0..13 {
            world.step();
            restarted.step();
        }
        assert_eq!(world.state(), restarted.state());
    }

    #[test]
    fn shared_channel_flow_round_trips_as_the_only_extended_option() {
        let mut world = World::with_processes(
            73,
            false,
            crate::world::Processes {
                shared_channel_flow: true,
                ..crate::world::Processes::default()
            },
        );
        for _ in 0..23 {
            world.step();
        }
        let bytes = encode(world.state());
        let mut resumed = decode(&bytes).unwrap();
        assert!(resumed.has_inset_channels() && resumed.has_shared_channel_flow());
        assert_eq!(encode(resumed.state()), bytes);
        for _ in 0..96 {
            world.step();
            resumed.step();
        }
        assert_eq!(encode(world.state()), encode(resumed.state()));
    }

    #[test]
    fn custom_channel_width_preserves_material_and_replays() {
        use crate::world::{Processes, SURFACE, index};

        for shared in [false, true] {
            let settings = Processes {
                inset_channels: true,
                shared_channel_flow: shared,
                ..Processes::default()
            };
            let standard = World::with_processes(73, false, settings);
            let explicit = World::with_processes(
                73,
                false,
                Processes {
                    channel_width: Some(InsetChannelWidth::STANDARD),
                    ..settings
                },
            );
            assert_eq!(encode(standard.state()), encode(explicit.state()));

            let width = InsetChannelWidth::new(25);
            let mut world = World::with_processes(
                73,
                false,
                Processes {
                    inset_channels: false,
                    channel_width: width,
                    ..settings
                },
            );
            let i = index(5, 20);
            let storage = standard.water()[i][SURFACE].depth;
            assert!(
                world.terrain()[i].surface_depth(storage)
                    < standard.terrain()[i].surface_depth(storage)
            );
            assert_eq!(world.terrain()[i].surface_wetted_fraction(0.001), 0.25);
            assert_eq!(world.water(), standard.water());
            for _ in 0..23 {
                world.step();
            }
            let bytes = encode(world.state());
            let mut resumed = decode(&bytes).unwrap();
            assert_eq!(resumed.inset_channel_width(), width);
            assert_eq!(resumed.has_shared_channel_flow(), shared);
            assert_eq!(encode(resumed.state()), bytes);
            for _ in 0..96 {
                world.step();
                resumed.step();
            }
            assert_eq!(encode(world.state()), encode(resumed.state()));
        }
    }

    #[test]
    fn paired_offspring_keep_parentage_and_replay_without_other_modes() {
        use crate::world::{Processes, TICKS_PER_DAY, index};

        let initial = World::with_processes(
            42,
            true,
            Processes {
                paired_reproduction: true,
                ..Processes::default()
            },
        );
        let mut state = initial.state().clone();
        state.tick = TICKS_PER_DAY / 2;
        for (i, parent) in state.population.iter_mut().take(2).enumerate() {
            parent.cell = index(21 + i, 20);
            parent.age = TICKS_PER_DAY / 2;
            parent.energy = 3.5;
            parent.genome.motility = 0.0;
            parent.genome.pair_drive = 1.0;
        }
        let mut world = World::from_state(state);
        for _ in 0..192 {
            world.step();
            if world
                .population()
                .iter()
                .any(|organism| organism.other_parent > 0)
            {
                break;
            }
        }
        assert!(
            world
                .population()
                .iter()
                .any(|organism| organism.other_parent > 0)
        );
        let bytes = encode(world.state());
        let mut resumed = decode(&bytes).unwrap();
        assert!(resumed.has_paired_reproduction());
        assert_eq!(encode(resumed.state()), bytes);
        for _ in 0..96 {
            world.step();
            resumed.step();
        }
        assert_eq!(encode(resumed.state()), encode(world.state()));
    }

    #[test]
    fn cold_precipitation_accumulates_and_melt_rejoins_the_water_cycle() {
        use crate::world::{Processes, index};

        let i = index(5, 20);
        let world = World::with_processes(
            42,
            false,
            Processes {
                snow_insulation: true,
                ..Processes::default()
            },
        );
        let mut controlled = world.state().clone();
        let cold_vapor = 0.006;
        controlled.initial.depth += cold_vapor - controlled.water[i][AIR].depth;
        controlled.water[i][AIR].depth = cold_vapor;
        let heat = controlled.heat.as_mut().unwrap();
        heat.columns[i].air_k = 257.0;
        heat.columns[i].soil.temperatures_k = [257.0; 4];
        heat.initial_j_m2 = heat.inventory(&controlled.water);

        let mut original = World::from_state(controlled);
        original.step();
        assert!(original.snow().unwrap().depth(i) > 0.0);
        let bytes = encode(original.state());
        let mut restarted = decode(&bytes).unwrap();
        assert!(restarted.snow().unwrap().has_insulation());
        assert!(!restarted.snow().unwrap().falling_snow);
        assert_eq!(encode(restarted.state()), bytes);
        for _ in 0..23 {
            original.step();
            restarted.step();
        }
        assert_eq!(encode(original.state()), encode(restarted.state()));

        let cold = decode(&bytes).unwrap();
        let mut warmed = cold.state().clone();
        let before = cold.heat_inventory().unwrap();
        warmed.heat.as_mut().unwrap().columns[i].soil.temperatures_k[0] = 283.0;
        let mut warmed = World::from_state(warmed);
        let added_heat = warmed.heat_inventory().unwrap() - before;
        let mut heated = warmed.state().clone();
        heated.heat.as_mut().unwrap().external_j_m2 += added_heat;
        warmed = World::from_state(heated);
        let budget = warmed.measure_day().unwrap();
        assert!(budget[i].snowmelt_m > 0.0);
        assert!(
            budget
                .iter()
                .all(|cell| cell.snow_balance_error_m().abs() < 1e-12)
        );
        assert!(
            budget
                .iter()
                .flat_map(|cell| cell.balance_error())
                .all(|error| error.depth.abs() < 1e-11 && error.salt.abs() < 1e-8)
        );
        assert!(decode(&encode(warmed.state())).is_ok());
    }

    #[test]
    fn phase_flags_require_their_checkpoint_dependencies() {
        use crate::world::Processes;

        for (processes, flag) in [
            (
                Processes {
                    snowpack: true,
                    ..Processes::default()
                },
                FALLING_SNOW_FLAG,
            ),
            (
                Processes {
                    warm_clouds: true,
                    ..Processes::default()
                },
                FALLING_SNOW_FLAG,
            ),
            (
                Processes {
                    warm_clouds: true,
                    snowpack: true,
                    finite_rain_evaporation: true,
                    ..Processes::default()
                },
                FINITE_SNOW_FLIGHT_FLAG,
            ),
            (
                Processes {
                    falling_snow: true,
                    ..Processes::default()
                },
                FINITE_SNOW_FLIGHT_FLAG,
            ),
            (
                Processes {
                    soil_recharge: true,
                    ..Processes::default()
                },
                FROZEN_SOIL_FLAG,
            ),
            (
                Processes {
                    thermal: true,
                    ..Processes::default()
                },
                FROZEN_SOIL_FLAG,
            ),
        ] {
            let world = World::with_processes(42, false, processes);
            let mut bytes = encode(world.state());
            assert!(decode(&bytes).is_ok());
            let mut flag_bytes = &bytes[8..16];
            let flags = integer(&mut flag_bytes).unwrap() | flag;
            bytes[8..16].copy_from_slice(&flags.to_le_bytes());
            let checksum_start = bytes.len() - 8;
            let hash = checksum(&bytes[..checksum_start]);
            bytes[checksum_start..].copy_from_slice(&hash.to_le_bytes());
            let Err(error) = decode(&bytes) else {
                panic!("phase model requires the other supported processes");
            };
            assert_eq!(error.to_string(), "unknown or truncated checkpoint header");
        }
    }

    fn controlled_cold_cloud(finite_snow_flight: bool) -> World {
        use crate::world::{Processes, index};

        let world = World::with_processes(
            42,
            false,
            Processes {
                falling_snow: true,
                finite_snow_flight,
                background_temperature_offset_k: -28,
                ..Processes::default()
            },
        );
        let mut controlled = world.state().clone();
        let cell = index(5, 20);
        let cloud_water = 0.02;
        controlled.heat.as_mut().unwrap().clouds.as_mut().unwrap()[cell].liquid_m += cloud_water;
        controlled.initial.depth += cloud_water;
        World::from_state(controlled)
    }

    #[test]
    fn falling_snow_checkpoint_replays_a_cold_cloud() {
        let mut continuous = controlled_cold_cloud(false);
        for _ in 0..3 {
            continuous.step();
        }
        let saved = encode(continuous.state());
        let mut resumed = decode(&saved).unwrap();
        assert_eq!(encode(resumed.state()), saved);
        assert!(resumed.snow().unwrap().falling_snow);
        assert!(resumed.heat().unwrap().snow_in_transit_m().is_none());

        let budget = resumed.measure_day().unwrap();
        assert!(budget.iter().any(|cell| cell.upper_snow_at_ground_m > 0.0));
        for _ in 0..TICKS_PER_DAY {
            continuous.step();
        }
        let final_checkpoint = encode(resumed.state());
        assert_eq!(final_checkpoint, encode(continuous.state()));
        assert!(decode(&final_checkpoint).is_ok());
    }

    #[test]
    fn rain_wind_drift_reports_and_tags_the_downwind_landing_cell() {
        use crate::meltwater::{MeltwaterTrace, PrecipitationPhase};
        use crate::world::{AIR, Processes, index};

        let world = World::with_processes(
            42,
            false,
            Processes {
                rain_wind_drift: true,
                observe_precipitation: true,
                ..Processes::default()
            },
        );
        let source = index(5, 20);
        let target = index(6, 20);
        let mut state = world.state().clone();
        state.heat.as_mut().unwrap().clouds.as_mut().unwrap()[source].liquid_m += 0.02;
        state.initial.depth += 0.02;
        for column in &mut state.air_motion.as_mut().unwrap().columns {
            column.east_momentum = 0.5 * column.effective_depth_m;
        }
        let mut control = state.clone();
        control.heat.as_mut().unwrap().rain_wind_drift = false;
        let mut control = World::from_state(control);
        control.step();
        let vertical = control.heat().unwrap().ground_precipitation_m().unwrap()[source][0];
        assert!(vertical > 0.0);

        let mut observed = World::from_state(state.clone());
        let mut trace = MeltwaterTrace::from_upper_precipitation(
            &observed,
            6..=6,
            20..=20,
            0,
            1,
            PrecipitationPhase::Rain,
        )
        .unwrap();
        assert!(observed.advance_meltwater_day(&mut trace));
        let mut continuous = World::from_state(state);
        continuous.step();
        let downwind = continuous.heat().unwrap().ground_precipitation_m().unwrap()[target][0];
        assert_eq!(downwind, vertical);
        let totals = trace.totals();
        assert_eq!(totals.input_rain_m as f32, downwind);
        assert!(totals.balance_error_m.abs() < 1e-14);
        let mut measured = World::from_state(continuous.state().clone());
        let budgets = measured.measure_day().unwrap();
        assert!(
            budgets
                .iter()
                .any(|cell| cell.upper_rain_drift_m.abs() > 1e-9)
        );
        assert!(
            budgets
                .iter()
                .all(|cell| cell.balance_error()[AIR].depth.abs() < 1e-12)
        );
        assert!(
            budgets
                .iter()
                .map(|cell| cell.upper_rain_drift_m)
                .sum::<f64>()
                .abs()
                < 1e-12
        );
        for _ in 1..TICKS_PER_DAY {
            continuous.step();
        }
        let bytes = encode(continuous.state());
        assert_eq!(encode(observed.state()), bytes);
        let mut resumed = decode(&bytes).unwrap();
        assert!(resumed.heat().unwrap().has_rain_wind_drift());
        resumed.measure_day().unwrap();
        for _ in 0..TICKS_PER_DAY {
            continuous.step();
        }
        assert_eq!(encode(resumed.state()), encode(continuous.state()));
    }

    #[test]
    fn drifting_snow_closes_local_budgets_and_replays() {
        use crate::world::AIR;

        let cold = controlled_cold_cloud(true);
        let mut state = cold.state().clone();
        state.heat.as_mut().unwrap().snow_wind_drift = true;
        for column in &mut state.air_motion.as_mut().unwrap().columns {
            column.east_momentum = 0.20 * column.effective_depth_m;
        }
        let mut continuous = World::from_state(state);
        continuous.step();
        let saved = encode(continuous.state());
        let mut resumed = decode(&saved).unwrap();
        assert!(resumed.heat().unwrap().has_snow_wind_drift());
        let budgets = resumed.measure_day().unwrap();
        assert!(
            budgets
                .iter()
                .any(|cell| cell.upper_snow_drift_m.abs() > 1e-6)
        );
        assert!(budgets.iter().all(|cell| {
            cell.falling_snow_balance_error_m().abs() < 1e-12
                && cell.balance_error()[AIR].depth.abs() < 1e-12
        }));
        let net = budgets
            .iter()
            .map(|cell| cell.upper_snow_drift_m)
            .sum::<f64>();
        assert!(net.abs() < 1e-12);
        for _ in 0..TICKS_PER_DAY {
            continuous.step();
        }
        assert_eq!(encode(resumed.state()), encode(continuous.state()));
        assert!(decode(&encode(resumed.state())).is_ok());
    }

    #[test]
    fn finite_snow_flight_checkpoint_preserves_a_cohort_still_aloft() {
        let mut continuous = controlled_cold_cloud(true);
        continuous.step();
        let transit = continuous.heat().unwrap().snow_in_transit_m().unwrap();
        assert!(transit.iter().any(|&depth| depth > 0.0));

        let saved = encode(continuous.state());
        let mut resumed = decode(&saved).unwrap();
        assert_eq!(
            resumed.heat().unwrap().snow_in_transit_m().unwrap(),
            transit
        );
        assert_eq!(encode(resumed.state()), saved);

        let budget = resumed.measure_day().unwrap();
        assert!(budget.iter().any(|cell| cell.upper_snow_at_ground_m > 0.0));
        for _ in 0..TICKS_PER_DAY {
            continuous.step();
        }
        let final_checkpoint = encode(resumed.state());
        assert_eq!(final_checkpoint, encode(continuous.state()));
        assert!(decode(&final_checkpoint).is_ok());
    }

    #[test]
    fn precipitation_sample_matches_ground_flux_and_resumes_exactly() {
        use crate::world::index;

        let cold = controlled_cold_cloud(true);
        let mut observed = cold.state().clone();
        observed.heat.as_mut().unwrap().ground_precipitation_m = Some(vec![[0.0; 2]; CELLS]);
        let mut observed = World::from_state(observed);
        let mut control = cold;
        observed.step();
        observed.step();
        control.step();
        control.step();
        let cell = index(5, 20);
        let observed_at_save = observed.heat().unwrap().ground_precipitation_m().unwrap();
        assert!(observed_at_save[cell][1] > 0.0);
        let saved = encode(observed.state());
        let mut resumed = decode(&saved).unwrap();
        assert_eq!(
            resumed.heat().unwrap().ground_precipitation_m().unwrap(),
            observed_at_save
        );
        for _ in 0..7 {
            observed.step();
            resumed.step();
            control.step();
        }
        assert_eq!(encode(resumed.state()), encode(observed.state()));
        let mut restored = resumed.state().clone();
        restored.heat.as_mut().unwrap().ground_precipitation_m = None;
        assert_eq!(encode(&restored), encode(control.state()));
    }

    #[test]
    fn precipitation_sample_checkpoint_rejects_nonfinite_depth() {
        let mut state = controlled_cold_cloud(false).state().clone();
        state.heat.as_mut().unwrap().ground_precipitation_m = Some(vec![[0.0, f32::NAN]; CELLS]);
        let err = decode(&encode(&state)).err().unwrap();
        assert_eq!(err.to_string(), "invalid ground precipitation sample");
    }

    #[test]
    fn precipitation_trace_uses_the_ground_arrival_tick() {
        use crate::meltwater::{MeltwaterTrace, PrecipitationPhase};

        let cold = controlled_cold_cloud(true);
        let mut reference = World::from_state(cold.state().clone());
        let measured = reference.measure_day().unwrap();
        assert!(
            measured
                .iter()
                .any(|cell| cell.upper_snow_at_ground_m > 0.0)
        );
        for (start, end) in [(0, 1), (1, 2)] {
            let mut observed = World::from_state(cold.state().clone());
            let mut trace = MeltwaterTrace::from_upper_precipitation(
                &observed,
                5..=5,
                20..=20,
                start,
                end,
                PrecipitationPhase::Snow,
            )
            .unwrap();
            assert!(observed.advance_meltwater_day(&mut trace));
            let totals = trace.totals();
            assert_eq!(totals.initial_m, 0.0);
            assert_eq!(totals.input_rain_m, 0.0);
            assert_eq!(totals.input_snow_m > 0.0, start == 1);
            assert!(totals.balance_error_m.abs() < 1e-14);
            assert!(totals.first_groundwater_balance_error_m.abs() < 1e-14);
            assert_eq!(encode(observed.state()), encode(reference.state()));
        }
    }

    #[test]
    fn mixed_precipitation_trace_matches_selected_ground_arrival_budgets() {
        use crate::meltwater::{MeltwaterTrace, PrecipitationPhase};
        use crate::world::index;

        let cold = controlled_cold_cloud(true);
        let mut state = cold.state().clone();
        let warm = index(6, 20);
        let excluded = index(4, 20);
        let heat = state.heat.as_mut().unwrap();
        let clouds = heat.clouds.as_mut().unwrap();
        clouds[warm].temperature_k = 285.0;
        clouds[warm].liquid_m += 0.02;
        clouds[excluded].liquid_m += 0.02;
        heat.columns[warm].air_k = 289.0;
        heat.columns[warm].deep_k = 289.0;
        heat.columns[warm].soil.temperatures_k = [289.0; 4];
        state.initial.depth += 0.04;

        let mut reference = World::from_state(state.clone());
        let budget = reference.measure_day().unwrap();
        let mut expected = [0.0; 2];
        for cell in &budget[index(5, 20)..=warm] {
            expected[0] += cell.upper_rain_m
                - cell.upper_rain_evaporated_m
                - cell.upper_snow_sublimated_m
                - cell.upper_snow_at_ground_m
                + cell.upper_snow_transit_initial_m
                - cell.upper_snow_transit_final_m;
            expected[1] += cell.upper_snow_at_ground_m;
        }
        assert!(expected.iter().all(|&depth| depth > 0.0));
        assert!(budget[excluded].upper_snow_at_ground_m > 0.0);

        let mut observed = World::from_state(state);
        let mut trace = MeltwaterTrace::from_upper_precipitation(
            &observed,
            5..=6,
            20..=20,
            0,
            TICKS_PER_DAY,
            PrecipitationPhase::Both,
        )
        .unwrap();
        assert!(observed.advance_meltwater_day(&mut trace));
        let totals = trace.totals();
        assert!((totals.input_rain_m - expected[0]).abs() < 1e-13);
        assert!((totals.input_snow_m - expected[1]).abs() < 1e-13);
        assert!(trace.is_within_water_inventory(&observed));
        assert!(totals.balance_error_m.abs() < 1e-14);
        assert!(totals.first_groundwater_balance_error_m.abs() < 1e-14);
        assert_eq!(encode(observed.state()), encode(reference.state()));
    }

    #[test]
    fn finite_snow_flight_checkpoint_rejects_invalid_transit_depth() {
        let world = controlled_cold_cloud(true);
        let mut malformed = world.state().clone();
        for invalid_depth in [-0.001, f64::NAN] {
            malformed
                .heat
                .as_mut()
                .unwrap()
                .snow_in_transit_m
                .as_mut()
                .unwrap()[0] = invalid_depth;
            let Err(error) = decode(&encode(&malformed)) else {
                panic!("checkpoint accepted an invalid depth of snow in transit");
            };
            assert_eq!(error.to_string(), "checkpoint contains an invalid quantity");
        }
    }

    #[test]
    fn rain_drop_spectrum_preserves_mixed_weather_across_resume() {
        use crate::world::{AIR, Processes, index};

        let world = World::with_processes(
            42,
            false,
            Processes {
                rain_drop_spectrum: true,
                rain_wind_drift: true,
                snow_wind_drift: true,
                observe_precipitation: true,
                background_temperature_offset_k: -28,
                ..Processes::default()
            },
        );
        let mut state = world.state().clone();
        let warm = index(6, 20);
        let cold = index(5, 20);
        let heat = state.heat.as_mut().unwrap();
        let clouds = heat.clouds.as_mut().unwrap();
        clouds[cold].liquid_m += 0.02;
        clouds[warm].temperature_k = 285.0;
        clouds[warm].liquid_m += 0.02;
        heat.columns[warm].air_k = 289.0;
        heat.columns[warm].deep_k = 289.0;
        heat.columns[warm].soil.temperatures_k = [289.0; 4];
        heat.initial_j_m2 = heat.inventory(&state.water);
        state.initial.depth += 0.04;
        for column in &mut state.air_motion.as_mut().unwrap().columns {
            column.east_momentum = 0.5 * column.effective_depth_m;
        }

        let mut continuous = World::from_state(state);
        continuous.step();
        let opening = encode(continuous.state());
        let mut resumed = decode(&opening).unwrap();
        assert!(resumed.heat().unwrap().has_rain_drop_spectrum());
        assert_eq!(resumed.heat().unwrap().rain_drop_diameter_um(), None);
        let budgets = resumed.measure_day().unwrap();
        assert!(budgets.iter().any(|cell| cell.upper_snow_at_ground_m > 0.0));
        assert!(
            budgets
                .iter()
                .any(|cell| cell.upper_rain_drift_m.abs() > 1e-8)
        );
        assert!(budgets.iter().all(|cell| {
            cell.falling_snow_balance_error_m().abs() < 1e-12
                && cell.balance_error()[AIR].depth.abs() < 1e-12
        }));
        for _ in 0..TICKS_PER_DAY {
            continuous.step();
        }
        let final_bytes = encode(resumed.state());
        assert_eq!(final_bytes, encode(continuous.state()));
        assert!(decode(&final_bytes).is_ok());
    }

    #[test]
    fn seasonal_watershed_replays_with_all_optional_processes() {
        let processes = crate::world::Processes {
            seeded_terrain: true,
            tributary_terrain: true,
            estuary_terrain: true,
            unconfined_groundwater: true,
            density_groundwater: true,
            seeded_aquifer: true,
            bank_seepage: true,
            bank_storage: true,
            inset_channels: true,
            shared_channel_flow: true,
            channel_width: InsetChannelWidth::new(25),
            nutrients: true,
            geomorphology: true,
            graded_sediment: true,
            erodible_deposits: true,
            atmosphere: Some(crate::atmosphere::FoundingAir::default()),
            tectonics: true,
            volcanism: true,
            seasons: true,
            landslides: true,
            root_stability: true,
            vegetation: true,
            soil_root_uptake: true,
            plant_dispersal: true,
            lava_flow: true,
            tides: true,
            thermal: true,
            air_momentum: true,
            air_heat_transport: true,
            air_gas_transport: true,
            air_circulation: true,
            warm_clouds: true,
            cloud_shading: true,
            cloud_infrared: true,
            regional_air: true,
            regional_air_humidity_percent: Some(85),
            ice: true,
            snowpack: true,
            paired_reproduction: true,
            soil_recharge: true,
            frozen_soil: true,
            snow_insulation: true,
            falling_snow: true,
            finite_snow_flight: true,
            snow_wind_drift: true,
            rain_wind_drift: true,
            rain_drop_diameter: RainDropDiameter::new(2200),
            rain_drop_spectrum: false,
            observe_precipitation: true,
            background_temperature_offset_k: -8,
            greenhouse: true,
            karst: true,
            weather: true,
            thermal_condensation: true,
            upper_air: true,
            rain_recycling: true,
            finite_rain_evaporation: true,
        };
        let mut world = World::with_processes(0, true, processes);
        for _ in 0..193 {
            world.step();
        }
        let mut restarted = decode(&encode(&world.state)).unwrap();
        assert_eq!(restarted.terrain_seed(), Some(0));
        assert!(restarted.has_tributary_terrain());
        assert!(restarted.has_estuary_terrain());
        assert!(restarted.has_unconfined_groundwater());
        assert!(restarted.has_density_groundwater());
        assert!(restarted.has_seeded_aquifer());
        assert!(restarted.vegetation().unwrap().has_dispersal());
        assert!(restarted.vegetation().unwrap().has_soil_root_uptake());
        assert!(restarted.geomorphology().unwrap().coarse_cells().is_some());
        assert!(restarted.has_bank_seepage());
        assert!(restarted.has_bank_storage());
        assert!(restarted.has_inset_channels());
        assert!(restarted.has_shared_channel_flow());
        assert!(restarted.has_seasons());
        assert!(restarted.heat().unwrap().has_finite_rain_evaporation());
        assert!(restarted.landslides().is_some());
        assert!(restarted.soil_water().unwrap().frozen);
        assert!(restarted.snow().unwrap().has_insulation());
        assert!(restarted.snow().unwrap().falling_snow);
        assert!(restarted.heat().unwrap().snow_in_transit_m().is_some());
        assert_eq!(
            restarted.heat().unwrap().rain_drop_diameter_um(),
            Some(2200)
        );
        assert!(restarted.heat().unwrap().ground_precipitation_m().is_some());
        for _ in 0..512 {
            assert_eq!(world.light(), restarted.light());
            world.step();
            restarted.step();
        }
        assert_eq!(encode(&world.state), encode(&restarted.state));
    }

    #[test]
    fn split_and_continuous_runs_have_identical_checkpoints() {
        let mut continuous = World::new(42, true);
        for _ in 0..413 {
            continuous.step();
        }

        let mut paused = World::new(42, true);
        for _ in 0..137 {
            paused.step();
        }
        let mut resumed = decode(&encode(paused.state())).unwrap();
        assert_eq!(resumed.state(), paused.state());
        for _ in 137..413 {
            resumed.step();
        }
        assert_eq!(encode(resumed.state()), encode(continuous.state()));
    }

    #[test]
    fn nutrient_checkpoint_replays_with_material_and_detritus_intact() {
        let mut uninterrupted = World::with_nutrient_cycle(0, true);
        for _ in 0..250 {
            uninterrupted.step();
        }
        let bytes = encode(uninterrupted.state());
        assert!(bytes.starts_with(NUTRIENT_MAGIC));
        let mut resumed = decode(&bytes).unwrap();
        assert!(resumed.has_nutrient_cycle());
        assert_eq!(encode(resumed.state()), bytes);
        for _ in 0..160 {
            uninterrupted.step();
            resumed.step();
        }
        assert_eq!(encode(uninterrupted.state()), encode(resumed.state()));
        assert!(uninterrupted.inventory().nutrient > 0.0);
    }

    #[test]
    fn changing_terrain_and_sediment_replay_with_nutrients_enabled() {
        let processes = crate::world::Processes {
            nutrients: true,
            geomorphology: true,
            ..crate::world::Processes::default()
        };
        let mut continuous = World::with_processes(42, true, processes);
        for _ in 0..1000 {
            continuous.step();
        }
        let bytes = encode(continuous.state());
        assert!(bytes.starts_with(GEO_NUTRIENT_MAGIC));
        let mut resumed = decode(&bytes).unwrap();
        for _ in 0..250 {
            continuous.step();
            resumed.step();
        }
        assert_eq!(encode(resumed.state()), encode(continuous.state()));
        assert!(
            resumed
                .terrain()
                .iter()
                .zip(continuous.terrain())
                .all(|(a, b)| a.bed == b.bed)
        );
    }

    #[test]
    fn flexible_atmosphere_replays_alongside_erosion_and_nutrients() {
        let options = crate::world::Processes {
            nutrients: true,
            geomorphology: true,
            atmosphere: Some(crate::atmosphere::FoundingAir::default()),
            ..crate::world::Processes::default()
        };
        let mut continuously = World::with_processes(42, true, options);
        for _ in 0..470 {
            continuously.step();
        }
        let saved = encode(continuously.state());
        assert_eq!(saved[7], 0x43);
        let mut resumed = decode(&saved).unwrap();
        for _ in 0..130 {
            continuously.step();
            resumed.step();
        }
        assert_eq!(encode(resumed.state()), encode(continuously.state()));
    }

    #[test]
    fn a_pressure_driven_rupture_changes_local_elevation_and_replays() {
        let processes = crate::world::Processes {
            geomorphology: true,
            tectonics: true,
            ..crate::world::Processes::default()
        };
        let mut world = World::with_processes(42, false, processes);
        let crust = world.state.crust.as_mut().unwrap();
        let normal = crust.fault.patches()[0].normal_pa;
        assert!(crust.fault.set_pore_pressure(0, 0.95 * normal));
        for _ in 0..75 {
            world.step();
        }
        let saved = encode(world.state());
        let mut resumed = decode(&saved).unwrap();
        assert_eq!(resumed.crust().unwrap().rupture_count, 0);
        let former = resumed.inventory();
        for _ in 0..120 {
            world.step();
            resumed.step();
        }
        assert_eq!(encode(world.state()), encode(resumed.state()));
        let terrain = resumed.terrain();
        assert!(terrain.iter().any(|tile| tile.rock_offset > 0.001));
        assert!(terrain.iter().any(|tile| tile.rock_offset < -0.001));
        assert!(
            terrain
                .iter()
                .map(|tile| tile.rock_offset)
                .sum::<f64>()
                .abs()
                < 1e-10
        );
        assert!((resumed.inventory().depth / former.depth - 1.0).abs() < 1e-12);
        assert!(resumed.crust().unwrap().rupture_count > 0);
    }

    #[test]
    fn lava_flow_replays_while_molten_and_conserves_rock_and_enthalpy() {
        let mut world = World::with_processes(
            0,
            false,
            crate::world::Processes {
                lava_flow: true,
                ..crate::world::Processes::default()
            },
        );
        for _ in 0..TICKS_PER_DAY * 120 {
            world.step();
            if world.lava().unwrap().moved_kg() > 10.0 {
                break;
            }
        }
        let field = world.lava().unwrap();
        assert!(field.moved_kg() > 10.0);
        assert!(field.cells().iter().any(|cell| {
            cell.temperature()
                .is_some_and(|t| t > crate::magma::SOLIDUS_K)
        }));
        let mut split = decode(&encode(world.state())).unwrap();
        for _ in 0..197 {
            world.step();
            split.step();
        }
        assert_eq!(encode(world.state()), encode(split.state()));
        assert!(decode(&encode(split.state())).is_ok());
        let volcano = split.volcanism().unwrap();
        let lava = split.lava().unwrap();
        let source = volcano.magma.extruded;
        assert!((lava.mass_kg() - source.rock_kg).abs() < 1e-8 * source.rock_kg);
        assert!((lava.closed_heat_j() - source.heat_j).abs() < 1e-8 * source.heat_j);
        assert!(
            split
                .terrain()
                .iter()
                .enumerate()
                .any(|(cell, tile)| cell != volcano.vent && tile.lava_height > 0.0)
        );
    }

    #[test]
    fn pressure_driven_magma_builds_relief_and_releases_conserved_co2() {
        let processes = crate::world::Processes {
            geomorphology: true,
            volcanism: true,
            ..crate::world::Processes::default()
        };
        let mut world = World::with_processes(42, false, processes);
        let site = world.state.volcanism.as_mut().unwrap();
        let mut geometry = site.magma.geometry;
        geometry.melt_storage_m3 = 110_000.0;
        site.magma = Magma::new(
            geometry,
            site.founding_rock_kg,
            site.founding_volatile_kg,
            1_180.0,
        )
        .unwrap();
        site.founding_heat_j = site.magma.tracked_heat_j();
        site.heat_input_w = 600e6;
        for _ in 0..300 {
            world.step();
        }

        let mut restarted = decode(&encode(world.state())).unwrap();
        for _ in 0..1100 {
            world.step();
            restarted.step();
        }
        let volcano = restarted.volcanism().unwrap();
        assert!(volcano.extrusion_steps > 0);
        assert!(restarted.terrain()[volcano.vent].lava_height > 0.0);
        let gas = restarted.atmosphere().unwrap();
        let chemical = gas.inventory()[2] - gas.founding_inventory()[2];
        assert!((chemical - volcano.atmospheric_co2_moles_per_m2()).abs() < 1e-5);
        assert_eq!(encode(restarted.state()), encode(world.state()));
        assert!(decode(&encode(restarted.state())).is_ok());
    }

    #[test]
    fn checkpoint_rejects_corruption_and_truncation() {
        let world = World::new(5, false);
        let bytes = encode(world.state());
        assert!(decode(&bytes[..bytes.len() - 4]).is_err());
        let mut corrupt = bytes;
        corrupt[100] ^= 1;
        assert!(
            decode(&corrupt)
                .err()
                .unwrap()
                .to_string()
                .contains("checksum")
        );
    }

    #[test]
    fn checkpoint_session_locks_writers_and_replaces_the_previous_save() {
        let directory =
            std::env::temp_dir().join(format!("genesis-session-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("watershed.genesis");
        let session = Session::open(&path).unwrap();
        assert_eq!(
            Session::open(&path).err().unwrap().kind(),
            io::ErrorKind::WouldBlock
        );
        let mut world = World::new(42, true);
        session.create(&world).unwrap();
        assert_eq!(load(&path).unwrap().tick(), 0);
        world.step();
        assert_eq!(
            session.create(&world).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(load(&path).unwrap().tick(), 0);
        session.save(&world).unwrap();
        assert_eq!(load(&path).unwrap().state(), world.state());
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;

            // A reader that omits FILE_SHARE_DELETE briefly blocks Windows replacement.
            let blocker = OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&path)
                .unwrap();
            let release = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(80));
                drop(blocker);
            });
            world.step();
            session.save(&world).unwrap();
            release.join().unwrap();
            assert_eq!(load(&path).unwrap().state(), world.state());
        }
        drop(session);
        assert!(Session::open(&path).is_ok());
        fs::remove_file(&path).unwrap();
        fs::remove_file(sidecar(&path, ".lock")).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
