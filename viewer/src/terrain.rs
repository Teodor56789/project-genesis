use bevy::asset::RenderAssetUsages;
use bevy::mesh::Indices;
use bevy::prelude::*;
use bevy::render::render_resource::PrimitiveTopology;
use genesis_engine::world::{CAVE, GROUND, HEIGHT, SURFACE, WET, WIDTH, World, index};

use crate::inspection::VisibleSurface;

const ELEVATION_SCALE: f32 = 0.075;

#[derive(Default)]
struct Geometry {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    uv: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

impl Geometry {
    fn face(&mut self, points: &[Vec3], color: LinearRgba) {
        let normal = (points[1] - points[0])
            .cross(points[2] - points[0])
            .normalize_or_zero();
        self.shaded_face(points, normal, color);
    }

    fn shaded_face(&mut self, points: &[Vec3], normal: Vec3, color: LinearRgba) {
        if normal == Vec3::ZERO {
            return;
        }
        let start = self.positions.len() as u32;
        for point in points {
            self.positions.push(point.to_array());
            self.normals.push(normal.to_array());
            self.colors.push(color.to_f32_array());
            self.uv.push([0.0, 0.0]);
        }
        for i in 1..points.len() as u32 - 1 {
            self.indices.extend([start, start + i, start + i + 1]);
        }
    }

    fn water_face(&mut self, points: &[Vec3], depth_m: &[f32], tint: LinearRgba, salinity: f64) {
        let first = self.uv.len();
        self.face(points, tint);
        let salt = (salinity / 32.0).clamp(0.0, 1.0) as f32;
        for (uv, &depth) in self.uv[first..].iter_mut().zip(depth_m) {
            *uv = [depth, salt];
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
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.uv)
        .with_inserted_indices(Indices::U32(self.indices))
    }
}

pub struct SceneMeshes {
    pub land: Mesh,
    pub water: Option<Mesh>,
    pub life: Option<Mesh>,
    pub visible_surface: VisibleSurface,
}

/// A fixed map overlay of ground arrivals during the last saved interval.
pub fn precipitation_layer(world: &World, sample: &[[f32; 2]]) -> Option<Mesh> {
    let geometry = precipitation_geometry(world, sample);
    (!geometry.indices.is_empty()).then(|| geometry.mesh())
}

fn precipitation_geometry(world: &World, sample: &[[f32; 2]]) -> Geometry {
    let mut geometry = Geometry::default();
    for (cell, ((tile, stores), &[rain, snow])) in world
        .terrain()
        .iter()
        .zip(world.water())
        .zip(sample)
        .enumerate()
    {
        if rain == 0.0 && snow == 0.0 {
            continue;
        }
        let water = tile.surface_depth(stores[SURFACE].depth);
        let ice = world.ice().map_or(0.0, |ice| ice.depth(cell));
        let center = point(
            (cell % WIDTH) as f32 + 0.5,
            (cell / WIDTH) as f32 + 0.5,
            tile.bed + water + ice,
        ) + Vec3::Y * 0.48;
        if rain > 0.0 {
            let size = precipitation_symbol_size(rain);
            let origin = center + Vec3::X * if snow > 0.0 { -0.22 } else { 0.0 };
            let narrow = Vec3::X * (size * 0.23);
            let slant = Vec3::new(size * 0.42, 0.0, -size);
            geometry.face(
                &[
                    origin - slant - narrow,
                    origin + slant - narrow,
                    origin + slant + narrow,
                    origin - slant + narrow,
                ],
                color(0.18, 0.70, 1.0),
            );
        }
        if snow > 0.0 {
            let size = precipitation_symbol_size(snow) * 0.80;
            let origin = center + Vec3::X * if rain > 0.0 { 0.22 } else { 0.0 };
            geometry.face(
                &[
                    origin - Vec3::X * size,
                    origin - Vec3::Z * size,
                    origin + Vec3::X * size,
                    origin + Vec3::Z * size,
                ],
                color(0.96, 0.98, 1.0),
            );
        }
    }
    geometry
}

fn precipitation_symbol_size(depth: f32) -> f32 {
    0.13 + 0.19 * (depth / 0.002).sqrt().min(1.0)
}

pub fn build(world: &World, cutaway: bool) -> SceneMeshes {
    let mut land = Geometry::default();
    let mut water = Geometry::default();
    let mut life = Geometry::default();
    let mut visible_surface = VisibleSurface::default();
    let ice = world.ice();
    let surface_levels: Vec<_> = world
        .terrain()
        .iter()
        .zip(world.water())
        .enumerate()
        .map(|(cell, (tile, stores))| {
            let depth = tile.surface_depth(stores[SURFACE].depth);
            let frozen = ice.map_or(0.0, |ice| ice.depth(cell));
            (depth >= WET || frozen >= 0.003).then(|| elevation(tile.bed + depth + frozen))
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
    let soil = color(0.29, 0.24, 0.20);
    let rock = color(0.39, 0.35, 0.30);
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
            let mut tint = water_color(surface.salinity(), surface.depth, suspended);
            let frozen = ice.map_or(0.0, |ice| (ice.depth(cell) / 0.03).min(1.0));
            // The opaque water shader reads this channel as liquid fraction.
            tint.alpha = 1.0 - frozen as f32;
            (level, tint)
        });
        let cover = canopy.map(|field| field.cells()[cell].cover() as f32);
        let snow_cover = world.snow().map_or(0.0, |snow| snow.cover(cell)) as f32;
        let ground_head = tile.ground_head(stores[GROUND].depth);
        let moisture = (1.0 - (tile.bed - ground_head) / 7.0).clamp(0.0, 1.0) as f32;
        let cave_floor = tile.cave_floor.filter(|_| cutaway).map(elevation);
        if let Some(floor) = cave_floor {
            let bottom = quad.map(|(p, _)| p.with_y(floor));
            land.face(&bottom, color(0.58, 0.43, 0.31));
            visible_surface.polygon(cell, &bottom);
            if let Some(depth) = tile
                .cave_depth(stores[CAVE].depth)
                .filter(|depth| *depth > 0.0)
            {
                let level = floor + elevation(depth) + 0.006;
                let surface = bottom.map(|p| p.with_y(level));
                water.water_face(
                    &surface,
                    &[depth as f32; 4],
                    color(0.23, 0.82, 0.87),
                    stores[CAVE].salinity(),
                );
                visible_surface.polygon(cell, &surface);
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
                let normal = (a - center).cross(b - center).normalize_or_zero();
                let slope = (1.0 - normal.y).clamp(0.0, 1.0);
                let paint_point = center.lerp((a + b) / 2.0, 0.55);
                let tint = land_color(
                    paint_point,
                    level.is_some_and(|stage| stage + 0.025 > paint_point.y),
                    tile.lava_height,
                    cover,
                    moisture,
                    slope,
                )
                .mix(&color(0.89, 0.93, 0.97), snow_cover);
                land.shaded_face(&facet, normal, tint);
                visible_surface.polygon(cell, &facet);
                if let Some((level, water_tint)) = water_render {
                    let fill = submerged_triangle(
                        facet,
                        [level, a_water.unwrap_or(level), b_water.unwrap_or(level)],
                    );
                    if fill.len() >= 3 {
                        let mut points = [Vec3::ZERO; 4];
                        let mut depths = [0.0; 4];
                        for (i, &(point, depth)) in fill.iter().enumerate() {
                            points[i] = point;
                            depths[i] = depth;
                        }
                        let points = &points[..fill.len()];
                        water.water_face(points, &depths, water_tint, surface.salinity());
                        visible_surface.polygon(cell, points);
                    }
                }
                if neighbor.is_none() {
                    let seam_a = a.with_y(a.y * 0.22 + base * 0.78);
                    let seam_b = b.with_y(b.y * 0.22 + base * 0.78);
                    land.face(&[a, seam_a, seam_b, b], rock);
                    land.face(&[seam_a, a.with_y(base), b.with_y(base), seam_b], soil);
                }
            }
            if cave_floor.is_none() && level.is_none() && tile.lava_height <= 0.04 {
                let seed = (cell * 4 + edge) as u32;
                let along = 0.18 + 0.64 * scatter(seed, 1);
                let inward = 0.34 + 0.50 * scatter(seed, 2);
                let root = center.lerp(a.lerp(mid, along), inward);
                if let Some(cover) = cover.filter(|&cover| scatter(seed, 0) < cover.sqrt() * 0.32) {
                    tree(&mut land, root, seed, cover);
                } else if scatter(seed, 0) < 0.045 && (center.y - mid.y).abs() > 0.10 {
                    boulder(&mut land, root, seed);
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
        visible_surface,
    }
}

fn submerged_triangle(points: [Vec3; 3], levels: [f32; 3]) -> Vec<(Vec3, f32)> {
    let mut polygon = Vec::with_capacity(4);
    let mut previous = 2;
    for current in 0..3 {
        let previous_depth = levels[previous] - points[previous].y;
        let current_depth = levels[current] - points[current].y;
        if (previous_depth > 0.0) != (current_depth > 0.0) {
            let along = previous_depth / (previous_depth - current_depth);
            let edge = points[previous].lerp(points[current], along);
            polygon.push((edge.with_y(edge.y + 0.006), 0.0));
        }
        if current_depth > 0.0 {
            polygon.push((
                points[current].with_y(levels[current] + 0.006),
                current_depth / ELEVATION_SCALE,
            ));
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

pub(crate) fn point(column: f32, row: f32, metres: f64) -> Vec3 {
    Vec3::new(
        column - WIDTH as f32 / 2.0,
        elevation(metres),
        row - HEIGHT as f32 / 2.0,
    )
}

fn color(red: f32, green: f32, blue: f32) -> LinearRgba {
    Color::srgb(red, green, blue).to_linear()
}

fn scatter(seed: u32, lane: u32) -> f32 {
    let mut hash = seed.wrapping_add(lane.wrapping_mul(0x9e37_79b9));
    hash = (hash ^ (hash >> 16)).wrapping_mul(0x7feb_352d);
    hash = (hash ^ (hash >> 15)).wrapping_mul(0x846c_a68b);
    ((hash ^ (hash >> 16)) >> 8) as f32 / 16_777_216.0
}

fn tree(land: &mut Geometry, root: Vec3, seed: u32, cover: f32) {
    let height = (0.35 + 0.32 * scatter(seed, 3)) * (0.68 + 0.32 * cover);
    let width = height * (0.28 + 0.10 * scatter(seed, 4));
    let angle = scatter(seed, 5) * std::f32::consts::TAU;
    let ring: [Vec3; 5] = std::array::from_fn(|side| {
        let bearing = angle + side as f32 * std::f32::consts::TAU / 5.0;
        Vec3::new(bearing.cos(), 0.0, bearing.sin())
    });
    let green = scatter(seed, 6);
    let bark = color(0.32, 0.23, 0.17);
    for side in 0..ring.len() {
        let a = ring[side];
        let b = ring[(side + 1) % ring.len()];
        let foot_a = root + a * width * 0.19;
        let foot_b = root + b * width * 0.19;
        let crown_base = root + Vec3::Y * (height * 0.31);
        land.face(&[foot_a, crown_base, foot_b], bark);
        for (bottom, tip, radius, hue) in [
            (0.29, 0.76, 1.0, color(0.17, 0.34 + 0.15 * green, 0.21)),
            (0.53, 1.00, 0.72, color(0.22, 0.44 + 0.15 * green, 0.28)),
        ] {
            let branch = root + Vec3::Y * (height * bottom);
            let crown = root + Vec3::Y * (height * tip);
            land.face(
                &[
                    branch + a * width * radius,
                    crown,
                    branch + b * width * radius,
                ],
                hue,
            );
        }
    }
}

fn boulder(land: &mut Geometry, root: Vec3, seed: u32) {
    let size = 0.055 + 0.10 * scatter(seed, 8);
    let crown = root + Vec3::new(size * 0.17, size * 0.75, 0.0);
    let base = [Vec3::X, Vec3::Z, -Vec3::X, -Vec3::Z];
    for i in 0..base.len() {
        let a = root + base[i] * size;
        let b = root + base[(i + 1) % base.len()] * size;
        land.face(&[a, crown, b], color(0.45, 0.42, 0.37));
    }
}

fn land_color(
    point: Vec3,
    wet: bool,
    lava: f64,
    cover: Option<f32>,
    moisture: f32,
    slope: f32,
) -> LinearRgba {
    if lava > 0.04 {
        return color(0.29, 0.26, 0.27);
    }
    if wet || point.y < elevation(1.0) {
        return color(0.66, 0.57, 0.41);
    }
    let height = (point.y / elevation(74.0)).clamp(0.0, 1.0);
    let broad =
        (point.x * 0.23 + (point.z * 0.18).sin()).sin() * (point.z * 0.27 - point.x * 0.11).cos();
    let patches = (point.x * 0.55 - point.z * 0.24).sin() * (point.z * 0.45).cos();
    let green =
        (0.43 * moisture + 0.70 * cover.unwrap_or_default() + 0.18 * broad + 0.34).clamp(0.0, 1.0);
    let soil = color(
        0.49 + height * 0.04,
        0.40 + height * 0.08,
        0.27 + height * 0.13,
    );
    let meadow = color(0.22 + patches * 0.03, 0.39 + patches * 0.06, 0.19);
    let stone = color(0.43 + broad * 0.06, 0.44 + broad * 0.04, 0.39);
    let rocky = ((slope - 0.13) * 2.0).clamp(0.0, 0.8);
    soil.mix(&meadow, green).mix(&stone, rocky)
}

fn water_color(salinity: f64, depth: f64, suspended: f64) -> LinearRgba {
    let blue = (salinity / 32.0).clamp(0.0, 1.0) as f32;
    let shade = (depth / 28.0).clamp(0.0, 1.0) as f32;
    let clear = [
        0.18 - 0.10 * blue - 0.05 * shade,
        0.65 - 0.19 * blue - 0.22 * shade,
        0.65 + 0.05 * blue - 0.15 * shade,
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
    fn precipitation_overlay_uses_at_most_two_distinct_marks_per_cell() {
        let world = World::new(42, false);
        let mut sample = vec![[0.0, 0.0]; WIDTH * HEIGHT];
        assert!(precipitation_layer(&world, &sample).is_none());

        let cell = index(5, 15);
        sample[cell] = [0.0002, 0.0003];
        let mixed = precipitation_geometry(&world, &sample);
        assert_eq!(mixed.positions.len(), 8);
        assert_eq!(mixed.indices.len(), 12);
        assert_ne!(mixed.colors[0], mixed.colors[4]);
        assert!(
            mixed.positions[..4]
                .iter()
                .all(|position| position[0] < -26.5)
        );
        assert!(
            mixed.positions[4..]
                .iter()
                .all(|position| position[0] > -26.5)
        );

        sample[cell][1] = 0.0;
        let rain_only = precipitation_geometry(&world, &sample);
        assert_eq!(rain_only.positions.len(), 4);
        assert_eq!(rain_only.colors, mixed.colors[..4]);
    }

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
        assert!(water.iter().all(|(point, _)| point.y == 1.006));
        assert!(
            water
                .iter()
                .all(|(point, _)| point.x <= 0.5 && point.z <= 0.5)
        );
        assert_eq!(water.iter().filter(|(_, depth)| *depth == 0.0).count(), 2);
        assert!(
            water
                .iter()
                .any(|(_, depth)| (*depth - 1.0 / ELEVATION_SCALE).abs() < 1e-5)
        );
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
