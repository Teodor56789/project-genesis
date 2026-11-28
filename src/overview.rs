use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use genesis_engine::world::{
    CAVE, CELL_METRES, HEIGHT, SPRING_OUTLET, SURFACE, TICKS_PER_DAY, WET, WIDTH, World,
};

const TEMPLATE: &str = include_str!("overview.html");

pub fn export(world: &World, destination: &Path) -> io::Result<()> {
    let mut out = BufWriter::new(
        File::options()
            .write(true)
            .create_new(true)
            .open(destination)?,
    );
    let (head, tail) = TEMPLATE
        .split_once("<!-- checkpoint data -->")
        .expect("checkpoint data marker");
    out.write_all(head.as_bytes())?;
    let mut residents = vec![None; world.terrain().len()];
    for resident in world.population() {
        residents[resident.cell] = Some(resident.genome.salt_optimum);
    }
    writeln!(
        out,
        "<script>const snapshot = {{width: {WIDTH}, height: {HEIGHT}, cellMetres: {CELL_METRES}, wet: {WET}, spring: {SPRING_OUTLET}, tick: {}n, day: {}n, population: {}, births: {}n, mutations: {}n, cells: [",
        world.tick(),
        world.tick() / TICKS_PER_DAY,
        world.population().len(),
        world.births(),
        world.mutations()
    )?;
    for ((tile, water), resident) in world.terrain().iter().zip(world.water()).zip(residents) {
        let surface = water[SURFACE];
        let cave_depth = tile.cave_depth(water[CAVE].depth);
        writeln!(
            out,
            "[{}, {}, {}, {}, {}],",
            tile.bed,
            tile.surface_depth(surface.depth),
            surface.salinity(),
            number_or_null(cave_depth),
            number_or_null(resident)
        )?;
    }
    writeln!(out, "]}};</script>")?;
    out.write_all(tail.as_bytes())?;
    out.flush()
}

fn number_or_null(value: Option<f64>) -> String {
    value.map_or_else(|| "null".to_owned(), |value| value.to_string())
}
