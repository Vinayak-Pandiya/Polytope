//! Section streaming, meshing and entity rendering: everything that turns the
//! bridge's [`TickOutput`]s into Bevy entities.
//!
//! What lives in the ECS is a *copy*: render meshes, and per-entity snapshot
//! histories for interpolation. The decoded sections are in [`Streaming`]
//! (a resource of render copies); the world itself is on the sim thread behind
//! the bridge (invariant 9).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::diagnostic::FrameCount;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{AsyncComputeTaskPool, ComputeTaskPool, Task, TaskPool};
use bevy::window::PrimaryWindow;
use polytope_bridge::present::{RenderSection, RenderWorld};
use polytope_bridge::{Bridge, POS_FRAC_BITS, SectionIndex, TICK_HZ, Y_MIN};
use polytope_mesh::{LodRegion, MeshData, SectionBox, distance, select_regions, skirt_depths};

use crate::camera::FlyCamera;
use crate::clock::InstantClock;
use crate::dirty::{EditLatency, Relight, Work};
use crate::edit::{Hud, announce};
use crate::interp::Interpolator;
use crate::lod::{Depth, LodView, Parts, Shown, margin};

/// Sections along each axis of a chunk.
const EDGE: i32 = 32;
/// Section rows requested around the surface: the reference world's surface is
/// within about +-100 m of y = 0, which is section row 16.
const Y_BAND: std::ops::RangeInclusive<i32> = 11..=21;
/// Around the camera's own section, rows outside the band are loaded too, this
/// many sections each way: a shaft goes deeper than the band.
const NEAR: i32 = 2;
/// Sections past the view kept loaded, so walking to and fro over a section
/// border does not load the same ones again and again.
const HYSTERESIS: i32 = 2;
/// Metres from the camera at which voxels start to double in size; again at
/// each doubling of the distance.
const LOD_BASE: f64 = 64.0;
/// Metres the camera moves before the LOD regions are picked again.
const LOD_STEP: f32 = 8.0;
/// Most new or streamed-in regions meshed per frame. Edited ones are not limited.
pub const REMESH_BUDGET: usize = 16;
/// Most sections requested from the sim per tick period.
const REQUESTS_PER_TICK: usize = 48;

/// The presentation side's handle on the sim: the bridge and the shared clock.
#[derive(Resource)]
pub struct Sim {
    pub bridge: Bridge,
    pub clock: Arc<InstantClock>,
    /// The clock reading the bridge's schedule starts from.
    pub origin: u64,
    /// The local player's entity id, if the sim started.
    pub player: Option<polytope_bridge::EntityId>,
}

impl Sim {
    /// Tick periods since the bridge origin, counted from the world's first tick
    /// (a loaded world's is not 0).
    pub fn now_ticks(&self) -> f64 {
        use polytope_bridge::Clock;
        self.clock.now_nanos().saturating_sub(self.origin) as f64 * TICK_HZ as f64 / 1e9
            + self.bridge.first_tick() as f64
    }
}

#[derive(Resource)]
pub struct ViewRadius(pub i32);

/// Render copies and bookkeeping. Nothing here is authoritative.
#[derive(Resource, Default)]
pub struct Streaming {
    /// The loaded sections; targeting queries them by voxel (`target.rs`).
    pub world: RenderWorld,
    /// The sections to have loaded, the ones not here yet, and of those the
    /// ones not asked for, farthest first.
    wanted: BTreeSet<SectionIndex>,
    missing: BTreeSet<SectionIndex>,
    to_request: Vec<SectionIndex>,
    lod: LodView,
    selecting: Option<Task<Vec<(LodRegion, Depth)>>>,
    /// Where the camera was when the regions were last picked.
    selected_at: Option<Vec3>,
    pub edit_latency: EditLatency,
    /// The camera's section, `[x, y, z]`.
    column: Option<[i32; 3]>,
    last_request_tick: f64,
    markers: HashMap<u64, Entity>,
    /// The local player's last snapshot flag (the demo script waits on it).
    pub player_on_ground: bool,
    /// Whether the local player is flying.
    pub player_flying: bool,
    /// The voxel containing the local player.
    pub player_at: [i32; 3],
    reported_failure: bool,
    /// Consecutive frames with nothing left to request, receive or mesh.
    pub idle_frames: u32,
    pub sections_loaded: usize,
    pub meshes_built: usize,
    pub status: SimStatus,
}

/// What the last tick outputs said about the sim, for the debug overlay.
#[derive(Default)]
pub struct SimStatus {
    pub tick: u64,
    pub root: [u8; 32],
    /// Commands rejected since the start.
    pub rejected: u64,
    /// Tick and reason of the latest one.
    pub last_rejection: Option<(u64, String)>,
}

#[derive(Resource)]
pub struct Palette {
    materials: HashMap<u16, Handle<StandardMaterial>>,
    unknown: Handle<StandardMaterial>,
    marker: Handle<StandardMaterial>,
    marker_mesh: Handle<Mesh>,
}

/// Marks the local player's render copy (the camera follows it).
#[derive(Component)]
pub struct PlayerMarker;

/// A copy of one sim entity, for rendering.
#[derive(Component)]
pub struct EntityView {
    interp: Interpolator,
}

/// Flat colours per `MaterialId`. 1 stone, 2 dirt, 3 deep stone, 4 iron and 5
/// copper are generated; 6 to 9 only a player places (keys 1-9), so each needs
/// a colour of its own (magenta is for unknown ids).
pub const COLOURS: [(u16, [f32; 3]); 9] = [
    (1, [0.52, 0.52, 0.55]),
    (2, [0.42, 0.30, 0.18]),
    (3, [0.20, 0.22, 0.30]),
    (4, [0.78, 0.42, 0.22]),
    (5, [0.20, 0.62, 0.55]),
    (6, [0.85, 0.75, 0.25]),
    (7, [0.70, 0.18, 0.18]),
    (8, [0.25, 0.40, 0.80]),
    (9, [0.90, 0.90, 0.88]),
];

pub fn setup_palette(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    let flat = |[r, g, b]: [f32; 3]| StandardMaterial {
        base_color: Color::srgb(r, g, b),
        perceptual_roughness: 1.0,
        reflectance: 0.0,
        ..default()
    };
    commands.insert_resource(Palette {
        materials: COLOURS
            .iter()
            .map(|&(id, c)| (id, materials.add(flat(c))))
            .collect(),
        unknown: materials.add(flat([1.0, 0.0, 1.0])),
        marker: materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.1, 0.8),
            unlit: true,
            ..default()
        }),
        marker_mesh: meshes.add(Cuboid::new(0.6, 1.8, 0.6)),
    });
}

/// The low corner of a region in world metres.
fn region_origin(r: &LodRegion) -> Vec3 {
    let [x, y, z] = r.min.map(|v| v as f32 * 32.0);
    Vec3::new(x, y + Y_MIN as f32, z)
}

/// A world position in the metres regions are measured in, whose y starts at
/// the bottom of the chunk.
fn region_space(p: Vec3) -> [f64; 3] {
    [p.x, p.y - Y_MIN as f32, p.z].map(f64::from)
}

/// Drains the bridge: decodes arrivals, queues remeshes, feeds interpolators.
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource.
pub fn pump_bridge(
    mut commands: Commands,
    sim: Res<Sim>,
    mut st: ResMut<Streaming>,
    palette: Res<Palette>,
    mut views: Query<&mut EntityView>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut hud: ResMut<Hud>,
    mut light: ResMut<Relight>,
    time: Res<Time>,
    mut recording: Option<ResMut<crate::Recording>>,
    frames: Res<FrameCount>,
) {
    let st = &mut *st;
    for out in sim.bridge.drain_outputs() {
        if let Some(log) = recording.as_deref_mut()
            && let Err(e) = log
                .0
                .record(out.tick - out.coalesced, out.tick, &out.inputs)
        {
            error!("{e}");
        }
        st.status.tick = out.tick;
        st.status.root = out.world_root;
        st.status.rejected += out.rejections.len() as u64 + out.rejections_dropped;
        if let Some(r) = out.rejections.last() {
            st.status.last_rejection = Some((r.tick, format!("{:?}", r.reason)));
        }
        for r in &out.rejections {
            announce(&mut hud, time.elapsed_secs(), r);
        }
        let decoded = ComputeTaskPool::get_or_init(TaskPool::default).scope(|scope| {
            for (_, bytes) in &out.dirty_sections {
                scope.spawn(async move { RenderSection::decode(bytes) });
            }
        });
        let (mut arrived, mut edited) = (Vec::new(), Vec::new());
        for (&(index, _), section) in out.dirty_sections.iter().zip(decoded) {
            // Out of view by now: it is asked for again when it is back.
            if !st.wanted.contains(&index) {
                continue;
            }
            match section {
                // Not missing: here already, so an edit changed it.
                Ok(section) => {
                    let list = if st.missing.remove(&index) {
                        &mut arrived
                    } else {
                        &mut edited
                    };
                    list.push(index);
                    st.world.insert(index, section);
                }
                Err(e) => error!("undecodable section {index:?}: {e}"),
            }
        }
        st.lod.dirty(&arrived, None);
        // Counted by Bevy, not by this system: a remesh that runs before
        // this one shows the edit a frame late, and has to be measured so.
        st.lod.dirty(&edited, Some((&out.remesh, frames.0.into())));
        st.sections_loaded = st.world.len();
        light.dirty.extend(&out.light_dirty);
        for e in &out.entities {
            // Exact sub-voxel position from the sim's integers; the marker's
            // origin is the box centre, 0.9 m above the feet.
            let f = |v: i32| v as f32 / (1u32 << POS_FRAC_BITS) as f32;
            let pos = [f(e.pos[0]), f(e.pos[1]) + 0.9, f(e.pos[2])];
            let id = e.id.to_bits();
            if let Some(&entity) = st.markers.get(&id) {
                if let Ok(mut v) = views.get_mut(entity) {
                    v.interp.push(out.tick, pos);
                }
            } else {
                let mut interp = Interpolator::default();
                interp.push(out.tick, pos);
                let entity = commands
                    .spawn((
                        EntityView { interp },
                        Mesh3d(palette.marker_mesh.clone()),
                        MeshMaterial3d(palette.marker.clone()),
                        Transform::from_xyz(pos[0], pos[1], pos[2]),
                    ))
                    .id();
                if sim.player == Some(e.id) {
                    commands.entity(entity).insert(PlayerMarker);
                }
                st.markers.insert(id, entity);
            }
            if sim.player == Some(e.id) {
                st.player_on_ground = e.on_ground;
                st.player_flying = e.flying;
                st.player_at = [e.at.x, e.at.y, e.at.z];
            }
        }
    }
    if let (Err(why), false) = (sim.bridge.health(), st.reported_failure) {
        st.reported_failure = true;
        error!("the sim thread died: {why}");
        if let Ok(mut w) = windows.single_mut() {
            w.title = format!("Polytope - SIM STOPPED: {why}");
        }
    }
}

/// Places entities at the interpolated position for the current render time.
pub fn interpolate_entities(sim: Res<Sim>, mut q: Query<(&EntityView, &mut Transform)>) {
    let now = sim.now_ticks();
    for (view, mut tf) in &mut q {
        if let Some(p) = view.interp.sample(now) {
            tf.translation = Vec3::from(p);
        }
    }
}

/// Whether section `[x, y, z]` belongs to the view from section `at`, with
/// `slack` more sections on every side.
fn in_view(at: [i32; 3], [x, y, z]: [i32; 3], radius: i32, slack: i32) -> bool {
    let d = (x - at[0]).abs().max((z - at[2]).abs());
    (d <= radius + slack && Y_BAND.contains(&y))
        || (d <= NEAR + slack && (y - at[1]).abs() <= NEAR + slack)
}

/// The camera entered section `at`: which sections to load and which to drop.
fn restream(st: &mut Streaming, at: [i32; 3], radius: i32) {
    let coords = |i: &SectionIndex| [i.x(), i.y(), i.z()].map(i32::from);
    let (wanted, missing, world) = (&mut st.wanted, &mut st.missing, &mut st.world);
    wanted.retain(|i| {
        let keep = in_view(at, coords(i), radius, HYSTERESIS);
        if !keep {
            missing.remove(i);
            world.remove(*i);
        }
        keep
    });
    st.sections_loaded = st.world.len();
    // What was wanted before and is still unasked for stays in the list.
    let mut ask: BTreeSet<SectionIndex> = st.to_request.drain(..).collect();
    ask.retain(|i| st.wanted.contains(i));
    let span = |c: i32| (c - radius).max(0)..=(c + radius).min(EDGE - 1);
    for z in span(at[2]) {
        for x in span(at[0]) {
            for y in (0..EDGE).filter(|&y| in_view(at, [x, y, z], radius, 0)) {
                let i = SectionIndex::new(x as u8, y as u8, z as u8).expect("in the chunk");
                if st.wanted.insert(i) {
                    st.missing.insert(i);
                    ask.insert(i);
                }
            }
        }
    }
    st.to_request = ask.into_iter().collect();
    // Farthest first, so taking from the end yields the nearest.
    st.to_request
        .sort_by_key(|i| std::cmp::Reverse(column_distance(at, coords(i))));
}

/// Squared distance between the columns of two sections, in sections.
fn column_distance(a: [i32; 3], b: [i32; 3]) -> i32 {
    (a[0] - b[0]).pow(2) + (a[2] - b[2]).pow(2)
}

/// Keeps the sections around the camera loaded: asks for the missing ones,
/// nearest first, paced by tick, and drops those that left the view.
pub fn request_sections(
    sim: Res<Sim>,
    radius: Res<ViewRadius>,
    mut st: ResMut<Streaming>,
    cam: Query<&Transform, With<FlyCamera>>,
) {
    let Ok(cam) = cam.single() else { return };
    let at = region_space(cam.translation).map(|v| (v / 32.0).floor() as i32);
    let st = &mut *st;
    if st.column != Some(at) {
        st.column = Some(at);
        restream(st, at, radius.0);
    }
    let now = sim.now_ticks();
    if st.to_request.is_empty() || now - st.last_request_tick < 1.0 {
        return;
    }
    st.last_request_tick = now;
    let keep = st.to_request.len().saturating_sub(REQUESTS_PER_TICK);
    sim.bridge.request_sections(st.to_request.split_off(keep));
}

/// Whether every section `r` reads that will be loaded is: sections arrive
/// nearest first, so it is a matter of how far out the nearest missing one is
/// (`front`, a [`column_distance`]).
fn ready(r: &LodRegion, at: [i32; 3], radius: i32, front: i32) -> bool {
    let m = margin(r);
    let farthest = [0, 2].map(|a| {
        let c = i64::from(at[a]);
        let lo = (r.min[a] - m).max(c - i64::from(radius)).max(0);
        let hi = (r.min[a] + r.sections() - 1 + m)
            .min(c + i64::from(radius))
            .min(i64::from(EDGE) - 1);
        (lo <= hi).then(|| (c - lo).abs().max((hi - c).abs()) as i32)
    });
    match farthest {
        [Some(x), Some(z)] => x * x + z * z < front,
        _ => true,
    }
}

/// The regions to show from `eye` with their skirts.
fn select(eye: Vec3, view: f64, world: SectionBox) -> Vec<(LodRegion, Depth)> {
    let leaves = select_regions(region_space(eye), view, LOD_BASE, &world);
    leaves
        .iter()
        .map(|r| (*r, skirt_depths(r, &leaves)))
        .collect()
}

/// Meshes every region an edit changed, then up to [`REMESH_BUDGET`] others,
/// nearest the camera first. In parallel: one edit can touch 7 full-detail
/// meshes and a `FillBox` more, and all of them belong in this frame (`SPEC.md`
/// 9.5). Picks the regions again, off this thread, when the camera has moved.
pub fn remesh(
    mut commands: Commands,
    mut st: ResMut<Streaming>,
    mut meshes: ResMut<Assets<Mesh>>,
    palette: Res<Palette>,
    radius: Res<ViewRadius>,
    cam: Query<&Transform, With<FlyCamera>>,
    frames: Res<FrameCount>,
) {
    let Ok(cam) = cam.single() else { return };
    let eye = cam.translation;
    let st = &mut *st;
    let Some(at) = st.column else { return };
    if let Some(leaves) = st.selecting.as_mut().and_then(check_ready) {
        st.selecting = None;
        st.lod.retarget(leaves);
    }
    let front = st.missing.iter();
    let front = front
        .map(|i| column_distance(at, [i.x(), i.y(), i.z()].map(i32::from)))
        .min()
        .unwrap_or(i32::MAX);
    let is_ready = |r: &LodRegion| ready(r, at, radius.0, front);

    let here = region_space(eye);
    let work = st
        .lod
        .queue
        .take(REMESH_BUDGET, |r| distance(here, r), is_ready);
    let (world, lod) = (&st.world, &mut st.lod);
    let built = ComputeTaskPool::get_or_init(TaskPool::default).scope(|scope| {
        for (region, why) in &work {
            let depth = match why {
                Work::New => lod.target[region],
                _ => lod.shown[region].depth,
            };
            scope.spawn(async move { split_by_material(&world.mesh(region, depth)) });
        }
    });
    let mut put = |region: &LodRegion, parts: Parts| -> Vec<Entity> {
        let at = Transform::from_translation(region_origin(region));
        let spawn = |(material, mesh): (u16, Mesh)| {
            let handle = palette.materials.get(&material).unwrap_or(&palette.unknown);
            let mesh = Mesh3d(meshes.add(mesh));
            commands
                .spawn((mesh, MeshMaterial3d(handle.clone()), at))
                .id()
        };
        parts.into_iter().map(spawn).collect()
    };
    let mut gone: Vec<Entity> = Vec::new();
    st.meshes_built += work.len();
    for ((region, why), parts) in work.into_iter().zip(built) {
        if why == Work::New {
            lod.staged.insert(region, parts);
            continue;
        }
        let entities = put(&region, parts);
        let shown = lod
            .shown
            .get_mut(&region)
            .expect("queued regions are shown");
        gone.extend(std::mem::replace(&mut shown.entities, entities));
        if let Work::Edited(frame) = why {
            // Wrapping: `FrameCount` is a `u32`.
            let after = frames.0.wrapping_sub(frame as u32);
            st.edit_latency.record(u64::from(after) + 1);
        }
    }
    // Change the picture once nothing more can be built for it, all at once.
    if !lod.queue.new.iter().any(is_ready) {
        let (off, on) = lod.change();
        for region in &off {
            gone.extend(
                lod.shown
                    .remove(region)
                    .into_iter()
                    .flat_map(|s| s.entities),
            );
            lod.queue.forget(region);
        }
        for region in on {
            let entities = put(&region, lod.staged.remove(&region).expect("staged"));
            let depth = lod.target[&region];
            lod.shown.insert(region, Shown { depth, entities });
        }
        let moved = st
            .selected_at
            .is_none_or(|p| p.distance_squared(eye) > LOD_STEP * LOD_STEP);
        if moved && st.selecting.is_none() {
            st.selected_at = Some(eye);
            let view = f64::from(radius.0) * 32.0;
            let rows = [*Y_BAND.start(), at[1] - NEAR, *Y_BAND.end(), at[1] + NEAR];
            let world = SectionBox {
                min: [0, i64::from(rows[0].min(rows[1]).max(0)), 0],
                max: [EDGE, rows[2].max(rows[3]).min(EDGE - 1) + 1, EDGE].map(i64::from),
            };
            let pool = AsyncComputeTaskPool::get_or_init(TaskPool::default);
            st.selecting = Some(pool.spawn(async move { select(eye, view, world) }));
        }
    }
    for entity in gone {
        commands.entity(entity).despawn();
    }
    let settled = st.missing.is_empty() && st.selecting.is_none() && lod.queue.is_empty();
    st.idle_frames = if settled {
        st.idle_frames.saturating_add(1)
    } else {
        0
    };
}

/// One triangle list per material. A triangle takes the material of the voxel
/// whose face it is, so a placed block has its own colour down to its foot;
/// vertices are not shared across groups.
fn split_by_material(m: &MeshData) -> Parts {
    #[derive(Default)]
    struct Group {
        positions: Vec<[f32; 3]>,
        normals: Vec<[f32; 3]>,
    }
    let mut groups: BTreeMap<u16, Group> = BTreeMap::new();
    for (tri, material) in m.indices.chunks_exact(3).zip(&m.face_materials) {
        let g = groups.entry(*material).or_default();
        for &i in tri {
            g.positions.push(m.positions[i as usize]);
            g.normals.push(m.normals[i as usize]);
        }
    }
    groups
        .into_iter()
        .map(|(material, g)| {
            let n = g.positions.len() as u32;
            let mesh = Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            )
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, g.positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, g.normals)
            .with_inserted_indices(Indices::U32((0..n).collect()));
            (material, mesh)
        })
        .collect()
}

#[cfg(test)]
mod tests;
