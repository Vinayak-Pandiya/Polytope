//! Targeting: the `f32` ray and the integer voxel it resolves to
//! (`PLAN.md` F4, `SPEC.md` 8.2).
//!
//! Presentation code: floats are fine here and nothing here is authoritative.
//! The ray walks the client's copy of the voxel field ([`polytope_bridge::present::RenderWorld`])
//! with the Amanatides-Woo grid traversal, so it finds exactly the voxel the
//! player collides with, not a triangle of the render mesh. Its result is a
//! [`Hit`] of *integers* (`VoxelCoord` and a face normal), and only that
//! crosses into an `InputCommand` (invariant 11).

use bevy::prelude::Vec3;
use polytope_bridge::{EntityId, InputCommand, MaterialId, VoxelCoord};

/// The voxel a ray ran into, and the face it came through.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hit {
    pub voxel: VoxelCoord,
    /// Unit step towards the open side that was crossed, e.g. `[0, 1, 0]` for
    /// a top face. All zero when the ray starts inside the voxel.
    pub normal: [i32; 3],
}

impl Hit {
    /// The empty voxel in front of the hit face, where `Place` would put
    /// matter. `None` when the ray started inside solid (no face).
    pub fn place_at(&self) -> Option<VoxelCoord> {
        if self.normal == [0; 3] {
            return None;
        }
        let (v, n) = (self.voxel, self.normal);
        Some(VoxelCoord::new(v.x + n[0], v.y + n[1], v.z + n[2]))
    }
}

/// What a click asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Mine,
    Place(MaterialId),
}

/// The command for `action` on `hit`, or `None` if it has no target (placing
/// against a ray that started inside solid). Integers only.
pub fn command(actor: EntityId, hit: &Hit, action: Action) -> Option<InputCommand> {
    match action {
        Action::Mine => Some(InputCommand::Mine {
            actor,
            at: hit.voxel,
        }),
        Action::Place(material) => Some(InputCommand::Place {
            actor,
            at: hit.place_at()?,
            material,
        }),
    }
}

/// The voxel containing `p` (`[v, v + 1)` per axis), by `floor`, so negative
/// coordinates round down, not towards zero. `None` for NaN, infinity or a
/// coordinate outside `i32`.
pub fn voxel_of(p: Vec3) -> Option<VoxelCoord> {
    let c = |v: f32| {
        // 2^31 is exactly representable; anything at or past it does not fit.
        (v.is_finite() && (-2_147_483_648.0..2_147_483_648.0).contains(&v))
            .then(|| v.floor() as i32)
    };
    Some(VoxelCoord::new(c(p.x)?, c(p.y)?, c(p.z)?))
}

/// Walks the ray from `origin` along `dir` (any length) for at most `max`
/// metres and returns the first voxel `solid` reports solid.
///
/// `solid` answers `None` for a voxel it cannot see (outside the chunk, or a
/// section not received yet); the walk stops there with no hit. A start inside
/// a solid voxel hits it at once with a zero normal. When the ray crosses an
/// edge or corner exactly, the axes are taken in `x, y, z` order, so it passes
/// through the voxel(s) that order reaches first, deterministically.
pub fn raycast(
    origin: Vec3,
    dir: Vec3,
    max: f32,
    solid: impl Fn(VoxelCoord) -> Option<bool>,
) -> Option<Hit> {
    let d = dir.normalize_or_zero();
    if d == Vec3::ZERO {
        return None;
    }
    let mut cell = voxel_of(origin)?;
    if solid(cell)? {
        return Some(Hit {
            voxel: cell,
            normal: [0; 3],
        });
    }
    let (o, d) = ([origin.x, origin.y, origin.z], [d.x, d.y, d.z]);
    let start = [cell.x, cell.y, cell.z];
    let step: [i32; 3] = d.map(|v| {
        if v > 0.0 {
            1
        } else if v < 0.0 {
            -1
        } else {
            0
        }
    });
    // Distance along the ray to the first plane crossed, and between planes.
    let mut t_max = [0, 1, 2].map(|a| match step[a] {
        1 => ((start[a] + 1) as f32 - o[a]) / d[a],
        -1 => (o[a] - start[a] as f32) / -d[a],
        _ => f32::INFINITY,
    });
    let t_delta = d.map(|v| {
        if v == 0.0 {
            f32::INFINITY
        } else {
            1.0 / v.abs()
        }
    });
    let mut at = start;
    loop {
        let a = if t_max[0] <= t_max[1] && t_max[0] <= t_max[2] {
            0
        } else if t_max[1] <= t_max[2] {
            1
        } else {
            2
        };
        if t_max[a] > max {
            return None;
        }
        at[a] += step[a];
        t_max[a] += t_delta[a];
        cell = VoxelCoord::new(at[0], at[1], at[2]);
        if solid(cell)? {
            let mut normal = [0; 3];
            normal[a] = -step[a];
            return Some(Hit {
                voxel: cell,
                normal,
            });
        }
    }
}

#[cfg(test)]
mod tests;
