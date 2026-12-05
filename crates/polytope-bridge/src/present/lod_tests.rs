//! LOD tests (`PLAN.md` E3): level accuracy on a sphere, and "no holes" by
//! ray casting through real worldgen terrain meshed at mixed LODs.

use super::*;
use polytope_mesh::{LodRegion, SectionBox, select_regions, skirt_depths};
use polytope_voxel::Voxel;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Instant;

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
                    let d = (0..3).map(|i| (p[i] - c[i]).powi(2)).sum::<f64>().sqrt();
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
            let d = ((0..3).map(|i| (p[i] - c[i]).powi(2)).sum::<f64>().sqrt() - radius).abs();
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
    grid: HashMap<[i32; 3], Vec<u32>>,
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
        let mut grid: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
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
                    let front = tri.skirt || dot(d, n) < 0.0;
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
    base: HashMap<LodRegion, usize>, // terrain vertex count
    skirted: HashMap<(LodRegion, [u32; 6]), MeshData>,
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
            let dist = (0..3).map(|k| (p[k] - cam[k]).powi(2)).sum::<f64>().sqrt();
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

// ---- reports ----

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

#[test]
#[ignore = "report: cargo test -p polytope-bridge --release lod_report -- --ignored --nocapture"]
fn lod_report() {
    // One surface region per level, around the first surface section of the
    // column (4, _, 4) (global section y: world y = 32 * (y - 16) m).
    let sy = (8..24)
        .find(|&y| {
            terrain_section([4, y, 4]).unwrap().representation()
                != polytope_voxel::Representation::Uniform
        })
        .unwrap();
    println!("level | voxel m | region m | triangles | mesh ms (median of 5)");
    for level in 0..=5u8 {
        let size = 1i64 << level;
        let min = [4, sy, 4].map(|v: i64| v.div_euclid(size) * size);
        let r = LodRegion { level, min };
        let mut ms = Vec::new();
        let mut tris = 0;
        for _ in 0..5 {
            let t = Instant::now();
            let m = mesh_region(&r, [[0.0; 3]; 2], terrain_section);
            ms.push(t.elapsed().as_secs_f64() * 1e3);
            tris = m.indices.len() / 3;
        }
        println!(
            "{level} | {} | {} | {tris} | {:.2}",
            r.voxel_size(),
            r.extent(),
            median(ms)
        );
    }
    // A full 1 km view: selection, meshing every leaf, triangle total.
    for cam in [[256.0, 530.0, 256.0], [700.0, 600.0, 300.0]] {
        let t = Instant::now();
        let leaves = select_regions(cam, 1000.0, BASE, &WORLD);
        let sel = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        let (mut tris, mut skirt) = (0usize, 0usize);
        let mut per_level = [0usize; 6];
        for l in &leaves {
            let m = mesh_region(l, skirt_depths(l, &leaves), terrain_section);
            tris += m.indices.len() / 3;
            per_level[usize::from(l.level)] += m.indices.len() / 3;
            skirt += m.indices.len() / 3;
        }
        let _ = skirt;
        println!(
            "camera {cam:?}: {} leaves, selection {sel:.2} ms, meshing all {:.0} ms, {tris} triangles, by level {per_level:?}",
            leaves.len(),
            t.elapsed().as_secs_f64() * 1e3
        );
    }
}
