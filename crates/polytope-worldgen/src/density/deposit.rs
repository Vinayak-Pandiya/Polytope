//! Stage 5, deposits -- `SPEC.md` 7.6, `PLAN.md` C6. Params version 3.
//!
//! A deposit is a contiguous region of one ore material. Membership is
//! computed from the descriptor, never stored: [`DepositGen::at`] answers
//! "which deposit, if any, contains this position" for any integer
//! noise-space position.
//!
//! # The lattice
//!
//! Deposit cells are [`DEPOSIT_CELL_M`] (32 m) cubes aligned to the chunk's
//! own section grid: cell `k` spans `gen_origin + 32 k ..+ 32` on each axis,
//! so within a chunk a cell *is* a section. Each cell holds at most one
//! deposit, wholly inside it, so a deposit never crosses a section or chunk
//! border, and its id can be per chunk. Chunks whose origins differ by a
//! multiple of 32 m (every chunk of the initial world: they differ by
//! 1024 m) share the lattice, so a voxel's content does not depend on which
//! chunk computes it.
//!
//! # A cell's deposit
//!
//! Drawn from `r = roll(roll(gen_seed, kx, kz, CELL_XZ), ky, 0, CELL_Y)`, the
//! cell corner's noise-space position `k = (x mod P_x, y, z mod P_z)` (so the
//! world wraps: cells a period apart draw the same deposit), Bulk path:
//!
//! - present iff `r & 0xff < chance` (`chance` in 256ths, `0..=256`);
//! - radius `R = radius_min + ((r >> 8) & 0xffff) mod (radius_max -
//!   radius_min + 1)`, `1 <= R <= 15`;
//! - centre per axis `corner + R + ((r >> (24 + 12 a)) & 0xfff) mod (32 - 2R)`,
//!   so the ball of radius `R` is inside the cell;
//! - ore [`IRON_ORE`] if bit 63 is clear, else [`COPPER_ORE`].
//!
//! # Shape and membership
//!
//! A position `p` is in its cell's deposit iff `d^2 = |p - c|^2 <= R^2`
//! (integers, exact) and `d^2 < r^2` with `r = R - A_d (1 + N(p)) / 2 > 0`:
//! `N` the deposit noise stack `S_d` (layer index 6) trilinear on the 8 m
//! density lattice, `A_d` its amplitude (0 switches the noise off: `r = R`).
//! The noise only pulls the surface in, so every deposit lies in the closed
//! ball of radius `R` -- the bound the section overlay relies on.
//!
//! A *generated* voxel is ore iff it is solid after stage 4 and in a deposit:
//! the ore replaces its material, its density stays. Air (a cave through a
//! deposit) stays air.
//!
//! # Identity (`SPEC.md` 7.6)
//!
//! `DepositId = BLAKE3(0x21 || chunk_id u64 LE || ordinal u32 LE)`, the
//! ordinal the cell's position in the fixed scan order over the chunk's
//! cells (= sections), `x + 32 (z + 32 y)`: x fastest, then z, then y
//! (`SPEC.md` 6.3). Cells without a deposit skip their ordinal. `0x21` is
//! disjoint from sim-core's `0x00..=0x04`, `0x12..=0x14`, voxel's
//! `0x10..=0x11` and the descriptor's `0x20`. The chunk id defines identity
//! only; content does not depend on it.
//!
//! # Amount
//!
//! A deposit's initial amount is the number of ore voxels it generates
//! (SPEC silent; this decision): mining every one of them exhausts it.

use alloc::vec::Vec;

use polytope_rng::{Purpose, SimRng};
use polytope_voxel::{MaterialId, Voxel};

use super::{DENSITY_LATTICE_M, Layer, cell, trilerp};
use crate::descriptor::ChunkId;
use crate::noise::Stack;

/// Edge of a deposit cell, metres: one section.
pub const DEPOSIT_CELL_M: i64 = 32;

/// Largest deposit radius: the ball fits a 32 m cell.
pub const MAX_DEPOSIT_RADIUS_M: i64 = 15;

/// Ore materials, after the strata's 1-3.
pub const IRON_ORE: MaterialId = MaterialId(4);
pub const COPPER_ORE: MaterialId = MaterialId(5);

const TAG_DEPOSIT_ID: u8 = 0x21;
const CELL_XZ: Purpose = Purpose::bulk(0x4445_504F_5358_5A00); // "DEPOSXZ"
const CELL_Y: Purpose = Purpose::bulk(0x4445_504F_5359_0000); // "DEPOSY"

/// Stage 5's parameters, the v3 extension of the reference stack.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Deposits {
    /// `S_d` (3D lattice); `amplitude_m` is `A_d`, how far the noise can pull
    /// a deposit's surface in from its ball.
    pub noise: Layer,
    /// Chance a cell holds a deposit, in 256ths, `0..=256`.
    pub chance: i64,
    /// Radius range, `1 <= radius_min_m <= radius_max_m <= 15`.
    pub radius_min_m: i64,
    pub radius_max_m: i64,
}

/// `BLAKE3(0x21 || chunk u64 LE || ordinal u32 LE)`; module docs.
pub fn deposit_id(chunk: ChunkId, ordinal: u32) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(&[TAG_DEPOSIT_ID]);
    h.update(&chunk.0.to_le_bytes());
    h.update(&ordinal.to_le_bytes());
    *h.finalize().as_bytes()
}

/// One cell's deposit: noise-space centre, radius, ore.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Blob {
    pub centre: [i64; 3],
    pub radius: i64,
    pub ore: MaterialId,
}

/// Stage 5, ready to evaluate.
#[derive(Debug)]
pub(crate) struct DepositGen {
    pub p: Deposits,
    pub noise: Stack,
    pub origin: [i64; 3],
    pub seed: u64,
    pub period: [i64; 2],
}

impl DepositGen {
    /// The cell holding noise-space position `p`, in the chunk's frame.
    pub fn cell_of(&self, p: [i64; 3]) -> [i64; 3] {
        [0, 1, 2].map(|a| (p[a] - self.origin[a]).div_euclid(DEPOSIT_CELL_M))
    }

    /// Cell `k`'s deposit, if it has one (module docs).
    pub fn blob(&self, k: [i64; 3]) -> Option<Blob> {
        let corner = [0, 1, 2].map(|a| self.origin[a] + DEPOSIT_CELL_M * k[a]);
        let (kx, kz) = (
            corner[0].rem_euclid(self.period[0]),
            corner[2].rem_euclid(self.period[1]),
        );
        let r = SimRng::roll(
            SimRng::roll(self.seed, kx as u64, kz as u64, CELL_XZ),
            corner[1] as u64,
            0,
            CELL_Y,
        );
        if (r & 0xff) as i64 >= self.p.chance {
            return None;
        }
        let (lo, hi) = (self.p.radius_min_m, self.p.radius_max_m);
        let radius = lo + (((r >> 8) & 0xffff) as i64).rem_euclid(hi - lo + 1);
        let span = DEPOSIT_CELL_M - 2 * radius;
        let centre = [0, 1, 2]
            .map(|a| corner[a] + radius + (((r >> (24 + 12 * a)) & 0xfff) as i64).rem_euclid(span));
        let ore = if r >> 63 == 0 { IRON_ORE } else { COPPER_ORE };
        Some(Blob {
            centre,
            radius,
            ore,
        })
    }

    /// `S_d` at an integer node position.
    fn node(&self, x: i64, y: i64, z: i64) -> f64 {
        self.noise.sample3(x as f64, y as f64, z as f64)
    }

    /// Whether `p` is in `blob`, with `n()` its interpolated noise (asked
    /// only inside the ball, and only when the noise is on).
    fn member(&self, blob: &Blob, p: [i64; 3], n: impl FnOnce() -> f64) -> bool {
        let d2: i64 = (0..3).map(|a| (p[a] - blob.centre[a]).pow(2)).sum();
        let big_r = blob.radius;
        if d2 > big_r * big_r {
            return false;
        }
        let r = match self.p.noise.amplitude_m {
            0 => big_r as f64,
            a => big_r as f64 - a as f64 * 0.5 * (1.0 + n()),
        };
        r > 0.0 && (d2 as f64) < r * r
    }

    /// The definition: the deposit of `p`'s own cell, if `p` is in it, with
    /// the noise sampled directly at its eight nodes.
    pub fn at(&self, p: [i64; 3]) -> Option<Blob> {
        self.at_with(p, |x, y, z| self.node(x, y, z))
    }

    /// [`DepositGen::at`] with the node values from `node`, which must be
    /// `S_d` at that node (a memo of it, in the tests' definition path).
    pub fn at_with(&self, p: [i64; 3], mut node: impl FnMut(i64, i64, i64) -> f64) -> Option<Blob> {
        let blob = self.blob(self.cell_of(p))?;
        let s = DENSITY_LATTICE_M;
        let n = || {
            let ((i, tx), (j, ty), (k, tz)) = (cell(p[0], s), cell(p[1], s), cell(p[2], s));
            let c: [f64; 8] = core::array::from_fn(|m| {
                let (a, b, d) = ((m & 1) as i64, ((m >> 1) & 1) as i64, (m >> 2) as i64);
                node((i + a) * s, (j + b) * s, (k + d) * s)
            });
            trilerp(c, [tx, ty, tz])
        };
        self.member(&blob, p, n).then_some(blob)
    }

    /// `S_d` at an integer node position, for a memo.
    pub fn node_value(&self, x: i64, y: i64, z: i64) -> f64 {
        self.node(x, y, z)
    }

    /// The sound bound: every deposit that can hold a voxel of the section
    /// whose voxel `(0, 0, 0)` is at `o`, with its ball's bounding box
    /// clipped to the section, `[lo, hi]` inclusive. Cells overlapping the
    /// section (one for a chunk-grid section, up to eight otherwise), then
    /// box against ball box: a member is in its ball, so in that box.
    pub fn touching(&self, o: [i64; 3]) -> Vec<(Blob, [i64; 3], [i64; 3])> {
        let last = o.map(|v| v + DEPOSIT_CELL_M - 1);
        let (k0, k1) = (self.cell_of(o), self.cell_of(last));
        let mut out = Vec::new();
        for ky in k0[1]..=k1[1] {
            for kz in k0[2]..=k1[2] {
                for kx in k0[0]..=k1[0] {
                    let Some(b) = self.blob([kx, ky, kz]) else {
                        continue;
                    };
                    // Integer max / min by comparison (the lint has no
                    // receiver types).
                    let lo = [0, 1, 2].map(|a| {
                        let v = b.centre[a] - b.radius;
                        if v > o[a] { v } else { o[a] }
                    });
                    let hi = [0, 1, 2].map(|a| {
                        let v = b.centre[a] + b.radius;
                        if v < last[a] { v } else { last[a] }
                    });
                    if (0..3).all(|a| lo[a] <= hi[a]) {
                        out.push((b, lo, hi));
                    }
                }
            }
        }
        out
    }

    /// Writes `blob`'s ore into every solid voxel of `voxels` (the section at
    /// `o`, scan order) inside the clipped box `[lo, hi]` that is a member.
    /// The noise nodes covering the box are sampled once.
    pub fn overlay(
        &self,
        (blob, lo, hi): &(Blob, [i64; 3], [i64; 3]),
        o: [i64; 3],
        voxels: &mut [Voxel],
    ) {
        let s = DENSITY_LATTICE_M;
        let n0 = lo.map(|v| v.div_euclid(s));
        let n = [0, 1, 2].map(|a| (hi[a].div_euclid(s) - n0[a] + 2) as usize);
        let nodes: Vec<f64> = if self.p.noise.amplitude_m == 0 {
            Vec::new()
        } else {
            let mut v = Vec::with_capacity(n[0] * n[1] * n[2]);
            for k in 0..n[2] {
                for j in 0..n[1] {
                    for i in 0..n[0] {
                        v.push(self.node(
                            (n0[0] + i as i64) * s,
                            (n0[1] + j as i64) * s,
                            (n0[2] + k as i64) * s,
                        ));
                    }
                }
            }
            v
        };
        let at = |i: usize, j: usize, k: usize| nodes[i + n[0] * (j + n[1] * k)];
        for y in lo[1]..=hi[1] {
            for z in lo[2]..=hi[2] {
                for x in lo[0]..=hi[0] {
                    let index = (x - o[0]) + 32 * ((z - o[2]) + 32 * (y - o[1]));
                    let voxel = voxels[index as usize];
                    if voxel.material() == MaterialId::EMPTY {
                        continue;
                    }
                    let p = [x, y, z];
                    let noise = || {
                        let ((i, tx), (j, ty), (k, tz)) = (cell(x, s), cell(y, s), cell(z, s));
                        let (i, j, k) = (
                            (i - n0[0]) as usize,
                            (j - n0[1]) as usize,
                            (k - n0[2]) as usize,
                        );
                        let c: [f64; 8] = core::array::from_fn(|m| {
                            at(i + (m & 1), j + ((m >> 1) & 1), k + (m >> 2))
                        });
                        trilerp(c, [tx, ty, tz])
                    };
                    if self.member(blob, p, noise) {
                        voxels[index as usize] =
                            Voxel::new(blob.ore, voxel.density()).unwrap_or(voxel);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::density::Layer;
    use crate::noise::{Fractal, StackSpec};

    /// A generator whose only use here is `member`: a deposit whose noise has
    /// amplitude `a` (0 switches it off).
    fn gen_with_amplitude(a: i64) -> DepositGen {
        let spec = StackSpec {
            fractal: Fractal::Fbm,
            seed: 1,
            octaves: 1,
            wavelength_m: 8,
            lacunarity: 2,
            gain: 0.5,
            period_m: [4096, 4096],
        };
        DepositGen {
            p: Deposits {
                noise: Layer {
                    fractal: Fractal::Fbm,
                    octaves: 1,
                    wavelength_m: 8,
                    lacunarity: 2,
                    gain: 0.5,
                    amplitude_m: a,
                },
                chance: 256,
                radius_min_m: 1,
                radius_max_m: 15,
            },
            noise: Stack::new(&spec).unwrap(),
            origin: [0, 0, 0],
            seed: 0,
            period: [4096, 4096],
        }
    }

    /// Membership exactly at the lumpy radius, radius 5 about the origin.
    /// Member iff `d^2 <= 25` and `d^2 < r^2`, with `r = 5 - a/2 (1 + N)`.
    #[test]
    fn membership_is_strict_at_the_lumpy_radius() {
        let blob = Blob {
            centre: [0, 0, 0],
            radius: 5,
            ore: IRON_ORE,
        };
        // Noise off (a = 0): r = 5, so d^2 = 25 is the surface, and the noise
        // closure must never be asked.
        let off = gen_with_amplitude(0);
        let never = || -> f64 { panic!("noise is off") };
        assert!(off.member(&blob, [4, 0, 0], never), "d^2 = 16 < 25");
        assert!(
            !off.member(&blob, [5, 0, 0], never),
            "d^2 = 25 is the surface"
        );
        assert!(
            !off.member(&blob, [3, 4, 0], never),
            "d^2 = 25 is the surface"
        );
        assert!(
            !off.member(&blob, [6, 0, 0], never),
            "d^2 = 36 outside the ball"
        );
        // Noise on, N = 0 (a = 4): r = 5 - 2 = 3, so d^2 = 9 is the surface.
        let on = gen_with_amplitude(4);
        let n0 = || 0.0;
        assert!(on.member(&blob, [2, 0, 0], n0), "d^2 = 4 < 9");
        assert!(on.member(&blob, [2, 2, 0], n0), "d^2 = 8 < 9");
        assert!(!on.member(&blob, [3, 0, 0], n0), "d^2 = 9 is the surface");
        assert!(!on.member(&blob, [2, 2, 1], n0), "d^2 = 9 is the surface");
        assert!(!on.member(&blob, [4, 0, 0], n0), "d^2 = 16 past r");
        // N = -1 (a = 4): r = 5, the whole ball, strict at its edge again.
        let n_low = || -1.0;
        assert!(on.member(&blob, [4, 0, 0], n_low), "d^2 = 16 < 25");
        assert!(
            !on.member(&blob, [5, 0, 0], n_low),
            "d^2 = 25 is the surface"
        );
    }
}
