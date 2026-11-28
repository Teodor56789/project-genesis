mod terrain;
mod worker;

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use bevy::app::AppExit;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll};
use bevy::prelude::*;
use bevy::render::RenderPlugin;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::render::settings::{Backends, RenderCreation, WgpuSettings};
use bevy::window::{FileDragAndDrop, PresentMode, PrimaryWindow};
use bevy::winit::{UpdateMode, WinitSettings};
use genesis_engine::checkpoint;
use genesis_engine::world::{TICKS_PER_DAY, World as SimWorld};

const USAGE: &str = "Usage: genesis-viewer [checkpoint] [--vulkan | --dx12] [--static] [--engine <path>] [--world-dir <path>]";
const SKY: Color = Color::srgb(0.11, 0.18, 0.21);

#[derive(Default)]
struct Options {
    path: Option<PathBuf>,
    backend: Option<Backends>,
    static_snapshot: bool,
    engine: Option<PathBuf>,
    world_dir: Option<PathBuf>,
}

impl Options {
    fn read(args: impl IntoIterator<Item = OsString>) -> Result<Option<Self>, String> {
        let mut options = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--help" | "-h") => return Ok(None),
                Some("--vulkan" | "--dx12") if options.backend.is_none() => {
                    options.backend = Some(if arg == "--dx12" {
                        Backends::DX12
                    } else {
                        Backends::VULKAN
                    });
                }
                Some("--static") => options.static_snapshot = true,
                Some("--engine" | "--world-dir") => {
                    let path = args
                        .next()
                        .ok_or_else(|| format!("{} needs a path", arg.to_string_lossy()))?;
                    if arg == "--engine" {
                        options.engine = Some(path.into());
                    } else {
                        options.world_dir = Some(path.into());
                    }
                }
                Some(option) if option.starts_with('-') => {
                    return Err(format!("Unexpected option {option}"));
                }
                _ if options.path.is_none() => options.path = Some(arg.into()),
                _ => return Err("Provide one checkpoint path".into()),
            }
        }
        Ok(Some(options))
    }
}

#[derive(Resource)]
struct Snapshot {
    world: SimWorld,
    path: Option<PathBuf>,
    follow: bool,
    unavailable: bool,
    open_error: bool,
    needs_initial_load: bool,
}

#[derive(Resource, Default)]
struct View {
    cave: bool,
    life: bool,
    saved_light: bool,
}

#[derive(Component)]
enum Layer {
    Land,
    Water,
    Life,
}

#[derive(Component)]
struct Status;

#[derive(Component)]
struct Orbit {
    center: Vec3,
    yaw: f32,
    pitch: f32,
    radius: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        Self {
            center: Vec3::ZERO,
            yaw: 0.16,
            pitch: 0.79,
            radius: 94.0,
        }
    }
}

impl Orbit {
    fn transform(&self) -> Transform {
        let direction = Vec3::new(
            self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.cos() * self.pitch.cos(),
        );
        Transform::from_translation(self.center + self.radius * direction)
            .looking_at(self.center, Vec3::Y)
    }
}

fn main() -> AppExit {
    match run() {
        Ok(exit) => exit,
        Err(err) => {
            eprintln!("Genesis Viewer: {err}\n{USAGE}");
            AppExit::error()
        }
    }
}

fn run() -> Result<AppExit, String> {
    let Some(options) = Options::read(std::env::args_os().skip(1))? else {
        println!("{USAGE}");
        return Ok(AppExit::Success);
    };
    let worker = worker::Controls::new(options.engine, options.world_dir);
    let (path, world) = match options.path {
        Some(path) => {
            let world =
                checkpoint::load(&path).map_err(|err| format!("{}: {err}", path.display()))?;
            (Some(path), world)
        }
        None => worker.latest_world().map_or_else(
            || (None, SimWorld::new(42, true)),
            |(path, world)| (Some(path), world),
        ),
    };
    let settings = WgpuSettings::default();
    let render = RenderCreation::Automatic(WgpuSettings {
        backends: options.backend.or(settings.backends),
        ..settings
    });
    Ok(App::new()
        .add_plugins(
            DefaultPlugins
                .set(RenderPlugin {
                    render_creation: render,
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Genesis · Watershed".into(),
                        resolution: (1200, 790).into(),
                        present_mode: PresentMode::AutoVsync,
                        ..default()
                    }),
                    ..default()
                }),
        )
        .insert_resource(WinitSettings {
            focused_mode: UpdateMode::Continuous,
            unfocused_mode: UpdateMode::reactive_low_power(Duration::from_millis(250)),
        })
        .insert_resource(ClearColor(SKY))
        .insert_resource(Snapshot {
            world,
            follow: !options.static_snapshot,
            path,
            unavailable: false,
            open_error: false,
            needs_initial_load: false,
        })
        .insert_resource(worker)
        .init_resource::<View>()
        .add_systems(Startup, (setup, worker::setup))
        .add_systems(
            Update,
            (
                open_dropped_checkpoint,
                worker::poll,
                worker::click,
                poll_checkpoint,
                orbit_camera,
                controls,
                update_layers,
                update_status,
                worker::update_notice,
            )
                .chain(),
        )
        .run())
}

fn setup(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    adapter: Res<RenderAdapterInfo>,
) {
    println!("Graphics adapter: {} ({:?})", adapter.name, adapter.backend);
    let orbit = Orbit::default();
    commands.spawn((
        Camera3d::default(),
        Tonemapping::ReinhardLuminance,
        orbit.transform(),
        orbit,
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 8_000.0,
            shadows_enabled: true,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(EulerRot::YXZ, -0.8, -0.85, 0.0)),
    ));
    commands.spawn((
        Layer::Land,
        Mesh3d::default(),
        MeshMaterial3d(materials.add(StandardMaterial {
            perceptual_roughness: 0.92,
            ..default()
        })),
    ));
    commands.spawn((
        Layer::Water,
        Mesh3d::default(),
        MeshMaterial3d(materials.add(StandardMaterial {
            perceptual_roughness: 0.28,
            reflectance: 0.36,
            ..default()
        })),
    ));
    commands.spawn((
        Layer::Life,
        Mesh3d::default(),
        MeshMaterial3d(materials.add(StandardMaterial {
            unlit: true,
            ..default()
        })),
        Visibility::Hidden,
    ));
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            top: px(18),
            left: px(20),
            padding: UiRect::axes(px(14), px(9)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.045, 0.095, 0.10, 0.88)),
        Text::default(),
        TextFont::from_font_size(17.0),
        TextColor(Color::srgb(0.92, 0.96, 0.88)),
        Status,
    ));
    commands.spawn((
        Node { position_type: PositionType::Absolute, bottom: px(18), left: px(20), right: px(20), padding: UiRect::axes(px(14), px(9)), ..default() },
        BackgroundColor(Color::srgba(0.045, 0.095, 0.10, 0.88)),
        Text::new("Drop a .genesis file to open it\nDrag to orbit  |  Right-drag to pan  |  Scroll to zoom  |  R Reset  |  C Cave  |  L Life  |  T Saved lighting"),
        TextFont::from_font_size(15.0),
        TextColor(Color::srgb(0.86, 0.92, 0.85)),
    ));
}

fn open_dropped_checkpoint(
    mut files: MessageReader<FileDragAndDrop>,
    mut snapshot: ResMut<Snapshot>,
) {
    let path = files
        .read()
        .filter_map(|event| match event {
            FileDragAndDrop::DroppedFile { path_buf, .. } => Some(path_buf),
            _ => None,
        })
        .last();
    let Some(path) = path else {
        return;
    };
    match checkpoint::load(path) {
        Ok(world) => {
            snapshot.world = world;
            snapshot.path =
                Some(checkpoint::control_path(path, "").unwrap_or_else(|_| path.clone()));
            snapshot.unavailable = false;
            snapshot.open_error = false;
            snapshot.needs_initial_load = false;
        }
        Err(error) => {
            eprintln!("Genesis Viewer: {}: {error}", path.display());
            snapshot.open_error = true;
        }
    }
}

fn poll_checkpoint(time: Res<Time>, mut snapshot: ResMut<Snapshot>, mut next_check: Local<f64>) {
    if !snapshot.follow || time.elapsed_secs_f64() < *next_check {
        return;
    }
    *next_check = time.elapsed_secs_f64() + 1.0;
    let Some(path) = snapshot.path.as_deref() else {
        return;
    };
    match checkpoint::load(path) {
        Ok(world) => {
            if snapshot.needs_initial_load || world.tick() != snapshot.world.tick() {
                snapshot.world = world;
                snapshot.needs_initial_load = false;
            }
            if snapshot.unavailable {
                snapshot.unavailable = false;
            }
        }
        Err(_) if !snapshot.unavailable => snapshot.unavailable = true,
        Err(_) => (),
    }
}

fn orbit_camera(
    camera: Single<(&mut Orbit, &mut Transform)>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
) {
    let (mut orbit, mut transform) = camera.into_inner();
    if keys.just_pressed(KeyCode::KeyR) {
        *orbit = Orbit::default();
    }
    let delta = motion.delta;
    if mouse.pressed(MouseButton::Left) && delta != Vec2::ZERO {
        orbit.yaw -= delta.x * 0.005;
        orbit.pitch = (orbit.pitch + delta.y * 0.005).clamp(0.13, 1.53);
    }
    if mouse.pressed(MouseButton::Right) && delta != Vec2::ZERO {
        let scale = orbit.radius * 0.0018;
        let east = Vec3::new(orbit.yaw.cos(), 0.0, -orbit.yaw.sin());
        let south = Vec3::new(orbit.yaw.sin(), 0.0, orbit.yaw.cos());
        orbit.center += (-delta.x * east - delta.y * south) * scale;
    }
    if scroll.delta.y != 0.0 {
        let zoom = scroll.delta.y.clamp(-5.0, 5.0);
        orbit.radius = (orbit.radius * (-0.13 * zoom).exp()).clamp(3.0, 130.0);
    }
    if orbit.is_changed() {
        *transform = orbit.transform();
    }
}

fn controls(
    keys: Res<ButtonInput<KeyCode>>,
    mut view: ResMut<View>,
    mut exit: MessageWriter<AppExit>,
) {
    if keys.just_pressed(KeyCode::Escape) {
        exit.write(AppExit::Success);
    }
    if keys.just_pressed(KeyCode::KeyC) {
        view.cave = !view.cave;
    }
    if keys.just_pressed(KeyCode::KeyL) {
        view.life = !view.life;
    }
    if keys.just_pressed(KeyCode::KeyT) {
        view.saved_light = !view.saved_light;
    }
}

fn update_layers(
    snapshot: Res<Snapshot>,
    view: Res<View>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut layers: Query<(&Layer, &mut Mesh3d, &mut Visibility)>,
    sun: Single<&mut DirectionalLight>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut sky: ResMut<ClearColor>,
) {
    if !snapshot.is_changed() && !view.is_changed() {
        return;
    }
    let new = terrain::build(&snapshot.world, view.cave);
    let land = Some(meshes.add(new.land));
    let water = new.water.map(|mesh| meshes.add(mesh));
    let life = new.life.map(|mesh| meshes.add(mesh));
    for (layer, mut mesh, mut visible) in &mut layers {
        let (handle, show) = match layer {
            Layer::Land => (&land, true),
            Layer::Water => (&water, true),
            Layer::Life => (&life, view.life),
        };
        mesh.0 = handle.clone().unwrap_or_default();
        *visible = if show && handle.is_some() {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
    let light = if view.saved_light {
        snapshot.world.light() as f32
    } else {
        1.0
    };
    sun.into_inner().illuminance = light * 8_000.0;
    ambient.brightness = 28.0 + light * 157.0;
    sky.0 = Color::srgb(
        0.025 + 0.085 * light,
        0.039 + 0.141 * light,
        0.073 + 0.137 * light,
    );
}

fn update_status(
    snapshot: Res<Snapshot>,
    view: Res<View>,
    mut label: Single<&mut Text, With<Status>>,
    mut window: Single<&mut Window, With<PrimaryWindow>>,
) {
    if !snapshot.is_changed() && !view.is_changed() {
        return;
    }
    let tick = snapshot.world.tick();
    let mode = if snapshot.open_error {
        "Could not open file; showing last snapshot"
    } else if snapshot.unavailable {
        "Waiting for checkpoint"
    } else if snapshot.path.is_some() && snapshot.follow {
        "Following checkpoint"
    } else if snapshot.path.is_some() {
        "Saved snapshot"
    } else {
        "Founding snapshot"
    };
    window.title = format!("Genesis · Watershed · Tick {tick}");
    label.0 = format!(
        "{mode}  |  Day {}  |  Tick {tick}  |  {} living{}{}{}",
        tick / TICKS_PER_DAY,
        snapshot.world.population().len(),
        if snapshot.world.has_root_stability() {
            "  |  Rooted slopes"
        } else {
            ""
        },
        if view.cave { "  |  Cave cutaway" } else { "" },
        if view.saved_light {
            "  |  Saved lighting"
        } else {
            ""
        }
    );
}
