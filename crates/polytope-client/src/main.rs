//! The single-player client -- `SPEC.md` section 11.
//!
//! # Class: presentation
//!
//! Floats, SIMD, parallelism and Bevy are all permitted, and the determinism
//! lint does not scan this crate. It is never authoritative. It talks to the
//! world only through `polytope-bridge`: it submits input commands and renders
//! the snapshots it is handed.
//!
//! Targeting raycasts are `f32` and live here ([`target`], [`edit`]). The
//! resolved target becomes an integer voxel coordinate before it becomes an
//! input command.
//!
//! # Architecture
//!
//! The sim runs on the bridge's own thread at 30 Hz, driven by an
//! `Instant`-backed clock ([`clock`]); Bevy's `Time` is used only for camera
//! movement. Per frame (`Update`, chained): `pump_bridge` drains tick outputs
//! (decoding section copies, queueing remeshes, recording entity snapshots),
//! `request_sections` keeps the surface band around the camera loaded,
//! `remesh` picks LOD regions ([`lod`]) and meshes every edited one and a
//! bounded number of others ([`dirty`]), `relight` takes the separate light
//! path, and
//! `interpolate_entities` places entity markers by the sim's timeline
//! ([`interp`]), and `follow_player` puts the camera behind the player.
//! `player_input` turns keys into integer `Move` commands ([`input`]). Saving,
//! loading and quitting are commands too ([`save`]). No sim state lives in the ECS
//! (invariant 9): meshes and snapshot histories are copies.

mod camera;
mod clock;
mod dirty;
mod edit;
mod input;
mod interp;
mod lod;
mod save;
mod target;
mod ui;
mod world;

use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use polytope_bridge::{
    Bridge, BridgeConfig, Clock, DEFAULT_WORLD, Header, Recorder, SaveMode, VoxelCoord,
    worldgen_source,
};

use camera::{CameraMode, FlyCamera};
use clock::InstantClock;
use world::{Sim, Streaming, ViewRadius};

const USAGE: &str = "usage: polytope-client [--save DIR] [--seed N] [--chunk K] [--radius SECTIONS] \
     [--cam X,Y,Z,YAW_DEG,PITCH_DEG] [--spawn X,Y,Z] [--demo-step] [--demo-edit STEPS] \
     [--after SECS] [--screenshot FILE.png] [--record FILE.log]";

struct Args {
    /// The directory the world is saved in: loaded if it holds one, else a new world.
    save: Option<PathBuf>,
    /// With `--save`, a world that is there must have this seed and chunk.
    seed: Option<u64>,
    chunk: Option<u32>,
    radius: i32,
    cam: [f32; 5],
    /// Where the player appears (voxel), dropping to the ground from there.
    spawn: [i32; 3],
    demo_step: bool,
    /// Run the first N steps of the scripted edit session (`edit::DemoEdit`).
    demo_edit: Option<usize>,
    /// Earliest screenshot, seconds after start.
    after: f32,
    screenshot: Option<String>,
    /// Write the session's input log here (`worldtool replay --log` reads it).
    record: Option<String>,
}

fn parse_args(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        save: None,
        seed: None,
        chunk: None,
        // 1 km (SPEC.md 9.4).
        radius: 32,
        // Mid-chunk, above the surface band, looking over the terrain.
        cam: [512.0, 140.0, 600.0, 0.0, -25.0],
        spawn: [512, 150, 600],
        demo_step: false,
        demo_edit: None,
        after: 0.0,
        screenshot: None,
        record: None,
    };
    while let Some(flag) = it.next() {
        let mut val = || it.next().ok_or(format!("{flag} needs a value"));
        let bad = |what: &str| format!("{flag}: bad {what}");
        match flag.as_str() {
            "--save" => a.save = Some(val()?.into()),
            "--seed" => a.seed = Some(val()?.parse().map_err(|_| bad("seed"))?),
            "--chunk" => a.chunk = Some(val()?.parse().map_err(|_| bad("chunk"))?),
            "--radius" => a.radius = val()?.parse().map_err(|_| bad("radius"))?,
            "--demo-step" => a.demo_step = true,
            "--demo-edit" => a.demo_edit = Some(val()?.parse().map_err(|_| bad("steps"))?),
            "--after" => a.after = val()?.parse().map_err(|_| bad("seconds"))?,
            "--spawn" => {
                let v: Vec<i32> = val()?.split(',').filter_map(|s| s.parse().ok()).collect();
                a.spawn = v.try_into().map_err(|_| bad("spawn (want 3 integers)"))?;
                // Outside is solid at every height: the player would rise for ever.
                let [x, y, z] = a.spawn;
                if VoxelCoord::new(x, y, z).locate().is_none() {
                    return Err(bad("spawn (x and z are 0 to 1023, y is -512 to 511)"));
                }
            }
            "--screenshot" => a.screenshot = Some(val()?),
            "--record" => a.record = Some(val()?),
            "--cam" => {
                let v: Vec<f32> = val()?.split(',').filter_map(|s| s.parse().ok()).collect();
                a.cam = v.try_into().map_err(|_| bad("camera (want 5 numbers)"))?;
            }
            _ => return Err(format!("unknown argument {flag}")),
        }
    }
    Ok(a)
}

/// `--record`: the log of the session's applied inputs. Dropping it ends the log.
#[derive(Resource)]
struct Recording(Recorder<File>);

fn start_recording(args: &Args, sim: &Sim, spawn: VoxelCoord) -> Result<Option<Recording>, String> {
    let Some(path) = &args.record else {
        return Ok(None);
    };
    if sim.bridge.first_tick() != 0 {
        return Err("--record needs a new world, and this save was loaded".into());
    }
    // A loaded save has its own; the arguments may name none.
    let (seed, chunk) = sim.bridge.saved_world().unwrap_or((
        args.seed.unwrap_or(DEFAULT_WORLD.0),
        args.chunk.unwrap_or(DEFAULT_WORLD.1),
    ));
    let header = Header {
        seed,
        chunk,
        players: vec![spawn],
    };
    // `create_new`: an earlier recording is not overwritten.
    let file = File::create_new(path).map_err(|e| format!("{path}: {e}"))?;
    Ok(Some(Recording(Recorder::new(file, &header)?)))
}

/// `--screenshot`: save once loading has been idle for a while, then exit.
#[derive(Resource)]
struct ScreenshotTo {
    file: String,
    after: f32,
    frame: u32,
    saved_at: Option<u32>,
}

fn screenshot(
    mut commands: Commands,
    mut shot: ResMut<ScreenshotTo>,
    st: Res<Streaming>,
    demo: Option<Res<edit::DemoEdit>>,
    time: Res<Time>,
    mut exit: MessageWriter<AppExit>,
) {
    shot.frame += 1;
    match shot.saved_at {
        None if time.elapsed_secs() >= shot.after
            && (st.idle_frames >= 30 || shot.frame >= 3000)
            && demo.as_ref().is_none_or(|d| d.done || shot.frame >= 3000) =>
        {
            info!(
                "screenshot after {} frames: {} sections, {} meshes",
                shot.frame, st.sections_loaded, st.meshes_built
            );
            commands
                .spawn(Screenshot::primary_window())
                .observe(save_to_disk(shot.file.clone()));
            shot.saved_at = Some(shot.frame);
        }
        Some(at) if shot.frame >= at + 30 => {
            exit.write(AppExit::Success);
        }
        _ => {}
    }
}

/// A world that is gone when the game ends (no `--save`).
fn unsaved_world(args: &Args, spawn: VoxelCoord) -> Result<Sim, String> {
    let (seed, chunk) = (
        args.seed.unwrap_or(DEFAULT_WORLD.0),
        args.chunk.unwrap_or(DEFAULT_WORLD.1),
    );
    let source = worldgen_source(seed, chunk)
        .ok_or_else(|| format!("chunk {chunk} is outside the initial world"))?;
    let clock = Arc::new(InstantClock::new());
    let origin = clock.now_nanos();
    let bridge = Bridge::start(BridgeConfig {
        seed,
        source,
        actors: vec![spawn],
        clock: clock.clone(),
    });
    // A sim that died while starting has no actors; say so rather than index.
    bridge
        .health()
        .map_err(|why| format!("the sim failed to start: {why}"))?;
    let player = bridge.actors().first().copied();
    Ok(Sim {
        bridge,
        clock,
        origin,
        player,
    })
}

fn main() -> AppExit {
    let args = parse_args(std::env::args().skip(1)).unwrap_or_else(|e| {
        eprintln!("error: {e}\n{USAGE}");
        std::process::exit(2);
    });
    let [sx, sy, sz] = args.spawn;
    let spawn = VoxelCoord::new(sx, sy, sz);
    let sim = match &args.save {
        Some(dir) => save::open_world(dir, SaveMode::LoadOrNew, (args.seed, args.chunk), spawn),
        None => unsaved_world(&args, spawn),
    };
    let sim = sim.unwrap_or_else(|why| {
        eprintln!("error: {why}");
        std::process::exit(1);
    });

    let recording = match start_recording(&args, &sim, spawn) {
        Ok(recording) => recording,
        Err(why) => {
            eprintln!("error: {why}");
            return AppExit::error();
        }
    };

    let [x, y, z, yaw, pitch] = args.cam;
    let mut app = App::new();
    app.add_plugins(DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window {
            title: "Polytope".into(),
            ..default()
        }),
        // `save` closes the game, once the world is saved.
        close_when_requested: false,
        ..default()
    }))
    .insert_resource(ClearColor(Color::srgb(0.53, 0.72, 0.92)))
    .insert_resource(sim)
    .insert_resource(save::SaveState::new(args.save.clone()))
    .insert_resource(save::Spawn(spawn))
    .add_plugins(save::SavePlugin)
    .init_resource::<CameraMode>()
    .init_resource::<input::SentIntent>()
    .init_resource::<edit::Target>()
    .init_resource::<edit::Held>()
    .init_resource::<edit::Hud>()
    .insert_resource(ViewRadius(args.radius))
    .init_resource::<Streaming>()
    .init_resource::<dirty::Relight>()
    .add_plugins(ui::ScreensPlugin)
    .add_systems(
        Startup,
        (
            world::setup_palette,
            edit::setup_hud,
            move |mut commands: Commands| {
                commands.spawn((
                    Camera3d::default(),
                    Transform::from_xyz(x, y, z),
                    FlyCamera {
                        yaw: yaw.to_radians(),
                        pitch: pitch.to_radians(),
                        speed: 40.0,
                    },
                    AmbientLight {
                        brightness: 700.0,
                        ..default()
                    },
                ));
                // Flat: no shadows, one fixed direction.
                commands.spawn((
                    DirectionalLight {
                        illuminance: 9_000.0,
                        shadow_maps_enabled: false,
                        ..default()
                    },
                    Transform::from_xyz(0.4, 1.0, 0.3).looking_at(Vec3::ZERO, Vec3::Y),
                ));
            },
        ),
    )
    .add_systems(
        Update,
        (
            camera::look,
            camera::fly_camera,
            input::player_input,
            world::pump_bridge,
            world::request_sections,
            world::remesh,
            dirty::relight,
            world::interpolate_entities,
            camera::follow_player,
            edit::aim,
            edit::click,
            edit::hud_text,
        )
            .chain(),
    );
    if let Some(recording) = recording {
        app.insert_resource(recording);
    }
    if args.demo_step {
        app.init_resource::<input::DemoStep>()
            .add_systems(Update, input::demo_step.after(world::pump_bridge));
    }
    if let Some(steps) = args.demo_edit {
        app.insert_resource(edit::DemoEdit::new(steps))
            .add_systems(Update, edit::demo_edit.after(edit::aim).before(edit::click));
    }
    if let Some(file) = args.screenshot {
        app.insert_resource(ScreenshotTo {
            file,
            after: args.after,
            frame: 0,
            saved_at: None,
        })
        .add_systems(Update, screenshot.after(world::remesh));
    }
    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spawn_outside_the_chunk_is_refused() {
        let parse = |spawn: &str| parse_args(["--spawn", spawn].map(String::from).into_iter());
        for good in ["0,-512,0", "1023,511,1023"] {
            assert!(parse(good).is_ok(), "{good}");
        }
        for bad in ["1024,0,0", "0,0,-1", "0,512,0", "0,-513,0", "1,2", "x,2,3"] {
            assert!(parse(bad).is_err_and(|e| e.contains("spawn")), "{bad}");
        }
    }
}
