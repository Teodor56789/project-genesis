use bevy::asset::RenderAssetUsages;
use bevy::mesh::Indices;
use bevy::prelude::*;
use bevy::render::render_resource::PrimitiveTopology;
use genesis_engine::world::{CAVE, HEIGHT, SURFACE, WET, WIDTH, World, index};

const ELEVATION_SCALE: f32 = 0.075;

#[derive(Default)]
struct Geometry {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
}

impl Geometry {
    fn face(&mut self, points: &[Vec3], color: LinearRgba) {
        let normal = (points[1] - points[0])
            .cross(points[2] - points[0])
            .normalize_or_zero();
        if normal == Vec3::ZERO {
            return;
        }
        let start = self.positions.len() as u32;
        for point in points {
            self.positions.push(point.to_array());
            self.normals.push(normal.to_array());
            self.colors.push(color.to_f32_array());
        }
        for i in 1..points.len() as u32 - 1 {
            self.indices.extend([start, start + i, start + i + 1]);
        }
    }

    fn mesh(self) -> Mesh {
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.colors)
        .with_inserted_indices(Indices::U32(self.indices))
    }
}

pub struct SceneMeshes {
    pub land: Mesh,
    pub water: Option<Mesh>,
    pub life: Option<Mesh>,
}

pub fn build(world: &World, cutaway: bool) -> SceneMeshes {
    let mut land = Geometry::default();
    let mut water = Geometry::default();
    let mut life = Geometry::default();
    let surface_levels: Vec<_> = world
        .terrain()
        .iter()
        .zip(world.water())
        .map(|(tile, stores)| {
            let depth = tile.surface_depth(stores[SURFACE].depth);
            (depth >= WET).then(|| elevation(tile.bed + depth))
        })
        .collect();
    let mut corners = vec![(0.0, None); (WIDTH + 1) * (HEIGHT + 1)];
    for row in 0..=HEIGHT {
        for column in 0..=WIDTH {
            let mut sum = 0.0;
            let mut count = 0;
            let mut water_sum = 0.0;
            let mut wet_count = 0;
            for y in row.saturating_sub(1)..=row.min(HEIGHT - 1) {
                for x in column.saturating_sub(1)..=column.min(WIDTH - 1) {
                    let cell = index(x, y);
                    sum += world.terrain()[cell].bed;
                    count += 1;
                    if let Some(level) = surface_levels[cell] {
                        water_sum += level;
                        wet_count += 1;
                    }
                }
            }
            corners[row * (WIDTH + 1) + column] = (
                sum / f64::from(count),
                (wet_count > 0).then(|| water_sum / wet_count as f32),
            );
        }
    }
    let base = world
        .terrain()
        .iter()
        .map(|tile| elevation(tile.bed))
        .fold(-4.0, f32::min)
        - 1.0;
    let soil = color(0.28, 0.20, 0.16);
    let canopy = world.vegetation();
    let sediment = world.geomorphology();
    for (cell, (tile, stores)) in world.terrain().iter().zip(world.water()).enumerate() {
        let x = cell % WIDTH;
        let y = cell / WIDTH;
        let vertex = |x, y| {
            let (bed, level) = corners[y * (WIDTH + 1) + x];
            (point(x as f32, y as f32, bed), level)
        };
        let quad = [
            vertex(x, y),
            vertex(x, y + 1),
            vertex(x + 1, y + 1),
            vertex(x + 1, y),
        ];
        let center = point(x as f32 + 0.5, y as f32 + 0.5, tile.bed);
        let level = surface_levels[cell];
        let neighbors = [
            (x > 0).then(|| cell - 1),
            (y + 1 < HEIGHT).then(|| cell + WIDTH),
            (x + 1 < WIDTH).then(|| cell + 1),
            (y > 0).then(|| cell - WIDTH),
        ];
        let surface = stores[SURFACE];
        let water_render = level.map(|level| {
            let suspended = sediment.map_or(0.0, |model| {
                let fine = model.cells()[cell].suspended;
                let coarse = model
                    .coarse_cells()
                    .map_or(0.0, |grains| grains[cell].suspended);
                fine + 0.15 * coarse
            });
            (
                level,
                water_color(surface.salinity(), surface.depth, suspended),
            )
        });
        let cover = canopy.map(|field| field.cells()[cell].cover() as f32);
        let tint = land_color(tile.bed, surface.depth, tile.lava_height, cell, cover);
        let cave_floor = tile.cave_floor.filter(|_| cutaway).map(elevation);
        if let Some(floor) = cave_floor {
            let bottom = quad.map(|(p, _)| p.with_y(floor));
            land.face(&bottom, color(0.45, 0.34, 0.25));
            if let Some(depth) = tile
                .cave_depth(stores[CAVE].depth)
                .filter(|depth| *depth > 0.0)
            {
                let level = floor + elevation(depth) + 0.006;
                water.face(&bottom.map(|p| p.with_y(level)), color(0.23, 0.82, 0.87));
            }
        }
        for (edge, neighbor) in neighbors.into_iter().enumerate() {
            let (a, a_water) = quad[edge];
            let (b, b_water) = quad[(edge + 1) % 4];
            let mut mid = (a + b) / 2.0;
            let mut mid_water = level;
            if let Some(other) = neighbor {
                mid.y = elevation((tile.bed + world.terrain()[other].bed) / 2.0);
                mid_water = level.zip(surface_levels[other]).map(|(a, b)| (a + b) / 2.0);
            }
            for ((a, a_water), (b, b_water)) in [
                ((a, a_water), (mid, mid_water)),
                ((mid, mid_water), (b, b_water)),
            ] {
                if let Some(floor) = cave_floor {
                    if !neighbor.is_some_and(|cell| world.terrain()[cell].cave_floor.is_some()) {
                        land.face(&[a, b, b.with_y(floor), a.with_y(floor)], soil);
                    }
                    continue;
                }
                let facet = [center, a, b];
                land.face(&facet, tint);
                if let Some((level, water_tint)) = water_render {
                    let fill = submerged_triangle(
                        facet,
                        [level, a_water.unwrap_or(level), b_water.unwrap_or(level)],
                    );
                    if fill.len() >= 3 {
                        water.face(&fill, water_tint);
                    }
                }
                if neighbor.is_none() {
                    land.face(&[a, a.with_y(base), b.with_y(base), b], soil);
                }
            }
        }
    }
    for organism in world.population() {
        let cell = organism.cell;
        if cutaway && world.terrain()[cell].cave_floor.is_some() {
            continue;
        }
        let location = point(
            (cell % WIDTH) as f32 + 0.5,
            (cell / WIDTH) as f32 + 0.5,
            world.terrain()[cell].bed
                + world.terrain()[cell].surface_depth(world.water()[cell][SURFACE].depth),
        );
        let tint = if organism.genome.salt_optimum < 0.5 {
            color(0.99, 0.83, 0.27)
        } else if organism.genome.salt_optimum < 25.0 {
            color(0.66, 0.98, 0.54)
        } else {
            color(0.90, 0.62, 0.99)
        };
        let size = 0.15;
        life.face(
            &[
                location + Vec3::new(-size, 0.08, 0.0),
                location + Vec3::new(0.0, 0.08, size),
                location + Vec3::new(size, 0.08, 0.0),
                location + Vec3::new(0.0, 0.08, -size),
            ],
            tint,
        );
    }
    SceneMeshes {
        land: land.mesh(),
        water: (!water.indices.is_empty()).then(|| water.mesh()),
        life: (!life.indices.is_empty()).then(|| life.mesh()),
    }
}

fn submerged_triangle(points: [Vec3; 3], levels: [f32; 3]) -> Vec<Vec3> {
    let mut polygon = Vec::with_capacity(4);
    let mut previous = 2;
    for current in 0..3 {
        let previous_depth = levels[previous] - points[previous].y;
        let current_depth = levels[current] - points[current].y;
        if (previous_depth > 0.0) != (current_depth > 0.0) {
            let along = previous_depth / (previous_depth - current_depth);
            let edge = points[previous].lerp(points[current], along);
            polygon.push(edge.with_y(edge.y + 0.006));
        }
        if current_depth > 0.0 {
            polygon.push(points[current].with_y(levels[current] + 0.006));
        }
        previous = current;
    }
    polygon.dedup();
    if polygon.len() > 1 && polygon.first() == polygon.last() {
        polygon.pop();
    }
    polygon
}

fn elevation(metres: f64) -> f32 {
    metres as f32 * ELEVATION_SCALE
}

fn point(column: f32, row: f32, metres: f64) -> Vec3 {
    Vec3::new(
        column - WIDTH as f32 / 2.0,
        elevation(metres),
        row - HEIGHT as f32 / 2.0,
    )
}

fn color(red: f32, green: f32, blue: f32) -> LinearRgba {
    Color::srgb(red, green, blue).to_linear()
}

fn land_color(
    bed: f64,
    water_depth: f64,
    lava: f64,
    cell: usize,
    cover: Option<f32>,
) -> LinearRgba {
    if lava > 0.04 {
        return color(0.29, 0.26, 0.27);
    }
    if water_depth > WET || bed < 1.0 {
        return color(0.61, 0.52, 0.38);
    }
    let height = (bed as f32 / 75.0).clamp(0.0, 1.0);
    let x = (cell % WIDTH) as f32;
    let y = (cell / WIDTH) as f32;
    let patches = (x * 0.41 + y * 0.29).sin() * (y * 0.53 - x * 0.17).cos() * 0.028;
    if let Some(cover) = cover {
        return color(
            0.53 + 0.08 * height - 0.29 * cover + patches,
            0.44 + 0.08 * height + 0.07 * cover + patches,
            0.33 + 0.09 * height - 0.13 * cover,
        );
    }
    color(
        0.25 + 0.31 * height + patches,
        0.43 + 0.16 * height + patches,
        0.27 + 0.15 * height,
    )
}

fn water_color(salinity: f64, depth: f64, suspended: f64) -> LinearRgba {
    let blue = (salinity / 32.0).clamp(0.0, 1.0) as f32;
    let shade = (depth / 28.0).clamp(0.0, 1.0) as f32;
    let clear = [
        0.25 - 0.10 * blue - 0.03 * shade,
        0.61 - 0.19 * blue - 0.13 * shade,
        0.66 - 0.05 * blue - 0.11 * shade,
    ];
    let concentration = 2650.0 * suspended / depth.max(WET);
    let muddy = (concentration / (concentration + 0.35)) as f32;
    let [red, green, blue] =
        std::array::from_fn(|i| clear[i] + ([0.53, 0.40, 0.27][i] - clear[i]) * muddy);
    color(red, green, blue)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suspended_sediment_tints_the_same_water_depth_and_salinity() {
        let clear = water_color(30.0, 1.0, 0.0);
        let suspended = water_color(30.0, 1.0, 0.001);
        assert!(suspended.red > clear.red);
        assert!(suspended.blue < clear.blue);
    }

    #[test]
    fn shoreline_stops_at_the_interpolated_waterline() {
        let points = [
            Vec3::ZERO,
            Vec3::new(0.0, 2.0, 1.0),
            Vec3::new(1.0, 2.0, 0.0),
        ];
        let water = submerged_triangle(points, [1.0; 3]);
        assert_eq!(water.len(), 3);
        assert!(water.iter().all(|point| point.y == 1.006));
        assert!(water.iter().all(|point| point.x <= 0.5 && point.z <= 0.5));
        assert!(submerged_triangle(points, [-1.0; 3]).is_empty());
    }

    #[test]
    fn shoreline_preserves_a_vertex_on_the_waterline() {
        let points = [Vec3::ZERO, Vec3::new(0.0, 1.0, 1.0), Vec3::X];
        assert_eq!(submerged_triangle(points, [1.0; 3]).len(), 3);
    }

    #[test]
    fn an_uninhabited_world_still_has_renderable_land_and_water() {
        let world = World::new(42, false);
        for cutaway in [false, true] {
            let mesh = build(&world, cutaway);
            assert!(mesh.land.count_vertices() > WIDTH * HEIGHT);
            assert!(mesh.water.is_some());
            assert!(mesh.life.is_none());
            assert_eq!(world.tick(), 0);
        }
    }
}
