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
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::tasks::{ComputeTaskPool, TaskPool};
use bevy::window::PrimaryWindow;
use polytope_bridge::present::RenderWorld;
use polytope_bridge::{Bridge, POS_FRAC_BITS, SectionIndex, TICK_HZ, VoxelView, Y_MIN};
use polytope_mesh::MeshData;

use crate::camera::FlyCamera;
use crate::clock::InstantClock;
use crate::dirty::{EditLatency, MeshQueue, Relight};
use crate::edit::{Hud, announce};
use crate::interp::Interpolator;

/// Sections along each axis of a chunk.
const EDGE: i32 = 32;
/// Section rows requested around the surface: the reference world's surface is
/// within about +-100 m of y = 0, which is section row 16.
const Y_BAND: std::ops::RangeInclusive<i32> = 11..=21;
/// Most streamed-in sections meshed per frame. Edited ones are not limited.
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
    /// Tick periods since the bridge origin.
    pub fn now_ticks(&self) -> f64 {
        use polytope_bridge::Clock;
        self.clock.now_nanos().saturating_sub(self.origin) as f64 * TICK_HZ as f64 / 1e9
    }
}

#[derive(Resource)]
pub struct ViewRadius(pub i32);

/// Render copies and bookkeeping. Nothing here is authoritative.
#[derive(Resource, Default)]
pub struct Streaming {
    world: RenderWorld,
    /// The same sections, queried by voxel for targeting (`target.rs`).
    pub voxels: VoxelView,
    requested: BTreeSet<SectionIndex>,
    to_request: Vec<SectionIndex>,
    dirty: MeshQueue,
    /// Frames pumped so far.
    frame: u64,
    pub edit_latency: EditLatency,
    meshes: BTreeMap<SectionIndex, Vec<Entity>>,
    column: Option<(i32, i32)>,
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

/// Flat colours per `MaterialId`: 1 stone, 2 dirt, 3 deep stone, 4 iron, 5 copper.
const COLOURS: [(u16, [f32; 3]); 5] = [
    (1, [0.52, 0.52, 0.55]),
    (2, [0.42, 0.30, 0.18]),
    (3, [0.20, 0.22, 0.30]),
    (4, [0.78, 0.42, 0.22]),
    (5, [0.20, 0.62, 0.55]),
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

fn section_origin(i: SectionIndex) -> Vec3 {
    Vec3::new(
        f32::from(i.x()) * 32.0,
        f32::from(i.y()) * 32.0 + Y_MIN as f32,
        f32::from(i.z()) * 32.0,
    )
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
) {
    let st = &mut *st;
    st.frame += 1;
    for out in sim.bridge.drain_outputs() {
        st.status.tick = out.tick;
        st.status.root = out.world_root;
        st.status.rejected += out.rejections.len() as u64 + out.rejections_dropped;
        if let Some(r) = out.rejections.last() {
            st.status.last_rejection = Some((r.tick, format!("{:?}", r.reason)));
        }
        for r in &out.rejections {
            announce(&mut hud, time.elapsed_secs(), r);
        }
        for (index, bytes) in &out.dirty_sections {
            if let Err(e) = st.voxels.insert(*index, bytes) {
                error!("undecodable section {index:?}: {e}");
            }
            // A section already here changed by an edit, and `remesh` says
            // whose meshes that touches.
            let arrival = !st.world.contains(*index);
            match st.world.insert(*index, bytes) {
                Ok(()) if !arrival => {}
                Ok(()) => {
                    st.sections_loaded = st.world.len();
                    // Neighbours of an arrival were meshed without it.
                    for d in 0..27i8 {
                        let o = [d % 3 - 1, d / 3 % 3 - 1, d / 9 - 1];
                        if let Some(n) =
                            RenderWorld::offset(*index, o).filter(|n| st.world.contains(*n))
                        {
                            st.dirty.streamed(n);
                        }
                    }
                }
                Err(e) => error!("undecodable section {index:?}: {e}"),
            }
        }
        for index in &out.remesh {
            if st.world.contains(*index) {
                st.dirty.edited(*index, st.frame);
            }
        }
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

/// Asks for the surface band around the camera, nearest first, paced by tick.
pub fn request_sections(
    sim: Res<Sim>,
    radius: Res<ViewRadius>,
    mut st: ResMut<Streaming>,
    cam: Query<&Transform, With<FlyCamera>>,
) {
    let Ok(cam) = cam.single() else { return };
    let col = [cam.translation.x, cam.translation.z].map(|v| (v / 32.0).floor() as i32);
    if st.column != Some((col[0], col[1])) {
        st.column = Some((col[0], col[1]));
        let r = radius.0;
        let mut wanted: Vec<(i32, SectionIndex)> = Vec::new();
        for dz in -r..=r {
            for dx in -r..=r {
                let (x, z) = (col[0] + dx, col[1] + dz);
                if !(0..EDGE).contains(&x) || !(0..EDGE).contains(&z) {
                    continue;
                }
                for y in Y_BAND {
                    if let Ok(i) = SectionIndex::new(x as u8, y as u8, z as u8)
                        && !st.requested.contains(&i)
                    {
                        wanted.push((dx * dx + dz * dz, i));
                    }
                }
            }
        }
        wanted.sort_by_key(|w| w.0);
        // Reverse so `pop` yields the nearest.
        st.to_request = wanted.into_iter().rev().map(|w| w.1).collect();
    }
    let now = sim.now_ticks();
    if st.to_request.is_empty() || now - st.last_request_tick < 1.0 {
        return;
    }
    st.last_request_tick = now;
    let keep = st.to_request.len().saturating_sub(REQUESTS_PER_TICK);
    let batch: Vec<SectionIndex> = st.to_request.split_off(keep);
    st.requested.extend(batch.iter().copied());
    sim.bridge.request_sections(batch);
}

/// Meshes every edited section, then up to [`REMESH_BUDGET`] streamed ones,
/// nearest the camera first. In parallel: one edit dirties up to 7 sections and
/// a `FillBox` more, and all of them belong in this frame (`SPEC.md` 9.5).
pub fn remesh(
    mut commands: Commands,
    mut st: ResMut<Streaming>,
    mut meshes: ResMut<Assets<Mesh>>,
    palette: Res<Palette>,
    cam: Query<&Transform, With<FlyCamera>>,
) {
    let eye = cam.single().map(|t| t.translation).unwrap_or(Vec3::ZERO);
    let st = &mut *st;
    let busy = !st.dirty.is_empty() || !st.to_request.is_empty();
    let work = st.dirty.take(REMESH_BUDGET, |i| {
        (section_origin(i) + Vec3::splat(16.0)).distance_squared(eye)
    });
    let world = &st.world;
    let built = ComputeTaskPool::get_or_init(TaskPool::default).scope(|scope| {
        for &(index, _) in &work {
            scope.spawn(async move { world.mesh(index).map(|m| split_by_material(&m)) });
        }
    });
    for ((next, edited_in), parts) in work.into_iter().zip(built) {
        for old in st.meshes.remove(&next).unwrap_or_default() {
            commands.entity(old).despawn();
        }
        let Some(parts) = parts else { continue };
        let mut entities = Vec::new();
        for (material, mesh) in parts {
            let handle = palette.materials.get(&material).unwrap_or(&palette.unknown);
            entities.push(
                commands
                    .spawn((
                        Mesh3d(meshes.add(mesh)),
                        MeshMaterial3d(handle.clone()),
                        Transform::from_translation(section_origin(next)),
                    ))
                    .id(),
            );
        }
        st.meshes_built += 1;
        if let Some(frame) = edited_in {
            st.edit_latency.record(st.frame - frame + 1);
        }
        if !entities.is_empty() {
            st.meshes.insert(next, entities);
        }
    }
    let waiting = st.requested.len() > st.sections_loaded;
    if busy || waiting {
        st.idle_frames = 0;
    } else {
        st.idle_frames = st.idle_frames.saturating_add(1);
    }
}

/// One triangle list per material. A triangle takes the material of its first
/// vertex (surface-nets vertices carry one material each, so a triangle across
/// a boundary is coloured by one side); vertices are not shared across groups.
fn split_by_material(m: &MeshData) -> BTreeMap<u16, Mesh> {
    #[derive(Default)]
    struct Group {
        positions: Vec<[f32; 3]>,
        normals: Vec<[f32; 3]>,
    }
    let mut groups: BTreeMap<u16, Group> = BTreeMap::new();
    for tri in m.indices.chunks_exact(3) {
        let g = groups.entry(m.materials[tri[0] as usize]).or_default();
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
