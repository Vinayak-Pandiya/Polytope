//! Kinematic player scaffold -- PLAN.md F3, `SPEC.md` section 12.
//!
//! # M2: replace
//!
//! This whole module is replaced by the physics engine at M2. It exists so
//! the world can be walked and flown before there is physics. Keep it small.
//!
//! # Model
//!
//! Strict `f64` (`claude.m0/SPEC.md` 4.5): only `+ - * /`, `sqrt`, comparisons
//! and `as` casts, so the player is bit-identical on every platform. The
//! lint's strict-`f64` policy covers this directory. Position is the centre
//! of the feet in metres, in `VoxelCoord`'s frame (voxel `v` spans
//! `[v, v + 1)`); the body is an AABB `2 * HALF_WIDTH` wide and `HEIGHT` tall.
//!
//! Collision derives from the voxel field, never a mesh (invariant 12): a
//! voxel is solid iff its density is at least 128 (`SPEC.md` 6.1). The
//! chunk's four sides and bottom are solid, the sky is open.
//!
//! The body moves one axis at a time, X then Z then Y, each as an exact
//! *sweep*: it visits every voxel plane the leading face crosses and stops on
//! the first solid one, so no speed can tunnel through a thin wall. Resting
//! contact lands on an exact integer, so a ledge is climbed or not
//! deterministically.
//!
//! *Step-up*: a horizontal move blocked while standing retries from `STEP`
//! higher (up by `STEP`, forward by the unspent distance, back down) and is
//! kept only if it made forward progress and ended higher. `STEP` is one
//! voxel, so the terrain's one-voxel ledges climb and two-voxel ones do not.
//!
//! Intent is integers (`Control`): persistent until replaced. Horizontal
//! velocity follows intent instantly; there is no momentum.

use alloc::vec::Vec;

use crate::edit::{Actor, CHUNK_EDGE, Control, VoxelCoord, Y_MIN};
use crate::entity::EntityId;
use crate::hash::{CanonicalHash, FieldSink};
use crate::terrain::Terrain;
use crate::tick::{TICK_HZ, TickInput};
use crate::world::World;

pub const HALF_WIDTH: f64 = 0.3;
pub const HEIGHT: f64 = 1.8;
/// Tallest ledge climbed without jumping, metres.
pub const STEP: f64 = 1.0;
pub const WALK_SPEED: f64 = 5.0;
pub const FLY_SPEED: f64 = 20.0;
const GRAVITY: f64 = 28.0;
const JUMP_SPEED: f64 = 9.0;
const TERMINAL_SPEED: f64 = 55.0;
const DT: f64 = 1.0 / TICK_HZ as f64;
/// Cross-section overlaps and progress are judged with this slack, so a face
/// resting on a plane (give or take an ulp) does not touch the next cell.
const EPS: f64 = 1e-6;
/// Fractional bits of [`Player::position_fixed`].
pub const POS_FRAC_BITS: u32 = 16;

/// The player component; also the world's one component type in the bridge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Player {
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    /// Persistent intent from `Control::Move`.
    pub dir: [i8; 3],
    pub jump: bool,
    pub fly: bool,
    pub on_ground: bool,
}

fn floor(x: f64) -> i64 {
    let i = x as i64;
    if (i as f64) > x { i - 1 } else { i }
}

fn ceil(x: f64) -> i64 {
    -floor(-x)
}

fn solid(t: &Terrain, [x, y, z]: [i64; 3]) -> bool {
    if y >= i64::from(Y_MIN) + i64::from(CHUNK_EDGE) {
        return false;
    }
    let edge = i64::from(CHUNK_EDGE);
    if y < i64::from(Y_MIN) || !(0..edge).contains(&x) || !(0..edge).contains(&z) {
        return true;
    }
    match VoxelCoord::new(x as i32, y as i32, z as i32).locate() {
        Some((s, l)) => t.voxel(s, l).density() >= 128,
        None => true,
    }
}

impl Player {
    /// Standing at the centre of voxel column `at`, feet at its bottom.
    pub fn at_voxel(at: VoxelCoord) -> Player {
        Player {
            pos: [
                f64::from(at.x) + 0.5,
                f64::from(at.y),
                f64::from(at.z) + 0.5,
            ],
            vel: [0.0; 3],
            dir: [0; 3],
            jump: false,
            fly: false,
            on_ground: false,
        }
    }

    /// Position in `1 / 2^POS_FRAC_BITS` metre units (floored), for snapshots:
    /// presentation reads integers, never this type's floats.
    pub fn position_fixed(&self) -> [i32; 3] {
        self.pos
            .map(|p| floor(p * f64::from(1u32 << POS_FRAC_BITS)) as i32)
    }

    fn extent(&self, axis: usize) -> (f64, f64) {
        match axis {
            1 => (0.0, HEIGHT),
            _ => (HALF_WIDTH, HALF_WIDTH),
        }
    }

    /// Whether the body overlaps a solid voxel (cells touched by more than `EPS`).
    fn buried(&self, t: &Terrain) -> bool {
        let r = [0, 1, 2].map(|a| {
            let (lo, hi) = self.extent(a);
            (
                floor(self.pos[a] - lo + EPS),
                ceil(self.pos[a] + hi - EPS) - 1,
            )
        });
        (r[0].0..=r[0].1)
            .any(|x| (r[1].0..=r[1].1).any(|y| (r[2].0..=r[2].1).any(|z| solid(t, [x, y, z]))))
    }

    /// Moves along `axis` by up to `d`, stopping flush against the first solid
    /// voxel plane. Returns the distance moved and whether it was blocked.
    fn sweep(&mut self, t: &Terrain, axis: usize, d: f64) -> (f64, bool) {
        if d == 0.0 {
            return (0.0, false);
        }
        let (below, above) = self.extent(axis);
        let (lo, hi) = (self.pos[axis] - below, self.pos[axis] + above);
        let o = [[1, 2], [2, 0], [0, 1]][axis];
        let span = o.map(|i| {
            let (l, h) = self.extent(i);
            (
                floor(self.pos[i] - l + EPS),
                ceil(self.pos[i] + h - EPS) - 1,
            )
        });
        let hit = |k: i64| {
            (span[0].0..=span[0].1).any(|p| {
                (span[1].0..=span[1].1).any(|q| {
                    let mut c = [0; 3];
                    c[axis] = k;
                    c[o[0]] = p;
                    c[o[1]] = q;
                    solid(t, c)
                })
            })
        };
        let old = self.pos[axis];
        let mut blocked = false;
        if d > 0.0 {
            let target = hi + d;
            self.pos[axis] = old + d;
            if let Some(k) = (floor(hi)..ceil(target)).find(|&k| hit(k)) {
                self.pos[axis] = if (k as f64 - above) > old {
                    k as f64 - above
                } else {
                    old
                };
                blocked = true;
            }
        } else {
            let target = lo + d;
            self.pos[axis] = old + d;
            if let Some(k) = (floor(target)..ceil(lo)).rev().find(|&k| hit(k)) {
                let rest = (k + 1) as f64 + below;
                self.pos[axis] = if rest < old { rest } else { old };
                blocked = true;
            }
        }
        (self.pos[axis] - old, blocked)
    }

    /// A horizontal move, with step-up when blocked while standing.
    fn walk(&mut self, t: &Terrain, axis: usize, d: f64, may_step: bool) {
        let (moved, blocked) = self.sweep(t, axis, d);
        if !(blocked && may_step) {
            return;
        }
        let kept = self.pos;
        let (up, _) = self.sweep(t, 1, STEP);
        let (fwd, _) = self.sweep(t, axis, d - moved);
        self.sweep(t, 1, -up);
        let progressed = if d > 0.0 { fwd > EPS } else { fwd < -EPS };
        if !progressed || self.pos[1] <= kept[1] + EPS {
            self.pos = kept;
        }
    }

    /// Intent per axis in `[-1, 1]` (`y` only matters flying).
    // ponytail: clamped per axis, not normalised: this crate is `no_std`, which
    // has no `f64::sqrt`, so a hand-built diagonal moves up to sqrt(2) faster.
    // The client sends a unit-length vector. Speed authority arrives with M2.
    fn wish(&self) -> [f64; 3] {
        let c = |v: i8| f64::from(if v < -127 { -127 } else { v }) / 127.0;
        [
            c(self.dir[0]),
            if self.fly { c(self.dir[1]) } else { 0.0 },
            c(self.dir[2]),
        ]
    }

    /// Advances one tick (`1 / TICK_HZ` s).
    pub fn step(&mut self, t: &Terrain) {
        if self.buried(t) {
            // An edit filled the body's space: rise a voxel per tick until clear.
            self.pos[1] += 1.0;
            self.vel[1] = 0.0;
            return;
        }
        let w = self.wish();
        if self.fly {
            self.vel = w.map(|v| v * FLY_SPEED);
        } else {
            self.vel[0] = w[0] * WALK_SPEED;
            self.vel[2] = w[2] * WALK_SPEED;
            if self.on_ground && self.jump {
                self.vel[1] = JUMP_SPEED;
            }
            let fall = self.vel[1] - GRAVITY * DT;
            self.vel[1] = if fall < -TERMINAL_SPEED {
                -TERMINAL_SPEED
            } else {
                fall
            };
        }
        let d = self.vel.map(|v| v * DT);
        let standing = self.on_ground && !self.fly;
        self.walk(t, 0, d[0], standing);
        self.walk(t, 2, d[2], standing);
        let (_, blocked) = self.sweep(t, 1, d[1]);
        if blocked {
            self.vel[1] = 0.0;
        }
        self.on_ground = blocked && d[1] < 0.0 && !self.fly;
    }
}

impl Actor for Player {
    fn voxel_position(&self) -> VoxelCoord {
        let [x, y, z] = self.pos.map(|p| floor(p) as i32);
        VoxelCoord::new(x, y, z)
    }

    fn control(&mut self, control: Control) {
        match control {
            Control::Move { dir, jump } => {
                self.dir = dir;
                self.jump = jump;
            }
            Control::ToggleFly => {
                self.fly = !self.fly;
                self.vel = [0.0; 3];
                self.on_ground = false;
            }
        }
    }
}

impl CanonicalHash for Player {
    fn hash_canonical(&self, sink: &mut FieldSink) {
        for v in self.pos.into_iter().chain(self.vel) {
            sink.u64(v.to_bits());
        }
        for v in self.dir {
            sink.i8(v);
        }
        sink.bool(self.jump);
        sink.bool(self.fly);
        sink.bool(self.on_ground);
    }
}

/// The tick system: steps every player against the world's terrain, in
/// ascending entity id. Does nothing in a world without terrain.
pub fn step_players(world: &mut World<Player>, _input: &TickInput) {
    let ids: Vec<EntityId> = world.iter().map(|(id, _)| id).collect();
    for id in ids {
        let Some(mut player) = world.get(id).copied() else {
            continue;
        };
        let Some(terrain) = world.terrain() else {
            return;
        };
        player.step(terrain);
        if let Some(slot) = world.get_mut(id) {
            *slot = player;
        }
    }
}

#[cfg(test)]
mod tests;
