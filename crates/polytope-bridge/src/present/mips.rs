//! Per-section downsamples, so a coarse region is assembled instead of read
//! voxel by voxel (ticket H-LOD). Render-only.
//!
//! A cell of a LOD `n` field is a block of `2^n` voxels per axis on a grid
//! aligned with the sections, so for `n <= 5` it lies in one section and can be
//! computed once, when the section arrives. The values are the ones
//! `region_field` computes, bit for bit (tested).

use polytope_mesh::LodRegion;
use polytope_voxel::{LocalPos, Representation, Section};

use super::lod::N;

/// Levels kept: 2 to 5. Level 1 would be 8 times the memory of the rest
/// together (24 KB a section) and reads few sections anyway.
pub(super) const FIRST: u8 = 2;
const LEVELS: usize = 4;

/// Cells per axis of a section at level `n`.
fn edge(level: u8) -> usize {
    32 >> level
}

/// The mean density and the plurality solid material of each cell (0 if none
/// is solid), x fastest, then z, then y.
type Cells = Vec<(f32, u16)>;

#[derive(Debug)]
pub(super) enum Mips {
    /// Every cell of every level.
    Uniform(f32, u16),
    Levels([Cells; LEVELS]),
}

impl Mips {
    pub fn new(s: &Section) -> Mips {
        if s.representation() == Representation::Uniform {
            let v = s.get(LocalPos::new(0, 0, 0).expect("in range"));
            let d = v.density();
            return Mips::Uniform(f32::from(d), if d >= 128 { v.material().0 } else { 0 });
        }
        let mut e = edge(FIRST);
        let mut sum = vec![0u32; e.pow(3)];
        // Solid voxels per cell, one table per material met (a handful).
        let mut counts: Vec<(u16, Vec<u32>)> = Vec::new();
        let mut last = 0;
        s.for_each_in_box([0; 3], [31; 3], |x, y, z, v| {
            let c = usize::from(x >> FIRST)
                + e * (usize::from(z >> FIRST) + e * usize::from(y >> FIRST));
            sum[c] += u32::from(v.density());
            if v.density() >= 128 {
                let m = v.material().0;
                if counts.get(last).is_none_or(|t| t.0 != m) {
                    last = counts.iter().position(|t| t.0 == m).unwrap_or_else(|| {
                        counts.push((m, vec![0; sum.len()]));
                        counts.len() - 1
                    });
                }
                counts[last].1[c] += 1;
            }
        });
        // Lowest id first, so the first of the largest counts wins a tie.
        counts.sort_by_key(|t| t.0);
        Mips::Levels(std::array::from_fn(|k| {
            if k > 0 {
                sum = halve(&sum, e);
                for t in &mut counts {
                    t.1 = halve(&t.1, e);
                }
                e /= 2;
            }
            let volume = (1u32 << (3 * (usize::from(FIRST) + k))) as f32;
            let material = |c: usize| {
                let mut best = (0, 0);
                for (m, n) in &counts {
                    if n[c] > best.0 {
                        best = (n[c], *m);
                    }
                }
                best.1
            };
            sum.iter()
                .enumerate()
                .map(|(c, &d)| (d as f32 / volume, material(c)))
                .collect()
        }))
    }
}

/// Sums each 2^3 block of an `e^3` grid.
fn halve(from: &[u32], e: usize) -> Vec<u32> {
    let h = e / 2;
    let mut to = vec![0; h.pow(3)];
    for (i, v) in from.iter().enumerate() {
        let (x, z, y) = (i % e, i / e % e, i / (e * e));
        to[x / 2 + h * (z / 2 + h * (y / 2))] += v;
    }
    to
}

/// `region_field` from the downsamples; `r.level` is at least [`FIRST`].
pub(super) fn mip_field<'a>(
    r: &LodRegion,
    mips: impl Fn([i64; 3]) -> Option<&'a Mips>,
) -> (Vec<f32>, Vec<u16>) {
    let e = edge(r.level) as i64;
    let mut density = vec![0.0; N.pow(3)];
    let mut material = vec![0; N.pow(3)];
    // Field sample 0 is the cell before the region's low corner.
    let last = (N as i64 - 2).div_euclid(e);
    for sy in -1..=last {
        for sz in -1..=last {
            for sx in -1..=last {
                let rel = [sx, sy, sz];
                let Some(m) = mips([0, 1, 2].map(|i| r.min[i] + rel[i])) else {
                    continue;
                };
                // The section's cells inside the field, per axis.
                let o = rel.map(|s| s * e + 1);
                let lo = o.map(|o| (-o).max(0));
                let hi = o.map(|o| (N as i64 - o).min(e));
                for y in lo[1]..hi[1] {
                    for z in lo[2]..hi[2] {
                        for x in lo[0]..hi[0] {
                            let (d, id) = match m {
                                Mips::Uniform(d, id) => (*d, *id),
                                Mips::Levels(l) => {
                                    l[usize::from(r.level - FIRST)][(x + e * (z + e * y)) as usize]
                                }
                            };
                            let f = [o[0] + x, o[1] + y, o[2] + z].map(|v| v as usize);
                            let i = f[0] + N * (f[2] + N * f[1]);
                            (density[i], material[i]) = (d, id);
                        }
                    }
                }
            }
        }
    }
    (density, material)
}
