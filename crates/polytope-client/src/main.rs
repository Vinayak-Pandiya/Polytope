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
//! `request_sections` streams the surface band around the camera,
//! `remesh` meshes a bounded number of dirty sections, and
//! `interpolate_entities` places entity markers by the sim's timeline
//! ([`interp`]), and `follow_player` puts the camera behind the player.
//! `player_input` turns keys into integer `Move` commands ([`input`]). No sim state lives in the ECS (invariant 9): meshes and
//! snapshot histories are copies.

mod camera;
mod clock;
mod edit;
mod input;
mod interp;
mod target;
mod ui;
mod world;

use std::fs::File;
use std::sync::Arc;

use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use polytope_bridge::{Bridge, BridgeConfig, Clock, Header, Recorder, VoxelCoord, worldgen_source};

use camera::{CameraMode, FlyCamera};
use clock::InstantClock;
use world::{Sim, Streaming, ViewRadius};

const USAGE: &str = "usage: polytope-client [--seed N] [--chunk K] [--radius SECTIONS] \
     [--cam X,Y,Z,YAW_DEG,PITCH_DEG] [--spawn X,Y,Z] [--demo-step] [--demo-edit STEPS] \
     [--after SECS] [--screenshot FILE.png] [--record FILE.log]";

struct Args {
    seed: u64,
    chunk: u32,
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

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        seed: 42,
        chunk: 0,
        radius: 8,
        // Mid-chunk, above the surface band, looking over the terrain.
        cam: [512.0, 140.0, 600.0, 0.0, -25.0],
        spawn: [512, 150, 600],
        demo_step: false,
        demo_edit: None,
        after: 0.0,
        screenshot: None,
        record: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut val = || it.next().ok_or(format!("{flag} needs a value"));
        let bad = |what: &str| format!("{flag}: bad {what}");
        match flag.as_str() {
            "--seed" => a.seed = val()?.parse().map_err(|_| bad("seed"))?,
            "--chunk" => a.chunk = val()?.parse().map_err(|_| bad("chunk"))?,
            "--radius" => a.radius = val()?.parse().map_err(|_| bad("radius"))?,
            "--demo-step" => a.demo_step = true,
            "--demo-edit" => a.demo_edit = Some(val()?.parse().map_err(|_| bad("steps"))?),
            "--after" => a.after = val()?.parse().map_err(|_| bad("seconds"))?,
            "--spawn" => {
                let v: Vec<i32> = val()?.split(',').filter_map(|s| s.parse().ok()).collect();
                a.spawn = v.try_into().map_err(|_| bad("spawn (want 3 integers)"))?;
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

fn start_recording(args: &Args) -> Result<Option<Recording>, String> {
    let Some(path) = &args.record else {
        return Ok(None);
    };
    let [x, y, z] = args.spawn;
    let header = Header {
        seed: args.seed,
        chunk: args.chunk,
        players: vec![VoxelCoord::new(x, y, z)],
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

fn main() {
    let args = parse_args().unwrap_or_else(|e| {
        eprintln!("error: {e}\n{USAGE}");
        std::process::exit(2);
    });
    let Some(source) = worldgen_source(args.seed, args.chunk) else {
        eprintln!(
            "error: chunk {} is outside the initial world\n{USAGE}",
            args.chunk
        );
        std::process::exit(2);
    };
    let recording = start_recording(&args).unwrap_or_else(|e| {
        eprintln!("error: {e}");
        std::process::exit(2);
    });
    let clock = Arc::new(InstantClock::new());
    let origin = clock.now_nanos();
    let [sx, sy, sz] = args.spawn;
    let bridge = Bridge::start(BridgeConfig {
        seed: args.seed,
        source,
        actors: vec![VoxelCoord::new(sx, sy, sz)],
        clock: clock.clone(),
    });
    // A sim that died while starting has no actors; say so rather than index.
    if let Err(why) = bridge.health() {
        eprintln!("error: the sim failed to start: {why}");
        std::process::exit(1);
    }
    let player = bridge.actors().first().copied();

    let [x, y, z, yaw, pitch] = args.cam;
    let mut app = App::new();
    app.add_plugins(DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window {
            title: "Polytope".into(),
            ..default()
        }),
        ..default()
    }))
    .insert_resource(ClearColor(Color::srgb(0.53, 0.72, 0.92)))
    .insert_resource(Sim {
        bridge,
        clock,
        origin,
        player,
    })
    .init_resource::<CameraMode>()
    .init_resource::<input::SentIntent>()
    .init_resource::<edit::Target>()
    .init_resource::<edit::Held>()
    .init_resource::<edit::Hud>()
    .insert_resource(ViewRadius(args.radius))
    .init_resource::<Streaming>()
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
    app.run();
}
