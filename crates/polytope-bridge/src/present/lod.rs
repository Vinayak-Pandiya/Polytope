//! LOD region meshing: the section-sampling half of `PLAN.md` E3. Selection and
//! skirts are in `polytope-mesh`; this reads sections into the downsampled
//! field. Render-only (`SPEC.md` section 9.1).

use polytope_mesh::{Field, LodRegion, MeshData, add_skirts, surface_nets_owned};
use polytope_voxel::{LocalPos, Representation, Section};

use super::HARD;

/// Samples per axis of a region field: 32 own, one border sample on the low side
/// and two on the high side (the second serves [`mesh_region`]'s extension).
pub(super) const N: usize = 35;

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
    mesh_field(r, depth, &region_field(r, &section), section)
}

/// [`mesh_region`] from the region's downsampled field; `section` serves the
/// skirts.
pub(super) fn mesh_field<'a>(
    r: &LodRegion,
    depth: [[f32; 3]; 2],
    (density, material): &(Vec<f32>, Vec<u16>),
    section: impl Fn([i64; 3]) -> Option<&'a Section>,
) -> MeshData {
    let vs = r.voxel_size();
    let mut mesh = surface_nets_owned(
        &Field {
            dims: [N; 3],
            density,
            material,
            iso: 128.0,
            // A coarse field steps this much over ordinary ground.
            hard: if r.level == 0 { HARD } else { f32::INFINITY },
            voxel_size: vs,
            origin: [-vs + (vs - 1.0) / 2.0; 3],
        },
        [1; 3],
        [0, 1, 2].map(|a| if depth[1][a] > 0.0 { N - 1 } else { N - 2 }),
    );
    add_region_skirts(&mut mesh, r, depth, section);
    mesh
}

/// [`add_skirts`] for region `r`, snapping flap ends onto the true surface:
/// the boundary of the solid voxels (density >= 128, nearest voxel; a missing
/// section is empty) along the vertex normal. Tests that build the unskirted
/// mesh first call this.
pub fn add_region_skirts<'a>(
    m: &mut MeshData,
    r: &LodRegion,
    depth: [[f32; 3]; 2],
    section: impl Fn([i64; 3]) -> Option<&'a Section>,
) {
    let base = r.min.map(|c| c * 32);
    let solid = |p: [f32; 3]| {
        let g = [0, 1, 2].map(|i| base[i] + p[i].round() as i64);
        section(g.map(|c| c.div_euclid(32))).is_some_and(|s| {
            let l = g.map(|c| c.rem_euclid(32) as u8);
            s.get(LocalPos::new(l[0], l[1], l[2]).expect("in range"))
                .density()
                >= 128
        })
    };
    let snap = |p: [f32; 3], n: [f32; 3], range: f32| {
        // Walk out from `p` along the normal in steps of an eighth of the
        // search range (twice the flap length, each way) to the nearest sign
        // change (the lower side first on a tie), then bisect it to a
        // sixteenth of a step.
        let at = |s: f32| [0, 1, 2].map(|i| p[i] + n[i] * s);
        let step = range * 2.0 / 8.0;
        let c = solid(p);
        let (mut neg, mut pos) = (c, c);
        let (mut lo, mut hi, mut lo_solid) = (0.0, 0.0, c);
        for d in 1..=8 {
            let d = d as f32;
            let (sn, sp) = (solid(at(-d * step)), solid(at(d * step)));
            if sn != neg {
                (lo, hi, lo_solid) = (-d * step, (1.0 - d) * step, sn);
                break;
            }
            if sp != pos {
                (lo, hi, lo_solid) = ((d - 1.0) * step, d * step, pos);
                break;
            }
            (neg, pos) = (sn, sp);
        }
        if lo == hi {
            return None;
        }
        for _ in 0..4 {
            let mid = (lo + hi) / 2.0;
            if solid(at(mid)) == lo_solid {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Some(at((lo + hi) / 2.0))
    };
    add_skirts(m, r.extent(), r.voxel_size(), depth, &snap);
}

/// Per-cell density sums and, per distinct solid material met (a handful on
/// real terrain), the solid voxel count per cell: `counts[slot * N^3 + cell]`.
struct Acc {
    sum: Vec<u32>,
    counts: Vec<u32>,
    ids: Vec<u16>,
}

impl Default for Acc {
    fn default() -> Self {
        Self {
            sum: vec![0; N.pow(3)],
            counts: Vec::new(),
            ids: Vec::new(),
        }
    }
}

impl Acc {
    /// `w` fine voxels in `cell` with density sum `dsum`, all solid of
    /// material `m` or all not solid.
    fn add(&mut self, cell: usize, dsum: u32, solid: bool, m: u16, w: u32) {
        self.sum[cell] += dsum;
        if solid {
            let slot = self.ids.iter().position(|&i| i == m).unwrap_or_else(|| {
                self.ids.push(m);
                self.counts.resize(self.ids.len() * N.pow(3), 0);
                self.ids.len() - 1
            });
            self.counts[slot * N.pow(3) + cell] += w;
        }
    }

    /// [`Acc::add`] for a run key built by [`region_field`].
    fn add_key(&mut self, key: u64, dsum: u32, len: u32) {
        self.add(
            (key >> 17) as usize,
            dsum,
            key >> 16 & 1 == 1,
            key as u16,
            len,
        );
    }
}

/// The downsampled `N^3` density and material samples of a region (see
/// [`mesh_region`]), x fastest, then z, then y.
pub(super) fn region_field<'a>(
    r: &LodRegion,
    section: impl Fn([i64; 3]) -> Option<&'a Section>,
) -> (Vec<f32>, Vec<u16>) {
    let n = u32::from(r.level);
    let v = 1i64 << n;
    let mut acc = Acc::default();
    let cell = |c: [usize; 3]| c[0] + N * (c[2] + N * c[1]);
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
                                let w = wx * wy * wz;
                                acc.add(cell([cx, cy, cz]), u32::from(d) * w, d >= 128, m, w);
                            }
                        }
                    }
                } else {
                    // Voxels arrive x fastest: consecutive ones usually share a
                    // cell and a material, so they are summed as a run and the
                    // material bookkeeping happens once per run, not per voxel.
                    // Run key: cell << 17 | solid << 16 | material (0 unless solid).
                    let (mut key, mut len, mut dsum) = (u64::MAX, 0u32, 0u32);
                    for y in lmin[1]..=lmax[1] {
                        for z in lmin[2]..=lmax[2] {
                            let base =
                                cell([0, ((o[1] + y) >> n) as usize, ((o[2] + z) >> n) as usize]);
                            let lo = [lmin[0] as u8, y as u8, z as u8];
                            let hi = [lmax[0] as u8, y as u8, z as u8];
                            s.for_each_in_box(lo, hi, |x, _, _, vx| {
                                let c = base + ((o[0] + i64::from(x)) >> n) as usize;
                                let d = vx.density();
                                let k = if d >= 128 {
                                    (c as u64) << 17 | 1 << 16 | u64::from(vx.material().0)
                                } else {
                                    (c as u64) << 17
                                };
                                if k != key {
                                    if len > 0 {
                                        acc.add_key(key, dsum, len);
                                    }
                                    (key, len, dsum) = (k, 0, 0);
                                }
                                len += 1;
                                dsum += u32::from(d);
                            });
                        }
                    }
                    if len > 0 {
                        acc.add_key(key, dsum, len);
                    }
                }
            }
        }
    }
    let Acc { sum, counts, ids } = acc;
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
