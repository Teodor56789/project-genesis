use std::collections::BinaryHeap;
use std::ffi::OsString;
use std::io::{self, BufWriter, Write};
use std::ops::RangeInclusive;
use std::path::Path;
use std::thread;
use std::time::Duration;

use genesis_engine::atmosphere::GAS_NAMES;
use genesis_engine::basins;
use genesis_engine::checkpoint;
use genesis_engine::meltwater::{MeltwaterTrace, PrecipitationPhase, TraceStore};
use genesis_engine::world::{
    CAVE, CELL_METRES, CellBudget, FLUX_NAMES, GROUND, HEIGHT, LifeEvent, MINUTES_PER_TICK, Region,
    SPRING_OUTLET, SURFACE, TICKS_PER_DAY, WET, WIDTH, Water, World, gravity, index,
};

use crate::{DEFAULT_BUSY_CPU_PERCENT, host, usage};

const FRESH_SALINITY_LIMIT: f64 = 0.5;

struct PrecipitationTraceEvent {
    start_tick: u64,
    end_tick: u64,
    phase: PrecipitationPhase,
}

impl PrecipitationTraceEvent {
    fn read(args: &mut impl Iterator<Item = OsString>) -> io::Result<Self> {
        let mut read_tick = |name| {
            args.next()
                .and_then(|value| value.to_str()?.parse::<u64>().ok())
                .ok_or_else(|| {
                    usage(&format!(
                        "--precipitation-trace-series needs an absolute {name}"
                    ))
                })
        };
        let start_tick = read_tick("START_TICK")?;
        let end_tick = read_tick("END_TICK")?;
        if start_tick >= end_tick {
            return Err(usage("precipitation trace needs START_TICK < END_TICK"));
        }
        let phase = match args.next().as_deref().and_then(|value| value.to_str()) {
            Some("rain") => PrecipitationPhase::Rain,
            Some("snow") => PrecipitationPhase::Snow,
            Some("both") => PrecipitationPhase::Both,
            _ => {
                return Err(usage(
                    "precipitation trace phase must be rain, snow, or both",
                ));
            }
        };
        Ok(Self {
            start_tick,
            end_tick,
            phase,
        })
    }

    fn phase_name(&self) -> &'static str {
        match self.phase {
            PrecipitationPhase::Rain => "rain",
            PrecipitationPhase::Snow => "snow",
            PrecipitationPhase::Both => "both",
        }
    }
}

fn read_station(
    x: Option<OsString>,
    y: Option<OsString>,
    format: &str,
) -> io::Result<(usize, usize)> {
    let coordinate = |arg: Option<OsString>, limit| {
        arg.and_then(|value| value.to_str()?.parse::<usize>().ok())
            .filter(|&value| value < limit)
            .ok_or_else(|| usage(&format!("{format} needs complete, in-grid X Y coordinates")))
    };
    Ok((coordinate(x, WIDTH)?, coordinate(y, HEIGHT)?))
}

pub fn command(path: &Path, mut args: impl Iterator<Item = OsString>) -> io::Result<()> {
    let format = args.next();
    let format = format
        .as_deref()
        .map(|value| value.to_str().unwrap_or_default());
    if format == Some("--html") {
        let destination = args
            .next()
            .ok_or_else(|| usage("--html needs a new output file"))?;
        if args.next().is_some() {
            return Err(usage("too many inspect arguments"));
        }
        return crate::overview::export(&checkpoint::load(path)?, Path::new(&destination));
    }
    if format == Some("--basin-changes") {
        let later = args
            .next()
            .ok_or_else(|| usage("--basin-changes needs a later checkpoint"))?;
        if args.next().is_some() {
            return Err(usage("too many inspect arguments"));
        }
        return basin_changes_csv(
            &checkpoint::load(path)?,
            &checkpoint::load(Path::new(&later))?,
        );
    }
    if format == Some("--events") {
        let days = match args.next() {
            None => 1,
            Some(arg) => arg
                .to_str()
                .and_then(|text| text.parse::<u64>().ok())
                .filter(|days| *days > 0)
                .ok_or_else(|| usage("--events needs a positive number of days"))?,
        };
        if args.next().is_some() {
            return Err(usage("--events accepts at most one day count"));
        }
        return events_csv(checkpoint::load(path)?, days);
    }
    if let Some(format @ "--fresh-route") = format {
        let start = read_station(args.next(), args.next(), format)?;
        let end = read_station(args.next(), args.next(), format)?;
        if args.next().is_some() {
            return Err(usage("--fresh-route expects exactly two X Y stations"));
        }
        return fresh_route_csv(&checkpoint::load(path)?, start, end);
    }
    if let Some(
        format @ ("--cell-series" | "--wet-path-series" | "--life-series" | "--spring-series"),
    ) = format
    {
        let positive = |arg: Option<OsString>| {
            arg.and_then(|value| value.to_str()?.parse::<u64>().ok())
                .filter(|&value| value > 0)
        };
        let ticks = positive(args.next())
            .ok_or_else(|| usage(&format!("{format} needs positive TICKS")))?;
        let stride =
            positive(args.next()).ok_or_else(|| usage(&format!("{format} needs positive STEP")))?;
        if matches!(format, "--life-series" | "--spring-series") {
            if args.next().is_some() {
                return Err(usage(&format!("{format} expects TICKS and STEP only")));
            }
            let world = checkpoint::load(path)?;
            if format == "--spring-series" {
                return spring_series_csv(world, ticks, stride);
            }
            return life_series_csv(world, ticks, stride);
        }
        let mut stations = Vec::new();
        while let Some(x) = args.next() {
            stations.push(read_station(Some(x), args.next(), format)?);
        }
        if stations.is_empty() {
            return Err(usage(&format!("{format} needs at least one X Y station")));
        }
        if format == "--wet-path-series" {
            let [start, end] = stations.as_slice() else {
                return Err(usage("--wet-path-series expects exactly two X Y stations"));
            };
            return wet_path_series_csv(checkpoint::load(path)?, ticks, stride, *start, *end);
        }
        return cell_series_csv(checkpoint::load(path)?, ticks, stride, &stations);
    }
    if let Some(
        format @ ("--water-series"
        | "--ground-series"
        | "--snowmelt-series"
        | "--precipitation-trace-series"
        | "--flow-series"
        | "--bank-series"),
    ) = format
    {
        let days = args
            .next()
            .and_then(|arg| arg.to_str()?.parse::<u64>().ok())
            .filter(|&days| days > 0)
            .ok_or_else(|| usage(&format!("{format} needs a positive number of days")))?;
        let section = if format == "--flow-series" {
            Some(FlowSection::read(&mut args)?)
        } else {
            None
        };
        let precipitation = if format == "--precipitation-trace-series" {
            Some(PrecipitationTraceEvent::read(&mut args)?)
        } else {
            None
        };
        let first_x = match format {
            "--snowmelt-series" | "--precipitation-trace-series" => {
                Some(args.next().ok_or_else(|| {
                    usage(&format!(
                        "{format} needs source bounds MIN_X MIN_Y MAX_X MAX_Y"
                    ))
                })?)
            }
            "--water-series" | "--ground-series" => args.next(),
            _ => None,
        };
        let (x, y) = if let Some(first_x) = first_x {
            let (min_x, min_y) = read_station(Some(first_x), args.next(), format)?;
            let (max_x, max_y) = read_station(args.next(), args.next(), format)?;
            if min_x > max_x || min_y > max_y {
                return Err(usage(&format!(
                    "{format} bounds must be in increasing order"
                )));
            }
            (min_x..=max_x, min_y..=max_y)
        } else {
            (0..=WIDTH - 1, 0..=HEIGHT - 1)
        };
        if args.next().is_some() {
            return Err(usage("too many inspect arguments"));
        }
        let world = checkpoint::load(path)?;
        return match section {
            Some(section) => flow_series_csv(world, days, section),
            None if format == "--bank-series" => bank_series_csv(world, days),
            None if format == "--ground-series" => ground_series_csv(world, days, x, y),
            None if matches!(format, "--snowmelt-series" | "--precipitation-trace-series") => {
                water_trace_series_csv(world, days, x, y, precipitation)
            }
            None => water_series_csv(world, days, x, y),
        };
    }
    let layer = match format {
        None | Some("--csv" | "--budget" | "--basins") => None,
        Some("--map") => Some(Layer::read(args.next())?.unwrap_or(Layer::Water)),
        _ => {
            return Err(usage(
                "inspect accepts --map, --csv, --budget, --cell-series, --life-series, --spring-series, --wet-path-series, --fresh-route, --water-series, --ground-series, --snowmelt-series, --precipitation-trace-series, --flow-series, --bank-series, --events, --basins, --basin-changes, or --html",
            ));
        }
    };
    if args.next().is_some() {
        return Err(usage("too many inspect arguments"));
    }

    let world = checkpoint::load(path)?;
    match format {
        Some("--csv") => return csv(&world),
        Some("--budget") => return budget_csv(world),
        Some("--basins") => return basins_csv(&world),
        _ => (),
    }
    describe(&world);
    if let Some(layer) = layer {
        map(&world, layer, &mut io::stdout().lock())?;
    }
    Ok(())
}

pub fn watch(path: &Path, mut args: impl Iterator<Item = OsString>) -> io::Result<()> {
    let layer = Layer::read(args.next())?;
    if args.next().is_some() {
        return Err(usage("watch accepts one map layer"));
    }

    let mut previous_tick = None;
    let mut previous_ruptures = None;
    let mut out = BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "Watching {}. Checkpoint updates appear here. Ctrl+C closes the view.",
        path.display()
    )?;
    loop {
        let world = checkpoint::load(path)?;
        let tick = world.tick();
        if previous_tick != Some(tick) {
            writeln!(
                out,
                "Tick {tick} | day {} | light {:.3} | population {} | births {} | deaths {} | mutated offspring {}",
                tick / TICKS_PER_DAY,
                world.light(),
                world.population().len(),
                world.births(),
                world.deaths(),
                world.mutations()
            )?;
            if let Some(crust) = world.crust()
                && previous_ruptures != Some(crust.rupture_count)
            {
                if crust.rupture_count > 0 {
                    writeln!(
                        out,
                        "Fault ruptures {} | last rupture tick {}",
                        crust.rupture_count, crust.last_rupture_tick
                    )?;
                }
                previous_ruptures = Some(crust.rupture_count);
            }
            if let Some(layer) = layer {
                map(&world, layer, &mut out)?;
            }
            out.flush()?;
            previous_tick = Some(tick);
        }
        thread::sleep(Duration::from_secs(1));
    }
}

#[derive(Clone, Copy)]
enum Layer {
    Water,
    Salt,
    Cave,
    Life,
    Terrain,
    Plants,
    Heat,
    Ice,
    Snow,
}

impl Layer {
    fn read(arg: Option<OsString>) -> io::Result<Option<Self>> {
        let arg = arg
            .as_deref()
            .map(|value| value.to_str().unwrap_or_default());
        match arg {
            None => Ok(None),
            Some("water") => Ok(Some(Self::Water)),
            Some("salt") => Ok(Some(Self::Salt)),
            Some("cave") => Ok(Some(Self::Cave)),
            Some("life") => Ok(Some(Self::Life)),
            Some("terrain") => Ok(Some(Self::Terrain)),
            Some("plants") => Ok(Some(Self::Plants)),
            Some("heat") => Ok(Some(Self::Heat)),
            Some("ice") => Ok(Some(Self::Ice)),
            Some("snow") => Ok(Some(Self::Snow)),
            _ => Err(usage(
                "map layer must be water, salt, cave, life, terrain, plants, heat, ice, or snow",
            )),
        }
    }
}

fn map(world: &World, layer: Layer, out: &mut impl Write) -> io::Result<()> {
    let vegetation = world.vegetation();
    let heat = world.heat();
    let ice = world.ice();
    let snow = world.snow();
    let legend = match layer {
        Layer::Water => "Water    . dry   : wet land   r river   L lake   ~ coast",
        Layer::Salt => "Salinity . dry   f <0.5   b 0.5–25   s 25–40   ! ≥40 kg/m³",
        Layer::Cave => {
            "Cave     . rock   o dry void   ~ free water   # pressurized   + spring outlet"
        }
        Layer::Life => "Life     . empty   f optimum <0.5   b 0.5–25   s ≥25 kg/m³",
        Layer::Terrain => {
            "Terrain  v down ≥1 m   - down ≥1 cm   . unchanged within 1 cm   + up ≥1 cm   ^ up ≥1 m"
        }
        Layer::Plants if vegetation.is_none() => {
            return writeln!(out, "Vegetation is inactive in this checkpoint.");
        }
        Layer::Plants => "Plants   . <0.5%   : 0.5–10%   + 10–30%   # ≥30% cover",
        Layer::Heat if heat.is_none() => {
            return writeln!(out, "Heat is inactive in this checkpoint.");
        }
        Layer::Heat => "Heat     * <0°C   1 0–10°C   2 10–20°C   3 20–30°C   4 ≥30°C surface",
        Layer::Ice if ice.is_none() => return writeln!(out, "Ice is inactive in this checkpoint."),
        Layer::Ice => "Ice      . <0.1 mm   : 0.1–1 mm   + 1–10 mm   # ≥10 mm water equivalent",
        Layer::Snow if snow.is_none() => {
            return writeln!(out, "Snow is inactive in this checkpoint.");
        }
        Layer::Snow => "Snow     . <0.1 mm   : 0.1–1 mm   + 1–10 mm   # ≥10 mm water equivalent",
    };
    writeln!(out, "{legend}")?;
    let mut life = [None; WIDTH * HEIGHT];
    for organism in world.population() {
        life[organism.cell] = Some(organism.genome.salt_optimum);
    }
    for y in 0..HEIGHT {
        let row: String = (0..WIDTH)
            .map(|x| {
                let i = index(x, y);
                let tile = world.terrain()[i];
                let surface = world.water()[i][SURFACE];
                match layer {
                    Layer::Water if tile.surface_depth(surface.depth) < WET => '.',
                    Layer::Water => match tile.region {
                        Region::Hills => ':',
                        Region::River => 'r',
                        Region::Lake => 'L',
                        Region::Coast => '~',
                    },
                    Layer::Salt if tile.surface_depth(surface.depth) < WET => '.',
                    Layer::Salt => {
                        let salinity = surface.salinity();
                        if salinity >= 40.0 {
                            '!'
                        } else {
                            salt_symbol(salinity)
                        }
                    }
                    Layer::Cave if i == SPRING_OUTLET => '+',
                    Layer::Cave => match tile.cave_roof {
                        None => '.',
                        Some(_) if world.water()[i][CAVE].depth == 0.0 => 'o',
                        Some(roof)
                            if tile
                                .cave_head(world.water()[i][CAVE].depth)
                                .unwrap_or_default()
                                > roof =>
                        {
                            '#'
                        }
                        Some(_) => '~',
                    },
                    Layer::Life => life[i].map_or('.', salt_symbol),
                    Layer::Terrain => {
                        let change = tile.bed - tile.founding_bed;
                        if change <= -1.0 {
                            'v'
                        } else if change <= -0.01 {
                            '-'
                        } else if change >= 1.0 {
                            '^'
                        } else if change >= 0.01 {
                            '+'
                        } else {
                            '.'
                        }
                    }
                    Layer::Plants => band_symbol(
                        vegetation.expect("active vegetation layer").cells()[i].cover(),
                        [0.005, 0.10, 0.30],
                        ['.', ':', '+', '#'],
                    ),
                    Layer::Heat => {
                        let temperature = heat.expect("active heat layer").columns()[i].soil_k()[0];
                        if temperature >= 303.15 {
                            '4'
                        } else {
                            band_symbol(temperature, [273.15, 283.15, 293.15], ['*', '1', '2', '3'])
                        }
                    }
                    Layer::Ice => band_symbol(
                        ice.expect("active ice layer").depth(i),
                        [0.0001, 0.001, 0.01],
                        ['.', ':', '+', '#'],
                    ),
                    Layer::Snow => band_symbol(
                        snow.expect("active snow layer").depth(i),
                        [0.0001, 0.001, 0.01],
                        ['.', ':', '+', '#'],
                    ),
                }
            })
            .collect();
        writeln!(out, "{row}")?;
    }
    Ok(())
}

fn band_symbol(value: f64, cuts: [f64; 3], symbols: [char; 4]) -> char {
    symbols[cuts.partition_point(|&cut| value >= cut)]
}

fn salt_symbol(value: f64) -> char {
    if value < 0.5 {
        'f'
    } else if value < 25.0 {
        'b'
    } else {
        's'
    }
}

pub fn describe(world: &World) {
    let area = CELL_METRES.powi(2);
    let inventory = world.inventory();
    let initial = world.initial_inventory();
    println!(
        "Watershed {WIDTH} × {HEIGHT}, {:.0} m cells, {:.3} m/s² gravity, {MINUTES_PER_TICK} min/tick.",
        CELL_METRES,
        gravity()
    );
    if let Some(seed) = world.terrain_seed() {
        println!("Seeded terrain | seed {seed}");
    }
    if world.has_tributary_terrain() {
        println!("Terrain includes a second headwater valley upstream of the lake.");
    }
    if world.has_estuary_terrain() {
        println!("Terrain includes an inland coastal inlet connected to the eastern shelf.");
    }
    if world.has_unconfined_groundwater() {
        println!(
            "Groundwater | lateral flow responds to saturated thickness and local conductivity"
        );
    }
    if world.has_density_groundwater() {
        println!("Groundwater pressure along aquifer faces responds to salinity.");
    }
    if world.has_seeded_aquifer() {
        println!("Aquifer thickness varies across the seeded terrain.");
    }
    if world.has_bank_storage() {
        println!("Groundwater and surface water exchange across exposed banks as levels change.");
    } else if world.has_bank_seepage() {
        println!("Groundwater can emerge across exposed banks into lower surface cells.");
    }
    if let Some(width) = world.inset_channel_width() {
        println!(
            "Upstream river cells use {} m inset channels and hydraulic depth.",
            width.metres()
        );
    }
    if world.has_shared_channel_flow() {
        println!("Inset channel branches and confluences share flow limits.");
    }
    if world.has_paired_reproduction() {
        println!("Reproduction requires two compatible nearby adults.");
    }
    println!(
        "Day {} | light {:.3} | population {} | births {} | deaths {} | mutated offspring {} | highest living generation {}",
        world.tick() / TICKS_PER_DAY,
        world.light(),
        world.population().len(),
        world.births(),
        world.deaths(),
        world.mutations(),
        world
            .population()
            .iter()
            .map(|organism| organism.generation)
            .max()
            .unwrap_or_default()
    );
    if world.has_seasons() {
        use genesis_engine::solar::{LATITUDE_DEGREES, YEAR_DAYS, daylight_hours, declination};
        println!(
            "Sun | {:.1}° N latitude | {:.2}° declination | {:.2} h daylight | day {:.2} of a {YEAR_DAYS}-day year",
            LATITUDE_DEGREES,
            declination(world.tick()).to_degrees(),
            daylight_hours(world.tick()),
            (world.tick() % genesis_engine::solar::YEAR_TICKS) as f64 / TICKS_PER_DAY as f64
        );
    }
    println!(
        "Water {:.3} m³ (drift {:+.3e} m³) | salt {:.3} kg (drift {:+.3e} kg)",
        inventory.depth * area,
        (inventory.depth - initial.depth) * area,
        inventory.salt * area,
        (inventory.salt - initial.salt) * area
    );
    if world.has_nutrient_cycle() {
        println!(
            "Nutrient {:.6} kg (drift {:+.3e} kg), {:.6} kg in living tissue",
            inventory.nutrient * area,
            (inventory.nutrient - initial.nutrient) * area,
            world
                .population()
                .iter()
                .map(|organism| organism.nutrient)
                .sum::<f64>()
                * area
        );
    }
    for (layer, name) in ["surface", "ground", "vapor", "cave"].iter().enumerate() {
        let store = world
            .water()
            .iter()
            .fold(Water::default(), |total, layers| Water {
                depth: total.depth + layers[layer].depth,
                salt: total.salt + layers[layer].salt,
                nutrient: total.nutrient + layers[layer].nutrient,
            });
        println!(
            "  {name:>8}  {:>14.3} m³  {:>14.3} kg salt",
            store.depth * area,
            store.salt * area
        );
    }
    if let Some(geo) = world.geomorphology() {
        let max_change = world
            .terrain()
            .iter()
            .map(|tile| (tile.bed - tile.founding_bed).abs())
            .fold(0.0, f64::max);
        println!(
            "Sediment {:.6} m³ | eroded {:.6} m³ | deposited {:.6} m³ | transported {:.6} m³ | maximum elevation change {:.6} m",
            geo.inventory() * area,
            geo.eroded * area,
            geo.deposited * area,
            geo.transported * area,
            max_change
        );
        if geo.has_erodible_deposits() {
            println!("Flow can scour newly accumulated sediment faster than founding soil.");
        }
        if geo.coarse_cells().is_some() {
            println!("Fine and coarse sediment settle and entrain separately.");
        }
    }
    if world
        .vegetation()
        .is_some_and(genesis_engine::canopy::CanopyField::has_dispersal)
    {
        println!("Rooted vegetation can spread into suitable neighboring cells.");
    }
    if world.has_thermal_condensation() {
        println!("Condensation uses lower-air temperature and returns latent heat to the air.");
    }
    if world.air_motion().is_some() {
        println!("Air motion | pressure-driven lower winds on the 800 m grid");
    }
    if world
        .air_motion()
        .is_some_and(|motion| motion.transports_heat())
    {
        println!("Air motion carries sensible heat as well as vapor.");
    }
    if world
        .air_motion()
        .is_some_and(|motion| motion.transports_dry_gases())
    {
        println!("Air motion carries nitrogen, oxygen, and carbon dioxide.");
    }
    if world
        .air_motion()
        .is_some_and(|motion| motion.circulates_vapor())
    {
        println!("Lower-air convergence lifts moisture and drives an opposing upper return flow.");
    }
    if let Some(upper) = world.heat().and_then(|heat| heat.upper_vapor_m()) {
        println!(
            "Upper-air vapor | stored {:.3} m³ water equivalent",
            upper.iter().sum::<f64>() * area
        );
    }
    if let Some(clouds) = world.heat().and_then(|heat| heat.clouds()) {
        let liquid = clouds.iter().map(|cloud| cloud.liquid_m).sum::<f64>() * area;
        let (coldest, warmest) = clouds.iter().fold(
            (f64::INFINITY, f64::NEG_INFINITY),
            |(coldest, warmest), cloud| {
                (
                    coldest.min(cloud.temperature_k),
                    warmest.max(cloud.temperature_k),
                )
            },
        );
        println!(
            "Upper clouds | stored {liquid:.3} m³ liquid water | air {coldest:.2}–{warmest:.2} K"
        );
    }
    if world.heat().is_some_and(|heat| heat.has_cloud_shading()) {
        println!("Cloud liquid reflects a share of incoming sunlight.");
    }
    if world.heat().is_some_and(|heat| heat.has_cloud_infrared()) {
        println!("Clouds exchange infrared energy with the surface and sky.");
    }
    if let Some(air) = world.heat().and_then(|heat| heat.regional_air()) {
        println!(
            "Regional upper air | {:.2} K | {:.3} m³ total water equivalent",
            air.cloud.temperature_k,
            air.water_inventory() * area
        );
    }
    if world.heat().is_some_and(|heat| heat.has_rain_recycling()) {
        println!("Falling upper-layer rain can evaporate into unsaturated lower air.");
    }
    if world
        .heat()
        .is_some_and(|heat| heat.has_finite_rain_evaporation())
    {
        println!("Below-cloud rain evaporation is limited by drop fall time.");
    }
    if world.heat().is_some_and(|heat| heat.has_rain_wind_drift()) {
        println!("Horizontal wind transports cloud rain during its descent.");
    }
    if let Some(diameter) = world.heat().and_then(|heat| heat.rain_drop_diameter_um()) {
        println!("Representative raindrop diameter {diameter} µm");
    }
    if world
        .heat()
        .is_some_and(|heat| heat.has_rain_drop_spectrum())
    {
        println!("Rain size spectrum | 1000, 1400 and 2500 µm");
    }
    if let Some(slope) = world.landslides() {
        println!(
            "Slopes | transfers {} | displaced soil {:.3} m³ | drained pore water {:.3} m³",
            slope.transfers,
            slope.sediment_depth * area,
            slope.pore_water_depth * area
        );
        if world.has_root_stability() {
            println!("Slope resistance includes root cohesion from live cover.");
        }
    }
    if let Some(cover) = world.vegetation() {
        let area_equivalent = cover.cells().iter().map(|cell| cell.cover()).sum::<f64>() * area;
        println!(
            "Canopy | cover area equivalent {area_equivalent:.2} m² | living {:.3} mol C | litter {:.3} mol C | net organic carbon {:+.3} mol",
            cover
                .cells()
                .iter()
                .map(|cell| cell.live_moles_m2)
                .sum::<f64>()
                * area,
            cover
                .cells()
                .iter()
                .map(|cell| cell.litter_moles_m2)
                .sum::<f64>()
                * area,
            cover.net_organic() * area
        );
        if cover.has_soil_root_uptake() {
            println!(
                "Roots draw water and nutrients from shallow liquid soil and accessible groundwater."
            );
        }
    }
    if let Some(air) = world.atmosphere() {
        let dry = air.air_inventory();
        let total = dry.iter().sum::<f64>();
        let mut inventory = world.gas_inventory().expect("atmospheric inventory");
        let mut expected = air.founding_inventory();
        if let Some(volcano) = world.volcanism() {
            expected[2] += volcano.atmospheric_co2_moles_per_m2();
        }
        if let Some(cover) = world.vegetation() {
            let net = cover.net_organic();
            expected[1] += net;
            expected[2] -= net;
        }
        if let Some(karst) = world.karst() {
            expected[2] += karst.initial_calcite_mol_m2;
            let [carbon, _, _] = world.mineral_solute_inventory().expect("karst solution");
            inventory[2] += karst.wall_stock() + carbon;
        }
        println!("Atmosphere (dry mole fractions)");
        for (gas, name) in GAS_NAMES.iter().enumerate() {
            println!(
                "  {name:>3} {:.9}% | system balance error {:+.3e} mol | absorbed {:.3} mol | released {:.3} mol",
                100.0 * dry[gas] / total,
                (inventory[gas] - expected[gas]) * area,
                air.absorbed[gas] * area,
                air.released[gas] * area
            );
        }
    }
    if let Some(crust) = world.crust() {
        let maximum = world
            .terrain()
            .iter()
            .map(|tile| tile.rock_offset.abs())
            .fold(0.0, f64::max);
        println!(
            "Crust | fault trace x={} | ruptures {} | last rupture tick {} | cumulative scalar moment {:.6e} N·m | maximum rock displacement {:.6} m",
            crust.trace_x,
            crust.rupture_count,
            crust.last_rupture_tick,
            crust.scalar_moment_nm,
            maximum
        );
    }
    if let Some(volcano) = world.volcanism() {
        let chamber = volcano.magma().thermal_state();
        println!(
            "Magma | vent ({}, {}) | {:.2} K | melt fraction {:.6} | extrusion steps {} | last extrusion tick {} | deposited rock {:.3} m³ | volcanic CO₂ {:.3} mol",
            volcano.vent % WIDTH,
            volcano.vent / WIDTH,
            chamber.temperature_k,
            chamber.melt_fraction,
            volcano.extrusion_steps,
            volcano.last_extrusion_tick,
            volcano.magma().deposit_volume_m3(),
            volcano.atmospheric_co2_moles_per_m2() * area
        );
    }
    if let Some(lava) = world.lava() {
        println!(
            "Lava flow | {} cells with deposits at least 1 mm | {:.3} kg moved across cells | {:.5e} J released to surroundings",
            lava.cells()
                .iter()
                .filter(|cell| cell.thickness_m() >= 0.001)
                .count(),
            lava.moved_kg(),
            lava.exported_heat_j()
        );
    }
    if let Some(pool) = world.offshore() {
        println!(
            "Offshore | head {:+.3} m | stored {:.3} m³ | salinity {:.6} kg/m³ | shoreward {:.3} m³ | seaward {:.3} m³",
            pool.head_m(world.tick()),
            pool.water.depth * area,
            pool.water.salinity(),
            pool.gross_inflow.depth * area,
            pool.gross_outflow.depth * area
        );
    }
    if let Some(heat) = world.heat() {
        let (low, high) = heat
            .columns()
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), column| {
                (low.min(column.air_k), high.max(column.air_k))
            });
        let inventory = world.heat_inventory().expect("thermal inventory");
        println!(
            "Heat | air {:.2}–{:.2} K | external energy {:+.4e} J | balance error {:+.3e} J",
            low,
            high,
            heat.external_j_m2 * area,
            (inventory - heat.initial_j_m2 - heat.external_j_m2) * area
        );
    }
    if let Some(ice) = world.ice() {
        println!(
            "Ice | stored {:.6} m³ water equivalent | froze {:.6} m³ | melted {:.6} m³",
            ice.inventory() * area,
            ice.frozen_m * area,
            ice.melted_m * area
        );
    }
    if let Some(snow) = world.snow() {
        println!(
            "Snow | stored {:.6} m³ water equivalent | snowfall {:.6} m³ | meltwater {:.6} m³",
            snow.inventory() * area,
            snow.fallen_m * area,
            snow.melted_m * area
        );
        if snow.has_insulation() {
            println!("Snow cover insulates the soil below the surface.");
        }
        if snow.has_falling_snow() {
            println!("Falling precipitation can freeze, melt, or sublimate between air layers.");
        }
    }
    if let Some(transit) = world.heat().and_then(|heat| heat.snow_in_transit_m()) {
        println!(
            "Snow in flight | stored {:.9} m³ water equivalent",
            transit.iter().sum::<f64>() * area
        );
    }
    if let Some(soil) = world.soil_water() {
        let water = soil.inventory();
        println!(
            "Unsaturated soil | stored {:.6} m³ water | {:.6} kg salt | {:.6} kg nutrient",
            water.depth * area,
            water.salt * area,
            water.nutrient * area,
        );
        if soil.has_pore_ice() {
            println!(
                "Pore ice | stored {:.9} m³ water equivalent",
                soil.ice_inventory() * area
            );
        }
    }
    if let Some((karst, [carbon, calcium, _])) = world.karst().zip(world.mineral_solute_inventory())
    {
        println!(
            "Karst | dissolved {:.3} mol calcite | precipitated {:.3} mol | aqueous carbonate carbon {:.3} mol | aqueous calcium {:.3} mol",
            karst.dissolved_mol_m2 * area,
            karst.precipitated_mol_m2 * area,
            carbon * area,
            calcium * area,
        );
    }
    if world.has_greenhouse() {
        let air = world.atmosphere().expect("greenhouse atmosphere");
        let count = world.terrain().len();
        let perturbation = (0..count)
            .map(|i| genesis_engine::greenhouse::longwave_adjustment_w_m2(air.cell(i).air))
            .sum::<f64>()
            / count as f64;
        println!("Greenhouse | mean longwave adjustment {perturbation:+.4} W/m²");
    }
    println!("Cumulative transfers since founding");
    for (name, flux) in FLUX_NAMES.iter().zip(world.fluxes()) {
        if world.has_nutrient_cycle() {
            println!(
                "  {name:>15}  {:>14.3} m³  {:>14.3} kg salt  {:>12.3} kg nutrient",
                flux.depth * area,
                flux.salt * area,
                flux.nutrient * area
            );
        } else {
            println!(
                "  {name:>15}  {:>14.3} m³  {:>14.3} kg salt",
                flux.depth * area,
                flux.salt * area
            );
        }
    }
}

fn csv(world: &World) -> io::Result<()> {
    let mut out = BufWriter::new(io::stdout().lock());
    let nutrients = world.has_nutrient_cycle();
    let geomorphology = world.geomorphology();
    let atmosphere = world.atmosphere();
    let crust = world.crust();
    let has_volcanism = world.volcanism().is_some();
    write!(
        out,
        "tick,x,y,region,elevation_m,surface_depth_m,surface_salt_kg_m2,surface_salinity_kg_m3,ground_water_equivalent_m,ground_head_m,ground_salt_kg_m2,vapor_water_equivalent_m,cave_floor_m,cave_roof_m,cave_depth_m,cave_head_m,cave_water_equivalent_m,cave_salt_kg_m2,id,parent,generation,age_ticks,energy,salt_optimum,affinity,motility"
    )?;
    if nutrients {
        write!(out, ",organism_nutrient_kg,surface_nutrient_kg_m2")?;
    }
    if geomorphology.is_some() {
        write!(
            out,
            ",founding_elevation_m,elevation_change_m,bed_sediment_m,suspended_sediment_m"
        )?;
        if geomorphology
            .and_then(genesis_engine::geomorphology::Geomorphology::coarse_cells)
            .is_some()
        {
            write!(
                out,
                ",fine_bed_m,fine_suspended_m,coarse_bed_m,coarse_suspended_m"
            )?;
        }
    }
    if atmosphere.is_some() {
        write!(
            out,
            ",air_pressure_pa,wet_n2_fraction,wet_o2_fraction,wet_co2_fraction,water_vapor_fraction,surface_dissolved_n2_mol_m2,surface_dissolved_o2_mol_m2,surface_dissolved_co2_mol_m2"
        )?;
    }
    if crust.is_some() {
        write!(out, ",fault_rock_offset_m")?;
    }
    if has_volcanism {
        write!(out, ",volcanic_rock_height_m")?;
    }
    let lava = world.lava();
    if lava.is_some() {
        write!(out, ",lava_temperature_k")?;
    }
    let vegetation = world.vegetation();
    if vegetation.is_some() {
        write!(out, ",canopy_fraction,live_canopy_mol_m2,litter_mol_m2")?;
    }
    let heat = world.heat();
    let humidity = world.has_thermal_condensation();
    let motion = world.air_motion();
    let upper = heat.and_then(|heat| heat.upper_vapor_m());
    let clouds = heat.and_then(|heat| heat.clouds());
    let cloud_shading = heat.filter(|heat| heat.has_cloud_shading());
    let cloud_infrared = heat.filter(|heat| heat.has_cloud_infrared());
    if heat.is_some() {
        write!(
            out,
            ",air_temp_k,surface_temp_k,soil_2_temp_k,soil_3_temp_k,soil_4_temp_k"
        )?;
    }
    if humidity {
        write!(
            out,
            ",air_saturation_water_equivalent_m,air_relative_humidity"
        )?;
    }
    if motion.is_some() {
        write!(out, ",air_effective_depth_m,wind_east_m_s,wind_south_m_s")?;
    }
    if upper.is_some() {
        write!(out, ",upper_vapor_water_equivalent_m")?;
    }
    if clouds.is_some() {
        write!(
            out,
            ",upper_air_temperature_k,upper_cloud_water_equivalent_m"
        )?;
    }
    if cloud_shading.is_some() {
        write!(out, ",cloud_shortwave_transmission")?;
    }
    if cloud_infrared.is_some() {
        write!(out, ",cloud_infrared_emissivity")?;
    }
    let ice = world.ice();
    if ice.is_some() {
        write!(out, ",ice_water_equivalent_m")?;
    }
    let snow = world.snow();
    if snow.is_some() {
        write!(out, ",snow_water_equivalent_m")?;
    }
    let radiative_air = atmosphere.filter(|_| world.has_greenhouse());
    if radiative_air.is_some() {
        write!(out, ",co2_longwave_adjustment_w_m2")?;
    }
    let karst = world.karst();
    if karst.is_some() {
        write!(
            out,
            ",karst_dissolved_wall_volume_m3,cave_calcium_mol_m2,surface_calcium_mol_m2,cave_ph,cave_calcite_saturation_ratio"
        )?;
    }
    if world.has_weather() {
        write!(
            out,
            ",east_vapor_drift_fraction_per_tick,south_vapor_drift_fraction_per_tick"
        )?;
    }
    if world.has_unconfined_groundwater() {
        write!(
            out,
            ",saturated_ground_depth_m,horizontal_conductivity_ratio"
        )?;
    }
    if world.has_seeded_aquifer() {
        write!(out, ",aquifer_base_m,aquifer_thickness_m")?;
    }
    if world.has_inset_channels() {
        write!(
            out,
            ",surface_water_equivalent_m,surface_wetted_fraction,inset_channel"
        )?;
    }
    let paired = world.has_paired_reproduction();
    if paired {
        write!(out, ",other_parent,pair_drive")?;
    }
    let soil = world.soil_water();
    if soil.is_some() {
        write!(
            out,
            ",soil_water_equivalent_m,soil_salt_kg_m2,soil_nutrient_kg_m2"
        )?;
    }
    let soil_ice = soil.is_some_and(|soil| soil.has_pore_ice());
    if soil_ice {
        write!(out, ",soil_ice_water_equivalent_m")?;
    }
    let precipitation = world.heat().and_then(|heat| heat.ground_precipitation_m());
    if precipitation.is_some() {
        write!(out, ",last_tick_rain_m,last_tick_snow_water_equivalent_m")?;
    }
    writeln!(out)?;
    let mut by_cell = [None; WIDTH * HEIGHT];
    for organism in world.population() {
        by_cell[organism.cell] = Some(organism);
    }
    for (i, tile) in world.terrain().iter().enumerate() {
        let [surface, ground, air, cave] = world.water()[i];
        write!(
            out,
            "{},{},{},{:?},{:.6},{:.9},{:.9},{:.9},{:.9},{:.9},{:.9},{:.9},",
            world.tick(),
            i % WIDTH,
            i / WIDTH,
            tile.region,
            tile.bed,
            tile.surface_depth(surface.depth),
            surface.salt,
            surface.salinity(),
            ground.depth,
            tile.ground_head(ground.depth),
            ground.salt,
            air.depth
        )?;
        if let (Some(floor), Some(roof), Some(depth), Some(head)) = (
            tile.cave_floor,
            tile.cave_roof,
            tile.cave_depth(cave.depth),
            tile.cave_head(cave.depth),
        ) {
            write!(
                out,
                "{floor:.6},{roof:.6},{depth:.9},{head:.9},{:.9},{:.9},",
                cave.depth, cave.salt
            )?;
        } else {
            write!(out, ",,,,,,")?;
        }
        if let Some(o) = by_cell[i] {
            write!(
                out,
                "{},{},{},{},{:.6},{:.6},{:.6},{:.6}",
                o.id,
                o.parent,
                o.generation,
                o.age,
                o.energy,
                o.genome.salt_optimum,
                o.genome.affinity,
                o.genome.motility
            )?;
        } else {
            write!(out, ",,,,,,,")?;
        }
        if nutrients {
            write!(out, ",")?;
            if let Some(o) = by_cell[i] {
                write!(out, "{:.9}", o.nutrient * CELL_METRES.powi(2))?;
            }
            write!(out, ",{:.12e}", surface.nutrient)?;
        }
        if let Some(model) = geomorphology {
            let sediment = model.total_at(i);
            write!(
                out,
                ",{:.9},{:.12e},{:.12e},{:.12e}",
                tile.founding_bed,
                tile.bed - tile.founding_bed,
                sediment.bed,
                sediment.suspended
            )?;
            if let Some(coarse) = model.coarse_cells() {
                let fine = model.cells()[i];
                let coarse = coarse[i];
                write!(
                    out,
                    ",{:.12e},{:.12e},{:.12e},{:.12e}",
                    fine.bed, fine.suspended, coarse.bed, coarse.suspended
                )?;
            }
        }
        if let Some(model) = atmosphere {
            let reading = model.reading(i, air.depth);
            let dissolved = model.cell(i).dissolved[SURFACE];
            write!(
                out,
                ",{:.9},{:.12e},{:.12e},{:.12e},{:.12e},{:.12e},{:.12e},{:.12e}",
                reading.pressure_pa,
                reading.wet_fraction[0],
                reading.wet_fraction[1],
                reading.wet_fraction[2],
                reading.vapor_fraction,
                dissolved[0],
                dissolved[1],
                dissolved[2]
            )?;
        }
        if crust.is_some() {
            write!(out, ",{:.12e}", tile.rock_offset)?;
        }
        if has_volcanism {
            write!(out, ",{:.12e}", tile.lava_height)?;
        }
        if let Some(lava) = lava {
            write!(out, ",")?;
            if let Some(temperature) = lava.cells()[i].temperature() {
                write!(out, "{temperature:.6}")?;
            }
        }
        if let Some(cover) = vegetation {
            let cell = cover.cells()[i];
            write!(
                out,
                ",{:.12e},{:.12e},{:.12e}",
                cell.cover(),
                cell.live_moles_m2,
                cell.litter_moles_m2
            )?;
        }
        if let Some(heat) = heat {
            let column = heat.columns()[i];
            write!(out, ",{:.6}", column.air_k)?;
            for temperature in column.soil_k() {
                write!(out, ",{temperature:.6}")?;
            }
            if humidity {
                let capacity = heat.air_saturation_m(i);
                write!(out, ",{capacity:.12e},{:.9}", air.depth / capacity)?;
            }
        }
        if let Some(motion) = motion {
            let column = motion.at(i);
            let [east, south] = column.velocity_m_s();
            write!(out, ",{:.9},{east:.9},{south:.9}", column.effective_depth_m)?;
        }
        if let Some(upper) = upper {
            write!(out, ",{:.12e}", upper[i])?;
        }
        if let Some(clouds) = clouds {
            let cloud = &clouds[i];
            write!(out, ",{:.9},{:.9}", cloud.temperature_k, cloud.liquid_m)?;
        }
        if let Some(heat) = cloud_shading {
            write!(out, ",{:.9}", heat.cloud_shortwave_transmission(i))?;
        }
        if let Some(heat) = cloud_infrared {
            write!(out, ",{:.9}", heat.cloud_infrared_emissivity(i))?;
        }
        if let Some(ice) = ice {
            write!(out, ",{:.12e}", ice.depth(i))?;
        }
        if let Some(snow) = snow {
            write!(out, ",{:.12e}", snow.depth(i))?;
        }
        if let Some(model) = radiative_air {
            let forcing = genesis_engine::greenhouse::longwave_adjustment_w_m2(model.cell(i).air);
            write!(out, ",{forcing:.9}")?;
        }
        if let Some(model) = karst {
            let volume = if tile.cave_floor.is_some() {
                model.wall_volume_change_m3_per_m2(i) * CELL_METRES.powi(2)
            } else {
                0.0
            };
            write!(
                out,
                ",{volume:.9e},{:.9e},{:.9e}",
                model.dissolved_at(i, CAVE)[1],
                model.dissolved_at(i, SURFACE)[1]
            )?;
            let reading = atmosphere.and_then(|air| {
                model.cave_water_reading(
                    i,
                    world.water()[i][CAVE].depth,
                    air.cell(i).dissolved[CAVE][2],
                )
            });
            if let Some(reading) = reading {
                write!(out, ",{:.6},{:.9e}", reading.ph, reading.saturation_ratio)?;
            } else {
                write!(out, ",,")?;
            }
        }
        if world.has_weather() {
            for neighbor in [
                (i % WIDTH + 1 < WIDTH).then_some(i + 1),
                (i / WIDTH + 1 < HEIGHT).then_some(i + WIDTH),
            ] {
                write!(out, ",")?;
                if let Some(to) = neighbor {
                    write!(out, "{:.9}", world.vapor_drift(i, to).unwrap())?;
                }
            }
        }
        if world.has_unconfined_groundwater() {
            write!(
                out,
                ",{:.9},{:.9}",
                tile.saturated_ground_depth(ground.depth),
                tile.horizontal_conductivity_ratio()
            )?;
        }
        if world.has_seeded_aquifer() {
            write!(
                out,
                ",{:.9},{:.9}",
                tile.aquifer_base(),
                tile.aquifer_thickness_m
            )?;
        }
        if world.has_inset_channels() {
            write!(
                out,
                ",{:.9},{:.9},{}",
                surface.depth,
                tile.surface_wetted_fraction(surface.depth),
                tile.inset_channel
            )?;
        }
        if paired {
            if let Some(organism) = by_cell[i] {
                write!(
                    out,
                    ",{},{:.9}",
                    organism.other_parent, organism.genome.pair_drive
                )?;
            } else {
                write!(out, ",,")?;
            }
        }
        if let Some(soil) = soil {
            let water = soil.water(i);
            write!(
                out,
                ",{:.12e},{:.12e},{:.12e}",
                water.depth, water.salt, water.nutrient
            )?;
            if soil_ice {
                write!(out, ",{:.12e}", soil.ice(i))?;
            }
        }
        if let Some(sample) = precipitation {
            let [rain, snow] = sample[i];
            write!(out, ",{rain:.9e},{snow:.9e}")?;
        }
        writeln!(out)?;
    }
    out.flush()
}

#[derive(Default)]
struct RegionalWaterBudget {
    cells: usize,
    wet_cells: usize,
    ground_head: f64,
    rain: f64,
    surface: Water,
    bank_seepage_in: Water,
    bank_seepage_out: Water,
    bank_storage_in: Water,
    bank_storage_out: Water,
    max_water_error: f64,
    max_salt_error: f64,
    snow_stored: f64,
    snowfall: f64,
    snowmelt: f64,
    max_snow_error: f64,
}

fn life_series_csv(world: World, ticks: u64, stride: u64) -> io::Result<()> {
    let header = "tick,living,births,deaths,mutations,living_two_parent,max_generation,mean_age_ticks,mean_energy,mean_salt_optimum,mean_affinity,mean_motility,mean_pair_drive";
    sample_ticks(world, ticks, stride, header, |out, world| {
        let population = world.population();
        let paired_living = population
            .iter()
            .filter(|organism| organism.other_parent > 0)
            .count();
        write!(
            out,
            "{},{},{},{},{},{paired_living}",
            world.tick(),
            population.len(),
            world.births(),
            world.deaths(),
            world.mutations(),
        )?;
        if population.is_empty() {
            return writeln!(out, ",,,,,,,");
        }
        let mut generation = 0;
        let mut totals = [0.0; 6];
        for organism in population {
            generation = generation.max(organism.generation);
            for (total, value) in totals.iter_mut().zip([
                organism.age as f64,
                organism.energy,
                organism.genome.salt_optimum,
                organism.genome.affinity,
                organism.genome.motility,
                organism.genome.pair_drive,
            ]) {
                *total += value;
            }
        }
        write!(out, ",{generation}")?;
        for total in &totals[..5] {
            write!(out, ",{:.12e}", total / population.len() as f64)?;
        }
        if world.has_paired_reproduction() {
            writeln!(out, ",{:.12e}", totals[5] / population.len() as f64)
        } else {
            writeln!(out, ",")
        }
    })
}

fn cell_series_csv(
    world: World,
    ticks: u64,
    stride: u64,
    stations: &[(usize, usize)],
) -> io::Result<()> {
    let header = "tick,x,y,region,bed_m,surface_depth_m,surface_head_m,surface_salinity_kg_m3,ground_head_m,ground_salinity_kg_m3,offshore_head_m";
    sample_ticks(world, ticks, stride, header, |out, world| {
        let tick = world.tick();
        let offshore_head = world
            .offshore()
            .map_or_else(String::new, |pool| format!("{:.12e}", pool.head_m(tick)));
        for &(x, y) in stations {
            let cell = index(x, y);
            let tile = world.terrain()[cell];
            let [surface, ground, _, _] = world.water()[cell];
            write!(out, "{tick},{x},{y},{:?}", tile.region)?;
            for quantity in [
                tile.bed,
                tile.surface_depth(surface.depth),
                tile.bed + tile.surface_depth(surface.depth),
                surface.salinity(),
                tile.ground_head(ground.depth),
                ground.salinity(),
            ] {
                write!(out, ",{quantity:.12e}")?;
            }
            writeln!(out, ",{offshore_head}")?;
        }
        Ok(())
    })
}

fn wet_path_series_csv(
    world: World,
    ticks: u64,
    stride: u64,
    start: (usize, usize),
    end: (usize, usize),
) -> io::Result<()> {
    let from = index(start.0, start.1);
    let to = index(end.0, end.1);
    let header = "tick,start_x,start_y,end_x,end_y,start_depth_m,end_depth_m,wet_connected,wet_reachable_cells,fresh_connected,fresh_reachable_cells";
    sample_ticks(world, ticks, stride, header, |out, world| {
        let water = world.water();
        let neighbors = world.neighbor_cells();
        let depth = |cell: usize| world.terrain()[cell].surface_depth(water[cell][SURFACE].depth);
        let (wet_connected, wet_count) = surface_reach(water, neighbors, from, to, false, depth);
        let (fresh_connected, fresh_count) = surface_reach(water, neighbors, from, to, true, depth);
        writeln!(
            out,
            "{},{},{},{},{},{:.12e},{:.12e},{wet_connected},{wet_count},{fresh_connected},{fresh_count}",
            world.tick(),
            start.0,
            start.1,
            end.0,
            end.1,
            depth(from),
            depth(to)
        )
    })
}

fn surface_reach(
    water: &[[Water; 4]],
    neighbors: &[[Option<usize>; 4]],
    from: usize,
    to: usize,
    fresh_only: bool,
    depth: impl Fn(usize) -> f64,
) -> (bool, usize) {
    let eligible = |cell: usize| {
        let surface = water[cell][SURFACE];
        depth(cell) >= WET && (!fresh_only || surface.salinity() < FRESH_SALINITY_LIMIT)
    };
    if !eligible(from) {
        return (false, 0);
    }
    let mut seen = vec![false; water.len()];
    let mut pending = vec![from];
    seen[from] = true;
    let mut count = 0;
    while let Some(cell) = pending.pop() {
        count += 1;
        for next in neighbors[cell].into_iter().flatten() {
            if !seen[next] && eligible(next) {
                seen[next] = true;
                pending.push(next);
            }
        }
    }
    (seen[to], count)
}

fn deepest_fresh_route(
    water: &[[Water; 4]],
    neighbors: &[[Option<usize>; 4]],
    from: usize,
    to: usize,
    depth: impl Fn(usize) -> f64,
) -> Vec<usize> {
    let depth_key = |cell: usize| {
        let surface = water[cell][SURFACE];
        if depth(cell) > 0.0 && surface.salinity() < FRESH_SALINITY_LIMIT {
            // Positive finite floating-point depths sort numerically by their bits.
            depth(cell).to_bits()
        } else {
            0
        }
    };
    let start_depth = depth_key(from);
    if start_depth == 0 || depth_key(to) == 0 {
        return Vec::new();
    }
    let mut best = vec![0; water.len()];
    let mut previous = vec![from; water.len()];
    let mut pending = BinaryHeap::from([(start_depth, from)]);
    best[from] = start_depth;
    while let Some((depth, cell)) = pending.pop() {
        if cell == to {
            let mut route = vec![to];
            let mut step = to;
            while step != from {
                step = previous[step];
                route.push(step);
            }
            route.reverse();
            return route;
        }
        if depth < best[cell] {
            continue;
        }
        for next in neighbors[cell].into_iter().flatten() {
            let candidate = depth.min(depth_key(next));
            if candidate > best[next] {
                best[next] = candidate;
                previous[next] = cell;
                pending.push((candidate, next));
            }
        }
    }
    Vec::new()
}

fn fresh_route_csv(world: &World, start: (usize, usize), end: (usize, usize)) -> io::Result<()> {
    let water = world.water();
    let depth = |cell: usize| world.terrain()[cell].surface_depth(water[cell][SURFACE].depth);
    let route = deepest_fresh_route(
        water,
        world.neighbor_cells(),
        index(start.0, start.1),
        index(end.0, end.1),
        depth,
    );
    let minimum = route
        .iter()
        .map(|&cell| depth(cell))
        .fold(f64::INFINITY, f64::min);
    let mut out = BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "tick,step,x,y,surface_depth_m,surface_salinity_kg_m3,shallowest,meets_wet_threshold"
    )?;
    for (step, cell) in route.into_iter().enumerate() {
        let surface = water[cell][SURFACE];
        writeln!(
            out,
            "{},{step},{},{},{:.12e},{:.12e},{},{}",
            world.tick(),
            cell % WIDTH,
            cell / WIDTH,
            depth(cell),
            surface.salinity(),
            depth(cell) == minimum,
            depth(cell) >= WET
        )?;
    }
    out.flush()
}

fn spring_series_csv(world: World, ticks: u64, stride: u64) -> io::Result<()> {
    let header = "start_tick,end_tick,outlet_x,outlet_y,outlet_depth_m,outlet_salinity_kg_m3,discharge_m3,backflow_m3,discharge_salt_kg,backflow_salt_kg,discharge_nutrient_kg,backflow_nutrient_kg";
    let area = CELL_METRES.powi(2);
    let mut previous_tick = world.tick();
    let (mut previous_discharge, mut previous_backflow) = world.spring_exchange_totals();
    sample_ticks(world, ticks, stride, header, |out, world| {
        let tick = world.tick();
        let outlet = world.water()[SPRING_OUTLET][SURFACE];
        let depth = world.terrain()[SPRING_OUTLET].surface_depth(outlet.depth);
        let (discharge, backflow) = world.spring_exchange_totals();
        writeln!(
            out,
            "{previous_tick},{tick},{},{},{depth:.12e},{:.12e},{:.12e},{:.12e},{:.12e},{:.12e},{:.12e},{:.12e}",
            SPRING_OUTLET % WIDTH,
            SPRING_OUTLET / WIDTH,
            outlet.salinity(),
            (discharge.depth - previous_discharge.depth) * area,
            (backflow.depth - previous_backflow.depth) * area,
            (discharge.salt - previous_discharge.salt) * area,
            (backflow.salt - previous_backflow.salt) * area,
            (discharge.nutrient - previous_discharge.nutrient) * area,
            (backflow.nutrient - previous_backflow.nutrient) * area,
        )?;
        previous_tick = tick;
        previous_discharge = discharge;
        previous_backflow = backflow;
        Ok(())
    })
}

fn sample_ticks(
    mut world: World,
    ticks: u64,
    stride: u64,
    header: &str,
    mut sample: impl FnMut(&mut dyn Write, &World) -> io::Result<()>,
) -> io::Result<()> {
    let end = world
        .tick()
        .checked_add(ticks)
        .ok_or_else(|| usage("sampled replay would exceed the maximum tick"))?;
    let mut background = host::Background::start(DEFAULT_BUSY_CPU_PERCENT)?;
    let mut out = BufWriter::new(io::stdout().lock());
    writeln!(out, "{header}")?;
    loop {
        let tick = world.tick();
        sample(&mut out, &world)?;
        out.flush()?;
        if tick == end {
            return Ok(());
        }
        let next = tick.saturating_add(stride).min(end);
        while world.tick() < next {
            if host::stop_requested() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "sampled replay interrupted",
                ));
            }
            let batch = (next - world.tick()).min(TICKS_PER_DAY);
            for _ in 0..batch {
                world.step();
            }
            let sample = background.sample()?;
            background.pace(sample);
        }
    }
}

fn replay_days(
    mut world: World,
    days: u64,
    header: &str,
    mut write_day: impl FnMut(&mut dyn Write, u64, &World, Vec<CellBudget>) -> io::Result<()>,
) -> io::Result<()> {
    days.checked_mul(TICKS_PER_DAY)
        .and_then(|ticks| world.tick().checked_add(ticks))
        .ok_or_else(|| usage("daily replay would exceed the maximum tick"))?;
    let mut background = host::Background::start(DEFAULT_BUSY_CPU_PERCENT)?;
    let mut out = BufWriter::new(io::stdout().lock());
    writeln!(out, "{header}")?;
    for _ in 0..days {
        if host::stop_requested() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "daily replay interrupted",
            ));
        }
        let start = world.tick();
        let budget = world
            .measure_day()
            .ok_or_else(|| usage("daily replay would exceed the maximum tick"))?;
        write_day(&mut out, start, &world, budget)?;
        out.flush()?;
        let sample = background.sample()?;
        background.pace(sample);
    }
    Ok(())
}

fn water_trace_series_csv(
    mut world: World,
    days: u64,
    x: RangeInclusive<usize>,
    y: RangeInclusive<usize>,
    precipitation: Option<PrecipitationTraceEvent>,
) -> io::Result<()> {
    let vegetation = world.vegetation().is_some();
    let replay = if precipitation.is_some() {
        "precipitation trace"
    } else {
        "snowmelt replay"
    };
    let end = days
        .checked_mul(TICKS_PER_DAY)
        .and_then(|ticks| world.tick().checked_add(ticks))
        .ok_or_else(|| usage(&format!("{replay} would exceed the maximum tick")))?;
    let [min_x, min_y, max_x, max_y] = [*x.start(), *y.start(), *x.end(), *y.end()];
    let mut trace = if let Some(event) = &precipitation {
        if event.start_tick < world.tick() || event.end_tick > end {
            return Err(usage(
                "precipitation trace window must be inside the replay ticks",
            ));
        }
        MeltwaterTrace::from_upper_precipitation(
            &world,
            x,
            y,
            event.start_tick,
            event.end_tick,
            event.phase,
        )
        .ok_or_else(|| usage("--precipitation-trace-series requires a checkpoint with upper air"))?
    } else {
        MeltwaterTrace::from_snow(&world, x, y)
            .ok_or_else(|| usage("--snowmelt-series requires a checkpoint with snowpack"))?
    };
    let mut background = host::Background::start(DEFAULT_BUSY_CPU_PERCENT)?;
    let mut out = BufWriter::new(io::stdout().lock());
    write!(
        out,
        concat!(
            "tick,source_min_x,source_min_y,source_max_x,source_max_y,initial_tagged_m3,",
            "tagged_snow_m3,tagged_surface_m3,tagged_surface_ice_m3,tagged_soil_m3,",
            "tagged_pore_ice_m3,tagged_ground_m3,tagged_cave_m3,cumulative_evaporated_m3,",
            "cumulative_offshore_m3,cumulative_soil_recharge_m3,cumulative_surface_routing_m3,",
            "balance_error_m3,first_groundwater_m3,first_groundwater_via_soil_m3,",
            "waiting_for_groundwater_m3,exit_before_groundwater_m3,first_groundwater_balance_error_m3"
        )
    )?;
    if precipitation.is_some() {
        write!(
            out,
            ",event_start_tick,event_end_tick,event_phase,cumulative_tagged_rain_input_m3,cumulative_tagged_snow_input_m3"
        )?;
    }
    if vegetation {
        write!(
            out,
            concat!(
                ",cumulative_transpired_m3,cumulative_canopy_retained_m3,",
                "cumulative_canopy_uptake_from_soil_m3,cumulative_canopy_uptake_from_groundwater_m3"
            )
        )?;
    }
    writeln!(out)?;

    let area = CELL_METRES.powi(2);
    loop {
        let tick = world.tick();
        let totals = trace.totals();
        write!(out, "{tick},{min_x},{min_y},{max_x},{max_y}")?;
        for depth in [
            totals.initial_m,
            totals.stores_m[TraceStore::Snow as usize],
            totals.stores_m[TraceStore::Surface as usize],
            totals.stores_m[TraceStore::SurfaceIce as usize],
            totals.stores_m[TraceStore::Soil as usize],
            totals.stores_m[TraceStore::PoreIce as usize],
            totals.stores_m[TraceStore::Ground as usize],
            totals.stores_m[TraceStore::Cave as usize],
            totals.evaporated_m,
            totals.offshore_m,
            totals.soil_recharge_m,
            totals.surface_routing_m,
            totals.balance_error_m,
            totals.first_groundwater_m,
            totals.first_groundwater_via_soil_m,
            totals.waiting_for_groundwater_m,
            totals.first_groundwater_exit_m,
            totals.first_groundwater_balance_error_m,
        ] {
            write!(out, ",{:.12e}", depth * area)?;
        }
        if let Some(event) = &precipitation {
            write!(
                out,
                ",{},{},{},{:.12e},{:.12e}",
                event.start_tick,
                event.end_tick,
                event.phase_name(),
                totals.input_rain_m * area,
                totals.input_snow_m * area,
            )?;
        }
        if vegetation {
            write!(
                out,
                ",{:.12e},{:.12e},{:.12e},{:.12e}",
                totals.transpired_m * area,
                totals.canopy_retained_m * area,
                totals.canopy_uptake_from_soil_m * area,
                totals.canopy_uptake_from_groundwater_m * area,
            )?;
        }
        writeln!(out)?;
        out.flush()?;
        if tick == end {
            return Ok(());
        }
        if host::stop_requested() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                format!("{replay} interrupted"),
            ));
        }
        if !world.advance_meltwater_day(&mut trace) {
            return Err(usage(&format!("{replay} could not advance by a day")));
        }
        let sample = background.sample()?;
        background.pace(sample);
    }
}

fn bank_series_csv(world: World, days: u64) -> io::Result<()> {
    if !world.has_bank_seepage() {
        return Err(usage(
            "--bank-series needs a checkpoint with bank seepage or storage",
        ));
    }
    let header = "start_tick,end_tick,x,y,region,bed_m,surface_depth_m,ground_head_m,bank_seepage_in_m3,bank_seepage_in_salt_kg,bank_seepage_out_m3,bank_seepage_out_salt_kg,bank_storage_in_m3,bank_storage_in_salt_kg,bank_storage_out_m3,bank_storage_out_salt_kg";
    let area = CELL_METRES.powi(2);
    replay_days(world, days, header, |out, start, world, budget| {
        for (i, (tile, cell)) in world.terrain().iter().zip(budget).enumerate() {
            let transfers = [
                cell.bank_seepage_in,
                cell.bank_seepage_out,
                cell.bank_storage_in,
                cell.bank_storage_out,
            ];
            if transfers.iter().all(|parcel| parcel.depth == 0.0) {
                continue;
            }
            write!(
                out,
                "{start},{},{},{},{:?},{:.12e},{:.12e},{:.12e}",
                world.tick(),
                i % WIDTH,
                i / WIDTH,
                tile.region,
                tile.bed,
                tile.surface_depth(cell.final_water[SURFACE].depth),
                tile.ground_head(cell.final_water[GROUND].depth),
            )?;
            for parcel in transfers {
                write!(
                    out,
                    ",{:.12e},{:.12e}",
                    parcel.depth * area,
                    parcel.salt * area
                )?;
            }
            writeln!(out)?;
        }
        Ok(())
    })
}

type BudgetTerm = (&'static str, fn(&CellBudget) -> Water);

const SOIL_BUDGET_TERMS: [BudgetTerm; 6] = [
    ("soil_initial", |cell| cell.soil_initial),
    ("soil_final", |cell| cell.soil_final),
    ("soil_capture", |cell| cell.soil_capture),
    ("soil_recharge", |cell| cell.soil_recharge),
    ("soil_overflow", |cell| cell.soil_overflow),
    ("soil_balance_error", CellBudget::soil_balance_error),
];

const SOIL_ICE_CSV_COLUMNS: &str =
    ",soil_ice_initial_m3,soil_ice_final_m3,soil_freeze_m3,soil_thaw_m3,soil_ice_balance_error_m3";

fn soil_ice_depths(cell: &CellBudget) -> [f64; 5] {
    [
        cell.soil_ice_initial_m,
        cell.soil_ice_final_m,
        cell.soil_freeze_m,
        cell.soil_thaw_m,
        cell.soil_ice_balance_error_m(),
    ]
}

fn ground_series_csv(
    world: World,
    days: u64,
    x: RangeInclusive<usize>,
    y: RangeInclusive<usize>,
) -> io::Result<()> {
    let mut terms: Vec<BudgetTerm> = vec![
        ("initial_ground", |cell| cell.initial[GROUND]),
        ("final_ground", |cell| cell.final_water[GROUND]),
        ("infiltration", |cell| cell.infiltration),
        ("vertical_seepage", |cell| cell.seepage),
        ("bank_recharge", |cell| cell.bank_storage_in),
        ("bank_discharge", |cell| cell.bank_seepage_out),
        ("net_from_cave", |cell| cell.cave_ground_exchange),
        ("net_lateral_ground", CellBudget::lateral_ground_exchange),
        ("net_from_vegetation", |cell| cell.canopy_ground_exchange),
        ("landslide_ground_export", |cell| {
            cell.landslide_ground_export
        }),
        ("ground_balance_error", |cell| cell.balance_error()[GROUND]),
    ];
    if world.soil_water().is_some() {
        terms.extend(SOIL_BUDGET_TERMS);
    }
    if world
        .vegetation()
        .is_some_and(|canopy| canopy.has_soil_root_uptake())
    {
        terms.push(("canopy_soil_exchange", |cell| cell.canopy_soil_exchange));
    }
    let mut header = String::from(
        "start_tick,end_tick,min_x,min_y,max_x,max_y,cells,final_mean_ground_head_m,ground_rain_m3,cloud_precipitation_m3,falling_rain_evaporation_m3,surface_evaporation_m3",
    );
    for (name, _) in &terms {
        header.push_str(&format!(",{name}_m3,{name}_salt_kg,{name}_nutrient_kg"));
    }
    let tracks_soil_ice = world.soil_water().is_some_and(|soil| soil.has_pore_ice());
    if tracks_soil_ice {
        header.push_str(SOIL_ICE_CSV_COLUMNS);
    }
    let tracks_snow = world.snow().is_some();
    let tracks_falling_snow = world.snow().is_some_and(|snow| snow.has_falling_snow());
    let tracks_snow_transit = world
        .heat()
        .and_then(|heat| heat.snow_in_transit_m())
        .is_some();
    let tracks_snow_drift = world.heat().is_some_and(|heat| heat.has_snow_wind_drift());
    let tracks_rain_drift = world.heat().is_some_and(|heat| heat.has_rain_wind_drift());
    if tracks_snow {
        header.push_str(",snow_initial_m3,snow_final_m3,snowfall_m3,snowmelt_m3,snow_balance_error_m3,final_mean_second_soil_layer_k");
    }
    if tracks_falling_snow {
        header.push_str(FALLING_SNOW_CSV_COLUMNS);
    }
    if tracks_snow_transit {
        header.push_str(SNOW_TRANSIT_CSV_COLUMNS);
    }
    if tracks_snow_drift {
        header.push_str(",upper_snow_drift_m3");
    }
    if tracks_rain_drift {
        header.push_str(",upper_rain_drift_m3");
    }

    let cells = x.clone().count() * y.clone().count();
    let area = CELL_METRES.powi(2);
    replay_days(world, days, &header, |out, start, world, budget| {
        let mut totals = vec![Water::default(); terms.len()];
        let mut ground_head = 0.0;
        let mut soil_ice_totals = [0.0; 5];
        let mut snow_totals = [0.0; 5];
        let mut falling_snow_totals = [0.0; 4];
        let mut snow_transit_totals = [0.0; 3];
        let mut snow_drift = 0.0;
        let mut rain_drift = 0.0;
        let mut subsoil = 0.0;
        let snow_heat = world.heat().filter(|_| tracks_snow);
        let [
            mut rain,
            mut cloud_rain,
            mut rain_evaporation,
            mut surface_evaporation,
        ] = [0.0; 4];
        for row in y.clone() {
            for col in x.clone() {
                let i = index(col, row);
                let cell = &budget[i];
                snow_drift += cell.upper_snow_drift_m;
                rain_drift += cell.upper_rain_drift_m;
                if tracks_soil_ice {
                    for (total, amount) in soil_ice_totals.iter_mut().zip(soil_ice_depths(cell)) {
                        *total += amount;
                    }
                }
                ground_head += world.terrain()[i].ground_head(cell.final_water[GROUND].depth);
                rain += cell.rain.depth;
                cloud_rain += cell.upper_rain_m;
                rain_evaporation += cell.upper_rain_evaporated_m;
                surface_evaporation += cell.evaporation.depth;
                if tracks_falling_snow {
                    for (total, amount) in falling_snow_totals
                        .iter_mut()
                        .zip(falling_snow_depths(cell))
                    {
                        *total += amount;
                    }
                }
                if tracks_snow_transit {
                    for (total, amount) in snow_transit_totals
                        .iter_mut()
                        .zip(snow_transit_depths(cell))
                    {
                        *total += amount;
                    }
                }
                if let Some(heat) = snow_heat {
                    for (total, amount) in snow_totals.iter_mut().zip([
                        cell.snow_initial_m,
                        cell.snow_final_m,
                        cell.snowfall_m,
                        cell.snowmelt_m,
                        cell.snow_balance_error_m(),
                    ]) {
                        *total += amount;
                    }
                    subsoil += heat.columns()[i].soil_k()[1];
                }
                for (total, (_, read)) in totals.iter_mut().zip(&terms) {
                    let parcel = read(cell);
                    total.depth += parcel.depth;
                    total.salt += parcel.salt;
                    total.nutrient += parcel.nutrient;
                }
            }
        }
        write!(
            out,
            "{start},{},{},{},{},{},{cells},{:.12e},{:.12e},{:.12e},{:.12e},{:.12e}",
            world.tick(),
            x.start(),
            y.start(),
            x.end(),
            y.end(),
            ground_head / cells as f64,
            rain * area,
            cloud_rain * area,
            rain_evaporation * area,
            surface_evaporation * area,
        )?;
        for total in totals {
            write!(
                out,
                ",{:.12e},{:.12e},{:.12e}",
                total.depth * area,
                total.salt * area,
                total.nutrient * area,
            )?;
        }
        if tracks_soil_ice {
            for amount in soil_ice_totals {
                write!(out, ",{:.12e}", amount * area)?;
            }
        }
        if tracks_snow {
            for amount in snow_totals {
                write!(out, ",{:.12e}", amount * area)?;
            }
            write!(out, ",{:.12e}", subsoil / cells as f64)?;
        }
        if tracks_falling_snow {
            for amount in falling_snow_totals {
                write!(out, ",{:.12e}", amount * area)?;
            }
        }
        if tracks_snow_transit {
            for amount in snow_transit_totals {
                write!(out, ",{:.12e}", amount * area)?;
            }
        }
        if tracks_snow_drift {
            write!(out, ",{:.12e}", snow_drift * area)?;
        }
        if tracks_rain_drift {
            write!(out, ",{:.12e}", rain_drift * area)?;
        }
        writeln!(out)
    })
}

fn water_series_csv(
    world: World,
    days: u64,
    x: RangeInclusive<usize>,
    y: RangeInclusive<usize>,
) -> io::Result<()> {
    let mut header = String::from(
        "start_tick,end_tick,region,cells,wet_cells,mean_ground_head_m,rain_m3,surface_water_m3,surface_salt_kg,bank_seepage_in_m3,bank_seepage_in_salt_kg,bank_seepage_out_m3,bank_seepage_out_salt_kg,bank_storage_in_m3,bank_storage_in_salt_kg,bank_storage_out_m3,bank_storage_out_salt_kg,max_cell_water_error_m3,max_cell_salt_error_kg",
    );
    let snowpack = world.snow().is_some();
    if snowpack {
        header.push_str(",snow_stored_m3,snowfall_m3,snowmelt_m3,max_cell_snow_error_m3");
    }
    let area = CELL_METRES.powi(2);
    replay_days(world, days, &header, |out, start, world, budget| {
        let mut regions = [Region::Hills, Region::River, Region::Lake, Region::Coast]
            .map(|region| (region, RegionalWaterBudget::default()));
        for (i, (tile, cell)) in world.terrain().iter().zip(budget).enumerate() {
            if !x.contains(&(i % WIDTH)) || !y.contains(&(i / WIDTH)) {
                continue;
            }
            let (_, region) = &mut regions[match tile.region {
                Region::Hills => 0,
                Region::River => 1,
                Region::Lake => 2,
                Region::Coast => 3,
            }];
            region.cells += 1;
            region.wet_cells +=
                usize::from(tile.surface_depth(cell.final_water[SURFACE].depth) >= WET);
            region.ground_head += tile.ground_head(cell.final_water[GROUND].depth);
            region.rain += cell.rain.depth;
            if snowpack {
                region.snow_stored += cell.snow_final_m;
                region.snowfall += cell.snowfall_m;
                region.snowmelt += cell.snowmelt_m;
                region.max_snow_error =
                    region.max_snow_error.max(cell.snow_balance_error_m().abs());
            }
            for (total, parcel) in [
                (&mut region.surface, cell.final_water[SURFACE]),
                (&mut region.bank_seepage_in, cell.bank_seepage_in),
                (&mut region.bank_seepage_out, cell.bank_seepage_out),
                (&mut region.bank_storage_in, cell.bank_storage_in),
                (&mut region.bank_storage_out, cell.bank_storage_out),
            ] {
                total.depth += parcel.depth;
                total.salt += parcel.salt;
            }
            for error in cell.balance_error() {
                region.max_water_error = region.max_water_error.max(error.depth.abs());
                region.max_salt_error = region.max_salt_error.max(error.salt.abs());
            }
        }
        for (name, region) in regions {
            if region.cells == 0 {
                continue;
            }
            write!(
                out,
                "{start},{},{name:?},{},{},{:.12e},{:.12e}",
                world.tick(),
                region.cells,
                region.wet_cells,
                region.ground_head / region.cells as f64,
                region.rain * area
            )?;
            for parcel in [
                region.surface,
                region.bank_seepage_in,
                region.bank_seepage_out,
                region.bank_storage_in,
                region.bank_storage_out,
            ] {
                write!(
                    out,
                    ",{:.12e},{:.12e}",
                    parcel.depth * area,
                    parcel.salt * area
                )?;
            }
            write!(
                out,
                ",{:.12e},{:.12e}",
                region.max_water_error * area,
                region.max_salt_error * area
            )?;
            if snowpack {
                for value in [
                    region.snow_stored,
                    region.snowfall,
                    region.snowmelt,
                    region.max_snow_error,
                ] {
                    write!(out, ",{:.12e}", value * area)?;
                }
            }
            writeln!(out)?;
        }
        Ok(())
    })
}

struct FlowSection {
    east: bool,
    cut: usize,
    span: RangeInclusive<usize>,
}

impl FlowSection {
    fn read(args: &mut impl Iterator<Item = OsString>) -> io::Result<Self> {
        let east = match args.next().as_deref().and_then(|value| value.to_str()) {
            Some("east") => true,
            Some("south") => false,
            _ => return Err(usage("--flow-series needs east or south after DAYS")),
        };
        let mut coordinate = || {
            args.next()
                .and_then(|value| value.to_str()?.parse::<usize>().ok())
                .ok_or_else(|| usage("--flow-series needs nonnegative CUT FIRST LAST coordinates"))
        };
        let (cut, first, last) = (coordinate()?, coordinate()?, coordinate()?);
        let (length, width) = if east {
            (WIDTH, HEIGHT)
        } else {
            (HEIGHT, WIDTH)
        };
        if cut >= length - 1 || last >= width || first > last {
            return Err(usage(
                "flow section needs an interior cut and a nonempty in-grid span",
            ));
        }
        Ok(Self {
            east,
            cut,
            span: first..=last,
        })
    }
}

fn flow_series_csv(world: World, days: u64, section: FlowSection) -> io::Result<()> {
    let header = "start_tick,end_tick,direction,cut,first,last,forward_m3,reverse_m3,net_m3,mean_net_m3_s,forward_advected_salt_kg,reverse_advected_salt_kg";
    let area = CELL_METRES.powi(2);
    let seconds = (TICKS_PER_DAY * MINUTES_PER_TICK * 60) as f64;
    replay_days(world, days, header, |out, start, world, budget| {
        let (mut forward_m3, mut reverse_m3) = (0.0, 0.0);
        let (mut forward_salt_kg, mut reverse_salt_kg) = (0.0, 0.0);
        for offset in section.span.clone() {
            let face = if section.east {
                &budget[index(section.cut, offset)].surface_east
            } else {
                &budget[index(offset, section.cut)].surface_south
            };
            forward_m3 += face.forward.depth * area;
            reverse_m3 += face.reverse.depth * area;
            forward_salt_kg += face.forward.salt * area;
            reverse_salt_kg += face.reverse.salt * area;
        }
        let direction = if section.east { "east" } else { "south" };
        let net = forward_m3 - reverse_m3;
        writeln!(
            out,
            "{start},{},{direction},{},{},{},{forward_m3:.12e},{reverse_m3:.12e},{net:.12e},{:.12e},{forward_salt_kg:.12e},{reverse_salt_kg:.12e}",
            world.tick(),
            section.cut,
            section.span.start(),
            section.span.end(),
            net / seconds
        )
    })
}

const FALLING_SNOW_CSV_COLUMNS: &str =
    ",upper_snow_formed_m3,upper_snow_melted_m3,upper_snow_sublimated_m3,upper_snow_at_ground_m3";
const SNOW_TRANSIT_CSV_COLUMNS: &str = ",upper_snow_transit_initial_m3,upper_snow_transit_final_m3,upper_snow_transit_balance_error_m3";

fn falling_snow_depths(cell: &CellBudget) -> [f64; 4] {
    [
        cell.upper_snow_formed_m,
        cell.upper_snow_melted_m,
        cell.upper_snow_sublimated_m,
        cell.upper_snow_at_ground_m,
    ]
}

fn snow_transit_depths(cell: &CellBudget) -> [f64; 3] {
    [
        cell.upper_snow_transit_initial_m,
        cell.upper_snow_transit_final_m,
        cell.falling_snow_balance_error_m(),
    ]
}

fn budget_csv(mut world: World) -> io::Result<()> {
    let bank_seepage = world.has_bank_seepage();
    let bank_storage = world.has_bank_storage();
    let nutrients = world.has_nutrient_cycle();
    let vegetation = world.vegetation().is_some();
    let soil_root_uptake = world
        .vegetation()
        .is_some_and(|canopy| canopy.has_soil_root_uptake());
    let tides = world.offshore().is_some();
    let ice = world.ice().is_some();
    let snow = world.snow().is_some();
    let falling_snow = world.snow().is_some_and(|snow| snow.has_falling_snow());
    let snow_transit = world
        .heat()
        .and_then(|heat| heat.snow_in_transit_m())
        .is_some();
    let snow_drift = world.heat().is_some_and(|heat| heat.has_snow_wind_drift());
    let rain_drift = world.heat().is_some_and(|heat| heat.has_rain_wind_drift());
    let soil = world.soil_water().is_some();
    let soil_ice = world.soil_water().is_some_and(|soil| soil.has_pore_ice());
    let upper = world.heat().and_then(|heat| heat.upper_vapor_m()).is_some();
    let clouds = world.heat().and_then(|heat| heat.clouds()).is_some();
    let cloud_shading = world.heat().is_some_and(|heat| heat.has_cloud_shading());
    let cloud_infrared = world.heat().is_some_and(|heat| heat.has_cloud_infrared());
    let regional_air = world.heat().and_then(|heat| heat.regional_air()).is_some();
    let rain_recycling = world.heat().is_some_and(|heat| heat.has_rain_recycling());
    let wind_heat = world
        .air_motion()
        .is_some_and(|motion| motion.transports_heat());
    let wind_gases = world
        .air_motion()
        .is_some_and(|motion| motion.transports_dry_gases());
    let circulation = world
        .air_motion()
        .is_some_and(|motion| motion.circulates_vapor());
    let start = world.tick();
    let budget = world
        .measure_day()
        .ok_or_else(|| usage("budget would exceed the maximum tick"))?;
    let end = world.tick();
    let area = CELL_METRES.powi(2);
    let mut out = BufWriter::new(io::stdout().lock());

    write!(out, "start_tick,end_tick,x,y,region")?;
    for phase in ["rain", "evaporation", "infiltration", "seepage"] {
        write!(out, ",{phase}_m3,{phase}_salt_kg")?;
        if nutrients {
            write!(out, ",{phase}_nutrient_kg")?;
        }
    }
    if nutrients {
        write!(out, ",surface_biological_nutrient_kg")?;
    }
    if vegetation {
        write!(
            out,
            ",canopy_ground_exchange_m3,canopy_ground_exchange_nutrient_kg,transpiration_m3"
        )?;
    }
    if tides {
        write!(out, ",offshore_exchange_m3,offshore_exchange_salt_kg")?;
        if nutrients {
            write!(out, ",offshore_exchange_nutrient_kg")?;
        }
    }
    if ice {
        write!(out, ",net_surface_frozen_m3")?;
    }
    if snow {
        write!(
            out,
            ",snow_initial_m3,snow_final_m3,snowfall_m3,snowmelt_m3,snow_balance_error_m3"
        )?;
    }
    if soil {
        for (name, _) in SOIL_BUDGET_TERMS {
            write!(out, ",{name}_m3,{name}_salt_kg,{name}_nutrient_kg")?;
        }
    }
    if soil_ice {
        write!(out, "{SOIL_ICE_CSV_COLUMNS}")?;
    }
    if soil_root_uptake {
        write!(
            out,
            ",canopy_soil_exchange_m3,canopy_soil_exchange_nutrient_kg"
        )?;
    }
    if upper {
        write!(
            out,
            ",upper_air_initial_m3,upper_air_final_m3,upper_air_from_lower_m3,upper_air_routed_m3,upper_air_rain_m3,upper_air_balance_error_m3"
        )?;
    }
    if rain_recycling {
        write!(out, ",upper_air_rain_evaporated_m3")?;
    }
    if falling_snow {
        write!(out, "{FALLING_SNOW_CSV_COLUMNS}")?;
    }
    if snow_transit {
        write!(out, "{SNOW_TRANSIT_CSV_COLUMNS}")?;
    }
    if snow_drift {
        write!(out, ",upper_snow_drift_m3")?;
    }
    if rain_drift {
        write!(out, ",upper_rain_drift_m3")?;
    }
    if wind_heat {
        write!(out, ",wind_sensible_heat_j")?;
    }
    if wind_gases {
        write!(out, ",wind_n2_mol,wind_o2_mol,wind_co2_mol")?;
    }
    if circulation {
        write!(out, ",wind_vertical_vapor_m3")?;
    }
    if clouds {
        write!(
            out,
            ",cloud_initial_m3,cloud_final_m3,cloud_routed_m3,cloud_from_vapor_m3,cloud_balance_error_m3"
        )?;
    }
    if cloud_shading {
        write!(out, ",cloud_reflected_shortwave_j")?;
    }
    if cloud_infrared {
        write!(out, ",cloud_net_longwave_j,sky_net_longwave_j")?;
    }
    if regional_air {
        write!(
            out,
            ",regional_vapor_m3,regional_cloud_m3,regional_sensible_j"
        )?;
    }
    for layer in ["surface", "ground", "vapor", "cave"] {
        for quantity in ["initial", "final", "routed", "balance_error"] {
            write!(out, ",{layer}_{quantity}_m3,{layer}_{quantity}_salt_kg")?;
            if nutrients {
                write!(out, ",{layer}_{quantity}_nutrient_kg")?;
            }
        }
    }
    for (enabled, prefix) in [
        (bank_seepage, "bank_seepage"),
        (bank_storage, "bank_storage"),
    ] {
        if !enabled {
            continue;
        }
        for direction in ["in", "out"] {
            write!(out, ",{prefix}_{direction}_m3,{prefix}_{direction}_salt_kg")?;
            if nutrients {
                write!(out, ",{prefix}_{direction}_nutrient_kg")?;
            }
        }
    }
    writeln!(out)?;

    for (i, cell) in budget.iter().enumerate() {
        write!(
            out,
            "{start},{end},{},{},{:?}",
            i % WIDTH,
            i / WIDTH,
            world.terrain()[i].region
        )?;
        for transfer in [cell.rain, cell.evaporation, cell.infiltration, cell.seepage] {
            write!(
                out,
                ",{:.12e},{:.12e}",
                transfer.depth * area,
                transfer.salt * area
            )?;
            if nutrients {
                write!(out, ",{:.12e}", transfer.nutrient * area)?;
            }
        }
        if nutrients {
            write!(out, ",{:.12e}", cell.biological_nutrient * area)?;
        }
        if vegetation {
            write!(
                out,
                ",{:.12e},{:.12e},{:.12e}",
                cell.canopy_ground_exchange.depth * area,
                cell.canopy_ground_exchange.nutrient * area,
                cell.transpiration_depth * area
            )?;
        }
        if tides {
            write!(
                out,
                ",{:.12e},{:.12e}",
                cell.offshore_exchange.depth * area,
                cell.offshore_exchange.salt * area
            )?;
            if nutrients {
                write!(out, ",{:.12e}", cell.offshore_exchange.nutrient * area)?;
            }
        }
        if ice {
            write!(out, ",{:.12e}", cell.frozen_surface_m * area)?;
        }
        if snow {
            for value in [
                cell.snow_initial_m,
                cell.snow_final_m,
                cell.snowfall_m,
                cell.snowmelt_m,
                cell.snow_balance_error_m(),
            ] {
                write!(out, ",{:.12e}", value * area)?;
            }
        }
        if soil {
            for (_, read) in SOIL_BUDGET_TERMS {
                let parcel = read(cell);
                write!(
                    out,
                    ",{:.12e},{:.12e},{:.12e}",
                    parcel.depth * area,
                    parcel.salt * area,
                    parcel.nutrient * area,
                )?;
            }
        }
        if soil_ice {
            for amount in soil_ice_depths(cell) {
                write!(out, ",{:.12e}", amount * area)?;
            }
        }
        if soil_root_uptake {
            write!(
                out,
                ",{:.12e},{:.12e}",
                cell.canopy_soil_exchange.depth * area,
                cell.canopy_soil_exchange.nutrient * area
            )?;
        }
        if upper {
            for value in [
                cell.upper_initial_m,
                cell.upper_final_m,
                cell.upper_exchange_m,
                cell.upper_routed_m,
                cell.upper_rain_m,
                cell.upper_air_balance_error_m(),
            ] {
                write!(out, ",{:.12e}", value * area)?;
            }
        }
        if rain_recycling {
            write!(out, ",{:.12e}", cell.upper_rain_evaporated_m * area)?;
        }
        if falling_snow {
            for amount in falling_snow_depths(cell) {
                write!(out, ",{:.12e}", amount * area)?;
            }
        }
        if snow_transit {
            for amount in snow_transit_depths(cell) {
                write!(out, ",{:.12e}", amount * area)?;
            }
        }
        if snow_drift {
            write!(out, ",{:.12e}", cell.upper_snow_drift_m * area)?;
        }
        if rain_drift {
            write!(out, ",{:.12e}", cell.upper_rain_drift_m * area)?;
        }
        if wind_heat {
            write!(out, ",{:.12e}", cell.routed_sensible_heat_j_m2 * area)?;
        }
        if wind_gases {
            for transfer in cell.routed_dry_gas_mol_m2 {
                write!(out, ",{:.12e}", transfer * area)?;
            }
        }
        if circulation {
            write!(out, ",{:.12e}", cell.wind_vertical_vapor_m * area)?;
        }
        if clouds {
            for volume in [
                cell.cloud_initial_m,
                cell.cloud_final_m,
                cell.cloud_routed_m,
                cell.upper_vapor_to_liquid_m,
                cell.cloud_balance_error_m(),
            ] {
                write!(out, ",{:.12e}", volume * area)?;
            }
        }
        if cloud_shading {
            write!(out, ",{:.12e}", cell.cloud_reflected_shortwave_j_m2 * area)?;
        }
        if cloud_infrared {
            write!(
                out,
                ",{:.12e},{:.12e}",
                cell.cloud_net_longwave_j_m2 * area,
                cell.sky_net_longwave_j_m2 * area
            )?;
        }
        if regional_air {
            for value in [
                cell.regional_vapor_m,
                cell.regional_cloud_m,
                cell.regional_sensible_j_m2,
            ] {
                write!(out, ",{:.12e}", value * area)?;
            }
        }
        for (layer, error) in cell.balance_error().into_iter().enumerate() {
            for quantity in [
                cell.initial[layer],
                cell.final_water[layer],
                cell.routed[layer],
                error,
            ] {
                write!(
                    out,
                    ",{:.12e},{:.12e}",
                    quantity.depth * area,
                    quantity.salt * area
                )?;
                if nutrients {
                    write!(out, ",{:.12e}", quantity.nutrient * area)?;
                }
            }
        }
        for (enabled, parcels) in [
            (bank_seepage, [cell.bank_seepage_in, cell.bank_seepage_out]),
            (bank_storage, [cell.bank_storage_in, cell.bank_storage_out]),
        ] {
            if !enabled {
                continue;
            }
            for parcel in parcels {
                write!(
                    out,
                    ",{:.12e},{:.12e}",
                    parcel.depth * area,
                    parcel.salt * area
                )?;
                if nutrients {
                    write!(out, ",{:.12e}", parcel.nutrient * area)?;
                }
            }
        }
        writeln!(out)?;
    }
    out.flush()
}

fn events_csv(mut world: World, days: u64) -> io::Result<()> {
    let ticks = days
        .checked_mul(TICKS_PER_DAY)
        .ok_or_else(|| usage("event replay would exceed the maximum tick"))?;
    world
        .tick()
        .checked_add(ticks)
        .ok_or_else(|| usage("event replay would exceed the maximum tick"))?;
    let area = CELL_METRES.powi(2);
    let mut out = BufWriter::new(io::stdout().lock());
    let paired = world.has_paired_reproduction();
    write!(
        out,
        "tick,event,id,parent,generation,x,y,age_ticks,energy,nutrient_kg,salt_optimum,affinity,motility,parent_salt_optimum,parent_affinity,parent_motility,mutated"
    )?;
    if paired {
        write!(out, ",other_parent,pair_drive")?;
    }
    writeln!(out)?;
    let mut events = Vec::new();
    let mut background = cfg!(windows)
        .then(|| host::Background::start(DEFAULT_BUSY_CPU_PERCENT))
        .transpose()?;
    for _ in 0..days {
        if host::stop_requested() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "event replay interrupted",
            ));
        }
        for _ in 0..TICKS_PER_DAY {
            world.step_observing_life(&mut events);
            write_life_events(&mut out, &world, &events, area, paired)?;
        }
        out.flush()?;
        if let Some(background) = &mut background {
            let sample = background.sample()?;
            background.pace(sample);
        }
    }
    Ok(())
}

fn write_life_events(
    out: &mut impl Write,
    world: &World,
    events: &[LifeEvent],
    area: f64,
    paired: bool,
) -> io::Result<()> {
    for event in events {
        let (kind, organism, parent) = match *event {
            LifeEvent::Birth {
                child,
                parent_genome,
                mutated,
            } => ("birth", child, Some((parent_genome, mutated))),
            LifeEvent::Death { organism } => ("death", organism, None),
        };
        let genome = organism.genome;
        write!(
            out,
            "{},{kind},{},{},{},{},{},{},{:.12e},{:.12e},{:.12e},{:.12e},{:.12e}",
            world.tick(),
            organism.id,
            organism.parent,
            organism.generation,
            organism.cell % WIDTH,
            organism.cell / WIDTH,
            organism.age,
            organism.energy,
            organism.nutrient * area,
            genome.salt_optimum,
            genome.affinity,
            genome.motility,
        )?;
        if let Some((parent, mutated)) = parent {
            write!(
                out,
                ",{:.12e},{:.12e},{:.12e},{}",
                parent.salt_optimum, parent.affinity, parent.motility, mutated
            )?;
        } else {
            write!(out, ",,,,")?;
        }
        if paired {
            write!(out, ",{},{:.12e}", organism.other_parent, genome.pair_drive)?;
        }
        writeln!(out)?;
    }
    Ok(())
}

fn basins_csv(world: &World) -> io::Result<()> {
    let mut out = BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "tick,bottom_x,bottom_y,floor_m,spill_m,area_m2,wet_area_m2,capacity_m3,water_m3,water_below_spill_m3,peak_water_level_m,salt_kg,spill_x,spill_y,coast_x,coast_y"
    )?;
    for basin in basins::analyze(world) {
        write!(
            out,
            "{},{},{},{:.9},{:.9},{:.3},{:.3},{:.9},{:.9},{:.9},",
            world.tick(),
            basin.bottom_cell % WIDTH,
            basin.bottom_cell / WIDTH,
            basin.floor_m,
            basin.spill_m,
            basin.area_m2,
            basin.wet_area_m2,
            basin.capacity_m3,
            basin.water_m3,
            basin.water_below_spill_m3
        )?;
        if let Some(peak) = basin.peak_water_level_m {
            write!(out, "{peak:.9}")?;
        }
        writeln!(
            out,
            ",{:.9},{},{},{},{}",
            basin.salt_kg,
            basin.spill_cell % WIDTH,
            basin.spill_cell / WIDTH,
            basin.coast_cell % WIDTH,
            basin.coast_cell / WIDTH
        )?;
    }
    out.flush()
}

fn basin_changes_csv(before: &World, after: &World) -> io::Result<()> {
    if before.tick() > after.tick() {
        return Err(usage(
            "--basin-changes expects the earlier checkpoint first",
        ));
    }
    if before.terrain_seed() != after.terrain_seed() {
        return Err(usage(
            "--basin-changes needs the same founding terrain in both checkpoints",
        ));
    }
    let mut out = BufWriter::new(io::stdout().lock());
    write!(
        out,
        "before_tick,after_tick,geometry,wet_change,route_changed,overlap_m2,successors,predecessors"
    )?;
    for prefix in ["before", "after"] {
        for field in [
            "bottom_x",
            "bottom_y",
            "spill_x",
            "spill_y",
            "coast_x",
            "coast_y",
            "spill_m",
            "area_m2",
            "wet_area_m2",
            "capacity_m3",
            "water_m3",
        ] {
            write!(out, ",{prefix}_{field}")?;
        }
    }
    writeln!(out)?;
    for change in basins::compare(before, after) {
        let (geometry, wet_change, route_changed) = match (change.before, change.after) {
            (Some(a), Some(b)) => {
                let geometry = match (change.successors > 1, change.predecessors > 1) {
                    (true, true) => "reorganized",
                    (true, false) => "split",
                    (false, true) => "merged",
                    (false, false) => "persisted",
                };
                let wet = match (a.wet_area_m2 > 0.0, b.wet_area_m2 > 0.0) {
                    (false, true) => "became_wet",
                    (true, false) => "became_dry",
                    _ => "",
                };
                let changed = if (a.spill_cell, a.coast_cell) != (b.spill_cell, b.coast_cell) {
                    "true"
                } else {
                    "false"
                };
                (geometry, wet, changed)
            }
            (Some(_), None) => ("lost", "", ""),
            (None, Some(_)) => ("formed", "", ""),
            (None, None) => unreachable!("a change needs at least one basin"),
        };
        write!(
            out,
            "{},{},{geometry},{wet_change},{route_changed},{:.3},{},{}",
            before.tick(),
            after.tick(),
            change.overlap_m2,
            change.successors,
            change.predecessors
        )?;
        for basin in [change.before, change.after] {
            if let Some(basin) = basin {
                for cell in [basin.bottom_cell, basin.spill_cell, basin.coast_cell] {
                    write!(out, ",{},{}", cell % WIDTH, cell / WIDTH)?;
                }
                write!(
                    out,
                    ",{:.9},{:.3},{:.3},{:.9},{:.9}",
                    basin.spill_m,
                    basin.area_m2,
                    basin.wet_area_m2,
                    basin.capacity_m3,
                    basin.water_m3
                )?;
            } else {
                write!(out, ",,,,,,,,,,,")?;
            }
        }
        writeln!(out)?;
    }
    out.flush()
}

#[cfg(test)]
mod wet_path_tests {
    use super::*;

    #[test]
    fn salty_water_breaks_fresh_reach_and_dry_ground_breaks_both_paths() {
        let neighbors = [
            [None, Some(1), None, None],
            [Some(0), Some(2), None, None],
            [Some(1), None, None, None],
        ];
        let mut water = [[Water::default(); 4]; 3];
        for cell in &mut water {
            cell[SURFACE].depth = WET;
        }
        assert_eq!(
            surface_reach(&water, &neighbors, 0, 2, true, |i| water[i][SURFACE].depth),
            (true, 3)
        );
        water[1][SURFACE].salt = WET;
        assert_eq!(
            surface_reach(&water, &neighbors, 0, 2, false, |i| water[i][SURFACE].depth),
            (true, 3)
        );
        assert_eq!(
            surface_reach(&water, &neighbors, 0, 2, true, |i| water[i][SURFACE].depth),
            (false, 1)
        );
        water[1][SURFACE].depth = WET / 2.0;
        assert_eq!(
            surface_reach(&water, &neighbors, 0, 2, false, |i| water[i][SURFACE].depth),
            (false, 1)
        );
        assert_eq!(
            surface_reach(&water, &neighbors, 1, 1, false, |i| water[i][SURFACE].depth),
            (false, 0)
        );
    }

    #[test]
    fn deepest_fresh_route_prefers_deeper_cells_and_can_trace_a_shallow_connection() {
        let neighbors = [
            [None, Some(1), None, Some(3)],
            [Some(0), Some(2), None, None],
            [Some(1), None, None, Some(4)],
            [None, Some(4), Some(0), None],
            [Some(3), None, Some(2), None],
        ];
        let mut water = [[Water::default(); 4]; 5];
        for (cell, depth) in water.iter_mut().zip([0.05, 0.005, 0.05, 0.03, 0.02]) {
            cell[SURFACE].depth = depth;
        }
        assert_eq!(
            deepest_fresh_route(&water, &neighbors, 0, 2, |i| water[i][SURFACE].depth),
            [0, 3, 4, 2]
        );
        water[4][SURFACE].salt = 0.02;
        assert_eq!(
            deepest_fresh_route(&water, &neighbors, 0, 2, |i| water[i][SURFACE].depth),
            [0, 1, 2]
        );
        water[1][SURFACE].depth = 0.0;
        assert!(
            deepest_fresh_route(&water, &neighbors, 0, 2, |i| water[i][SURFACE].depth).is_empty()
        );
        assert_eq!(
            deepest_fresh_route(&water, &neighbors, 0, 0, |i| water[i][SURFACE].depth),
            [0]
        );
    }
}
