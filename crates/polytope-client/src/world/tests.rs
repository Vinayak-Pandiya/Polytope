//! The remesh schedule against a real bridge, headless: no window, no GPU, the
//! same systems in the same order as `main`.

use std::time::Duration;

use bevy::mesh::VertexAttributeValues;
use polytope_bridge::{
    BridgeConfig, Clock, InputCommand, MaterialId, SourceFactory, VoxelCoord, empty_source,
    worldgen_source,
};

use super::*;

/// An app over an empty world with one hovering player, the camera beside the
/// corner `(32, 32, 32)` and a view of two sections.
fn app(swapped: bool) -> App {
    let actor = VoxelCoord::new(28, 24, 28);
    app_on(empty_source(), actor, [40.0; 3], 2, swapped)
}

/// `swapped`: with the remesh before the bridge is read, which is wrong.
fn app_on(
    source: SourceFactory,
    actor: VoxelCoord,
    camera: [f32; 3],
    radius: i32,
    swapped: bool,
) -> App {
    let clock = Arc::new(InstantClock::new());
    let origin = clock.now_nanos();
    let bridge = Bridge::start(BridgeConfig {
        seed: 1,
        source,
        actors: vec![actor],
        clock: clock.clone(),
    });
    let player = bridge.actors().first().copied();
    bridge.send_input(vec![InputCommand::ToggleFly {
        actor: player.unwrap(),
    }]);
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<StandardMaterial>()
        .insert_resource(Sim {
            bridge,
            clock,
            origin,
            player,
        })
        .init_resource::<Hud>()
        .init_resource::<Relight>()
        .init_resource::<Streaming>()
        .insert_resource(ViewRadius(radius))
        .add_systems(Startup, setup_palette);
    app.world_mut().spawn((
        FlyCamera {
            yaw: 0.0,
            pitch: 0.0,
            speed: 0.0,
        },
        Transform::from_translation(camera.into()),
    ));
    let relight = crate::dirty::relight;
    if swapped {
        app.add_systems(
            Update,
            (request_sections, remesh, pump_bridge, relight).chain(),
        );
    } else {
        app.add_systems(
            Update,
            (pump_bridge, request_sections, remesh, relight).chain(),
        );
    }
    app
}

/// What is on screen for a region: the vertices of its mesh entities.
fn on_screen(app: &App, shown: &Shown) -> Vec<Vec<[f32; 3]>> {
    let meshes = app.world().resource::<Assets<Mesh>>();
    let entities = shown.entities.iter();
    entities
        .map(|&e| {
            positions(
                meshes
                    .get(&app.world().get::<Mesh3d>(e).unwrap().0)
                    .unwrap(),
            )
        })
        .collect()
}

fn positions(m: &Mesh) -> Vec<[f32; 3]> {
    match m.attribute(Mesh::ATTRIBUTE_POSITION) {
        Some(VertexAttributeValues::Float32x3(p)) => p.clone(),
        _ => panic!("no positions"),
    }
}

/// One frame. Whatever the sim had finished before it began is on screen after
/// it: every region shows the mesh of the voxels the client now holds.
fn frame(app: &mut App) {
    let before = app.world().resource::<Sim>().bridge.latest_tick();
    app.update();
    let st = app.world().resource::<Streaming>();
    assert!(before.is_none_or(|t| st.status.tick >= t));
    for (region, shown) in &st.lod.shown {
        let mesh = st.world.mesh(region, shown.depth);
        let want: Vec<_> = split_by_material(&mesh).values().map(positions).collect();
        assert!(on_screen(app, shown) == want, "{region:?} is stale");
    }
}

/// Runs until everything around the camera is loaded and on screen.
fn load(app: &mut App) {
    for _ in 0..6000 {
        app.update();
        if app.world().resource::<Streaming>().idle_frames > 2 {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the view never settled");
}

/// Edit `k` of a session around the corner, where one voxel is read by up to
/// seven meshes: `k % 2 == 1` takes away what `k - 1` put there.
fn edit(actor: polytope_bridge::EntityId, k: i32) -> InputCommand {
    let n = k / 2;
    let at = VoxelCoord::new(31 + n % 2, 31 + n / 2 % 2, 31 + n / 4 % 2);
    if k % 2 == 0 {
        InputCommand::SetVoxel {
            actor,
            at,
            material: MaterialId(1 + (n % 5) as u16),
            density: 255,
        }
    } else {
        InputCommand::Mine { actor, at }
    }
}

/// `PLAN.md` E4: every edit is on screen on the first frame after its tick,
/// with frames that take from nothing to several ticks (a stalled render) and
/// edits that come one by one and in bursts.
#[test]
fn edits_show_on_the_first_frame_after_their_tick() {
    let mut app = app(false);
    load(&mut app);
    let actor = app.world().resource::<Sim>().player.unwrap();
    let mut sent = 0;
    for f in 0..120u64 {
        let burst = [1, 0, 0, 5, 0, 2][f as usize % 6];
        let commands = (sent..sent + burst).map(|k| edit(actor, k)).collect();
        sent += burst;
        let sim = app.world().resource::<Sim>();
        sim.bridge.send_input(commands);
        std::thread::sleep(Duration::from_millis([1, 16, 33, 7, 150][f as usize % 5]));
        frame(&mut app);
    }
    std::thread::sleep(Duration::from_millis(300));
    frame(&mut app);
    let st = app.world().resource::<Streaming>();
    println!("{sent} edits: {:?}", st.edit_latency);
    assert_eq!(st.status.rejected, 0);
    assert!(st.edit_latency.meshes >= 7);
    assert_eq!(st.edit_latency.worst, 1);
    assert!(app.world().resource::<Relight>().relit > 0);
}

/// The measurement can fail: meshing before reading the bridge shows an edit
/// one frame late, and is measured as such.
#[test]
fn a_late_remesh_is_measured() {
    let mut app = app(true);
    load(&mut app);
    let sim = app.world().resource::<Sim>();
    sim.bridge.send_input(vec![edit(sim.player.unwrap(), 0)]);
    for _ in 0..2000 {
        app.update();
        let latency = app.world().resource::<Streaming>().edit_latency;
        if latency.meshes > 0 {
            assert_eq!(latency.worst, 2);
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the edit never came back");
}

/// The light path runs on its own: light-dirty sections with nothing to mesh
/// are taken, and nothing is meshed for them.
#[test]
fn light_dirt_needs_no_mesh_dirt() {
    let mut app = app(false);
    app.update();
    let index = SectionIndex::new(1, 16, 1).unwrap();
    app.world_mut()
        .resource_mut::<Relight>()
        .dirty
        .insert(index);
    app.update();
    let light = app.world().resource::<Relight>();
    assert!(light.dirty.is_empty());
    assert_eq!(light.relit, 1);
    assert_eq!(app.world().resource::<Streaming>().meshes_built, 0);
}

/// The loaded sections stay bounded on a 4 km walk (H-F2), nothing a region
/// on screen reads is missing under it, and the regions tile the view.
#[test]
fn a_long_walk_keeps_a_bounded_number_of_sections() {
    let mut app = app(false);
    load(&mut app);
    let start = app.world().resource::<Streaming>().sections_loaded;
    let mut most = 0;
    // Four times across the 1 km chunk, 16 m a frame.
    for step in 0..250 {
        let along = (step * 16) % 2048;
        let x = if along < 1024 { along } else { 2047 - along };
        let mut cam = app.world_mut().query::<(&FlyCamera, &mut Transform)>();
        let (_, mut at) = cam.single_mut(app.world_mut()).unwrap();
        at.translation.x = x as f32;
        app.update();
        let st = app.world().resource::<Streaming>();
        most = most.max(st.world.len());
        assert!(st.wanted.len() >= st.world.len());
        std::thread::sleep(Duration::from_millis(10));
    }
    load(&mut app);
    let st = app.world().resource::<Streaming>();
    println!(
        "{start} sections at the start, at most {most} on the way, {} at the end",
        st.world.len()
    );
    // A 5 x 5 view and 2 sections of slack all round, 11 rows and the extra
    // near ones.
    assert!(start > 0 && most <= 9 * 9 * 11 + 9 * 9 * 9);
    assert_eq!(st.world.len(), st.wanted.len());
    let shown: Vec<_> = st.lod.shown.keys().collect();
    assert_eq!(shown.len(), st.lod.target.len());
    for (i, a) in shown.iter().enumerate() {
        assert!(shown[i + 1..].iter().all(|b| !crate::lod::overlaps(a, b)));
    }
}

/// The generated world with the 1 km view (`SPEC.md` 9.4): it loads, the view is
/// covered to the edge of the chunk, and edits still show on the first frame
/// while the camera moves. Prints what H1 wants to know.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug; run with --release")]
fn a_kilometre_of_terrain_loads_and_edits_show_at_once() {
    let rss = || {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let line = status.lines().find(|l| l.starts_with("VmRSS"));
        line.unwrap_or("VmRSS unknown").to_owned()
    };
    let t0 = std::time::Instant::now();
    let source = worldgen_source(42, 0).unwrap();
    let actor = VoxelCoord::new(512, 100, 600);
    let mut app = app_on(source, actor, [512.0, 104.0, 606.0], 32, false);
    println!("sim started after {:?}, {}", t0.elapsed(), rss());
    let mut frames = Vec::new();
    let timed = |app: &mut App, frames: &mut Vec<f64>| {
        let t = std::time::Instant::now();
        app.update();
        frames.push(t.elapsed().as_secs_f64() * 1e3);
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut first = None;
    while app.world().resource::<Streaming>().idle_frames < 3 {
        timed(&mut app, &mut frames);
        let st = app.world().resource::<Streaming>();
        if first.is_none() && st.lod.shown.values().any(|s| !s.entities.is_empty()) {
            first = Some(t0.elapsed());
        }
        assert!(t0.elapsed() < Duration::from_secs(300), "never loaded");
    }
    let report = |what: &str, app: &App, frames: &mut Vec<f64>| {
        let st = app.world().resource::<Streaming>();
        frames.sort_by(f64::total_cmp);
        let at = |q: f64| frames[((frames.len() - 1) as f64 * q) as usize];
        println!(
            "{what}: {:?}, {} sections, {} regions, {} with a mesh, {} built, {}; {} frames, \
             update ms median {:.2} p99 {:.2} worst {:.2}; {:?}",
            t0.elapsed(),
            st.world.len(),
            st.lod.shown.len(),
            st.lod
                .shown
                .values()
                .filter(|s| !s.entities.is_empty())
                .count(),
            st.meshes_built,
            rss(),
            frames.len(),
            at(0.5),
            at(0.99),
            at(1.0),
            st.edit_latency,
        );
        frames.clear();
    };
    println!("first mesh after {first:?}");
    report("loaded", &app, &mut frames);

    // Every column of the chunk (all within 1 km of the camera) has a surface.
    let st = app.world().resource::<Streaming>();
    for x in (0..32).step_by(3) {
        for z in (0..32).step_by(3) {
            let over = |r: &LodRegion| {
                let on = |a: usize, c: i64| (r.min[a]..r.min[a] + r.sections()).contains(&c);
                on(0, x) && on(2, z)
            };
            let meshed = st.lod.shown.iter();
            let mut meshed = meshed.filter(|(_, s)| !s.entities.is_empty());
            assert!(meshed.any(|(r, _)| over(r)), "nothing at column {x}, {z}");
        }
    }

    // Land: `app_on` leaves the player flying, high above anything to mine.
    let sim = app.world().resource::<Sim>();
    let actor = sim.player.unwrap();
    sim.bridge
        .send_input(vec![InputCommand::ToggleFly { actor }]);
    let landing = std::time::Instant::now();
    loop {
        timed(&mut app, &mut frames);
        let st = app.world().resource::<Streaming>();
        if st.player_on_ground && !st.player_flying {
            break;
        }
        assert!(landing.elapsed() < Duration::from_secs(60), "never landed");
    }
    frames.clear();

    // Walk and mine the ground around the player all the way.
    let sim = app.world().resource::<Sim>();
    let mut mined = 0;
    let walk = |dir| InputCommand::Move {
        actor,
        dir,
        jump: false,
    };
    sim.bridge.send_input(vec![walk([127, 0, 0])]);
    for f in 0..900 {
        let [x, y, z] = app.world().resource::<Streaming>().player_at;
        let mut cam = app.world_mut().query::<(&FlyCamera, &mut Transform)>();
        let (_, mut tf) = cam.single_mut(app.world_mut()).unwrap();
        tf.translation = Vec3::new(x as f32, y as f32 + 4.0, z as f32 + 6.0);
        if f % 9 == 0 {
            // The topmost solid voxel of a column beside the player, within
            // reach: mining air is rejected and meshes nothing.
            let (x, z) = (x + mined % 5 - 2, z + 2 + mined % 3);
            let world = &app.world().resource::<Streaming>().world;
            let at = (y - 8..=y + 4)
                .rev()
                .map(|y| VoxelCoord::new(x, y, z))
                .find(|&at| world.is_solid(at) == Some(true));
            if let Some(at) = at {
                let sim = app.world().resource::<Sim>();
                sim.bridge
                    .send_input(vec![InputCommand::Mine { actor, at }]);
                mined += 1;
            }
        }
        timed(&mut app, &mut frames);
    }
    report("walked and edited", &app, &mut frames);
    let st = app.world().resource::<Streaming>();
    println!(
        "player at {:?}, {} rejected",
        st.player_at, st.status.rejected
    );
    assert!(st.edit_latency.meshes >= 50);
    assert_eq!(st.edit_latency.worst, 1);
}
