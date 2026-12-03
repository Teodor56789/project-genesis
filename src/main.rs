mod cpu;
mod host;
mod inspect;
mod overview;

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use genesis_engine::atmosphere::FoundingAir;
use genesis_engine::checkpoint::{self, Session};
use genesis_engine::heat::RainDropDiameter;
use genesis_engine::world::{InsetChannelWidth, Processes, World};
use inspect::describe;

const MIB: u64 = 1024 * 1024;
const DEFAULT_BUSY_CPU_PERCENT: u8 = 10;
const HELP: &str = "Genesis Engine, headless watershed
  genesis-engine --version
  genesis-engine new <checkpoint> [--seed N] [--no-life] [--nutrients] [--geomorphology] [--atmosphere] [--tectonics] [--volcanism] [--lava-flow] [--seasons] [--landslides] [--vegetation] [--tides] [--thermal] [--ice] [--greenhouse] [--karst] [--thermal-wind] [run options]
  genesis-engine resume <checkpoint> [run options]
  genesis-engine inspect <checkpoint> [--map [water|salt|cave|life|terrain|plants|heat|ice|snow] | --csv | --budget | --cell-series TICKS STEP X Y [X Y ...] | --flow-series DAYS east|south CUT FIRST LAST | --events | --basins | --basin-changes <later-checkpoint> | --html <new-file>]
  genesis-engine inspect <checkpoint> --water-series DAYS [MIN_X MIN_Y MAX_X MAX_Y]
  genesis-engine inspect <checkpoint> --ground-series DAYS [MIN_X MIN_Y MAX_X MAX_Y]
  genesis-engine inspect <checkpoint> --snowmelt-series DAYS MIN_X MIN_Y MAX_X MAX_Y
  genesis-engine inspect <checkpoint> --precipitation-trace-series DAYS START_TICK END_TICK rain|snow|both MIN_X MIN_Y MAX_X MAX_Y
  genesis-engine inspect <checkpoint> --wet-path-series TICKS STEP START_X START_Y END_X END_Y
  genesis-engine inspect <checkpoint> --life-series TICKS STEP
  genesis-engine inspect <checkpoint> --spring-series TICKS STEP
  genesis-engine inspect <checkpoint> --events [DAYS]
  genesis-engine inspect <checkpoint> --fresh-route START_X START_Y END_X END_Y
  genesis-engine inspect <checkpoint> --bank-series DAYS
  genesis-engine watch <checkpoint> [water|salt|cave|life|terrain|plants|heat|ice|snow]
  genesis-engine pause <checkpoint>
  genesis-engine fork <source-checkpoint> <new-checkpoint>
  genesis-engine bench [run options] [--seed N] [--no-life] [--nutrients] [--geomorphology] [--atmosphere] [--tectonics] [--volcanism] [--lava-flow] [--seasons] [--landslides] [--vegetation] [--tides] [--thermal] [--ice] [--greenhouse] [--karst] [--thermal-wind]
  genesis-engine cpu <checkpoint> <busy|idle|auto>

Precipitation tracing tags water arriving from the upper air at absolute ground-arrival
ticks from START_TICK up to but excluding END_TICK.

Run options
  --ticks N         Additional ticks. Default is continuous, or 10000 for bench
  --cpu-percent N   Busy total Windows CPU percent, default 10
  --idle-cpu-percent N   Idle total Windows CPU percent, default 50
  --auto-idle-secs N     Enable Auto with this input-idle delay (default delay is 300 s)
  --memory-mib N    Checkpoint and pause at this process budget, default 1536 MiB
  --report-secs N   Status interval, default 10 seconds
  --save-secs N     Checkpoint interval, default 30 seconds (new/resume)
  --rate N          Maximum simulation ticks per wall-clock second, default as fast as budget allows
  --root-stability  Enable rooted vegetation and landslides with root cohesion (new/bench)
  --thermal-condensation  Use local temperature for condensation and return latent heat to air (new/bench)
  --upper-air       Add an experimental upper moisture layer and return flow (new/bench)
  --rain-recycling  Evaporate falling upper-layer rain into dry air (new/bench)
  --air-momentum    Use the experimental coarse pressure-driven winds (new/bench)
  --air-heat-transport  Move sensible heat with the coarse wind solver (new/bench)
  --air-gas-transport   Move dry gases with the wind and enable heat transport (new/bench)
  --air-circulation     Couple moisture lofting and upper return flow to lower winds (new/bench)
  --warm-clouds         Evolve upper-air temperature and suspended liquid water (new/bench)
  --cloud-shading       Let liquid clouds reflect sunlight before it reaches the ground (new/bench)
  --cloud-infrared      Exchange infrared energy between the sky, clouds and ground (new/bench)
  --regional-air        Mix coastal upper air with a tracked regional reservoir (new/bench)
  --erodible-deposits   Let newly deposited sediment erode faster under flowing water (new/bench)
  --seeded-terrain      Generate watershed terrain from --seed (new/bench)
  --tributary-terrain   Generate a second headwater valley joining the main river
  --estuary-terrain     Generate a tidal inlet extending inland from the coastal shelf
  --unconfined-groundwater  Fit lateral flow to local saturated thickness and conductivity
  --bank-seepage        Let groundwater emerge along exposed banks in lower cells
  --bank-storage        Also let high river stages recharge exposed banks
  --inset-channels       Use narrow upstream channel storage and flow (new/bench)
  --channel-width-m N   Set upstream inset channel width from 1 to 100 m (new/bench)
  --snowpack            Accumulate and melt snow from cold precipitation (new/bench)
  --snow-insulation     Slow heat exchange through ground snow cover (new/bench)
  --falling-snow        Form, melt and sublimate snow before it reaches the ground (new/bench)
  --finite-snow-flight  Limit snow exchange rates and let solid snow fall across ticks (new/bench)
  --snow-wind-drift     Carry snow in flight with horizontal wind (new/bench)
  --rain-wind-drift     Carry falling rain with horizontal wind (new/bench)
  --rain-drop-diameter-um N  Set a representative liquid drop diameter from 1000 to 2500 µm (new/bench)
  --rain-drop-spectrum  Use three representative raindrop sizes in each rain column (new/bench)
  --observe-precipitation  Save upper-air rain and snow arrivals from the last tick (new/bench)
  --soil-recharge       Hold infiltration in shallow soil before it reaches groundwater (new/bench)
  --frozen-soil         Freeze and thaw pore water and slow flow through icy soil (new/bench)
  --soil-root-uptake    Let vegetation draw water and nutrients from shallow soil (new/bench)
  --climate-offset-k N  Shift founding and background temperature by -40 to 40 K (new/bench)
  --paired-reproduction  Require compatible local partners for offspring (new/bench)
  --shared-channel-flow  Limit combined flow at inset branches and confluences (new/bench)
  --founding-air-pressure-pa N   Initial dry pressure with --atmosphere, default 100000
  --founding-o2-ppm N            Initial oxygen by mole, default 210000
  --founding-co2-ppm N           Initial carbon dioxide by mole, default 500
  --regional-air-humidity-percent N  Found exterior upper air at 0–100% humidity (default 50)
  --finite-rain-evaporation  Limit below-cloud evaporation by drop fall time
  --density-groundwater     Let salinity affect lateral groundwater pressure
  --seeded-aquifer          Vary aquifer depth across the seeded terrain
  --graded-sediment        Track fine and coarser soil as separate grain classes
  --plant-dispersal        Let rooted cover recolonize suitable neighboring ground

Press Ctrl+C in a foreground worker or use the pause command from a separate window.
";

fn main() {
    if let Err(err) = command(env::args_os().skip(1).collect())
        && err.kind() != io::ErrorKind::BrokenPipe
    {
        eprintln!("Genesis Engine: {err}");
        std::process::exit(1);
    }
}

fn command(args: Vec<OsString>) -> io::Result<()> {
    let mut args = args.into_iter();
    let mode = args.next();
    let mode = mode.as_deref().and_then(|mode| mode.to_str());
    match mode {
        None | Some("--help" | "-h" | "help") => io::stdout().lock().write_all(HELP.as_bytes()),
        Some("--version" | "-V") => writeln!(
            io::stdout().lock(),
            "genesis-engine {}",
            env!("CARGO_PKG_VERSION")
        ),
        Some("new" | "resume" | "bench") => {
            let mode = mode.expect("matched command");
            let destination = if mode == "bench" {
                None
            } else {
                Some(PathBuf::from(
                    args.next().ok_or_else(|| usage("checkpoint is required"))?,
                ))
            };
            let options = Options::read(mode, args)?;
            let session = destination.as_deref().map(Session::open).transpose()?;
            let world = if mode == "resume" {
                checkpoint::load(session.as_ref().expect("resume session").path())?
            } else {
                if let Some(save) = &session
                    && save.path().try_exists()?
                {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "checkpoint already exists. Use resume or choose a different path.",
                    ));
                }
                World::with_processes(options.seed, options.life, options.processes)
            };
            run(world, session, options, mode == "new")
        }
        Some("pause") => {
            let path = PathBuf::from(args.next().ok_or_else(|| usage("checkpoint is required"))?);
            if args.next().is_some() {
                return Err(usage("pause needs exactly one checkpoint"));
            }
            checkpoint::request_pause(&path)?;
            println!("Pause requested. The worker will save before exiting.");
            Ok(())
        }
        Some("fork") => {
            let source = PathBuf::from(
                args.next()
                    .ok_or_else(|| usage("source checkpoint is required"))?,
            );
            let destination = PathBuf::from(
                args.next()
                    .ok_or_else(|| usage("new checkpoint is required"))?,
            );
            if args.next().is_some() {
                return Err(usage(
                    "fork needs a source checkpoint and a new destination",
                ));
            }
            let world = checkpoint::load(&source)?;
            let branch = Session::open(&destination)?;
            branch.create(&world)?;
            println!(
                "Forked tick {} into {}.",
                world.tick(),
                branch.path().display()
            );
            Ok(())
        }
        Some("cpu") => {
            let checkpoint =
                PathBuf::from(args.next().ok_or_else(|| usage("checkpoint is required"))?);
            let mode = args
                .next()
                .and_then(|arg| arg.to_str().and_then(cpu::Mode::parse))
                .ok_or_else(|| usage("CPU mode must be busy, idle, or auto"))?;
            if args.next().is_some() {
                return Err(usage("provide one CPU mode"));
            }
            mode.save(&checkpoint)?;
            println!("CPU mode {mode:?} selected. A running worker will pick it up automatically.");
            Ok(())
        }
        Some("watch") => {
            let path = PathBuf::from(args.next().ok_or_else(|| usage("checkpoint is required"))?);
            inspect::watch(&path, args)
        }
        Some("inspect") => {
            let path = PathBuf::from(args.next().ok_or_else(|| usage("checkpoint is required"))?);
            inspect::command(&path, args)
        }
        _ => Err(usage("unknown command")),
    }
}

struct Options {
    ticks: Option<u64>,
    seed: u64,
    life: bool,
    processes: Processes,
    cpu: cpu::Policy,
    memory: u64,
    report: Duration,
    save: Duration,
    interval: Option<Duration>,
}

impl Options {
    fn read(mode: &str, mut args: impl Iterator<Item = OsString>) -> io::Result<Self> {
        let mut options = Self {
            ticks: (mode == "bench").then_some(10_000),
            seed: 42,
            life: true,
            processes: Processes::default(),
            cpu: cpu::Policy {
                busy: DEFAULT_BUSY_CPU_PERCENT,
                idle: 50,
                threshold: Duration::from_secs(300),
                startup: cpu::Mode::Busy,
            },
            memory: 1536 * MIB,
            report: Duration::from_secs(10),
            save: Duration::from_secs(30),
            interval: None,
        };
        let mut idle = None;
        let mut dry_pressure = None;
        let mut oxygen = None;
        let mut carbon_dioxide = None;
        while let Some(arg) = args.next() {
            let name = arg.to_str().ok_or_else(|| usage("invalid option name"))?;
            if name == "--no-life" && mode != "resume" {
                options.life = false;
                continue;
            }
            if name == "--nutrients" && mode != "resume" {
                options.processes.nutrients = true;
                continue;
            }
            if name == "--geomorphology" && mode != "resume" {
                options.processes.geomorphology = true;
                continue;
            }
            if name == "--graded-sediment" && mode != "resume" {
                options.processes.graded_sediment = true;
                continue;
            }
            if name == "--erodible-deposits" && mode != "resume" {
                options.processes.erodible_deposits = true;
                continue;
            }
            if name == "--seeded-terrain" && mode != "resume" {
                options.processes.seeded_terrain = true;
                continue;
            }
            if name == "--tributary-terrain" && mode != "resume" {
                options.processes.tributary_terrain = true;
                continue;
            }
            if name == "--estuary-terrain" && mode != "resume" {
                options.processes.estuary_terrain = true;
                continue;
            }
            if name == "--unconfined-groundwater" && mode != "resume" {
                options.processes.unconfined_groundwater = true;
                continue;
            }
            if name == "--density-groundwater" && mode != "resume" {
                options.processes.density_groundwater = true;
                continue;
            }
            if name == "--seeded-aquifer" && mode != "resume" {
                options.processes.seeded_aquifer = true;
                continue;
            }
            if name == "--bank-seepage" && mode != "resume" {
                options.processes.bank_seepage = true;
                continue;
            }
            if name == "--bank-storage" && mode != "resume" {
                options.processes.bank_storage = true;
                continue;
            }
            if name == "--inset-channels" && mode != "resume" {
                options.processes.inset_channels = true;
                continue;
            }
            if name == "--shared-channel-flow" && mode != "resume" {
                options.processes.shared_channel_flow = true;
                continue;
            }
            if name == "--atmosphere" && mode != "resume" {
                options.processes.atmosphere = Some(FoundingAir::default());
                continue;
            }
            if name == "--tectonics" && mode != "resume" {
                options.processes.tectonics = true;
                continue;
            }
            if name == "--volcanism" && mode != "resume" {
                options.processes.volcanism = true;
                continue;
            }
            if name == "--lava-flow" && mode != "resume" {
                options.processes.lava_flow = true;
                continue;
            }
            if name == "--seasons" && mode != "resume" {
                options.processes.seasons = true;
                continue;
            }
            if name == "--landslides" && mode != "resume" {
                options.processes.landslides = true;
                continue;
            }
            if name == "--root-stability" && mode != "resume" {
                options.processes.root_stability = true;
                continue;
            }
            if name == "--vegetation" && mode != "resume" {
                options.processes.vegetation = true;
                continue;
            }
            if name == "--plant-dispersal" && mode != "resume" {
                options.processes.plant_dispersal = true;
                continue;
            }
            if name == "--tides" && mode != "resume" {
                options.processes.tides = true;
                continue;
            }
            if name == "--thermal" && mode != "resume" {
                options.processes.thermal = true;
                continue;
            }
            if name == "--thermal-condensation" && mode != "resume" {
                options.processes.thermal_condensation = true;
                continue;
            }
            if name == "--upper-air" && mode != "resume" {
                options.processes.upper_air = true;
                continue;
            }
            if name == "--observe-precipitation" && mode != "resume" {
                options.processes.observe_precipitation = true;
                continue;
            }
            if name == "--rain-recycling" && mode != "resume" {
                options.processes.rain_recycling = true;
                continue;
            }
            if name == "--finite-rain-evaporation" && mode != "resume" {
                options.processes.finite_rain_evaporation = true;
                continue;
            }
            if name == "--ice" && mode != "resume" {
                options.processes.ice = true;
                continue;
            }
            if name == "--snowpack" && mode != "resume" {
                options.processes.snowpack = true;
                continue;
            }
            if name == "--snow-insulation" && mode != "resume" {
                options.processes.snow_insulation = true;
                continue;
            }
            if name == "--falling-snow" && mode != "resume" {
                options.processes.falling_snow = true;
                continue;
            }
            if name == "--finite-snow-flight" && mode != "resume" {
                options.processes.finite_snow_flight = true;
                continue;
            }
            if name == "--snow-wind-drift" && mode != "resume" {
                options.processes.snow_wind_drift = true;
                continue;
            }
            if name == "--rain-wind-drift" && mode != "resume" {
                options.processes.rain_wind_drift = true;
                continue;
            }
            if name == "--rain-drop-spectrum" && mode != "resume" {
                options.processes.rain_drop_spectrum = true;
                continue;
            }
            if name == "--soil-recharge" && mode != "resume" {
                options.processes.soil_recharge = true;
                continue;
            }
            if name == "--frozen-soil" && mode != "resume" {
                options.processes.frozen_soil = true;
                continue;
            }
            if name == "--soil-root-uptake" && mode != "resume" {
                options.processes.soil_root_uptake = true;
                continue;
            }
            if name == "--paired-reproduction" && mode != "resume" {
                options.processes.paired_reproduction = true;
                continue;
            }
            if name == "--greenhouse" && mode != "resume" {
                options.processes.greenhouse = true;
                continue;
            }
            if name == "--karst" && mode != "resume" {
                options.processes.karst = true;
                continue;
            }
            if name == "--thermal-wind" && mode != "resume" {
                options.processes.weather = true;
                continue;
            }
            if name == "--air-momentum" && mode != "resume" {
                options.processes.air_momentum = true;
                continue;
            }
            if name == "--air-heat-transport" && mode != "resume" {
                options.processes.air_heat_transport = true;
                continue;
            }
            if name == "--air-gas-transport" && mode != "resume" {
                options.processes.air_gas_transport = true;
                continue;
            }
            if name == "--air-circulation" && mode != "resume" {
                options.processes.air_circulation = true;
                continue;
            }
            if name == "--warm-clouds" && mode != "resume" {
                options.processes.warm_clouds = true;
                continue;
            }
            if name == "--cloud-shading" && mode != "resume" {
                options.processes.cloud_shading = true;
                continue;
            }
            if name == "--cloud-infrared" && mode != "resume" {
                options.processes.cloud_infrared = true;
                continue;
            }
            if name == "--regional-air" && mode != "resume" {
                options.processes.regional_air = true;
                continue;
            }
            if name == "--climate-offset-k" && mode != "resume" {
                options.processes.background_temperature_offset_k = args
                    .next()
                    .and_then(|arg| arg.to_str()?.parse::<i8>().ok())
                    .filter(|offset| (-40..=40).contains(offset))
                    .ok_or_else(|| usage("climate offset must be between -40 and 40 kelvin"))?;
                continue;
            }
            let value = args
                .next()
                .and_then(|arg| arg.to_str()?.parse::<u64>().ok())
                .ok_or_else(|| usage(&format!("{name} needs a nonnegative integer")))?;
            match name {
                "--founding-air-pressure-pa"
                    if mode != "resume" && (1..=u32::MAX as u64).contains(&value) =>
                {
                    dry_pressure = Some(value as u32)
                }
                "--founding-o2-ppm" if mode != "resume" && value <= 1_000_000 => {
                    oxygen = Some(value as u32)
                }
                "--founding-co2-ppm" if mode != "resume" && value <= 1_000_000 => {
                    carbon_dioxide = Some(value as u32)
                }
                "--regional-air-humidity-percent" if mode != "resume" && value <= 100 => {
                    options.processes.regional_air_humidity_percent = Some(value as u8);
                }
                "--ticks" => options.ticks = Some(value),
                "--rain-drop-diameter-um" if mode != "resume" => {
                    options.processes.rain_drop_diameter =
                        Some(RainDropDiameter::new(value).ok_or_else(|| {
                            usage("rain drop diameter must be between 1000 and 2500 micrometres")
                        })?);
                }
                "--channel-width-m" if mode != "resume" => {
                    options.processes.channel_width =
                        Some(InsetChannelWidth::new(value).ok_or_else(|| {
                            usage("channel width must be between 1 and 100 metres")
                        })?);
                }
                "--seed" if mode != "resume" => options.seed = value,
                "--cpu-percent" if (1..=100).contains(&value) => options.cpu.busy = value as u8,
                "--idle-cpu-percent" if (1..=100).contains(&value) => idle = Some(value as u8),
                "--auto-idle-secs" if (1..=86400).contains(&value) => {
                    options.cpu.threshold = Duration::from_secs(value);
                    options.cpu.startup = cpu::Mode::Auto;
                }
                "--memory-mib" if (1..=1_048_576).contains(&value) => options.memory = value * MIB,
                "--report-secs" if value > 0 => options.report = Duration::from_secs(value),
                "--save-secs" if mode != "bench" && value > 0 => {
                    options.save = Duration::from_secs(value)
                }
                "--rate" if (1..=1_000_000).contains(&value) => {
                    options.interval = Some(Duration::from_secs_f64(1.0 / value as f64))
                }
                _ => return Err(usage(&format!("invalid option or value: {name} {value}"))),
            }
        }
        options.cpu.idle = idle.unwrap_or_else(|| options.cpu.idle.max(options.cpu.busy));
        if options.cpu.idle < options.cpu.busy {
            return Err(usage("idle CPU target must be at least the busy target"));
        }
        if dry_pressure.is_some() || oxygen.is_some() || carbon_dioxide.is_some() {
            if options.processes.atmosphere.is_none()
                && !options.processes.volcanism
                && !options.processes.vegetation
                && !options.processes.soil_root_uptake
                && !options.processes.plant_dispersal
                && !options.processes.root_stability
                && !options.processes.lava_flow
                && !options.processes.greenhouse
                && !options.processes.karst
                && !options.processes.air_gas_transport
                && !options.processes.air_circulation
                && !options.processes.warm_clouds
                && !options.processes.falling_snow
                && !options.processes.finite_snow_flight
                && !options.processes.snow_wind_drift
                && !options.processes.rain_wind_drift
                && !options.processes.cloud_shading
                && !options.processes.cloud_infrared
                && !options.processes.regional_air
                && options.processes.regional_air_humidity_percent.is_none()
            {
                return Err(usage(
                    "founding air settings require --atmosphere, --greenhouse, --volcanism, --lava-flow, --karst, --vegetation, --root-stability, --air-gas-transport, --air-circulation, --warm-clouds, --falling-snow, --finite-snow-flight, --cloud-shading, --cloud-infrared, or --regional-air",
                ));
            }
            let founding = FoundingAir::new(
                dry_pressure.unwrap_or(FoundingAir::REFERENCE_PRESSURE_PA),
                oxygen.unwrap_or(FoundingAir::REFERENCE_O2_PPM),
                carbon_dioxide.unwrap_or(FoundingAir::REFERENCE_CO2_PPM),
            )
            .ok_or_else(|| usage("oxygen and carbon dioxide must total at most one million ppm"))?;
            options.processes.atmosphere = Some(founding);
        }
        if options.processes.rain_drop_spectrum && options.processes.rain_drop_diameter.is_some() {
            return Err(usage(
                "choose either --rain-drop-spectrum or --rain-drop-diameter-um",
            ));
        }
        Ok(options)
    }
}

fn run(
    mut world: World,
    session: Option<Session>,
    options: Options,
    fresh: bool,
) -> io::Result<()> {
    let start_tick = world.tick();
    let end_tick = options
        .ticks
        .map(|ticks| {
            start_tick
                .checked_add(ticks)
                .ok_or_else(|| usage("tick target would overflow"))
        })
        .transpose()?
        .unwrap_or(u64::MAX);
    let pause = session
        .as_ref()
        .map(|session| checkpoint::sidecar(session.path(), ".pause"));
    let mut control = cpu::Control::new(session.as_ref().map(Session::path), options.cpu);
    let mut host = host::Background::start(options.cpu.busy)?;
    let sample = host.sample()?;
    let mut profile = control.refresh(sample.cpu);
    if profile.percent != options.cpu.busy {
        host.set_cpu_limit(profile.percent, sample);
    }
    println!(
        "{} across {} logical CPUs. Memory budget {} MiB.",
        host.policy,
        host.logical_cpus,
        options.memory / MIB
    );
    profile.report();
    if let Some(session) = &session {
        println!("Checkpoint {}", session.path().display());
        if fresh {
            session.create(&world)?;
        }
    }
    let mut saved = Instant::now();
    let mut reported = Instant::now();
    let mut checked_controls = Instant::now();
    let mut pause_file = pause_requested(pause.as_deref())?;

    let reason = loop {
        let sample = host.sample()?;
        if sample.working_set.max(sample.private_commit) >= options.memory {
            break "paused at memory budget";
        }
        if checked_controls.elapsed() >= Duration::from_millis(200) {
            pause_file = pause_requested(pause.as_deref())?;
            let next = control.refresh(sample.cpu);
            if next != profile {
                if next.percent != profile.percent {
                    host.set_cpu_limit(next.percent, sample);
                }
                next.report();
                profile = next;
            }
            checked_controls = Instant::now();
        }
        if host::stop_requested() || pause_file {
            break "paused by request";
        }
        if world.tick() == end_tick {
            break "tick target reached";
        }
        if let Some(session) = &session
            && saved.elapsed() >= options.save
        {
            session.save(&world)?;
            saved = Instant::now();
        }
        if reported.elapsed() >= options.report {
            print_measurement(&world, start_tick, &host, sample);
            reported = Instant::now();
        }

        let started = Instant::now();
        world.step();
        host.pace(sample);
        if let Some(interval) = options.interval {
            std::thread::sleep(interval.saturating_sub(started.elapsed()));
        }
    };

    if let Some(session) = &session {
        session.save(&world)?;
        if pause_file && let Some(path) = pause {
            match fs::remove_file(path) {
                Ok(()) => (),
                Err(err) if err.kind() == io::ErrorKind::NotFound => (),
                Err(err) => return Err(err),
            }
        }
        println!("Run {reason}. Saved tick {}.", world.tick());
    } else {
        println!("Benchmark {reason}.");
    }
    print_measurement(&world, start_tick, &host, host.sample()?);
    describe(&world);
    Ok(())
}

fn pause_requested(path: Option<&Path>) -> io::Result<bool> {
    path.map_or(Ok(false), |path| match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pause marker must be a regular file",
        )),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    })
}

fn print_measurement(
    world: &World,
    start_tick: u64,
    host: &host::Background,
    sample: host::Sample,
) {
    let elapsed = host.elapsed().as_secs_f64().max(f64::EPSILON);
    let cpu = if elapsed < 0.25 {
        "CPU sample pending".to_owned()
    } else {
        format!("{:.2}% total CPU", host.average_cpu(sample))
    };
    println!(
        "Tick {} | {:.2} s | {:.1} ticks/s | {cpu} | {:.2} MiB working set ({:.2} MiB peak) | {:.2} MiB private commit | {} organisms",
        world.tick(),
        elapsed,
        (world.tick() - start_tick) as f64 / elapsed,
        sample.working_set as f64 / MIB as f64,
        sample.working_set_peak as f64 / MIB as f64,
        sample.private_commit as f64 / MIB as f64,
        world.population().len()
    );
}

fn usage(message: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{message}. Run with --help for usage."),
    )
}
