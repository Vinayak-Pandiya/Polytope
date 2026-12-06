//! LOD region meshing: the section-sampling half of `PLAN.md` E3. Selection and
//! skirts are in `polytope-mesh`; this reads sections into the downsampled
//! field. Render-only (`SPEC.md` section 9.1).

use polytope_mesh::{Field, LodRegion, MeshData, add_skirts, surface_nets_owned};
use polytope_voxel::{LocalPos, Representation, Section};

/// Samples per axis of a region field: 32 own, one border sample on the low side
/// and two on the high side (the second serves [`mesh_region`]'s extension).
const N: usize = 35;

/// Meshes one LOD region.
///
/// The field has 35^3 samples at voxel size `v = 2^level` (own 1..=32, a
/// border of one below and two above). Sample `j` is
/// the **mean density of the `v^3` fine voxels** `j*v .. j*v + v` (region-
/// relative), placed at their centre, `j*v + (v-1)/2`. The mean conserves
/// volume, so the iso-surface of a half-space stays where it was (max or min
/// would bias it by up to a voxel, and point sampling aliases thin features
/// in and out); a feature thinner than about half a voxel fades below the
/// iso and disappears, which is what a coarse level is for. Material is the
/// plurality among the block's solid voxels (density >= 128), ties to the
/// lowest id. `section(global section coordinates)` returns the
/// loaded section, wrapped by the caller; `None` reads as empty. At level 0
/// this is exactly `mesh_section_with_borders`.
///
/// Ownership: as in [`super::mesh_section_with_borders`], the region owns the
/// edges starting at samples 1..=32. Across a face to a region of another
/// level the two lattices differ, and when the neighbour is the coarser one
/// *above* (a larger first sample) the fine region's last edge ends half a
/// coarse-minus-fine voxel short of it: a band no edge covers, where a surface
/// has no mesh at all (review round 2: a terrace 3 m above a seam). So on a
/// high face with a non-zero `depth` the region also owns the edges starting
/// at sample 33, which reach one voxel past the face and overlap the
/// neighbour. (On the low side a coarser neighbour's edges already overlap.)
///
/// Positions are region-local metres (low corner at 0), within about one
/// voxel outside `0..extent` in the border (two on a mixed high face). `depth` is
/// [`polytope_mesh::skirt_depths`] for this region.
pub fn mesh_region<'a>(
    r: &LodRegion,
    depth: [[f32; 3]; 2],
    section: impl Fn([i64; 3]) -> Option<&'a Section>,
) -> MeshData {
    let (density, material) = region_field(r, section);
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
        [0, 1, 2].map(|a| if depth[1][a] > 0.0 { N - 1 } else { N - 2 }),
    );
    add_skirts(&mut mesh, r.extent(), vs, depth);
    mesh
}

/// The downsampled `N^3` density and material samples of a region (see
/// [`mesh_region`]), x fastest, then z, then y.
pub(super) fn region_field<'a>(
    r: &LodRegion,
    section: impl Fn([i64; 3]) -> Option<&'a Section>,
) -> (Vec<f32>, Vec<u16>) {
    let n = u32::from(r.level);
    let v = 1i64 << n;
    let mut sum = vec![0u32; N.pow(3)];
    // Solid voxels per cell per material: `counts[slot * N^3 + cell]`, one slot
    // per distinct material met (a handful on real terrain), `ids[slot]`.
    let mut counts: Vec<u32> = Vec::new();
    let mut ids: Vec<u16> = Vec::new();
    let cell = |c: [usize; 3]| c[0] + N * (c[2] + N * c[1]);
    let mut cast = |c: usize, d: u8, m: u16, w: u32, sum: &mut Vec<u32>| {
        sum[c] += u32::from(d) * w;
        if d >= 128 {
            let slot = ids.iter().position(|&i| i == m).unwrap_or_else(|| {
                ids.push(m);
                counts.resize(ids.len() * N.pow(3), 0);
                ids.len() - 1
            });
            counts[slot * N.pow(3) + c] += w;
        }
    };
    // Field-fine coordinate f = region-relative voxel + v, in 0..34v.
    let rel_lo = (-v).div_euclid(32);
    let rel_hi = ((N as i64 - 1) * v - 1).div_euclid(32);
    for sy in rel_lo..=rel_hi {
        for sz in rel_lo..=rel_hi {
            for sx in rel_lo..=rel_hi {
                let rel = [sx, sy, sz];
                let Some(s) = section([0, 1, 2].map(|i| r.min[i] + rel[i])) else {
                    continue;
                };
                let o = rel.map(|q| q * 32 + v);
                let lmin = o.map(|o| (-o).max(0));
                let lmax = o.map(|o| (N as i64 * v - 1 - o).min(31));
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
    // Plurality of the solid voxels; a tie goes to the lowest id; 0 if none.
    let material: Vec<u16> = (0..N.pow(3))
        .map(|c| {
            let best = (0..ids.len())
                .map(|s| (counts[s * N.pow(3) + c], std::cmp::Reverse(ids[s])))
                .max();
            best.map_or(0, |(n, id)| if n == 0 { 0 } else { id.0 })
        })
        .collect();
    (density, material)
}
