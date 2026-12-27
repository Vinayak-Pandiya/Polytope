//! LOD tests (`PLAN.md` E3): level accuracy on a sphere, and "no holes" by
//! ray casting through real worldgen terrain meshed at mixed LODs.

use super::*;
use polytope_mesh::{LodRegion, SectionBox, select_regions, skirt_depths};
use polytope_voxel::Voxel;
use std::collections::BTreeMap;
use std::sync::OnceLock;

// ---- the test terrain: reference v3, 16 x 16 sections wide (the period), sections y 8..24 ----

fn terrain() -> &'static Region {
    static W: OnceLock<Region> = OnceLock::new();
    W.get_or_init(|| Region::new(0..16, 8..24, 0..16))
}

/// Global section coordinates -> terrain section: x and z wrap with the
/// period, nothing above or below the generated band.
fn terrain_section(p: [i64; 3]) -> Option<&'static Section> {
    let y = p[1] - 8;
    (0..16).contains(&y).then(|| {
        terrain()
            .get([p[0].rem_euclid(16), y, p[2].rem_euclid(16)])
            .unwrap()
    })
}

/// The box the LOD selection works in: nine LOD 5 regions wide in x and z
/// (the terrain repeats every 16 sections), one tall in y.
const WORLD: SectionBox = SectionBox {
    min: [-32, 0, -32],
    max: [64, 32, 64],
};

/// (`powi` is a libm call, which the lint keeps out of this subtree.)
fn sq(x: f64) -> f64 {
    x * x
}

// ---- level 0 is the bordered section mesh ----

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes in debug (worldgen and meshing); run with --release"
)]
fn level_zero_is_the_bordered_section_mesh() {
    let r = terrain();
    for p in [[3, 7, 5], [4, 8, 4], [9, 7, 12]] {
        let want = mesh_section_with_borders(r.get(p).unwrap(), |d| r.at(p, d));
        let reg = LodRegion {
            level: 0,
            min: [p[0], p[1] + 8, p[2]],
        };
        let got = mesh_region(&reg, [[0.0; 3]; 2], terrain_section);
        assert!(got == want, "{p:?}");
    }
}

// ---- a sphere at every level ----

fn sphere_sections(n: usize, c: [f64; 3], radius: f64) -> Vec<Section> {
    let mut out = Vec::new();
    for sy in 0..n {
        for sz in 0..n {
            for sx in 0..n {
                let o = [sx, sy, sz].map(|v| v as f64 * 32.0);
                let dens = |p: [f64; 3]| {
                    let d = (0..3).map(|i| sq(p[i] - c[i])).sum::<f64>().sqrt();
                    (128.0 + 64.0 * (radius - d)).clamp(0.0, 255.0) as u8
                };
                // Distance range over the section's box decides uniform ones.
                let (mut lo, mut hi) = (0.0f64, 0.0f64);
                for i in 0..3 {
                    let near = (o[i] - c[i]).max(c[i] - (o[i] + 31.0)).max(0.0);
                    let far = (c[i] - o[i]).abs().max((c[i] - o[i] - 31.0).abs());
                    lo += near * near;
                    hi += far * far;
                }
                let (lo, hi) = (lo.sqrt(), hi.sqrt());
                let s = if lo > radius + 3.0 {
                    Section::uniform(Voxel::EMPTY)
                } else if hi < radius - 3.0 {
                    Section::uniform(Voxel::new(MaterialId(1), 255).unwrap())
                } else {
                    let vox: Box<[Voxel]> = (0..SECTION_VOLUME)
                        .map(|i| {
                            let l = LocalPos::from_index(i).unwrap();
                            let d = dens([
                                o[0] + f64::from(l.x()),
                                o[1] + f64::from(l.y()),
                                o[2] + f64::from(l.z()),
                            ]);
                            if d == 0 {
                                Voxel::EMPTY
                            } else {
                                Voxel::new(MaterialId(1), d).unwrap()
                            }
                        })
                        .collect();
                    Section::from_voxels(vox).unwrap()
                };
                out.push(s);
            }
        }
    }
    out
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes in debug (worldgen and meshing); run with --release"
)]
fn every_level_meshes_a_closed_sphere_within_half_a_voxel() {
    let (n, c, radius) = (10usize, [161.3, 158.1, 163.7], 150.0);
    let secs = sphere_sections(n, c, radius);
    let get = |p: [i64; 3]| {
        (0..3)
            .all(|i| (0..n as i64).contains(&p[i]))
            .then(|| &secs[(p[1] as usize * n + p[2] as usize) * n + p[0] as usize])
    };
    for level in 0..=5u8 {
        let size = 1i64 << level;
        let vs = f64::from(1u32 << level);
        let mut parts = Vec::new();
        // From -1: edges starting in the border sample belong to the region before.
        for z in -1..(n as i64 + size - 1) / size {
            for y in -1..(n as i64 + size - 1) / size {
                for x in -1..(n as i64 + size - 1) / size {
                    let r = LodRegion {
                        level,
                        min: [x * size, y * size, z * size],
                    };
                    let m = mesh_region(&r, [[0.0; 3]; 2], get);
                    parts.push((m, r.min.map(|v| v as f32 * 32.0)));
                }
            }
        }
        let mut w = Weld::default();
        let tris = w.tris(&parts);
        let (open, _) = open_edges(&tris);
        assert!(open.is_empty(), "level {level}: {} open edges", open.len());
        let (mut sum, mut max, mut cnt) = (0.0f64, 0.0f64, 0usize);
        for p in &w.pts {
            let d = ((0..3).map(|i| sq(p[i] - c[i])).sum::<f64>().sqrt() - radius).abs();
            (sum, max, cnt) = (sum + d, max.max(d), cnt + 1);
        }
        println!(
            "level {level}: {} triangles, mean error {:.3} m = {:.3} voxels, max {:.3} voxels",
            tris.len(),
            sum / cnt as f64,
            sum / cnt as f64 / vs,
            max / vs
        );
        assert!(sum / cnt as f64 <= 0.5 * vs, "level {level} drifts");
        assert!(max <= 1.0 * vs, "level {level} max error");
    }
}

// ---- rays ----

type V3 = [f64; 3];

struct RTri {
    p: [V3; 3],
    skirt: bool,
}

struct Scene {
    tris: Vec<RTri>,
    grid: BTreeMap<[i32; 3], Vec<u32>>,
    lo: V3,
    hi: V3,
}

const CELL: f64 = 32.0;

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[derive(Debug)]
enum Hit {
    None,
    Front,
    Back,
    Skirt,
}

impl Scene {
    fn new(tris: Vec<RTri>) -> Self {
        let mut grid: BTreeMap<[i32; 3], Vec<u32>> = BTreeMap::new();
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for (i, t) in tris.iter().enumerate() {
            let (mut a, mut b) = ([f64::MAX; 3], [f64::MIN; 3]);
            for p in &t.p {
                for k in 0..3 {
                    (a[k], b[k]) = (a[k].min(p[k]), b[k].max(p[k]));
                }
            }
            for k in 0..3 {
                (lo[k], hi[k]) = (lo[k].min(a[k]), hi[k].max(b[k]));
            }
            let c = |v: f64| (v / CELL).floor() as i32;
            for z in c(a[2])..=c(b[2]) {
                for y in c(a[1])..=c(b[1]) {
                    for x in c(a[0])..=c(b[0]) {
                        grid.entry([x, y, z]).or_default().push(i as u32);
                    }
                }
            }
        }
        Self { tris, grid, lo, hi }
    }

    fn hit_tri(&self, i: u32, o: V3, d: V3) -> Option<f64> {
        let t = &self.tris[i as usize].p;
        let (e1, e2) = (sub(t[1], t[0]), sub(t[2], t[0]));
        let pv = cross(d, e2);
        let det = dot(e1, pv);
        if det.abs() < 1e-12 {
            return None;
        }
        let s = sub(o, t[0]);
        let u = dot(s, pv) / det;
        let q = cross(s, e1);
        let v = dot(d, q) / det;
        // Closed triangles with a small tolerance: neighbouring regions'
        // shared vertices differ in the last float bits.
        const E: f64 = 1e-6;
        if u < -E || v < -E || u + v > 1.0 + E {
            return None;
        }
        let tt = dot(e2, q) / det;
        (tt > 1e-6).then_some(tt)
    }

    /// First hit along `o + t d`, `d` unit, through the grid (Amanatides-Woo).
    fn cast(&self, o: V3, d: V3) -> Hit {
        // Clip to the scene box.
        let (mut t0, mut t1) = (0.0f64, f64::MAX);
        for k in 0..3 {
            if d[k].abs() < 1e-12 {
                if o[k] < self.lo[k] || o[k] > self.hi[k] {
                    return Hit::None;
                }
            } else {
                let (a, b) = ((self.lo[k] - o[k]) / d[k], (self.hi[k] - o[k]) / d[k]);
                t0 = t0.max(a.min(b));
                t1 = t1.min(a.max(b));
            }
        }
        if t0 > t1 {
            return Hit::None;
        }
        let p = [0, 1, 2].map(|k| o[k] + d[k] * (t0 + 1e-9));
        let mut c = p.map(|v| (v / CELL).floor() as i32);
        let step = d.map(|v| if v >= 0.0 { 1i32 } else { -1 });
        let next = |k: usize| {
            let edge = f64::from(c[k] + i32::from(step[k] > 0)) * CELL;
            if d[k].abs() < 1e-12 {
                f64::MAX
            } else {
                (edge - o[k]) / d[k]
            }
        };
        let mut tmax = [next(0), next(1), next(2)];
        let dt = d.map(|v| {
            if v.abs() < 1e-12 {
                f64::MAX
            } else {
                CELL / v.abs()
            }
        });
        loop {
            let exit = tmax[0].min(tmax[1]).min(tmax[2]);
            // Nearest hit; where two meet at one point (a ray along the
            // shared edge of a front and a back triangle at a silhouette),
            // the front one: the surface is there, the ray merely grazes it.
            let mut best: Option<(f64, u32, bool)> = None;
            for &i in self.grid.get(&c).into_iter().flatten() {
                if let Some(t) = self.hit_tri(i, o, d) {
                    let tri = &self.tris[i as usize];
                    let n = cross(sub(tri.p[1], tri.p[0]), sub(tri.p[2], tri.p[0]));
                    let front = dot(d, n) < 0.0;
                    // A flap seen from behind is not drawn.
                    if tri.skirt && !front {
                        continue;
                    }
                    if best.is_none_or(|b| t < b.0 - 1e-7 || (t < b.0 + 1e-7 && front && !b.2)) {
                        best = Some((t, i, front));
                    }
                }
            }
            if let Some((t, i, front)) = best
                && t <= exit + 1e-9
            {
                if self.tris[i as usize].skirt {
                    return Hit::Skirt;
                }
                return if front { Hit::Front } else { Hit::Back };
            }
            if exit > t1 {
                return Hit::None;
            }
            let k = (0..3).min_by(|&a, &b| tmax[a].total_cmp(&tmax[b])).unwrap();
            c[k] += step[k];
            tmax[k] += dt[k];
        }
    }
}

/// A fixed-seed generator (the tests must not depend on a crate for noise).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// LOD 0 surface vertices of the one period (metres, x and z in 0..512).
fn patch_vertices() -> &'static Vec<V3> {
    static P: OnceLock<Vec<V3>> = OnceLock::new();
    P.get_or_init(|| {
        let mut v = Vec::new();
        for y in 0..16i64 {
            for z in 0..16i64 {
                for x in 0..16i64 {
                    let s = terrain().get([x, y, z]).unwrap();
                    if s.representation() == polytope_voxel::Representation::Uniform {
                        continue;
                    }
                    let m = mesh_section_with_borders(s, |d| terrain().at([x, y, z], d));
                    let o = [
                        x as f64 * 32.0,
                        (y + 8) as f64 * 32.0 - 512.0,
                        z as f64 * 32.0,
                    ];
                    v.extend(m.positions.iter().map(|p| {
                        [
                            f64::from(p[0]) + o[0],
                            f64::from(p[1]) + o[1],
                            f64::from(p[2]) + o[2],
                        ]
                    }));
                }
            }
        }
        v
    })
}

/// Region meshes are cached across cameras: terrain only, and with skirts by depth.
#[derive(Default)]
struct Meshes {
    base: BTreeMap<LodRegion, usize>, // terrain vertex count
    skirted: BTreeMap<(LodRegion, [u32; 6]), MeshData>,
}

impl Meshes {
    fn get(&mut self, r: &LodRegion, depth: [[f32; 3]; 2]) -> (&MeshData, usize) {
        let key = (
            *r,
            [0, 1]
                .map(|s| depth[s].map(f32::to_bits))
                .concat()
                .try_into()
                .unwrap(),
        );
        if !self.base.contains_key(r) {
            let m = mesh_region(r, [[0.0; 3]; 2], terrain_section);
            self.base.insert(*r, m.positions.len());
        }
        let nv = self.base[r];
        let m = self
            .skirted
            .entry(key)
            .or_insert_with(|| mesh_region(r, depth, terrain_section));
        (m, nv)
    }
}

/// All leaves meshed with their skirts, as world-space triangles.
fn scene(leaves: &[LodRegion], cache: &mut Meshes) -> (Scene, usize) {
    let mut tris = Vec::new();
    for l in leaves {
        let d = skirt_depths(l, leaves);
        let o = l.min.map(|v| v as f64 * 32.0);
        // Terrain y is region-global metres minus the descriptor's -512 m origin.
        let o = [o[0], o[1] - 512.0, o[2]];
        let (m, nv) = cache.get(l, d);
        for t in m.indices.chunks_exact(3) {
            let p = |i: usize| {
                let q = m.positions[t[i] as usize];
                [0, 1, 2].map(|k| f64::from(q[k]) + o[k])
            };
            tris.push(RTri {
                p: [p(0), p(1), p(2)],
                skirt: t.iter().any(|&i| i as usize >= nv),
            });
        }
    }
    let n = tris.len();
    (Scene::new(tris), n)
}

fn ground(cam_xz: [f64; 2]) -> f64 {
    patch_vertices()
        .iter()
        .filter(|p| {
            (p[0] - cam_xz[0].rem_euclid(512.0)).abs() < 6.0
                && (p[2] - cam_xz[1].rem_euclid(512.0)).abs() < 6.0
        })
        .map(|p| p[1])
        .fold(f64::MIN, f64::max)
}

const BASE: f64 = 16.0;
const VIEW: f64 = 1100.0;

/// For many cameras, selection -> meshes with skirts -> rays at true surface
/// points (random, and on LOD transition planes) -> no ray may pass into the
/// solid. A ray that goes through a gap in a closed surface meets a back
/// face (or nothing) first; a skirt in the way counts as covered.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes in debug (worldgen and meshing); run with --release"
)]
fn no_ray_passes_through_a_lod_seam() {
    let cams = std::env::var("LOD_CAMERAS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(if cfg!(debug_assertions) { 2 } else { 6 });
    let mut rng = Lcg(99);
    let patch = patch_vertices();
    let mut cache = Meshes::default();
    let (mut rays, mut seam_rays, mut miss, mut skirt_hits, mut tri_total, mut skipped) =
        (0, 0, 0, 0, 0, 0);
    let mut levels_used = [0usize; 6];
    let mut worst = Vec::new();
    for ci in 0..cams {
        // Ground-level and flying cameras; a few at a fixed spot near a region corner.
        let xz = if ci < 3 {
            [[1.0, 1.0], [512.0, 512.0], [1000.0, 30.0]][ci]
        } else {
            [rng.next() * 1024.0, rng.next() * 1024.0]
        };
        let h = if ci % 2 == 0 {
            3.0
        } else {
            20.0 + rng.next() * 200.0
        };
        let mut cam = [xz[0], ground(xz) + h, xz[1]];
        let leaves = select_regions(cam, VIEW, BASE, &WORLD);
        for l in &leaves {
            levels_used[usize::from(l.level)] += 1;
        }
        let (sc, n) = scene(&leaves, &mut cache);
        tri_total += n;
        // A camera under the coarse surface (smoothing can lower a peak
        // below a ground-level camera, or raise a slope over it) is moved up
        // until it is outside.
        let inside = |p: V3| matches!(sc.cast(p, [0.0, 1.0, 0.0]), Hit::Back | Hit::Skirt);
        while inside(cam) {
            cam[1] += 4.0;
        }
        // Transition planes: (axis, metre position, leaf box) for faces with skirts.
        let mut planes = Vec::new();
        for l in &leaves {
            let d = skirt_depths(l, &leaves);
            let (lo, hi) = l.bounds();
            for a in 0..3 {
                if d[0][a] > 0.0 {
                    planes.push((a, lo[a], lo, hi));
                }
                if d[1][a] > 0.0 {
                    planes.push((a, hi[a], lo, hi));
                }
            }
        }
        let mut targets: Vec<(V3, bool)> = Vec::new();
        let (mut tries, mut seam) = (0, 0);
        while targets.iter().filter(|t| !t.1).count() < 250 || (seam < 120 && tries < 60_000) {
            tries += 1;
            if tries > 200_000 {
                break;
            }
            let v = patch[(rng.next() * patch.len() as f64) as usize];
            let tile = |c: f64, r: f64| 512.0 * ((c / 512.0).floor() - 2.0 + (r * 5.0).floor());
            let p = [
                v[0] + tile(cam[0], rng.next()),
                v[1],
                v[2] + tile(cam[2], rng.next()),
            ];
            let dist = (0..3).map(|k| sq(p[k] - cam[k])).sum::<f64>().sqrt();
            if !(5.0..=1000.0).contains(&dist) {
                continue;
            }
            // The test world's y is shifted: LOD boxes use section y, terrain y is -512.
            let shifted = [p[0], p[1] + 512.0, p[2]];
            let on_seam = planes.iter().any(|&(a, pos, lo, hi)| {
                (shifted[a] - pos).abs() < 1.5
                    && (0..3).all(|k| k == a || (shifted[k] >= lo[k] && shifted[k] <= hi[k]))
            });
            if on_seam && seam < 120 {
                targets.push((p, true));
                seam += 1;
            } else if targets.iter().filter(|t| !t.1).count() < 250 {
                targets.push((p, false));
            }
        }
        for (p, on_seam) in targets {
            // Aim below the surface, by two voxels of the level there: a ray
            // from outside to a point inside the solid must cross a front
            // face (or a skirt) on the way, unless the mesh has a gap. (Aimed
            // at the surface itself, a smoothed peak would let rays pass over.)
            let at = [p[0], p[1] + 512.0, p[2]];
            let lv = leaves.iter().find(|l| {
                let (lo, hi) = l.bounds();
                (0..3).all(|k| at[k] >= lo[k] && at[k] < hi[k])
            });
            let Some(lv) = lv else { continue };
            let q = [p[0], p[1] - 2.0 * f64::from(lv.voxel_size()), p[2]];
            if !inside(q) {
                skipped += 1;
                continue;
            }
            let dv = sub(q, cam);
            let len = dot(dv, dv).sqrt();
            let d = dv.map(|v| v / len);
            rays += 1;
            seam_rays += usize::from(on_seam);
            match sc.cast(cam, d) {
                Hit::Front => {}
                Hit::Skirt => skirt_hits += 1,
                hit => {
                    miss += 1;
                    if worst.len() < 60 {
                        worst.push(format!(
                            "cam{ci} cam {cam:?} -> {q:?}: {hit:?}, at seam {on_seam}, level {}",
                            lv.level
                        ));
                    }
                }
            }
        }
    }
    println!(
        "{cams} cameras, {rays} rays ({seam_rays} at LOD seams, {skirt_hits} stopped by a skirt), \
         {miss} misses ({skipped} targets skipped: surface not under the LOD mesh); mean triangles per view {}; leaves per level {levels_used:?}",
        tri_total / cams
    );
    assert!(
        levels_used.iter().all(|&n| n > 0),
        "every level used: {levels_used:?}"
    );
    assert!(seam_rays > 0);
    assert!(
        miss == 0,
        "{miss} of {rays} rays through a seam, e.g. {worst:#?}"
    );
}

// ---- the downsampled field: block means at block centres, plurality material ----

type Get<'a> = &'a dyn Fn([i64; 3]) -> Option<&'a Section>;

/// The region field from the definition, reading voxels one by one: sample `j`
/// (0 is the border) is the mean density of region-relative fine voxels
/// `(j-1)*v .. j*v`, the material the plurality of the solid ones (lowest id on
/// a tie).
fn independent_field(r: &LodRegion, get: Get) -> (Vec<f32>, Vec<u16>) {
    let v = 1i64 << r.level;
    let (mut density, mut material) = (Vec::new(), Vec::new());
    for jy in 0..35i64 {
        for jz in 0..35i64 {
            for jx in 0..35i64 {
                let (mut sum, mut tally) = (0u32, BTreeMap::<u16, u32>::new());
                for fy in (jy - 1) * v..jy * v {
                    for fz in (jz - 1) * v..jz * v {
                        for fx in (jx - 1) * v..jx * v {
                            let g = [0, 1, 2].map(|i| r.min[i] * 32 + [fx, fy, fz][i]);
                            let Some(s) = get(g.map(|c| c.div_euclid(32))) else {
                                continue;
                            };
                            let l = g.map(|c| c.rem_euclid(32) as u8);
                            let vx = s.get(LocalPos::new(l[0], l[1], l[2]).unwrap());
                            sum += u32::from(vx.density());
                            if vx.density() >= 128 {
                                *tally.entry(vx.material().0).or_default() += 1;
                            }
                        }
                    }
                }
                density.push(sum as f32 / (v * v * v) as f32);
                material.push(
                    tally
                        .iter()
                        .max_by_key(|&(&id, &n)| (n, std::cmp::Reverse(id)))
                        .map_or(0, |(&id, _)| id),
                );
            }
        }
    }
    (density, material)
}

/// On real terrain every level's field and mesh are bit-equal to the field
/// built independently from the definition: kills point sampling, a shifted
/// sample origin, a wrong block, and a wrong material vote.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes in debug (worldgen and meshing); run with --release"
)]
fn region_field_equals_the_independent_mean_field() {
    for r in [
        LodRegion {
            level: 1,
            min: [4, 14, 4],
        },
        LodRegion {
            level: 2,
            min: [4, 12, 4],
        },
        LodRegion {
            level: 3,
            min: [8, 8, 8],
        },
    ] {
        let (want_d, want_m) = independent_field(&r, &terrain_section);
        let (d, m) = lod::region_field(&r, terrain_section);
        assert!(d == want_d, "level {} density", r.level);
        assert!(m == want_m, "level {} material", r.level);
        if r.level >= mips::FIRST {
            assert_mips_match(&r, &(d, m));
        }
        let vs = r.voxel_size();
        let want = surface_nets_owned(
            &Field {
                dims: [35; 3],
                density: &want_d,
                material: &want_m,
                iso: 128.0,
                hard: f32::INFINITY,
                voxel_size: vs,
                origin: [-vs + (vs - 1.0) / 2.0; 3],
            },
            [1; 3],
            [33; 3],
        );
        let got = mesh_region(&r, [[0.0; 3]; 2], terrain_section);
        assert!(!got.positions.is_empty(), "level {} has a surface", r.level);
        assert!(got == want, "level {} mesh", r.level);
        let mats: std::collections::BTreeSet<_> = want_m.iter().collect();
        println!("level {}: materials {}", r.level, mats.len());
    }
}

/// The field assembled from per-section downsamples is the one read voxel by
/// voxel, bit for bit.
fn assert_mips_match(r: &LodRegion, want: &(Vec<f32>, Vec<u16>)) {
    let kept: BTreeMap<[i64; 3], mips::Mips> = (-1..=r.sections() + 1)
        .flat_map(|y| (-1..=r.sections() + 1).map(move |z| (y, z)))
        .flat_map(|(y, z)| (-1..=r.sections() + 1).map(move |x| [x, y, z]))
        .map(|d| [0, 1, 2].map(|i| r.min[i] + d[i]))
        .filter_map(|p| Some((p, mips::Mips::new(terrain_section(p)?))))
        .collect();
    let got = mips::mip_field(r, |p| kept.get(&p));
    assert!(got == *want, "level {} downsamples", r.level);
}

/// Levels 4 and 5 too, against `region_field` (itself checked against the
/// definition up to level 3 above).
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes in debug (worldgen and meshing); run with --release"
)]
fn downsamples_give_the_same_field_at_every_level() {
    for (level, min) in [
        (2, [0, 12, 8]),
        (3, [0, 16, 8]),
        (4, [0, 0, 0]),
        (5, [0, 0, 0]),
    ] {
        let r = LodRegion { level, min };
        assert_mips_match(&r, &lod::region_field(&r, terrain_section));
    }
}

/// A 40 / 30 / 30 block must give the 40 % material, whatever the order the
/// voxels are visited in (Boyer-Moore can give a 30 % one); ties go to the
/// lowest id.
#[test]
fn material_is_the_plurality_with_ties_to_the_lowest_id() {
    let r = LodRegion {
        level: 2,
        min: [0, 0, 0],
    };
    // 64 voxels per block, residue k % 10 of the in-block index picks the
    // material: 4 residues (28 voxels) for 7, 3 (18 each) for 9 and 5.
    for (shift, flip) in (0..10).flat_map(|s| [(s, false), (s, true)]) {
        let vox: Box<[Voxel]> = (0..SECTION_VOLUME)
            .map(|i| {
                let l = LocalPos::from_index(i).unwrap();
                let k = usize::from(l.x() % 4 + 4 * (l.z() % 4) + 16 * (l.y() % 4));
                let k = if flip { 63 - k } else { k };
                let m = match (k + shift) % 10 {
                    0..=3 => 7,
                    4..=6 => 9,
                    _ => 5,
                };
                Voxel::new(MaterialId(m), 255).unwrap()
            })
            .collect();
        let s = Section::from_voxels(vox).unwrap();
        let get = |p: [i64; 3]| (p == [0, 0, 0]).then_some(&s);
        let (_, m) = lod::region_field(&r, get);
        // Region-relative blocks 0..8 are field cells 1..=8.
        assert_eq!(m[1 + 35 * (1 + 35)], 7, "shift {shift} flip {flip}");
    }
    // Two materials, 32 voxels each: the lower id.
    let vox: Box<[Voxel]> = (0..SECTION_VOLUME)
        .map(|i| {
            let l = LocalPos::from_index(i).unwrap();
            let m = if l.x().is_multiple_of(2) { 8 } else { 6 };
            Voxel::new(MaterialId(m), 255).unwrap()
        })
        .collect();
    let s = Section::from_voxels(vox).unwrap();
    let (_, m) = lod::region_field(&r, |p| (p == [0, 0, 0]).then_some(&s));
    assert_eq!(m[1 + 35 * (1 + 35)], 6);
}

/// Mean downsampling of a linear field keeps the iso-surface where it was:
/// planes at several tilts, meshed at levels 1-3, stay within a tenth of a
/// coarse voxel on average (an off-by-half-a-voxel sample origin moves them
/// by `(v-1)/2` voxels).
#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug; run with --release")]
fn tilted_planes_do_not_drift_at_any_level() {
    for level in 1..=3u8 {
        let r = LodRegion {
            level,
            min: [0, 0, 0],
        };
        let (v, ext) = (f64::from(1u32 << level), f64::from(r.extent()));
        for tilt in [
            [0.0, 1.0, 0.0],
            [0.3, 1.0, 0.2],
            [1.0, 1.0, 1.0],
            [0.7, 0.2, 0.1],
            [-0.5, 1.0, 0.4],
        ] {
            let len = (0..3).map(|i| sq(tilt[i])).sum::<f64>().sqrt();
            let n = tilt.map(|t| t / len);
            let c = (0..3).map(|i| n[i] * ext / 2.0).sum::<f64>() + 0.37;
            // Solid below the plane `n . p = c`, 4 density per metre across it.
            let mut secs = BTreeMap::new();
            let hi = 1i64 << level;
            for sy in -1..=hi {
                for sz in -1..=hi {
                    for sx in -1..=hi {
                        let o = [sx, sy, sz].map(|q| q as f64 * 32.0);
                        let (mut lo, mut up) = (0.0, 0.0);
                        for i in 0..3 {
                            let (a, b) = (n[i] * o[i], n[i] * (o[i] + 31.0));
                            lo += a.min(b);
                            up += a.max(b);
                        }
                        let s = if c - up > 33.0 {
                            Section::uniform(Voxel::new(MaterialId(1), 255).unwrap())
                        } else if c - lo < -33.0 {
                            Section::uniform(Voxel::EMPTY)
                        } else {
                            let vox: Box<[Voxel]> = (0..SECTION_VOLUME)
                                .map(|i| {
                                    let l = LocalPos::from_index(i).unwrap();
                                    let p = [l.x(), l.y(), l.z()];
                                    let dist = c
                                        - (0..3)
                                            .map(|k| n[k] * (o[k] + f64::from(p[k])))
                                            .sum::<f64>();
                                    let d = (128.0 + 4.0 * dist).round().clamp(0.0, 255.0) as u8;
                                    if d == 0 {
                                        Voxel::EMPTY
                                    } else {
                                        Voxel::new(MaterialId(1), d).unwrap()
                                    }
                                })
                                .collect();
                            Section::from_voxels(vox).unwrap()
                        };
                        secs.insert([sx, sy, sz], s);
                    }
                }
            }
            let m = mesh_region(&r, [[0.0; 3]; 2], |p| secs.get(&p));
            let errs: Vec<f64> = m
                .positions
                .iter()
                .filter(|p| {
                    p.iter()
                        .all(|&q| f64::from(q) >= 2.0 * v && f64::from(q) <= ext - 2.0 * v)
                })
                .map(|p| (0..3).map(|k| n[k] * f64::from(p[k])).sum::<f64>() - c)
                .collect();
            assert!(
                errs.len() > 100,
                "level {level} {tilt:?}: {} vertices",
                errs.len()
            );
            let mean = errs.iter().sum::<f64>() / errs.len() as f64;
            let worst = errs.iter().fold(0.0f64, |a, e| a.max(e.abs()));
            println!(
                "level {level} {tilt:?}: mean {:.3} max {:.3} voxels",
                mean / v,
                worst / v
            );
            assert!(
                mean.abs() <= 0.1 * v,
                "level {level} {tilt:?}: mean error {mean} m"
            );
            assert!(
                worst <= 0.25 * v,
                "level {level} {tilt:?}: max error {worst} m"
            );
        }
    }
}

// ---- regression: no ray through a seam, on real v3 terrain and a synthetic course ----
//
// Coordinates here are voxel metres of the generated world (section y 0..32,
// the descriptor's -512 m origin is not applied), x and z wrap every 16
// sections. The rays below are the two found by independent review (F-1: a
// pit floor under a horizontal seam; F-2: a cliff lying in a seam).

/// Sections made on demand; below the generated band is solid, above empty.
struct World {
    slots: Vec<OnceLock<Section>>,
    make: Box<dyn Fn([i64; 3]) -> Section>,
    solid: Section,
    empty: Section,
}

const PERIOD: i64 = 16;
const BAND: i64 = 32;

impl World {
    fn new(make: impl Fn([i64; 3]) -> Section + 'static) -> Self {
        Self {
            slots: (0..PERIOD * PERIOD * BAND)
                .map(|_| OnceLock::new())
                .collect(),
            make: Box::new(make),
            solid: Section::uniform(Voxel::new(MaterialId(1), 255).unwrap()),
            empty: Section::uniform(Voxel::EMPTY),
        }
    }

    fn terrain(seed: u64) -> Self {
        let d = polytope_worldgen::ChunkDescriptor::new(
            polytope_worldgen::ChunkId(1),
            [0, -512, 0],
            seed,
            polytope_worldgen::density::REFERENCE_STACK,
            polytope_worldgen::ReferenceParams::reference_v3([PERIOD * 32, PERIOD * 32]).encode(),
        )
        .unwrap();
        let g = polytope_worldgen::Generator::new(&d);
        Self::new(move |p| {
            g.generate(
                polytope_voxel::SectionIndex::new(p[0] as u8, p[1] as u8, p[2] as u8).unwrap(),
            )
        })
    }

    fn from_fn(f: fn([f64; 3]) -> (f64, u16)) -> Self {
        Self::new(move |p| {
            let vox: Box<[Voxel]> = (0..SECTION_VOLUME)
                .map(|i| {
                    let l = LocalPos::from_index(i).unwrap();
                    let g = [
                        p[0] * 32 + i64::from(l.x()),
                        p[1] * 32 + i64::from(l.y()),
                        p[2] * 32 + i64::from(l.z()),
                    ];
                    let (sd, m) = f(g.map(|c| c as f64));
                    let d = (128.0 + 50.0 * sd).clamp(0.0, 255.0).round() as u8;
                    if d == 0 {
                        Voxel::EMPTY
                    } else {
                        Voxel::new(MaterialId(m.max(1)), d).unwrap()
                    }
                })
                .collect();
            Section::from_voxels(vox).unwrap()
        })
    }

    fn section(&self, p: [i64; 3]) -> Option<&Section> {
        if p[1] < 0 {
            return Some(&self.solid);
        }
        if p[1] >= BAND {
            return Some(&self.empty);
        }
        let (x, z) = (p[0].rem_euclid(PERIOD), p[2].rem_euclid(PERIOD));
        let slot = ((p[1] * PERIOD + z) * PERIOD + x) as usize;
        Some(self.slots[slot].get_or_init(|| (self.make)([x, p[1], z])))
    }

    fn density(&self, g: [i64; 3]) -> u8 {
        let s = self.section(g.map(|c| c.div_euclid(32))).unwrap();
        let l = g.map(|c| c.rem_euclid(32) as u8);
        s.get(LocalPos::new(l[0], l[1], l[2]).unwrap()).density()
    }

    /// Height of the highest solid voxel in the column.
    fn ground(&self, x: f64, z: f64) -> f64 {
        let (x, z) = (x.floor() as i64, z.floor() as i64);
        (0..BAND * 32)
            .rev()
            .find(|&y| self.density([x, y, z]) >= 128)
            .map_or(0.0, |y| y as f64)
    }
}

/// An obstacle course: terraces (30 m cliffs lying in LOD faces), a steep
/// slope, thin walls, spheres, an overhang shelf, a tunnel.
fn course(p: V3) -> (f64, u16) {
    let (x, y, z) = (p[0].rem_euclid(512.0), p[1], p[2].rem_euclid(512.0));
    let h = match (x < 256.0, z < 256.0) {
        (true, true) => 300.0 + 6.0 * (x / 20.0).floor(),
        (false, true) => 300.0 + ((x - 300.0) * 2.5).clamp(0.0, 150.0),
        _ => 300.0,
    };
    let (mut sd, mut m) = (h - y, 1 + ((y / 7.0).floor() as i64).rem_euclid(3) as u16);
    let mut un = |s: f64, mat: u16| {
        if s > sd {
            (sd, m) = (s, mat);
        }
    };
    // Signed distance inside a box: positive inside.
    let boxsd = |lo: V3, hi: V3| {
        let q = [x, y, z];
        (0..3)
            .map(|i| (q[i] - lo[i]).min(hi[i] - q[i]))
            .fold(f64::MAX, f64::min)
    };
    if x < 256.0 && z >= 256.0 {
        for (i, t) in [0.6, 1.0, 1.5, 2.0, 3.0].iter().enumerate() {
            let xc = 40.0 + 40.0 * i as f64;
            un(
                boxsd([xc - t / 2.0, 290.0, 280.0], [xc + t / 2.0, 340.0, 480.0]),
                4,
            );
            let zc = 300.0 + 40.0 * i as f64;
            un(
                boxsd(
                    [10.0, 290.0, zc - t / 2.0],
                    [30.0, 330.0 + 5.0 * i as f64, zc + t / 2.0],
                ),
                4,
            );
        }
    }
    if x >= 256.0 && z >= 256.0 {
        let sph = |c: V3, r: f64| r - (sq(x - c[0]) + sq(y - c[1]) + sq(z - c[2])).sqrt();
        un(sph([330.0, 300.0, 330.0], 40.0), 5);
        un(sph([420.0, 365.0, 400.0], 25.0), 5);
        un(boxsd([300.0, 330.0, 440.0], [460.0, 336.0, 470.0]), 6);
        un(boxsd([440.0, 290.0, 440.0], [460.0, 336.0, 470.0]), 6);
    }
    // A tunnel along x at y 292, z 128, inside the terraces' ground.
    let tunnel = (sq(y - 292.0) + sq(z - 128.0)).sqrt() - 6.0;
    (sd.min(tunnel), m)
}

/// Region meshes, kept across cameras: a region repeats with the period, so
/// the key is (level, wrapped corner); the skirted copy also by depths.
#[derive(Default)]
struct RegionMeshes {
    base: BTreeMap<(u8, [i64; 3]), MeshData>,
    skirted: BTreeMap<(u8, [i64; 3], [u32; 6]), MeshData>,
}

impl RegionMeshes {
    /// The skirted mesh and the vertex count before the skirts.
    fn get(&mut self, w: &World, r: &LodRegion, depth: [[f32; 3]; 2]) -> (&MeshData, usize) {
        let corner = [
            r.min[0].rem_euclid(PERIOD),
            r.min[1],
            r.min[2].rem_euclid(PERIOD),
        ];
        let base = self.base.entry((r.level, corner)).or_insert_with(|| {
            mesh_region(
                &LodRegion {
                    level: r.level,
                    min: corner,
                },
                [[0.0; 3]; 2],
                |p| w.section(p),
            )
        });
        let n = base.positions.len();
        let d = [0, 1].map(|s| depth[s].map(f32::to_bits));
        let key = (r.level, corner, [d[0], d[1]].concat().try_into().unwrap());
        let m = self.skirted.entry(key).or_insert_with(|| {
            let mut m = base.clone();
            add_region_skirts(
                &mut m,
                &LodRegion {
                    level: r.level,
                    min: corner,
                },
                depth,
                |p| w.section(p),
            );
            m
        });
        (m, n)
    }
}

/// `cams` x (camera, optional fixed target; without one the camera's y is its
/// height above the ground) -> (rays, rays at seams, holes).
/// Per camera: select, mesh with skirts, then rays from the camera to points
/// two voxels (of the leaf there) under the true surface, at random and on
/// skirted faces; the first thing hit must be a front face or a skirt.
fn ray_holes(
    w: &World,
    cams: &[(V3, Option<V3>)],
    seed: u64,
    rays_each: usize,
) -> (usize, usize, Vec<String>) {
    let open = SectionBox {
        min: [-100_000, 0, -100_000],
        max: [100_000, BAND, 100_000],
    };
    let (mut rng, mut meshes) = (Lcg(seed), RegionMeshes::default());
    let (mut rays, mut seam_rays, mut holes) = (0, 0, Vec::new());
    for &(mut cam, fixed) in cams {
        if fixed.is_none() {
            cam[1] += w.ground(cam[0], cam[2]); // y is the height above the ground
        }
        let leaves = select_regions(cam, VIEW, BASE, &open);
        let mut tris = Vec::new();
        for l in &leaves {
            let (m, base) = meshes.get(w, l, skirt_depths(l, &leaves));
            let o = l.min.map(|v| v as f64 * 32.0);
            // Flap vertices are appended after the terrain ones.
            for t in m.indices.chunks_exact(3) {
                let p =
                    |i: usize| [0, 1, 2].map(|k| f64::from(m.positions[t[i] as usize][k]) + o[k]);
                tris.push(RTri {
                    p: [p(0), p(1), p(2)],
                    skirt: t.iter().any(|&i| i as usize >= base),
                });
            }
        }
        let sc = Scene::new(tris);
        let inside = |p: V3| matches!(sc.cast(p, [0.0, 1.0, 0.0]), Hit::Back | Hit::Skirt);
        while fixed.is_none() && inside(cam) {
            cam[1] += 4.0;
        }
        let leaf_at = |p: V3| {
            leaves.iter().find(|l| {
                let (lo, hi) = l.bounds();
                (0..3).all(|k| p[k] >= lo[k] && p[k] < hi[k])
            })
        };
        let mut targets: Vec<(V3, bool)> = fixed.into_iter().map(|q| (q, true)).collect();
        let mut tries = 0;
        while targets.len() < rays_each && tries < 60 * rays_each {
            tries += 1;
            let seam = targets.len() % 2 == 1;
            let (mut x, mut z) = (
                cam[0] + (rng.next() * 2.0 - 1.0) * 1000.0,
                cam[2] + (rng.next() * 2.0 - 1.0) * 1000.0,
            );
            if seam {
                // A point on a skirted face of a random leaf (for a y face,
                // only where the ground is within 16 m of it).
                let l = &leaves[(rng.next() * leaves.len() as f64) as usize];
                let d = skirt_depths(l, &leaves);
                let (lo, hi) = l.bounds();
                let faces: Vec<(usize, f64)> = (0..3)
                    .flat_map(|a| [(a, 0usize), (a, 1)])
                    .filter(|&(a, s)| d[s][a] > 0.0)
                    .map(|(a, s)| (a, if s == 0 { lo[a] } else { hi[a] }))
                    .collect();
                if faces.is_empty() {
                    continue;
                }
                let (a, plane) = faces[(rng.next() * faces.len() as f64) as usize];
                let mut c = [0, 1, 2].map(|k| lo[k] + rng.next() * (hi[k] - lo[k]));
                c[a] = plane;
                (x, z) = (c[0], c[2]);
                if a == 1 && (w.ground(x, z) - plane).abs() > 16.0 {
                    continue;
                }
            }
            let g = w.ground(x, z);
            let Some(l) = leaf_at([x, g, z]) else {
                continue;
            };
            let q = [x.floor(), g - 2.0 * f64::from(l.voxel_size()), z.floor()];
            let dist = (0..3).map(|k| sq(q[k] - cam[k])).sum::<f64>().sqrt();
            if !(5.0..=1000.0).contains(&dist) || !inside(q) {
                continue;
            }
            targets.push((q, seam));
        }
        for (q, seam) in targets {
            let dv = sub(q, cam);
            let len = dot(dv, dv).sqrt();
            let d = dv.map(|v| v / len);
            rays += 1;
            seam_rays += usize::from(seam);
            if !matches!(sc.cast(cam, d), Hit::Front | Hit::Skirt) {
                holes.push(format!("cam {cam:?} -> {q:?}"));
            }
        }
    }
    (rays, seam_rays, holes)
}

fn assert_no_holes(w: &World, cams: &[(V3, Option<V3>)], name: &str) {
    let (rays, seam, holes) = ray_holes(w, cams, 5, 300);
    println!(
        "{name}: {} cameras, {rays} rays ({seam} at seams), {} holes",
        cams.len(),
        holes.len()
    );
    assert!(
        holes.is_empty(),
        "{name}: {} of {rays} rays through a seam: {holes:#?}",
        holes.len()
    );
}

/// The review's pit-floor ray (F-1) plus random cameras, seed 7.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes (worldgen and meshing); run with --release"
)]
fn terrain_seed_7_has_no_seam_holes() {
    let w = World::terrain(7);
    let cams = [
        ([455.1, 800.7, 802.7], Some([511.63, 396.74, 1019.03])),
        ([60.0, 3.0, 300.0], None),
        ([700.0, 120.0, 900.0], None),
        ([300.0, 40.0, 100.0], None),
        // E5's snapping left both regions at the face x = 512 without a flap.
        (
            [755.7593640063428, 552.0, 580.7875304398868],
            Some([66.0, 499.0, 512.0]),
        ),
    ];
    assert_no_holes(&w, &cams, "terrain seed 7");
}

#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes (worldgen and meshing); run with --release"
)]
fn terrain_seed_42_has_no_seam_holes() {
    let w = World::terrain(42);
    let cams = [
        ([200.0, 150.0, 200.0], None),
        ([900.0, 3.0, 400.0], None),
        ([500.0, 60.0, 950.0], None),
    ];
    assert_no_holes(&w, &cams, "terrain seed 42");
}

/// The review's cliff-in-a-face ray (F-2) plus random cameras on the course.
#[test]
#[cfg_attr(
    debug_assertions,
    ignore = "minutes (worldgen and meshing); run with --release"
)]
fn course_has_no_seam_holes() {
    let w = World::from_fn(course);
    let cams = [
        ([770.7, 453.7, 565.3], Some([631.5, 299.8, 251.5])),
        ([100.0, 3.0, 200.0], None),
        ([400.0, 60.0, 700.0], None),
        ([850.0, 30.0, 300.0], None),
        // Corners where two cliffs lie in two mixed faces (the diagonal flaps),
        // found by `lod_camera_sweep`.
        (
            [54.47900221407254, 420.0, 805.277258255991],
            Some([510.0, 442.0, 1024.0]),
        ),
        (
            [389.73555354117207, 420.0, 387.4287090316322],
            Some([511.0, 442.0, 512.0]),
        ),
        (
            [446.9663578830241, 570.0, 169.96852357340086],
            Some([-523.0, 418.0, 0.0]),
        ),
        (
            [504.50633040677417, 303.0, 768.707324985445],
            Some([401.0, 359.0, 896.0]),
        ),
    ];
    assert_no_holes(&w, &cams, "course");
}

/// The scripted camera sweep of `VERIFICATION.md` 1.7: a grid of cameras over
/// the course and over terrain, from just above the ground to high up.
/// `SWEEP=n` cameras per world, `RAYS=n` rays per camera.
#[test]
#[ignore = "report: cargo test -p polytope-bridge --release lod_camera_sweep -- --ignored --nocapture"]
fn lod_camera_sweep() {
    let env = |name, default| std::env::var(name).map_or(default, |v| v.parse().expect("a number"));
    let (n, rays_each): (usize, usize) = (env("SWEEP", 60), env("RAYS", 300));
    let mut total = 0;
    for (name, w) in [
        ("terrain 7", World::terrain(7)),
        ("terrain 42", World::terrain(42)),
        ("course", World::from_fn(course)),
    ] {
        let mut rng = Lcg(99);
        let cams: Vec<(V3, Option<V3>)> = (0..n)
            .map(|i| {
                let up = [2.0, 10.0, 40.0, 120.0][i % 4];
                ([rng.next() * 1024.0, up, rng.next() * 1024.0], None)
            })
            .collect();
        let (rays, seam, holes) = ray_holes(&w, &cams, 1234, rays_each);
        println!(
            "SWEEP {name}: {n} cameras, {rays} rays ({seam} at seams), {} holes {holes:#?}",
            holes.len()
        );
        total += holes.len();
    }
    println!("{total} holes");
}

/// Hard faces are for edits: generated terrain has no step that steep across
/// its surface, so its meshes stay smooth.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug; run with --release")]
fn generated_terrain_has_no_hard_faces() {
    let (mut crossings, mut steepest) = (0u64, 0.0f32);
    for y in 8..24 {
        for z in 0..16 {
            for x in 0..16 {
                let s = terrain_section([x, y, z]).unwrap();
                if s.representation() == polytope_voxel::Representation::Uniform {
                    continue;
                }
                let at = |p: [u8; 3]| {
                    let p = LocalPos::new(p[0], p[1], p[2]).unwrap();
                    f32::from(s.get(p).density())
                };
                s.for_each_in_box([0; 3], [30; 3], |x, y, z, v| {
                    let d = f32::from(v.density());
                    for n in [[x + 1, y, z], [x, y + 1, z], [x, y, z + 1]].map(at) {
                        if (d >= 128.0) != (n >= 128.0) {
                            crossings += 1;
                            steepest = steepest.max((d - n).abs());
                        }
                    }
                });
            }
        }
    }
    println!("{crossings} crossings, steepest step {steepest}");
    assert!(crossings > 100_000 && steepest < HARD);
}
