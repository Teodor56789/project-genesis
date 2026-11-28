use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use bevy::prelude::*;
use genesis_engine::checkpoint;

use crate::Snapshot;

#[derive(Clone, Copy)]
pub(super) enum Preset {
    Reference,
    Evolving,
}

impl Preset {
    fn options(self) -> &'static [&'static str] {
        match self {
            Self::Reference => &[],
            Self::Evolving => &[
                "--root-stability",
                "--seasons",
                "--thermal-wind",
                "--ice",
                "--greenhouse",
                "--tides",
                "--karst",
                "--tectonics",
                "--lava-flow",
            ],
        }
    }
}

#[derive(Component, Clone, Copy)]
pub(super) enum Action {
    New(Preset),
    Pause,
    Resume,
}

#[derive(Component)]
pub(super) struct Notice;

struct Running {
    checkpoint: PathBuf,
    log: PathBuf,
    process: Child,
}

#[derive(Resource)]
pub struct Controls {
    engine: Option<PathBuf>,
    world_dir: PathBuf,
    children: Vec<Running>,
    notice: String,
}

impl Controls {
    pub fn new(engine: Option<PathBuf>, world_dir: Option<PathBuf>) -> Self {
        Self {
            engine: engine.or_else(find_engine),
            world_dir: world_dir.unwrap_or_else(default_world_dir),
            children: Vec::new(),
            notice: String::new(),
        }
    }

    pub fn latest_world(&self) -> Option<(PathBuf, genesis_engine::world::World)> {
        let mut saves: Vec<_> = fs::read_dir(&self.world_dir)
            .ok()?
            .filter_map(|entry| {
                let entry = entry.ok()?;
                if !entry.file_type().ok()?.is_dir()
                    || !entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("watershed-")
                {
                    return None;
                }
                let path = entry.path().join("watershed.genesis");
                Some((path.metadata().ok()?.modified().ok()?, path))
            })
            .collect();
        saves.sort_unstable();
        saves.into_iter().rev().find_map(|(_, path)| {
            let world = checkpoint::load(&path).ok()?;
            let path = checkpoint::control_path(&path, "").unwrap_or(path);
            Some((path, world))
        })
    }

    fn action(&mut self, action: Action, path: Option<&Path>) -> io::Result<Option<PathBuf>> {
        match (action, path) {
            (Action::New(preset), _) => {
                self.engine_path()?;
                let directory = next_world_dir(&self.world_dir)?;
                let path = directory.join("watershed.genesis");
                self.launch(&path, Some(preset))?;
                self.notice = format!("Worker started. Saves: {}", directory.display());
                Ok(Some(path))
            }
            (Action::Pause, Some(path)) => {
                checkpoint::request_pause(path)?;
                self.notice =
                    "Pause requested. The worker will finish saving before it exits.".into();
                Ok(None)
            }
            (Action::Resume, Some(path)) => {
                let path = checkpoint::control_path(path, "")?;
                self.launch(&path, None)?;
                self.notice = "Worker started from the selected save.".into();
                Ok(Some(path))
            }
            (_, None) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Open a checkpoint first",
            )),
        }
    }

    fn engine_path(&self) -> io::Result<PathBuf> {
        self.engine
            .as_ref()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Worker executable missing. Build Genesis Engine or use --engine <path>.",
                )
            })?
            .canonicalize()
    }

    fn launch(&mut self, path: &Path, preset: Option<Preset>) -> io::Result<()> {
        if self.children.iter().any(|worker| worker.checkpoint == path) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "A worker started here is still running for this world",
            ));
        }
        let engine = self.engine_path()?;
        let log = checkpoint::sidecar(path, &format!(".worker-{}.log", timestamp()));
        let output = File::create_new(&log)?;
        let mut process = Command::new(engine);
        process
            .arg(if preset.is_some() { "new" } else { "resume" })
            .arg(path)
            .args(["--save-secs", "5"])
            .stdin(Stdio::null())
            .stdout(output.try_clone()?)
            .stderr(output);
        if let Some(preset) = preset {
            process.args(preset.options());
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            process.creation_flags(CREATE_NO_WINDOW);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            process.process_group(0);
        }
        self.children.push(Running {
            checkpoint: path.to_owned(),
            log,
            process: process.spawn()?,
        });
        Ok(())
    }
}

pub fn setup(mut commands: Commands) {
    commands
        .spawn((Node {
            position_type: PositionType::Absolute,
            top: px(64),
            left: px(20),
            right: px(20),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Start,
            row_gap: px(6),
            ..default()
        },))
        .with_children(|panel| {
            panel
                .spawn(Node {
                    column_gap: px(7),
                    row_gap: px(6),
                    flex_wrap: FlexWrap::Wrap,
                    ..default()
                })
                .with_children(|row| {
                    for (action, label) in [
                        (Action::New(Preset::Reference), "New reference world"),
                        (Action::New(Preset::Evolving), "New evolving world"),
                        (Action::Pause, "Pause"),
                        (Action::Resume, "Resume"),
                    ] {
                        row.spawn((
                            Button,
                            action,
                            Node {
                                padding: UiRect::axes(px(12), px(7)),
                                border_radius: BorderRadius::all(px(7)),
                                ..default()
                            },
                            BackgroundColor(button_color(Interaction::None)),
                        ))
                        .with_child((
                            Text::new(label),
                            TextFont::from_font_size(15.0),
                            TextColor(Color::srgb(0.92, 0.96, 0.88)),
                        ));
                    }
                });
            panel.spawn((
                Text::default(),
                TextFont::from_font_size(14.0),
                TextColor(Color::srgb(0.98, 0.92, 0.72)),
                Notice,
            ));
        });
}

type Buttons<'w, 's> = Query<
    'w,
    's,
    (
        &'static Interaction,
        &'static Action,
        &'static mut BackgroundColor,
    ),
    Changed<Interaction>,
>;

pub fn click(mut buttons: Buttons, mut controls: ResMut<Controls>, mut snapshot: ResMut<Snapshot>) {
    for (&interaction, &action, mut color) in &mut buttons {
        color.0 = button_color(interaction);
        if interaction != Interaction::Pressed {
            continue;
        }
        match controls.action(action, snapshot.path.as_deref()) {
            Ok(Some(path)) => {
                snapshot.path = Some(path);
                snapshot.follow = true;
                snapshot.needs_initial_load = true;
                snapshot.unavailable = true;
                snapshot.open_error = false;
            }
            Ok(None) => (),
            Err(error) => controls.notice = error.to_string(),
        }
    }
}

pub fn poll(
    mut controls: ResMut<Controls>,
    snapshot: Res<Snapshot>,
    time: Res<Time>,
    mut next: Local<f64>,
) {
    if controls.children.is_empty() || time.elapsed_secs_f64() < *next {
        return;
    }
    *next = time.elapsed_secs_f64() + 0.25;
    let mut index = 0;
    while index < controls.children.len() {
        match controls.children[index].process.try_wait() {
            Ok(Some(status)) => {
                let worker = controls.children.swap_remove(index);
                if snapshot.path.as_deref() == Some(worker.checkpoint.as_path()) {
                    controls.notice = exit_message(&worker.log).unwrap_or_else(|| {
                        format!("Worker ended ({status}). Log: {}", worker.log.display())
                    });
                }
            }
            Ok(None) => index += 1,
            Err(err) => {
                controls.notice = format!("Could not check the worker: {err}");
                index += 1;
            }
        }
    }
}

pub fn update_notice(
    controls: Res<Controls>,
    label: Single<(&mut Text, &mut Visibility), With<Notice>>,
) {
    if controls.is_changed() {
        let (mut text, mut visible) = label.into_inner();
        text.0 = controls.notice.clone();
        *visible = if controls.notice.is_empty() {
            Visibility::Hidden
        } else {
            Visibility::Visible
        };
    }
}

fn button_color(interaction: Interaction) -> Color {
    match interaction {
        Interaction::Pressed => Color::srgb(0.17, 0.37, 0.32),
        Interaction::Hovered => Color::srgb(0.17, 0.28, 0.25),
        Interaction::None => Color::srgb(0.10, 0.20, 0.19),
    }
}

fn timestamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn next_world_dir(base: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(base)?;
    let time = timestamp();
    for attempt in 0.. {
        let candidate = base.join(format!("watershed-{time}-{attempt}"));
        match fs::create_dir(&candidate) {
            Ok(()) => return candidate.canonicalize(),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

fn default_world_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map_or_else(
        || PathBuf::from("runs"),
        |dir| PathBuf::from(dir).join("Genesis").join("Worlds"),
    )
}

fn find_engine() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let mut name = OsString::from("genesis-engine");
    name.push(std::env::consts::EXE_SUFFIX);
    let adjacent = exe.with_file_name(&name);
    if adjacent.is_file() {
        return Some(adjacent);
    }
    let root = exe.ancestors().nth(4)?;
    let source_build = root.join("target").join("release").join(name);
    source_build.is_file().then_some(source_build)
}

fn exit_message(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let from_end = file.metadata().ok()?.len().min(8192);
    file.seek(SeekFrom::End(-(from_end as i64))).ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    String::from_utf8_lossy(&tail)
        .lines()
        .rev()
        .find(|line| {
            line.starts_with("Genesis Engine:")
                || (line.starts_with("Run ") && line.contains("Saved tick"))
        })
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::{Duration, Instant};

    fn wait_for<T>(mut check: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(value) = check() {
                return value;
            }
            assert!(
                Instant::now() < deadline,
                "worker did not reach the expected state"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    struct PauseOnDrop(PathBuf);

    impl Drop for PauseOnDrop {
        fn drop(&mut self) {
            let _ = checkpoint::request_pause(&self.0);
        }
    }

    #[test]
    #[ignore = "needs the built release engine in target/release"]
    fn evolving_world_buttons_start_pause_and_resume_before_viewer_drops_its_handle() {
        exercise_buttons(Preset::Evolving, |world| {
            assert!(world.has_root_stability() && world.has_seasons() && world.has_weather());
            assert!(world.vegetation().is_some() && world.atmosphere().is_some());
            assert!(world.heat().is_some() && world.ice().is_some() && world.has_greenhouse());
            assert!(world.karst().is_some() && world.offshore().is_some());
            assert!(world.crust().is_some() && world.lava().is_some());
        });
    }

    #[test]
    #[ignore = "needs the built release engine in target/release"]
    fn reference_world_keeps_the_base_processes() {
        exercise_buttons(Preset::Reference, |world| {
            assert!(world.atmosphere().is_none() && world.geomorphology().is_none());
            assert!(!world.has_seasons() && !world.has_root_stability());
        });
    }

    fn exercise_buttons(preset: Preset, assert_processes: impl Fn(&genesis_engine::world::World)) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let binary = format!("genesis-engine{}", std::env::consts::EXE_SUFFIX);
        let worlds = root
            .join("runs/viewer-worker-test")
            .join(timestamp().to_string());
        let controls = Controls::new(
            Some(root.join("target/release").join(binary)),
            Some(worlds.clone()),
        );
        let mut app = App::new();
        app.insert_resource(controls)
            .insert_resource(Snapshot {
                world: genesis_engine::world::World::new(42, true),
                path: None,
                follow: true,
                unavailable: false,
                open_error: false,
                needs_initial_load: false,
            })
            .add_systems(Update, click);

        let press = |app: &mut App, action| {
            app.world_mut()
                .spawn((action, Interaction::Pressed, BackgroundColor::default()));
            app.update();
        };
        press(&mut app, Action::New(preset));
        let path = app.world().resource::<Snapshot>().path.clone().unwrap();
        let _cleanup = PauseOnDrop(path.clone());
        assert_processes(&wait_for(|| checkpoint::load(&path).ok()));
        press(&mut app, Action::Pause);
        let result = wait_for(|| {
            app.world_mut().resource_mut::<Controls>().children[0]
                .process
                .try_wait()
                .unwrap()
        });
        assert!(result.success());
        let previous = checkpoint::load(&path).unwrap().tick();
        let ended = app
            .world_mut()
            .resource_mut::<Controls>()
            .children
            .pop()
            .unwrap();
        assert!(
            exit_message(&ended.log)
                .unwrap()
                .contains("paused by request")
        );

        press(&mut app, Action::Resume);
        assert_eq!(app.world().resource::<Controls>().children.len(), 1);
        drop(app);
        let reopened = Controls::new(None, Some(worlds));
        let (reopened_path, world) = wait_for(|| {
            reopened
                .latest_world()
                .filter(|(_, world)| world.tick() > previous)
        });
        assert_eq!(reopened_path, path);
        assert_processes(&world);
        checkpoint::request_pause(&path).unwrap();
        wait_for(|| checkpoint::Session::open(&path).ok());
    }
}
