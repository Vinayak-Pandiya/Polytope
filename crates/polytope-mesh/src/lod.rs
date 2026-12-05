//! LOD regions, their selection by camera distance, and skirts (`SPEC.md`
//! section 9.4, `PLAN.md` E3).
//!
//! A LOD `n` **region** is a cube of `2^n` sections per axis (`32 * 2^n`
//! metres) meshed from a 32-cell field at voxel size `2^n` m, so every level
//! costs about the same to mesh. Levels 0-5 give voxel sizes 1-32 m; a LOD 5
//! region is 1024 m. Everything here is render-only: collision never derives
//! from these meshes (`SPEC.md` section 9.1).

use crate::MeshData;
use std::collections::{HashMap, HashSet};

/// The coarsest level: voxel size 32 m, region 1024 m.
pub const MAX_LOD: u8 = 5;

/// A LOD region: `level` and the global section coordinates of its low
/// corner, a multiple of `2^level` on every axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LodRegion {
    pub level: u8,
    pub min: [i64; 3],
}

impl LodRegion {
    /// Sections per axis.
    pub fn sections(&self) -> i64 {
        1 << self.level
    }

    /// Voxel size in metres.
    pub fn voxel_size(&self) -> f32 {
        (1u32 << self.level) as f32
    }

    /// Edge length in metres.
    pub fn extent(&self) -> f32 {
        32.0 * self.voxel_size()
    }

    /// Low and high corners in metres.
    pub fn bounds(&self) -> ([f64; 3], [f64; 3]) {
        let lo = self.min.map(|v| v as f64 * 32.0);
        (lo, lo.map(|v| v + f64::from(self.extent())))
    }

    fn children(&self) -> impl Iterator<Item = LodRegion> {
        let (level, min, h) = (self.level - 1, self.min, 1i64 << (self.level - 1));
        (0..8i64).map(move |k| LodRegion {
            level,
            min: [
                min[0] + (k & 1) * h,
                min[1] + (k >> 1 & 1) * h,
                min[2] + (k >> 2) * h,
            ],
        })
    }

    /// The boxes touch or overlap (closed): faces, edges and corners count.
    fn touches(&self, o: &LodRegion) -> bool {
        (0..3).all(|i| {
            self.min[i] <= o.min[i] + o.sections() && o.min[i] <= self.min[i] + self.sections()
        })
    }
}

/// The sections that exist: `min..max` per axis, in global section
/// coordinates (unwrapped; the caller wraps).
#[derive(Clone, Copy, Debug)]
pub struct SectionBox {
    pub min: [i64; 3],
    pub max: [i64; 3],
}

/// Distance in metres from `p` to the region's box (0 inside).
pub fn distance(p: [f64; 3], r: &LodRegion) -> f64 {
    let (lo, hi) = r.bounds();
    (0..3)
        .map(|i| (lo[i] - p[i]).max(p[i] - hi[i]).max(0.0).powi(2))
        .sum::<f64>()
        .sqrt()
}

/// Picks the LOD regions to render around `camera` (metres).
///
/// Rule: a region of level `n > 0` splits into its eight children while the
/// camera is nearer than `base * 2^n` m to its box, so level `n` is used from
/// about `base * 2^n` to `base * 2^(n+1)` m: one voxel size per distance
/// octave. Regions farther than `view` m, or outside `world`, are dropped.
/// The result is then balanced as a restricted octree: any two regions that
/// touch (face, edge or corner) differ by at most one level, by splitting the
/// coarser one until that holds. The regions tile the part of the view inside
/// `world` without overlap.
pub fn select_regions(
    camera: [f64; 3],
    view: f64,
    base: f64,
    world: &SectionBox,
) -> Vec<LodRegion> {
    let keep = |r: &LodRegion| {
        (0..3).all(|i| r.min[i] < world.max[i] && r.min[i] + r.sections() > world.min[i])
            && distance(camera, r) <= view
    };
    let top = 1i64 << MAX_LOD;
    let span = |i: usize| {
        let lo = ((camera[i] - view) / 32.0).floor() as i64;
        let hi = ((camera[i] + view) / 32.0).floor() as i64;
        lo.div_euclid(top)..=hi.div_euclid(top)
    };
    let mut leaves = Vec::new();
    let mut stack = Vec::new();
    for z in span(2) {
        for y in span(1) {
            for x in span(0) {
                stack.push(LodRegion {
                    level: MAX_LOD,
                    min: [x * top, y * top, z * top],
                });
            }
        }
    }
    while let Some(r) = stack.pop() {
        if !keep(&r) {
            continue;
        }
        if r.level > 0 && distance(camera, &r) < base * f64::from(1u32 << r.level) {
            stack.extend(r.children());
        } else {
            leaves.push(r);
        }
    }
    // ponytail: O(n^2) per pass; a spatial hash if leaf counts reach the tens of thousands.
    loop {
        let mut next = Vec::with_capacity(leaves.len());
        let mut changed = false;
        for m in &leaves {
            if m.level >= 2 && leaves.iter().any(|l| l.level + 1 < m.level && l.touches(m)) {
                next.extend(m.children().filter(|c| keep(c)));
                changed = true;
            } else {
                next.push(*m);
            }
        }
        leaves = next;
        if !changed {
            break;
        }
    }
    leaves.sort();
    leaves
}

/// Skirt depth in metres on each face of `r`, `[side][axis]` with side 0 the
/// low face: four times the coarser voxel size of `r` and any touching region at a
/// different level (the two surfaces can differ by more than one coarse voxel:
/// mean-downsampling smoothing, the half-voxel sample shift, and a flap that
/// runs along the normal rather than along the offset; one voxel left three
/// of 4370 test rays through the seam, two left one of 14593, four leave
/// none of 14616; the flap is hidden in the solid, so depth costs triangles
/// only), else 0 (equal-level neighbours join without a seam).
pub fn skirt_depths(r: &LodRegion, leaves: &[LodRegion]) -> [[f32; 3]; 2] {
    let mut d = [[0.0f32; 3]; 2];
    for l in leaves.iter().filter(|l| l.level != r.level && r.touches(l)) {
        let depth = 4.0 * l.voxel_size().max(r.voxel_size());
        #[allow(clippy::needless_range_loop)] // `axis` indexes four arrays
        for axis in 0..3 {
            let (lo, hi) = (r.min[axis], r.min[axis] + r.sections());
            if l.min[axis] + l.sections() == lo {
                d[0][axis] = d[0][axis].max(depth);
            }
            if l.min[axis] == hi {
                d[1][axis] = d[1][axis].max(depth);
            }
        }
    }
    d
}

/// Appends skirts to a region mesh in region-local metres (`0..extent` per
/// axis): for each boundary edge (used by one triangle) lying within 1.5
/// voxels of a face whose `depth` is non-zero, a flap from the edge to the
/// same edge moved `depth` m against the vertex normals, i.e. into the solid.
/// The flap is double-sided (both windings), since it is a patch over a gap
/// seen from either side. The coarser mesh and the finer one each carry a
/// flap deep enough ([`skirt_depths`]) to reach the other's surface, so
/// whichever is higher at the seam, the flap of the other covers the gap.
pub fn add_skirts(m: &mut MeshData, extent: f32, voxel_size: f32, depth: [[f32; 3]; 2]) {
    if depth.iter().flatten().all(|&d| d == 0.0) {
        return;
    }
    let edges: HashSet<(u32, u32)> = m
        .indices
        .chunks_exact(3)
        .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
        .collect();
    let tol = 1.5 * voxel_size;
    let edge_depth = |a: u32, b: u32| {
        let (p, q) = (m.positions[a as usize], m.positions[b as usize]);
        let mut best = 0.0f32;
        for axis in 0..3 {
            for (side, plane) in [(0, 0.0), (1, extent)] {
                if (p[axis] - plane).abs() <= tol && (q[axis] - plane).abs() <= tol {
                    best = best.max(depth[side][axis]);
                }
            }
        }
        best
    };
    let open: Vec<(u32, u32, f32)> = edges
        .iter()
        .filter(|&&(a, b)| !edges.contains(&(b, a)))
        .map(|&(a, b)| (a, b, edge_depth(a, b)))
        .filter(|e| e.2 > 0.0)
        .collect();
    let mut open = open;
    open.sort_by_key(|e| (e.0, e.1)); // HashSet order is random; keep the output stable.
    let mut moved: HashMap<(u32, u32), u32> = HashMap::new();
    for (a, b, d) in open {
        let mut down = |v: u32| {
            *moved.entry((v, d.to_bits())).or_insert_with(|| {
                let (p, n) = (m.positions[v as usize], m.normals[v as usize]);
                m.positions
                    .push([p[0] - n[0] * d, p[1] - n[1] * d, p[2] - n[2] * d]);
                m.normals.push(n);
                m.materials.push(m.materials[v as usize]);
                m.positions.len() as u32 - 1
            })
        };
        let (a2, b2) = (down(a), down(b));
        m.indices.extend([a, b, b2, a, b2, a2, b, a, b2, a, a2, b2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORLD: SectionBox = SectionBox {
        min: [-64, 0, -64],
        max: [64, 32, 64],
    };

    fn cams() -> Vec<[f64; 3]> {
        let mut s = 12345u64;
        let mut r = move |lo: f64, hi: f64| {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            lo + (hi - lo) * ((s >> 11) as f64 / (1u64 << 53) as f64)
        };
        let mut v = vec![
            [0.0, 0.0, 0.0],
            [31.9, 16.0, 32.0],
            [-2047.0, 1000.0, 2047.0],
        ];
        v.extend((0..60).map(|_| [r(-2048.0, 2048.0), r(0.0, 1024.0), r(-2048.0, 2048.0)]));
        v
    }

    fn interiors_overlap(a: &LodRegion, b: &LodRegion) -> bool {
        (0..3).all(|i| a.min[i] < b.min[i] + b.sections() && b.min[i] < a.min[i] + a.sections())
    }

    #[test]
    fn selection_is_a_restricted_tiling_that_reaches_a_kilometre() {
        let (view, base) = (1100.0, 16.0);
        let mut seen = [false; 6];
        let mut most = 0;
        for cam in cams() {
            let leaves = select_regions(cam, view, base, &WORLD);
            most = most.max(leaves.len());
            for (i, a) in leaves.iter().enumerate() {
                seen[usize::from(a.level)] = true;
                assert!((0..3).all(|k| a.min[k].rem_euclid(a.sections()) == 0));
                for b in &leaves[i + 1..] {
                    assert!(!interiors_overlap(a, b), "{a:?} overlaps {b:?}");
                    if a.touches(b) {
                        assert!(a.level.abs_diff(b.level) <= 1, "{a:?} touches {b:?}");
                    }
                }
            }
            // Every world point within 1 km of the camera is covered.
            let mut s = 7u64;
            for _ in 0..400 {
                let mut c = [0.0; 3];
                for (i, c) in c.iter_mut().enumerate() {
                    s = s
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    let u = (s >> 11) as f64 / (1u64 << 53) as f64;
                    *c = cam[i] + (u * 2.0 - 1.0) * 1000.0;
                }
                let d = (0..3).map(|i| (c[i] - cam[i]).powi(2)).sum::<f64>().sqrt();
                let inside = (0..3).all(|i| c[i] >= world_lo(i) && c[i] < world_hi(i));
                if d <= 1000.0 && inside {
                    let covered = leaves.iter().any(|l| {
                        let (lo, hi) = l.bounds();
                        (0..3).all(|i| c[i] >= lo[i] && c[i] < hi[i])
                    });
                    assert!(covered, "{c:?} from {cam:?} not covered");
                }
            }
        }
        assert!(seen.iter().all(|&s| s), "levels used: {seen:?}");
        println!("most leaves for one camera: {most}");
    }

    fn world_lo(i: usize) -> f64 {
        WORLD.min[i] as f64 * 32.0
    }
    fn world_hi(i: usize) -> f64 {
        WORLD.max[i] as f64 * 32.0
    }

    #[test]
    fn far_regions_are_coarse_and_near_regions_fine() {
        let cam = [16.0, 16.0, 16.0];
        let leaves = select_regions(cam, 1100.0, 16.0, &WORLD);
        let near = leaves.iter().find(|l| distance(cam, l) == 0.0).unwrap();
        assert_eq!(near.level, 0);
        // A level n > 0 leaf not forced by balancing is at least base*2^n away;
        // level 5 is never closer than that (nothing coarser to balance to).
        assert!(
            leaves
                .iter()
                .filter(|l| l.level == 5)
                .all(|l| distance(cam, l) >= 16.0 * 32.0)
        );
        // Voxel size grows with distance on average.
        let mean = |lv: u8| {
            let d: Vec<_> = leaves
                .iter()
                .filter(|l| l.level == lv)
                .map(|l| distance(cam, l))
                .collect();
            d.iter().sum::<f64>() / d.len() as f64
        };
        assert!((0..5).all(|lv| mean(lv) < mean(lv + 1)));
    }

    #[test]
    fn skirt_depth_is_four_times_the_coarser_voxel_size_on_mixed_faces_only() {
        let a = LodRegion {
            level: 0,
            min: [0, 0, 0],
        };
        let b = LodRegion {
            level: 1,
            min: [1, 0, 0],
        };
        let c = LodRegion {
            level: 0,
            min: [0, 1, 0],
        };
        let all = [a, b, c];
        assert_eq!(skirt_depths(&a, &all), [[0.0; 3], [8.0, 0.0, 0.0]]);
        assert_eq!(skirt_depths(&b, &all)[0], [8.0, 0.0, 0.0]);
        assert_eq!(skirt_depths(&c, &[a, c])[0], [0.0; 3]);
    }

    /// A flat open strip gets flaps on the edges near a skirted face and nowhere else.
    #[test]
    fn skirts_hang_from_boundary_edges_only() {
        let mut m = MeshData {
            positions: vec![
                [0.0, 0.0, 0.0],
                [8.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [8.0, 0.0, 1.0],
            ],
            normals: vec![[0.0, 1.0, 0.0]; 4],
            materials: vec![1, 2, 3, 4],
            indices: vec![0, 2, 1, 1, 2, 3],
        };
        let before = m.clone();
        add_skirts(&mut m, 32.0, 1.0, [[0.0; 3]; 2]);
        assert_eq!(m, before);
        add_skirts(&mut m, 32.0, 1.0, [[2.0, 0.0, 0.0], [0.0; 3]]);
        // The x = 0 edge (vertices 0, 2) only: two flaps' worth, double-sided.
        assert_eq!(m.indices.len(), 6 + 12);
        assert!(m.positions[4..].iter().all(|p| p[1] == -2.0 && p[0] == 0.0));
    }
}
