use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use genesis_engine::world::{CAVE, GROUND, Region, SURFACE, WET, WIDTH};

use crate::{Orbit, Snapshot, View, terrain};

#[derive(Resource, Default)]
pub struct VisibleSurface(Vec<(usize, [Vec3; 3])>);

impl VisibleSurface {
    pub fn polygon(&mut self, cell: usize, points: &[Vec3]) {
        for i in 1..points.len().saturating_sub(1) {
            self.0.push((cell, [points[0], points[i], points[i + 1]]));
        }
    }

    fn pick(&self, ray: Ray3d) -> Option<usize> {
        self.0
            .iter()
            .filter_map(|&(cell, triangle)| distance(ray, triangle).map(|t| (cell, t)))
            .min_by(|(_, first), (_, second)| first.total_cmp(second))
            .map(|(cell, _)| cell)
    }
}

fn distance(ray: Ray3d, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let side = b - a;
    let edge = c - a;
    let orthogonal = ray.direction.cross(edge);
    let determinant = side.dot(orthogonal);
    if determinant <= 1e-6 {
        return None;
    }
    let origin = ray.origin - a;
    let u = origin.dot(orthogonal) / determinant;
    let normal = origin.cross(side);
    let v = ray.direction.dot(normal) / determinant;
    let t = edge.dot(normal) / determinant;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

#[derive(Resource, Default)]
pub struct Selection(Option<usize>);

#[derive(Component)]
pub struct Readout;

#[derive(Component)]
pub struct Marker;

pub fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Readout,
        Node {
            display: Display::None,
            position_type: PositionType::Absolute,
            top: px(116),
            right: px(20),
            padding: UiRect::axes(px(14), px(11)),
            border_radius: BorderRadius::all(px(8)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.035, 0.07, 0.085, 0.94)),
        Text::default(),
        TextFont::from_font_size(15.0),
        TextColor(Color::srgb(0.92, 0.96, 0.88)),
    ));
    commands.spawn((
        Marker,
        Mesh3d(meshes.add(Torus::new(0.29, 0.34))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.78, 0.37),
            unlit: true,
            ..default()
        })),
        Transform::default(),
        Visibility::Hidden,
    ));
}

pub fn select(
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &GlobalTransform), With<Orbit>>,
    buttons: Query<&Interaction, With<Button>>,
    mouse: Res<ButtonInput<MouseButton>>,
    surface: Res<VisibleSurface>,
    mut pressed: Local<Option<Vec2>>,
    mut selection: ResMut<Selection>,
) {
    let cursor = window.cursor_position();
    if mouse.just_pressed(MouseButton::Left) {
        *pressed = cursor.filter(|_| buttons.iter().all(|input| *input == Interaction::None));
    }
    if mouse.just_released(MouseButton::Left)
        && let Some(start) = pressed.take()
        && let Some(cursor) = cursor.filter(|cursor| cursor.distance_squared(start) < 16.0)
        && buttons.iter().all(|input| *input == Interaction::None)
        && let Ok(ray) = camera.0.viewport_to_world(camera.1, cursor)
    {
        selection.0 = surface.pick(ray);
    }
}

pub fn update(
    snapshot: Res<Snapshot>,
    view: Res<View>,
    selection: Res<Selection>,
    readout: Single<(&mut Text, &mut Node), With<Readout>>,
    marker: Single<(&mut Transform, &mut Visibility), With<Marker>>,
) {
    if !snapshot.is_changed() && !view.is_changed() && !selection.is_changed() {
        return;
    }
    let (mut text, mut panel) = readout.into_inner();
    let (mut transform, mut marker_visibility) = marker.into_inner();
    let Some(cell) = selection.0 else {
        panel.display = Display::None;
        *marker_visibility = Visibility::Hidden;
        return;
    };
    let world = &snapshot.world;
    let tile = world.terrain()[cell];
    let stores = world.water()[cell];
    let location = match tile.region {
        Region::Hills => "Hills",
        Region::River => "River",
        Region::Lake => "Lake",
        Region::Coast => "Coast",
    };
    let depth = tile.surface_depth(stores[SURFACE].depth);
    let water = if depth >= WET {
        format!(
            "{depth:.2} m  |  {:.2} kg/m3 salt",
            stores[SURFACE].salinity()
        )
    } else {
        format!("{:.1} mm  |  Below wet threshold", depth * 1000.0)
    };
    let head = tile.ground_head(stores[GROUND].depth);
    let population = world
        .population()
        .iter()
        .filter(|organism| organism.cell == cell)
        .count();
    text.0 = format!(
        "{location}  ({}, {})\nElevation   {:.1} m\nSurface     {water}\nWater table {:.1} m elevation\nOrganisms   {population}",
        cell % WIDTH,
        cell / WIDTH,
        tile.bed,
        head,
    );
    if tile.inset_channel
        && let Some(width) = world.inset_channel_width()
    {
        let area = tile.surface_wetted_fraction(stores[SURFACE].depth) * 100.0;
        text.0.push_str(&format!(
            "\nChannel     {} m wide | {:.0}% wetted area",
            width.metres(),
            area
        ));
    }
    if world.has_paired_reproduction()
        && let Some(organism) = world
            .population()
            .iter()
            .find(|organism| organism.cell == cell)
    {
        text.0.push_str(&format!(
            "\nLife        #{} | generation {}\nPairing trait {:.2}",
            organism.id, organism.generation, organism.genome.pair_drive
        ));
        if organism.other_parent != 0 {
            text.0.push_str(&format!(
                "\nParents     #{} and #{}",
                organism.parent, organism.other_parent
            ));
        }
    }
    let ice = world.ice().map_or(0.0, |ice| ice.depth(cell));
    if ice > 0.0 {
        text.0.push_str(&format!(
            "\nIce         {:.0} mm water equiv.",
            ice * 1_000.0
        ));
    }
    if let Some(snow) = world.snow() {
        text.0.push_str(&format!(
            "\nSnow        {:.1} mm water equiv.",
            snow.depth(cell) * 1_000.0
        ));
    }
    if let Some(&[rain, snow]) = snapshot.precipitation().and_then(|sample| sample.get(cell)) {
        text.0.push_str(&format!(
            "\nCloud precipitation · last {} min\nRain {:.3} mm | Snow {:.3} mm water equiv.",
            genesis_engine::world::MINUTES_PER_TICK,
            rain * 1_000.0,
            snow * 1_000.0,
        ));
    } else if view.precipitation {
        text.0.push_str("\nNo precipitation sample");
    }
    if let Some(soil) = world.soil_water() {
        let water = soil.water(cell);
        text.0.push_str(&format!(
            "\nSoil water  {:.1} mm water equiv. | {:.2} kg/m3 salt",
            water.depth * 1_000.0,
            water.salinity()
        ));
        if soil.has_pore_ice() {
            text.0.push_str(&format!(
                "\nPore ice    {:.1} mm water equiv.",
                soil.ice(cell) * 1_000.0
            ));
        }
    }
    if let Some(vegetation) = world.vegetation() {
        text.0.push_str(&format!(
            "\nCanopy      {:.0}%",
            vegetation.cells()[cell].cover() * 100.0
        ));
    }
    let mut visual_surface = tile.bed + depth + ice;
    if let Some(floor) = tile.cave_floor.filter(|_| view.cave) {
        let cave = tile.cave_depth(stores[CAVE].depth).unwrap_or_default();
        text.0.push_str(&format!("\nCave water  {cave:.2} m"));
        visual_surface = floor + cave;
    }
    transform.translation = terrain::point(
        (cell % WIDTH) as f32 + 0.5,
        (cell / WIDTH) as f32 + 0.5,
        visual_surface,
    ) + Vec3::Y * 0.12;
    panel.display = Display::Flex;
    *marker_visibility = Visibility::Visible;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_nearest_rendered_surface_from_above() {
        let mut surface = VisibleSurface::default();
        let bottom = [Vec3::ZERO, Vec3::Z, Vec3::X];
        surface.polygon(4, &bottom);
        surface.polygon(7, &bottom.map(|point| point + Vec3::Y));
        let above = Ray3d::new(Vec3::new(0.25, 2.0, 0.25), Dir3::NEG_Y);
        let beside = Ray3d::new(Vec3::new(1.25, 2.0, 0.25), Dir3::NEG_Y);
        assert_eq!(surface.pick(above), Some(7));
        assert_eq!(surface.pick(beside), None);
    }

    #[test]
    fn selecting_and_clearing_a_cell_updates_the_panel_and_marker() {
        let mut app = App::new();
        app.insert_resource(Snapshot {
            world: genesis_engine::world::World::new(42, false),
            path: None,
            follow: false,
            unavailable: false,
            open_error: false,
            needs_initial_load: false,
        })
        .init_resource::<View>()
        .insert_resource(Selection(Some(genesis_engine::world::index(24, 20))))
        .add_systems(Update, update);
        let panel = app
            .world_mut()
            .spawn((Readout, Text::default(), Node::default()))
            .id();
        let marker = app
            .world_mut()
            .spawn((Marker, Transform::default(), Visibility::Hidden))
            .id();

        app.update();
        assert_eq!(
            app.world().get::<Node>(panel).unwrap().display,
            Display::Flex
        );
        assert!(
            app.world()
                .get::<Text>(panel)
                .unwrap()
                .0
                .starts_with("Lake  (24, 20)")
        );
        assert_eq!(
            *app.world().get::<Visibility>(marker).unwrap(),
            Visibility::Visible
        );

        use genesis_engine::world::{InsetChannelWidth, Processes, World, index};
        app.world_mut().resource_mut::<Snapshot>().world = World::with_processes(
            42,
            true,
            Processes {
                channel_width: InsetChannelWidth::new(25),
                paired_reproduction: true,
                ..Processes::default()
            },
        );
        app.world_mut().resource_mut::<Selection>().0 = Some(index(5, 20));
        app.update();
        assert!(
            app.world()
                .get::<Text>(panel)
                .unwrap()
                .0
                .contains("25 m wide | 100% wetted area")
        );
        assert!(
            app.world()
                .get::<Text>(panel)
                .unwrap()
                .0
                .contains("Life        #1 | generation 0")
        );

        app.world_mut().resource_mut::<Selection>().0 = None;
        app.update();
        assert_eq!(
            app.world().get::<Node>(panel).unwrap().display,
            Display::None
        );
        assert_eq!(
            *app.world().get::<Visibility>(marker).unwrap(),
            Visibility::Hidden
        );
    }
}
