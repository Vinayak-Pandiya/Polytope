//! LOD region meshing: the section-sampling half of `PLAN.md` E3. Selection and
//! skirts are in `polytope-mesh`; this reads sections into the downsampled
//! field. Render-only (`SPEC.md` section 9.1).

use polytope_mesh::{Field, LodRegion, MeshData, add_skirts, surface_nets_owned};
use polytope_voxel::{LocalPos, Representation, Section};

/// Samples per axis of a region field: 32 own plus one border sample each side.
const N: usize = 34;

/// Meshes one LOD region.
///
/// The field has 34^3 samples at voxel size `v = 2^level` (own 0..32 plus a
/// border of one, as in [`super::mesh_section_with_borders`]). Sample `j` is
/// the **mean density of the `v^3` fine voxels** `j*v .. j*v + v` (region-
/// relative), placed at their centre, `j*v + (v-1)/2`. The mean conserves
/// volume, so the iso-surface of a half-space stays where it was (max or min
/// would bias it by up to a voxel, and point sampling aliases thin features
/// in and out); a feature thinner than about half a voxel fades below the
/// iso and disappears, which is what a coarse level is for. Material is the
/// majority vote among the block's solid voxels (Boyer-Moore, so exact where
/// a majority exists). `section(global section coordinates)` returns the
/// loaded section, wrapped by the caller; `None` reads as empty. At level 0
/// this is exactly `mesh_section_with_borders`.
///
/// Positions are region-local metres (low corner at 0), within about one
/// voxel outside `0..extent` in the border. `depth` is
/// [`polytope_mesh::skirt_depths`] for this region.
pub fn mesh_region<'a>(
    r: &LodRegion,
    depth: [[f32; 3]; 2],
    section: impl Fn([i64; 3]) -> Option<&'a Section>,
) -> MeshData {
    let n = u32::from(r.level);
    let v = 1i64 << n;
    let mut sum = vec![0u32; N.pow(3)];
    let mut vote = vec![(0u16, 0u32); N.pow(3)];
    let cell = |c: [usize; 3]| c[0] + N * (c[2] + N * c[1]);
    let mut cast = |c: usize, d: u8, m: u16, w: u32, sum: &mut Vec<u32>| {
        sum[c] += u32::from(d) * w;
        if d >= 128 {
            let e = &mut vote[c];
            if e.0 == m {
                e.1 += w;
            } else if e.1 >= w {
                e.1 -= w;
            } else {
                *e = (m, w - e.1);
            }
        }
    };
    // Field-fine coordinate f = region-relative voxel + v, in 0..34v.
    let rel_lo = (-v).div_euclid(32);
    let rel_hi = (33 * v - 1).div_euclid(32);
    for sy in rel_lo..=rel_hi {
        for sz in rel_lo..=rel_hi {
            for sx in rel_lo..=rel_hi {
                let rel = [sx, sy, sz];
                let Some(s) = section([0, 1, 2].map(|i| r.min[i] + rel[i])) else {
                    continue;
                };
                let o = rel.map(|q| q * 32 + v);
                let lmin = o.map(|o| (-o).max(0));
                let lmax = o.map(|o| (34 * v - 1 - o).min(31));
                if (0..3).any(|i| lmin[i] > lmax[i]) {
                    continue;
                }
                if s.representation() == Representation::Uniform {
                    let u = s.get(LocalPos::new(0, 0, 0).expect("in range"));
                    let (d, m) = (u.density(), u.material().0);
                    // Fine voxels of the box per coarse cell, per axis.
                    let span = |i: usize| {
                        let (a, b) = (o[i] + lmin[i], o[i] + lmax[i] + 1);
                        ((a >> n)..=((b - 1) >> n))
                            .map(move |c| (c as usize, (b.min((c + 1) * v) - a.max(c * v)) as u32))
                    };
                    for (cy, wy) in span(1) {
                        for (cz, wz) in span(2) {
                            for (cx, wx) in span(0) {
                                cast(cell([cx, cy, cz]), d, m, wx * wy * wz, &mut sum);
                            }
                        }
                    }
                } else {
                    let l = |a: [i64; 3]| a.map(|q| q as u8);
                    s.for_each_in_box(l(lmin), l(lmax), |x, y, z, vx| {
                        let f = [x, y, z].map(i64::from);
                        let c = [0, 1, 2].map(|i| ((o[i] + f[i]) >> n) as usize);
                        cast(cell(c), vx.density(), vx.material().0, 1, &mut sum);
                    });
                }
            }
        }
    }
    let count = (v * v * v) as f32;
    let density: Vec<f32> = sum.iter().map(|&s| s as f32 / count).collect();
    let material: Vec<u16> = vote.iter().map(|e| e.0).collect();
    let vs = r.voxel_size();
    let mut mesh = surface_nets_owned(
        &Field {
            dims: [N; 3],
            density: &density,
            material: &material,
            iso: 128.0,
            voxel_size: vs,
            origin: [-vs + (vs - 1.0) / 2.0; 3],
        },
        [1; 3],
        [N - 1; 3],
    );
    add_skirts(&mut mesh, r.extent(), vs, depth);
    mesh
}
