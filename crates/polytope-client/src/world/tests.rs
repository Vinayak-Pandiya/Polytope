//! The remesh schedule against a real bridge, headless: no window, no GPU, the
//! same systems in the same order as `main`.

use std::time::Duration;

use bevy::mesh::VertexAttributeValues;
use polytope_bridge::{BridgeConfig, Clock, InputCommand, MaterialId, VoxelCoord, empty_source};

use super::*;

/// The sections that meet at the corner `(32, 32, 32)`, and one more all round.
fn corner_block() -> Vec<SectionIndex> {
    let mut v = Vec::new();
    for x in 0..3 {
        for y in 15..19 {
            for z in 0..3 {
                v.push(SectionIndex::new(x, y, z).unwrap());
            }
        }
    }
    v
}

/// An app over an empty world with one hovering player.
fn app(swapped: bool) -> App {
    let clock = Arc::new(InstantClock::new());
    let origin = clock.now_nanos();
    let bridge = Bridge::start(BridgeConfig {
        seed: 1,
        source: empty_source(),
        actors: vec![VoxelCoord::new(28, 24, 28)],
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
        .add_systems(Startup, setup_palette);
    let relight = crate::dirty::relight;
    if swapped {
        app.add_systems(Update, (remesh, pump_bridge, relight).chain());
    } else {
        app.add_systems(Update, (pump_bridge, remesh, relight).chain());
    }
    app
}

/// What is on screen for `index`: the vertices of its mesh entities.
fn shown(app: &App, index: SectionIndex) -> Vec<Vec<[f32; 3]>> {
    let meshes = app.world().resource::<Assets<Mesh>>();
    let st = app.world().resource::<Streaming>();
    let entities = st.meshes.get(&index).into_iter().flatten();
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
/// it: every loaded section shows the mesh of the voxels the client now holds.
fn frame(app: &mut App) {
    let before = app.world().resource::<Sim>().bridge.latest_tick();
    app.update();
    let st = app.world().resource::<Streaming>();
    assert!(before.is_none_or(|t| st.status.tick >= t));
    for index in corner_block() {
        if let Some(mesh) = st.world.mesh(index) {
            let want: Vec<_> = split_by_material(&mesh).values().map(positions).collect();
            assert_eq!(shown(app, index), want, "{index:?} is stale");
        }
    }
}

fn load(app: &mut App) {
    let sim = app.world().resource::<Sim>();
    sim.bridge.request_sections(corner_block());
    for _ in 0..6000 {
        app.update();
        let st = app.world().resource::<Streaming>();
        if st.sections_loaded == corner_block().len() && st.dirty.is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the sections never arrived");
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
    let index = corner_block()[0];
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
