//! LOD regions, their selection by camera distance, and skirts (`SPEC.md`
//! section 9.4, `PLAN.md` E3).
//!
//! A LOD `n` **region** is a cube of `2^n` sections per axis (`32 * 2^n`
//! metres) meshed from a 32-cell field at voxel size `2^n` m, so every level
//! costs about the same to mesh. Levels 0-5 give voxel sizes 1-32 m; a LOD 5
//! region is 1024 m. Everything here is render-only: collision never derives
//! from these meshes (`SPEC.md` section 9.1).

use crate::MeshData;
use crate::nets::sub;
use std::collections::HashMap;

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
/// low face: four times the coarser voxel size of `r` and any touching region
/// (face, edge or corner) at a different level, else 0 (equal-level
/// neighbours join without a seam). The flaps of [`add_skirts`] are a
/// quarter of this, one coarse voxel: the two surfaces can differ by that
/// much (mean-downsampling smoothing, the half-voxel sample shift).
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

/// Flap length as a fraction of the face's [`skirt_depths`] depth: one coarse
/// voxel. Real terrain and the obstacle course close at a quarter; the
/// regression test in `polytope-bridge` (`lod_tests.rs`) guards it.
const FLAP: f32 = 0.25;

/// A flap is drawn on both sides when the cosine between its normal and the
/// surface normal is within this of zero, and on the surface's side only
/// otherwise.
const EDGE_ON: f32 = 0.5;

/// Appends skirts to a region mesh in region-local metres (`0..extent` per
/// axis). For each boundary edge (used by one triangle) with both ends within
/// 1.5 voxels of a face whose `depth` is non-zero, two flaps hang from it,
/// each aimed [`FLAP`] x `depth` out from the edge:
///
/// - **outward**, along the face normal into the neighbour, which bridges a
///   gap that opens *across* the face (a surface running through the face);
/// - **in-plane**, in the face plane, perpendicular to the edge and away from
///   its triangle, which bridges a gap that opens *along* the face (a surface
///   parallel to the face, a cliff lying in it, or a pit floor the finer
///   neighbour owns but this field lost).
///
/// These two directions depend on the face and the edge only, never on the
/// surface orientation: a flap along the surface alone runs along a gap
/// instead of across it (`PLAN.md` E3 review F-1, F-2). But a flap left at its straight-line end
/// stands in open air wherever the surface curves away from it (review F-A: a
/// fin one coarse voxel tall). So the far end of each flap is **snapped onto
/// the surface**: `snap(p, n, r)` returns the surface point nearest `p` on the
/// line `p + n * s` (`n` the vertex normal, `r` the flap length, which scales
/// the caller's search range), or `None` where it finds no surface there. A flap then runs from the edge
/// to the surface instead of to wherever the straight line ends, and a vertex
/// with no surface in reach gets no flap: it would hang over air, or lie
/// buried under the ground. A flap with neither end snapped is not emitted.
/// Each end snaps on its own (and a vertex shared by neighbouring flaps of one
/// direction snaps once), so the strip follows the surface edge to edge.
/// That no crack is left by this is checked by the ray tests in
/// `polytope-bridge`, not proven. A flap faces the way the surface does, and
/// is drawn both ways only when it stands across it (within [`EDGE_ON`]).
///
/// Snapped flaps alone leave cracks: the neighbour's mesh is not on the true
/// surface but up to a coarse voxel off it, and at the foot of a cliff the
/// surface turns away from the flap (`World::terrain(7)` in `lod_tests.rs`). So:
///
/// - where snapping moved an end, the straight flap is drawn too, both ways. It
///   can show as a fin a coarse voxel long, which is less of a fault than a hole;
/// - an edge near two mixed faces also gets flaps along their diagonal, over the
///   corner that neither face's own flap reaches;
/// - a flap goes one coarse voxel into the ground, over a step between surfaces.
///
/// Still open: a feature thinner than a coarse voxel that the coarse side lost
/// altogether, whose cut end no flap this long can close.
///
/// Flaps are render-only (`CLAUDE.md` invariant 12).
pub fn add_skirts(
    m: &mut MeshData,
    extent: f32,
    voxel_size: f32,
    depth: [[f32; 3]; 2],
    snap: &dyn Fn([f32; 3], [f32; 3], f32) -> Option<[f32; 3]>,
) {
    if depth.iter().flatten().all(|&d| d == 0.0) {
        return;
    }
    // Directed edge -> the triangle's third vertex.
    let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
    for t in m.indices.chunks_exact(3) {
        for (a, b, c) in [(t[0], t[1], t[2]), (t[1], t[2], t[0]), (t[2], t[0], t[1])] {
            edges.insert((a, b), c);
        }
    }
    let tol = 1.5 * voxel_size;
    let mut open: Vec<(u32, u32, u32)> = edges
        .iter()
        .filter(|&(&(a, b), _)| !edges.contains_key(&(b, a)))
        .map(|(&(a, b), &c)| (a, b, c))
        .collect();
    open.sort(); // HashMap order is random; keep the output stable.
    // (vertex, kind of end, offset) -> the vertex pushed there, or the vertex
    // itself when a snapped flap has no surface to end on.
    let mut moved: HashMap<(u32, End, [u32; 3]), u32> = HashMap::new();
    for (a, b, c) in open {
        let [pa, pb, pc] = [a, b, c].map(|v| m.positions[v as usize]);
        let (mut outs, mut flats, mut reach) = (Vec::new(), Vec::new(), 0.0f32);
        for axis in 0..3 {
            for (side, plane) in [(0, 0.0), (1, extent)] {
                let len = depth[side][axis] * FLAP;
                if len == 0.0 || (pa[axis] - plane).abs() > tol || (pb[axis] - plane).abs() > tol {
                    continue;
                }
                reach = reach.max(len);
                let mut out = [0.0f32; 3];
                out[axis] = if side == 1 { len } else { -len };
                outs.push(out);
                // In the face plane, perpendicular to the edge, away from `c`.
                let (i, j) = ((axis + 1) % 3, (axis + 2) % 3);
                let e = [pb[i] - pa[i], pb[j] - pa[j]];
                let l = (e[0] * e[0] + e[1] * e[1]).sqrt();
                if l < 1e-6 {
                    continue;
                }
                let u = [-e[1] / l, e[0] / l];
                let away = if u[0] * (pc[i] - pa[i]) + u[1] * (pc[j] - pa[j]) > 0.0 {
                    -len
                } else {
                    len
                };
                let mut flat = [0.0f32; 3];
                (flat[i], flat[j]) = (u[0] * away, u[1] * away);
                flats.push(flat);
            }
        }
        if outs.is_empty() {
            continue;
        }
        let diagonals: Vec<[f32; 3]> = (0..outs.len())
            .flat_map(|i| (i + 1..outs.len()).map(move |j| (i, j)))
            .map(|(i, j)| [0, 1, 2].map(|k| outs[i][k] + outs[j][k]))
            .collect();
        for off in outs.into_iter().chain(flats).chain(diagonals) {
            let len = off.iter().map(|o| o * o).sum::<f32>().sqrt();
            let mut at = |m: &mut MeshData, v: u32, end: End| {
                *moved
                    .entry((v, end, off.map(f32::to_bits)))
                    .or_insert_with(|| {
                        let (p, n) = (m.positions[v as usize], m.normals[v as usize]);
                        let q0 = [0, 1, 2].map(|k| p[k] + off[k]);
                        match end {
                            End::Snapped => snap(q0, n, len).map_or(v, |q| push(m, v, q)),
                            End::Straight => push(m, v, q0),
                        }
                    })
            };
            let ends = [a, b].map(|v| at(m, v, End::Snapped));
            flap(m, [a, b], ends, false);
            let same = |(v, e): (u32, u32)| {
                let (p, q) = (m.positions[v as usize], m.positions[e as usize]);
                (0..3).all(|k| (p[k] + off[k] - q[k]).abs() < len / 16.0)
            };
            if ![(a, ends[0]), (b, ends[1])].into_iter().all(same) {
                let ends = [a, b].map(|v| at(m, v, End::Straight));
                flap(m, [a, b], ends, true);
            }
        }
        let mut under = |v: u32| {
            let key = (v, End::Straight, [f32::NAN, reach, 0.0].map(f32::to_bits));
            *moved.entry(key).or_insert_with(|| {
                let (p, n) = (m.positions[v as usize], m.normals[v as usize]);
                push(m, v, [0, 1, 2].map(|k| p[k] - n[k] * reach))
            })
        };
        let ends = [a, b].map(&mut under);
        flap(m, [a, b], ends, true);
    }
}

/// How the far end of a flap is placed.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum End {
    Snapped,
    Straight,
}

/// A copy of vertex `v` at `q`.
fn push(m: &mut MeshData, v: u32, q: [f32; 3]) -> u32 {
    m.positions.push(q);
    m.normals.push(m.normals[v as usize]);
    m.materials.push(m.materials[v as usize]);
    m.positions.len() as u32 - 1
}

/// The flap from the edge `a`, `b` to its far ends: a quad, or a triangle where
/// one end is the vertex itself (nothing where both are). It faces where the
/// surface does (towards the vertex normals); seen edge-on to that, or when
/// `both`, it is drawn both ways.
fn flap(m: &mut MeshData, [a, b]: [u32; 2], [a2, b2]: [u32; 2], both: bool) {
    let tris: &[[u32; 3]] = match (a2 != a, b2 != b) {
        (true, true) => &[[a, b, b2], [a, b2, a2]],
        (false, true) => &[[a, b, b2]],
        (true, false) => &[[a, b, a2]],
        (false, false) => &[],
    };
    for &[i, j, k] in tris {
        let [p, q, r] = [i, j, k].map(|v| m.positions[v as usize]);
        let (u, w) = (sub(q, p), sub(r, p));
        let cr = [
            u[1] * w[2] - u[2] * w[1],
            u[2] * w[0] - u[0] * w[2],
            u[0] * w[1] - u[1] * w[0],
        ];
        let n = [i, j, k].map(|v| m.normals[v as usize]);
        let dot = (0..3)
            .map(|d| cr[d] * (n[0][d] + n[1][d] + n[2][d]))
            .sum::<f32>();
        let len = cr.iter().map(|c| c * c).sum::<f32>().sqrt();
        let cos = dot / (len * 3.0).max(1e-12);
        let face = m.materials[i as usize];
        if both || cos >= -EDGE_ON {
            m.indices.extend([i, j, k]);
            m.face_materials.push(face);
        }
        if both || cos <= EDGE_ON {
            m.indices.extend([j, i, k]);
            m.face_materials.push(face);
        }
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
        let strip = || MeshData {
            positions: vec![
                [0.0, 0.0, 0.0],
                [8.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [8.0, 0.0, 1.0],
            ],
            normals: vec![[0.0, 1.0, 0.0]; 4],
            materials: vec![1, 2, 3, 4],
            indices: vec![0, 2, 1, 1, 2, 3],
            ..Default::default()
        };
        let mut m = strip();
        add_skirts(&mut m, 32.0, 1.0, [[0.0; 3]; 2], &|p, _, _| Some(p));
        assert!(m == strip());
        // Face x = 0, depth 8, flap 2: the x = 0 edge (vertices 0, 2) only. It
        // gets an outward flap (to x = -2) and an in-plane one (along y; the
        // edge's perpendicular in the x = 0 plane, here along y, away from
        // the triangle which has no y extent: either sign), double-sided.
        add_skirts(
            &mut m,
            32.0,
            1.0,
            [[8.0, 0.0, 0.0], [0.0; 3]],
            &|p, _, _| Some(p),
        );
        // The outward flap lies in the surface (y = 0 plane, normal +y) and
        // faces +y only: 2 triangles. The in-plane flap stands across the
        // surface and is drawn both ways: 4 triangles.
        // One into the ground too, both ways; nothing moved by snapping, so no
        // straight ones.
        assert_eq!(m.indices.len(), 6 + 6 + 12 + 12);
        for t in m.indices[6..12].chunks_exact(3) {
            let [p, q, r] = [0, 1, 2].map(|k| m.positions[t[k] as usize]);
            let (u, w) = (sub(q, p), sub(r, p));
            assert!(u[2] * w[0] - u[0] * w[2] > 0.0, "faces +y, like the mesh");
        }
        assert!(m.positions[4..].iter().all(|p| p[0] == -2.0 || p[0] == 0.0));
        assert!(m.positions[4..].iter().any(|p| p[0] == -2.0 && p[1] == 0.0));
        assert!(
            m.positions[4..]
                .iter()
                .any(|p| p[0] == 0.0 && p[1].abs() == 2.0)
        );
    }

    /// The mesh's cut edges sit up to a voxel off the face plane (the outermost
    /// cells' vertices), so an edge up to 1.5 voxels away gets flaps and one
    /// 2 voxels away does not (a mutant narrowing this to 0.5 voxels leaves the
    /// cells just inside a mixed face uncovered).
    #[test]
    fn flaps_reach_edges_up_to_one_and_a_half_voxels_from_the_face() {
        let strip = |x: f32| MeshData {
            positions: vec![[x, 0.0, 0.0], [x, 0.0, 1.0], [x + 4.0, 0.0, 0.0]],
            normals: vec![[0.0, 1.0, 0.0]; 3],
            materials: vec![1; 3],
            indices: vec![0, 2, 1],
            ..Default::default()
        };
        let depth = [[8.0, 0.0, 0.0], [0.0; 3]];
        for (x, flaps) in [(0.0, true), (1.0, true), (1.4, true), (2.0, false)] {
            let mut m = strip(x);
            add_skirts(&mut m, 32.0, 1.0, depth, &|p, _, _| Some(p));
            assert_eq!(m.indices.len() > 3, flaps, "edge at {x} voxels");
        }
    }

    /// A pit rim: a boundary edge on the low y face with the triangle to one side
    /// gets an in-plane flap that reaches over the hole, away from the triangle.
    #[test]
    fn in_plane_flap_points_away_from_the_triangle() {
        let mut m = MeshData {
            positions: vec![[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [2.0, 1.0, 3.0]],
            normals: vec![[0.0, 1.0, 0.0]; 3],
            materials: vec![1; 3],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        // Face y = 0, depth 8: the edge 0-1 lies in it; the triangle is toward +z.
        add_skirts(
            &mut m,
            32.0,
            1.0,
            [[0.0, 8.0, 0.0], [0.0; 3]],
            &|p, _, _| Some(p),
        );
        let reach = m.positions[3..]
            .iter()
            .map(|p| p[2])
            .fold(f32::MAX, f32::min);
        assert_eq!(reach, -2.0, "the shelf extends toward -z, over the hole");
    }

    /// Edge and corner neighbours at another level also skirt the faces they
    /// lie beyond (a mutant that only reads face neighbours left holes).
    #[test]
    fn edge_and_corner_neighbours_skirt_their_faces() {
        let a = LodRegion {
            level: 0,
            min: [0, 0, 0],
        };
        let edge = LodRegion {
            level: 1,
            min: [1, 1, 0],
        };
        assert_eq!(skirt_depths(&a, &[a, edge]), [[0.0; 3], [8.0, 8.0, 0.0]]);
        let corner = LodRegion {
            level: 1,
            min: [-2, -2, -2],
        };
        assert_eq!(skirt_depths(&a, &[a, corner]), [[8.0; 3], [0.0; 3]]);
    }
}
