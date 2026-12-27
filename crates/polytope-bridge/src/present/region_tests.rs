//! Meshing tests on real worldgen terrain (reference v3 descriptor).

use super::*;
use polytope_voxel::SectionIndex;
use polytope_worldgen::density::REFERENCE_STACK;
use polytope_worldgen::{ChunkDescriptor, ChunkId, Generator, ReferenceParams};

fn descriptor(period: i64) -> ChunkDescriptor {
    ChunkDescriptor::new(
        ChunkId(1),
        [0, -512, 0],
        42,
        REFERENCE_STACK,
        ReferenceParams::reference_v3([period, period]).encode(),
    )
    .unwrap()
}

/// The non-uniform sections of 64 scattered columns: what the timing tests
/// call surface sections.
fn surface_sections(g: &Generator, max: usize) -> Vec<Section> {
    let mut out = Vec::new();
    for c in 0..64u8 {
        let (x, z) = ((c * 7) % 32, (c * 13 + 5) % 32);
        for y in 0..32 {
            let s = g.generate(SectionIndex::new(x, y, z).unwrap());
            if s.representation() != polytope_voxel::Representation::Uniform {
                out.push(s);
            }
        }
    }
    out.truncate(max);
    out
}

/// (zero-area triangles, of which two corners coincide in position)
fn zero_area(m: &MeshData) -> (usize, usize) {
    let zero = m
        .indices
        .chunks_exact(3)
        .filter(|t| {
            let t = *t;
            let p = |i: usize| m.positions[t[i] as usize];
            let (a, b) = (p(1), p(0));
            let (b2, c) = ([a[0] - b[0], a[1] - b[1], a[2] - b[2]], p(2));
            let c2 = [c[0] - b[0], c[1] - b[1], c[2] - b[2]];
            let x = [
                b2[1] * c2[2] - b2[2] * c2[1],
                b2[2] * c2[0] - b2[0] * c2[2],
                b2[0] * c2[1] - b2[1] * c2[0],
            ];
            x == [0.0; 3]
        })
        .collect::<Vec<_>>();
    let same = zero
        .iter()
        .filter(|t| {
            (0..3).any(|i| m.positions[t[i] as usize] == m.positions[t[(i + 1) % 3] as usize])
        })
        .count();
    (zero.len(), same)
}

#[test]
#[ignore = "report: cargo test -p polytope-bridge --release zero_area_report -- --ignored --nocapture"]
fn zero_area_report() {
    let g = Generator::new(&descriptor(4096));
    let secs = surface_sections(&g, 200);
    let (mut zero, mut same, mut tris) = (0, 0, 0);
    for s in &secs {
        let m = mesh_section(s);
        let (z, c) = zero_area(&m);
        (zero, same) = (zero + z, same + c);
        tris += m.indices.len() / 3;
    }
    println!(
        "{} sections, {tris} triangles, {zero} zero-area ({same} with coincident corners)",
        secs.len()
    );
}

#[path = "lod_tests.rs"]
mod lod_tests;

// ---- E2: section borders ----

use polytope_mesh::{Field as MeshField, surface_nets_owned};
use polytope_voxel::{LocalPos, MaterialId, Representation, Voxel};
use std::collections::BTreeMap;

/// The smallest period the v3 stack accepts (its 512 m layer): 16 sections.
const PERIOD_SECTIONS: i64 = 16;

/// A box of sections `xs x ys x zs` (global section coordinates; x and z are
/// generated at `rem_euclid(period)`, which is what a neighbour across the
/// world wrap is), indexed `[y][z][x]`.
struct Region {
    n: [usize; 3],
    secs: Vec<Section>,
}

impl Region {
    fn new(xs: std::ops::Range<i64>, ys: std::ops::Range<u8>, zs: std::ops::Range<i64>) -> Self {
        let g = Generator::new(&descriptor(PERIOD_SECTIONS * 32));
        let n = [xs.clone().count(), ys.clone().count(), zs.clone().count()];
        let mut secs = Vec::new();
        for y in ys {
            for z in zs.clone() {
                for x in xs.clone() {
                    let w = |v: i64| v.rem_euclid(PERIOD_SECTIONS) as u8;
                    secs.push(g.generate(SectionIndex::new(w(x), y, w(z)).unwrap()));
                }
            }
        }
        Self { n, secs }
    }

    fn get(&self, p: [i64; 3]) -> Option<&Section> {
        let inside = (0..3).all(|i| (0..self.n[i] as i64).contains(&p[i]));
        inside.then(|| {
            &self.secs[(p[1] as usize * self.n[2] + p[2] as usize) * self.n[0] + p[0] as usize]
        })
    }

    fn at(&self, [x, y, z]: [i64; 3], d: [i8; 3]) -> Option<&Section> {
        self.get([
            x + i64::from(d[0]),
            y + i64::from(d[1]),
            z + i64::from(d[2]),
        ])
    }

    fn all(&self) -> impl Iterator<Item = [i64; 3]> + '_ {
        let n = self.n.map(|v| v as i64);
        (0..n[1]).flat_map(move |y| (0..n[2]).flat_map(move |z| (0..n[0]).map(move |x| [x, y, z])))
    }

    /// Every section meshed with borders, with its region-global offset.
    fn meshes(&self) -> Vec<(MeshData, [f32; 3])> {
        self.all()
            .map(|p| {
                let m = mesh_section_with_borders(self.get(p).unwrap(), |d| self.at(p, d));
                (m, p.map(|v| v as f32 * 32.0))
            })
            .collect()
    }

    /// The same region as one field with a one-sample border of empty: the
    /// whole-field reference the per-section meshes must add up to.
    fn whole(&self) -> MeshData {
        let dims = self.n.map(|v| v * 32 + 2);
        let mut density = vec![0.0f32; dims[0] * dims[1] * dims[2]];
        let mut material = vec![0u16; density.len()];
        for p in self.all() {
            self.get(p)
                .unwrap()
                .for_each_in_box([0; 3], [31; 3], |x, y, z, v| {
                    let at = |o: i64, l: u8| o as usize * 32 + usize::from(l) + 1;
                    let i = at(p[0], x) + dims[0] * (at(p[2], z) + dims[2] * at(p[1], y));
                    density[i] = f32::from(v.density());
                    material[i] = v.material().0;
                });
        }
        surface_nets_owned(
            &MeshField {
                dims,
                density: &density,
                material: &material,
                iso: 128.0,
                hard: crate::present::HARD,
                voxel_size: 1.0,
                origin: [-1.0; 3],
            },
            [1; 3],
            dims.map(|d| d - 1),
        )
    }

    /// Columns with more than one solid run: caves and overhangs, which a
    /// heightfield cannot make.
    fn multi_run_columns(&self) -> usize {
        let [nx, ny, nz] = self.n.map(|v| v * 32);
        let mut runs = vec![(0u8, false); nx * nz]; // (solid runs, last was solid)
        for y in 0..ny {
            for z in 0..nz {
                for x in 0..nx {
                    let s = self
                        .get([x / 32, y / 32, z / 32].map(|v| v as i64))
                        .unwrap();
                    let l = LocalPos::new((x % 32) as u8, (y % 32) as u8, (z % 32) as u8).unwrap();
                    let solid = s.get(l).density() >= 128;
                    let c = &mut runs[x + nx * z];
                    c.0 += u8::from(solid && !c.1);
                    c.1 = solid;
                }
            }
        }
        runs.iter().filter(|c| c.0 > 1).count()
    }
}

type Tri = [u32; 3];

/// Welds vertices closer than `EPS` metres (positions from different
/// sections differ in the last float bits) to one id. One welder serves every
/// mesh being compared, so ids mean the same point in all of them.
#[derive(Default)]
struct Weld {
    cells: BTreeMap<[i64; 3], Vec<u32>>,
    pts: Vec<[f64; 3]>,
}

const EPS: f64 = 2e-4;

impl Weld {
    fn id(&mut self, p: [f64; 3]) -> u32 {
        let c = p.map(|v| (v / 1e-3).floor() as i64);
        for d in 0..27i64 {
            let k = [c[0] + d % 3 - 1, c[1] + d / 3 % 3 - 1, c[2] + d / 9 - 1];
            for &i in self.cells.get(&k).into_iter().flatten() {
                let q = self.pts[i as usize];
                if (0..3).all(|a| (q[a] - p[a]).abs() < EPS) {
                    return i;
                }
            }
        }
        self.pts.push(p);
        let i = self.pts.len() as u32 - 1;
        self.cells.entry(c).or_default().push(i);
        i
    }

    /// Welded triangles, each rotated to start at its smallest vertex, those
    /// that collapse (a repeated vertex) dropped, sorted.
    fn tris(&mut self, parts: &[(MeshData, [f32; 3])]) -> Vec<Tri> {
        let mut out = Vec::new();
        for (m, off) in parts {
            let ids: Vec<u32> = m
                .positions
                .iter()
                .map(|p| self.id(std::array::from_fn(|a| f64::from(p[a]) + f64::from(off[a]))))
                .collect();
            for t in m.indices.chunks_exact(3) {
                let mut tri = [ids[t[0] as usize], ids[t[1] as usize], ids[t[2] as usize]];
                if tri[0] == tri[1] || tri[1] == tri[2] || tri[0] == tri[2] {
                    continue;
                }
                let lo = (0..3).min_by_key(|&i| tri[i]).unwrap();
                tri.rotate_left(lo);
                out.push(tri);
            }
        }
        out.sort();
        out
    }

    /// The edge lies in a low outer face of the region (coordinate <= 0 on an axis).
    fn on_low_face(&self, e: (u32, u32)) -> bool {
        let (a, b) = (self.pts[e.0 as usize], self.pts[e.1 as usize]);
        (0..3).any(|i| a[i] <= EPS && b[i] <= EPS)
    }
}

/// Directed edges with no opposite edge, and the number used twice.
fn open_edges(tris: &[Tri]) -> (Vec<(u32, u32)>, usize) {
    let mut dir: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    for t in tris {
        for i in 0..3 {
            *dir.entry((t[i], t[(i + 1) % 3])).or_default() += 1;
        }
    }
    let twice = dir.values().filter(|&&n| n > 1).count();
    let open = dir
        .keys()
        .filter(|&&(a, b)| !dir.contains_key(&(b, a)))
        .copied()
        .collect();
    (open, twice)
}

/// The crack and overlap checks, plus exact equality with the whole-field mesh.
fn assert_seamless(r: &Region) {
    let mixed = r
        .secs
        .iter()
        .filter(|s| s.representation() != Representation::Uniform)
        .count();
    let overhangs = r.multi_run_columns();
    println!(
        "{mixed} of {} sections non-uniform; {overhangs} cave/overhang columns",
        r.secs.len()
    );
    assert!(mixed >= r.secs.len() / 2, "region should be mostly surface");
    assert!(overhangs > 0, "region has no cave or overhang column");

    let mut w = Weld::default();
    let got = w.tris(&r.meshes());
    let want = w.tris(&[(r.whole(), [0.0; 3])]);
    assert!(got.len() > 10_000);
    // The union of the per-section meshes is the whole-field mesh.
    assert_eq!(got.len(), want.len());
    assert!(
        got == want,
        "union of section meshes differs from whole-field mesh"
    );

    // No overlap: no triangle emitted twice, by one section or two. (A
    // directed edge can still repeat where welding merges the coincident
    // corners of a zero-area quad; the whole-field mesh has the same ones.)
    assert!(got.windows(2).all(|w| w[0] != w[1]), "duplicate triangle");
    let (open, twice) = open_edges(&got);
    println!("{twice} directed edges repeat after welding");
    // No cracks: the only open edges are on the low outer faces, whose owners
    // would be the sections outside the region.
    let stray: Vec<_> = open.iter().filter(|&&e| !w.on_low_face(e)).collect();
    assert!(
        stray.is_empty(),
        "{} crack edges, e.g. {:?}",
        stray.len(),
        stray.first()
    );
    println!(
        "{} triangles, {} open edges, all on low outer faces",
        got.len(),
        open.len()
    );
}

#[test]
fn per_section_meshes_add_up_to_the_whole_field_mesh() {
    assert_seamless(&Region::new(0..4, 14..17, 0..4));
}

/// The world wrap seam: sections 14 and 15 meet sections generated at
/// `x mod 16` (0 and 1), as a neighbour across the wrap is. Their voxels are
/// those of sections 16 and 17 of the generator, which is the period.
#[test]
fn wrap_seam_is_crack_free() {
    let r = Region::new(14..18, 14..17, 0..4);
    assert_seamless(&r);
    let g = Generator::new(&descriptor(PERIOD_SECTIONS * 32));
    for (i, x) in [(2, 16u8), (3, 17)] {
        let beyond = g.generate(SectionIndex::new(x, 15, 1).unwrap());
        let wrapped = r.get([i, 1, 1]).unwrap();
        let (mut a, mut b) = (Vec::new(), Vec::new());
        beyond.for_each_in_box([0; 3], [31; 3], |x, y, z, v| a.push((x, y, z, v)));
        wrapped.for_each_in_box([0; 3], [31; 3], |x, y, z, v| b.push((x, y, z, v)));
        assert!(a == b, "section {x} is not section {}", x - 16);
    }
}

/// The border is what closes the seams: meshed without neighbours, every
/// section opens up where its neighbours should be.
#[test]
fn borders_matter() {
    let r = Region::new(0..3, 15..17, 0..3);
    let alone: Vec<_> = r
        .all()
        .map(|p| {
            let m = mesh_section_with_borders(r.get(p).unwrap(), |_| None);
            (m, p.map(|v| v as f32 * 32.0))
        })
        .collect();
    let mut w = Weld::default();
    let (open_alone, _) = open_edges(&w.tris(&alone));
    let (open_with, _) = open_edges(&w.tris(&r.meshes()));
    assert!(open_alone.len() > open_with.len());
    assert!(open_with.iter().all(|&e| w.on_low_face(e)));
}

fn uniform(density: u8) -> Section {
    Section::uniform(Voxel::new(MaterialId(1), density).unwrap())
}

#[test]
fn missing_neighbours_read_as_empty() {
    let solid = uniform(255);
    let empty = uniform(0);
    let alone = mesh_section_with_borders(&solid, |_| None);
    assert!(alone == mesh_section_with_borders(&solid, |_| Some(&empty)));
    // Walls against the empty border on the three high sides: a 32x32 grid of
    // quads on each. The low sides' quads belong to the missing neighbours.
    assert_eq!(alone.indices.len() / 3, 3 * 2 * 32 * 32);
    assert!(
        alone
            .positions
            .iter()
            .all(|p| p.iter().all(|c| (-1.0..=32.0).contains(c)))
    );
    assert!(
        mesh_section_with_borders(&empty, |_| Some(&empty))
            .indices
            .is_empty()
    );
}

#[test]
fn neighbours_are_asked_for_once_and_never_the_unused_corner() {
    let seen = std::cell::RefCell::new(Vec::new());
    let s = uniform(0);
    let _ = mesh_section_with_borders(&s, |d| {
        seen.borrow_mut().push(d);
        None
    });
    let mut v = seen.into_inner();
    assert_eq!(v.len(), 25);
    v.sort();
    v.dedup();
    assert_eq!(v.len(), 25);
    assert!(!v.contains(&[-1, -1, -1]) && !v.contains(&[0, 0, 0]));
}

/// Every triangle of the border-less `mesh_section` is in the bordered mesh:
/// the border only adds the quads on the section's faces.
#[test]
fn border_only_adds_geometry() {
    let r = Region::new(0..3, 15..17, 0..3);
    let s = r.get([1, 0, 1]).unwrap();
    let mut w = Weld::default();
    let plain = w.tris(&[(mesh_section(s), [0.0; 3])]);
    let bordered = mesh_section_with_borders(s, |d| r.at([1, 0, 1], d));
    let bordered = w.tris(&[(bordered, [0.0; 3])]);
    assert!(!plain.is_empty() && bordered.len() > plain.len());
    assert!(plain.iter().all(|t| bordered.binary_search(t).is_ok()));
}

// ---- E2 follow-up: synthetic corners ----

/// A synthetic region from a per-voxel density function of region voxel
/// coordinates (material 1 where solid).
fn synthetic(n: [usize; 3], f: impl Fn([usize; 3]) -> u8) -> Region {
    let mut secs = Vec::new();
    for sy in 0..n[1] {
        for sz in 0..n[2] {
            for sx in 0..n[0] {
                let mut s = Section::uniform(Voxel::EMPTY);
                for i in 0..SECTION_VOLUME {
                    let l = LocalPos::from_index(i).unwrap();
                    let v = f([
                        sx * 32 + usize::from(l.x()),
                        sy * 32 + usize::from(l.y()),
                        sz * 32 + usize::from(l.z()),
                    ]);
                    if v != 0 {
                        s.set(l, Voxel::new(MaterialId(1), v).unwrap());
                    }
                }
                secs.push(s);
            }
        }
    }
    Region { n, secs }
}

fn assert_union_is_whole(r: &Region) {
    let mut w = Weld::default();
    let got = w.tris(&r.meshes());
    let want = w.tris(&[(r.whole(), [0.0; 3])]);
    assert!(!want.is_empty());
    assert!(
        got == want,
        "union of section meshes differs from whole-field mesh"
    );
}

/// Blocks of 0 or 255 aligned to the section grid (and to 4 m inside it), so
/// mixed cells sit on every section corner, edge and face.
#[test]
fn random_blocks_union_is_whole() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut bits = Vec::new();
    for _ in 0..16 * 16 * 16 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        bits.push(seed >> 63 == 1);
    }
    let r = synthetic([2, 2, 2], |p| {
        let b = p.map(|v| v / 4);
        if bits[b[0] + 16 * (b[2] + 16 * b[1])] {
            255
        } else {
            0
        }
    });
    assert_union_is_whole(&r);
}

/// Only the corner neighbour [1,1,1] of section [0,0,0] differs between the
/// two worlds, and it is the only thing separating them at the corner: the
/// far corner sample (33,33,33) of that section's field must be read.
#[test]
fn corner_neighbour_sample_matters() {
    // Solid in sections [1,0,0] and [1,1,1]: the cell at the section-0 corner
    // has solid corners (33,32,32) and (33,33,33) only.
    let solid = |p: [usize; 3]| {
        let s = p.map(|v| v / 32);
        if s == [1, 0, 0] || s == [1, 1, 1] {
            255
        } else {
            0
        }
    };
    assert_union_is_whole(&synthetic([2, 2, 2], solid));
    // Same, with the corner neighbour as the only solid block.
    let only = |p: [usize; 3]| {
        if p.map(|v| v / 32) == [1, 1, 1] {
            255
        } else {
            0
        }
    };
    assert_union_is_whole(&synthetic([2, 2, 2], only));
    // And partial density in the corner block moves the vertex, not just flips it.
    let soft = |p: [usize; 3]| match p.map(|v| v / 32) {
        [1, 0, 0] => 255,
        [1, 1, 1] => 200,
        _ => 0,
    };
    assert_union_is_whole(&synthetic([2, 2, 2], soft));
}
