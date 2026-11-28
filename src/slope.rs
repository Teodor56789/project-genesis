//! Coarse mass wasting from local slope, soil strength and groundwater head.

use crate::canopy::Canopy;
use crate::geomorphology::Geomorphology;
use crate::world::{CELL_METRES, GROUND, Tile, Water, gravity};

const SOIL_DENSITY: f64 = 1_900.0;
const WATER_DENSITY: f64 = 1_000.0;
const FRICTION: f64 = 0.60;
const COHESION_PA: f64 = 40.0;
const MAX_MOVED_FRACTION: f64 = 0.25;
const ACTIVE_SOIL_METRES: f64 = 2.0;
const MAX_ROOT_COHESION_PA: f64 = 4_000.0;
const ROOT_DECAY_DEPTH_METRES: f64 = 0.80;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Landslides {
    pub transfers: u64,
    pub sediment_depth: f64,
    pub pore_water_depth: f64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Movement {
    pub from: usize,
    pub to: usize,
    pub sediment: f64,
    pub pore_water: f64,
}

pub(crate) fn movements(
    terrain: &[Tile],
    sediment: &Geomorphology,
    water: &[[Water; 4]],
    neighbors: &[[Option<usize>; 4]],
    roots: Option<&[Canopy]>,
    porosity: f64,
    output: &mut Vec<Movement>,
) {
    output.clear();
    let gravity = gravity();
    for (from, tile) in terrain.iter().copied().enumerate() {
        let thickness = sediment.total_at(from).bed.min(ACTIVE_SOIL_METRES);
        if thickness <= 0.0 {
            continue;
        }
        let Some(to) = neighbors[from]
            .iter()
            .flatten()
            .copied()
            .min_by(|&a, &b| terrain[a].bed.total_cmp(&terrain[b].bed))
        else {
            continue;
        };
        let slope = (tile.bed - terrain[to].bed) / CELL_METRES;
        if slope <= 0.0 {
            continue;
        }

        let ground = water[from][GROUND].depth;
        let water_table = tile.ground_head(ground);
        let saturated = (water_table - (tile.bed - thickness)).clamp(0.0, thickness);
        let gravity_normal = gravity / (1.0 + slope * slope);
        let overburden = SOIL_DENSITY * gravity_normal * thickness;
        let pore_pressure = WATER_DENSITY * gravity_normal * saturated;
        let driving = overburden * slope;
        let root_cohesion = roots.map_or(0.0, |cells| {
            MAX_ROOT_COHESION_PA
                * cells[from].cover()
                * (-thickness / ROOT_DECAY_DEPTH_METRES).exp()
        });
        let resistance = COHESION_PA + root_cohesion + FRICTION * (overburden - pore_pressure);
        if driving > resistance {
            let fraction = (1.0 - resistance / driving).min(MAX_MOVED_FRACTION);
            output.push(Movement {
                from,
                to,
                sediment: thickness * fraction,
                pore_water: (porosity * saturated * fraction).min(ground),
            });
        }
    }
}
