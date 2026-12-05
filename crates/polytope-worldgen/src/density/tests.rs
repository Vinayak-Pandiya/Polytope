//! Density pipeline tests: the quantization boundary, params, the uniform
//! classification, interpolation continuity, order independence and golden
//! section hashes. Under the same strict-`f64` policy as the code.

use super::{
    DENSITY_LATTICE_M, Deposits, Generator, HEIGHT_LATTICE_M, Layer, ParamsError, REFERENCE_STACK,
    ReferenceParams, STONE, Stages, quantize, round_half_even, voxel_from_field,
};
use crate::descriptor::{ChunkDescriptor, ChunkId};
use crate::generate_section;
use crate::noise::Fractal;

use polytope_rng::{Purpose, SimRng};
use polytope_voxel::{LocalPos, Representation, Section, SectionIndex, Voxel, section_leaf_hash};
use std::vec::Vec;

mod c5;
mod c6;
mod c7;

const SEED: u64 = 0x504F_4C59_544F_5045;
/// A 4 x 4 chunk world.
const P: i64 = 4 * 1024;

fn descriptor_at(id: u64, origin: [i64; 3]) -> ChunkDescriptor {
    let params = ReferenceParams::reference([P, P]).encode();
    ChunkDescriptor::new(ChunkId(id), origin, SEED, REFERENCE_STACK, params).unwrap()
}

/// [`descriptor_at`] with the C5 stages (params v2).
fn descriptor_v2_at(id: u64, origin: [i64; 3]) -> ChunkDescriptor {
    let params = ReferenceParams::reference_v2([P, P]).encode();
    ChunkDescriptor::new(ChunkId(id), origin, SEED, REFERENCE_STACK, params).unwrap()
}

/// [`descriptor`] with the C5 stages.
fn descriptor_v2() -> ChunkDescriptor {
    descriptor_v2_at(8, [0, -512, 0])
}

/// [`descriptor_at`] with the C6 deposits (params v3).
fn descriptor_v3_at(id: u64, origin: [i64; 3]) -> ChunkDescriptor {
    let params = ReferenceParams::reference_v3([P, P]).encode();
    ChunkDescriptor::new(ChunkId(id), origin, SEED, REFERENCE_STACK, params).unwrap()
}

/// [`descriptor_v2`] with deposits.
fn descriptor_v3() -> ChunkDescriptor {
    descriptor_v3_at(8, [0, -512, 0])
}

/// The chunk whose noise-space origin is `(0, -512, 0)`: sections `y = 0..32`
/// cover `-512..512`, the hills sit around `y = 16`.
fn descriptor() -> ChunkDescriptor {
    descriptor_at(7, [0, -512, 0])
}

fn idx(x: u8, y: u8, z: u8) -> SectionIndex {
    SectionIndex::new(x, y, z).unwrap()
}

fn bytes(mut s: Section) -> Vec<u8> {
    s.canonical().to_vec()
}

#[test]
fn round_half_even_ties_go_to_even() {
    for (x, want) in [
        (0.5, 0),
        (1.5, 2),
        (2.5, 2),
        (3.5, 4),
        (126.5, 126),
        (127.5, 128),
        (128.5, 128),
        (253.5, 254),
        (254.5, 254),
    ] {
        assert_eq!(round_half_even(x), want, "{x}");
    }
    // Next to a tie, the nearest integer.
    let below = f64::from_bits(127.5f64.to_bits() - 1);
    let above = f64::from_bits(127.5f64.to_bits() + 1);
    assert_eq!(round_half_even(below), 127);
    assert_eq!(round_half_even(above), 128);
    let below = f64::from_bits(2.5f64.to_bits() - 1);
    let above = f64::from_bits(2.5f64.to_bits() + 1);
    assert_eq!((round_half_even(below), round_half_even(above)), (2, 3));
    for (x, want) in [(0.0, 0), (0.49, 0), (0.51, 1), (254.9, 255), (255.0, 255)] {
        assert_eq!(round_half_even(x), want, "{x}");
    }
}

#[test]
fn quantize_clamps_and_puts_the_surface_on_128() {
    // The surface v = 0 is the exact tie 127.5, which goes to 128.
    assert_eq!(quantize(0.0), 128);
    assert_eq!(quantize(-0.0), 128);
    assert_eq!(quantize(1.0), 255);
    assert_eq!(quantize(-1.0), 0);
    // Stack overshoot by a few ulp, and far beyond: clamped.
    for v in [
        1.0 + 7.0 * f64::EPSILON,
        1.000_001,
        2.0,
        1e300,
        f64::INFINITY,
    ] {
        assert_eq!(quantize(v), 255, "{v}");
        assert_eq!(quantize(-v), 0, "{v}");
    }
    assert_eq!(quantize(f64::NAN), 0);
    // The material threshold: density 128 and up is solid.
    assert_eq!(
        voxel_from_field(0.0, 4.0, || STONE),
        Voxel::new(STONE, 128).unwrap()
    );
    assert_eq!(voxel_from_field(-1e-3, 4.0, || STONE), Voxel::EMPTY);
    assert_eq!(
        voxel_from_field(4.0, 4.0, || STONE),
        Voxel::new(STONE, 255).unwrap()
    );
    assert_eq!(voxel_from_field(-4.0, 4.0, || STONE), Voxel::EMPTY);
}

#[test]
fn quantize_is_monotone() {
    let mut prev = 0;
    for i in -2100..=2100 {
        let q = quantize(i as f64 / 2000.0);
        assert!(q >= prev, "not monotone at {i}");
        prev = q;
    }
    assert_eq!(prev, 255);
    // And through a dense run of adjacent floats around the surface.
    let mut prev = quantize(-1e-12);
    let mut x = -1e-12;
    for _ in 0..10_000 {
        x += 1e-16;
        let q = quantize(x);
        assert!(q >= prev);
        prev = q;
    }
}

#[test]
fn params_round_trip_and_refuse_invalid() {
    let p = ReferenceParams::reference([P, 2 * P]);
    let enc = p.encode();
    assert_eq!(enc.len(), 101);
    assert_eq!(ReferenceParams::decode(&enc), Ok(p));

    let bad = |f: fn(&mut ReferenceParams)| {
        let mut q = ReferenceParams::reference([P, P]);
        f(&mut q);
        ReferenceParams::decode(&q.encode())
    };
    // 8 octaves from 512 m end at 4 m, finer than twice the 4 m lattice.
    assert_eq!(
        bad(|q| q.height.octaves = 8),
        Err(ParamsError::OctavesTooFine { layer: 0 })
    );
    assert_eq!(
        bad(|q| q.perturb.octaves = 4),
        Err(ParamsError::OctavesTooFine { layer: 1 })
    );
    assert_eq!(
        bad(|q| q.period_m = [1028, 1024]),
        Err(ParamsError::PeriodNotWholeCells)
    );
    assert!(matches!(
        bad(|q| q.height.gain = f64::NAN),
        Err(ParamsError::Stack { layer: 0, .. })
    ));
    assert!(matches!(
        bad(|q| q.perturb.octaves = 0),
        Err(ParamsError::Stack { layer: 1, .. })
    ));
    assert_eq!(
        bad(|q| q.height.octaves = 200),
        Err(ParamsError::OctavesOutOfRange)
    );
    assert_eq!(
        bad(|q| q.transition_m = 0),
        Err(ParamsError::TransitionOutOfRange)
    );
    assert_eq!(
        bad(|q| q.transition_m = 257),
        Err(ParamsError::TransitionOutOfRange)
    );
    assert_eq!(
        bad(|q| q.perturb.amplitude_m = -1),
        Err(ParamsError::HeightOutOfRange)
    );
    assert_eq!(bad(|q| q.base_m = 2049), Err(ParamsError::HeightOutOfRange));
    assert_eq!(
        bad(|q| q.height = Layer {
            amplitude_m: 2049,
            ..q.height
        }),
        Err(ParamsError::HeightOutOfRange)
    );

    let mut e = enc.clone();
    e[0] = 4;
    assert_eq!(
        ReferenceParams::decode(&e),
        Err(ParamsError::UnknownVersion(4))
    );
    // A v1 body under the v2 version byte is the wrong length.
    let mut e = enc.clone();
    e[0] = 2;
    assert_eq!(ReferenceParams::decode(&e), Err(ParamsError::BadLength));
    let mut e = enc.clone();
    e[25] = 9;
    assert_eq!(
        ReferenceParams::decode(&e),
        Err(ParamsError::UnknownFractal(9))
    );
    assert_eq!(
        ReferenceParams::decode(&enc[..100]),
        Err(ParamsError::BadLength)
    );
    let mut e = enc.clone();
    e.push(0);
    assert_eq!(ReferenceParams::decode(&e), Err(ParamsError::BadLength));
    assert_eq!(ReferenceParams::decode(&[]), Err(ParamsError::BadLength));
    // Gain -0.0: a different bit pattern from 0.0, and refused (gain > 0).
    assert!(bad(|q| q.height.gain = -0.0).is_err());
}

/// Deterministic test randomness: Bulk rolls on a counter.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 += 1;
        SimRng::roll(SEED, self.0, 0, Purpose::bulk(0x4449_4345))
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next().rem_euclid(n)
    }

    fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[self.below(xs.len() as u64) as usize]
    }

    /// An amplitude: half the time a small one (where the bound is easiest
    /// to reach, so an off-by-a-metre margin shows), else up to the limit.
    fn amplitude(&mut self) -> i64 {
        if self.below(2) == 0 {
            self.pick(&[0, 1, 1, 2, 2, 3, 4, 6, 8, 16])
        } else {
            let any = 1 + self.below(2048) as i64;
            self.pick(&[any, any, 2048])
        }
    }

    /// A valid layer on a lattice of `spacing` metres for period `P`.
    fn layer(&mut self, spacing: i64) -> Layer {
        // Wavelength 2^k up to P = 2^12, finest octave >= 2 * spacing.
        let min_k = u64::from((2 * spacing).trailing_zeros());
        let k = min_k + self.below(13 - min_k);
        let max_octaves = k - min_k + 1;
        Layer {
            fractal: self.pick(&[Fractal::Fbm, Fractal::Ridged]),
            octaves: 1 + self.below(max_octaves) as u8,
            wavelength_m: 1 << k,
            lacunarity: 2,
            gain: self.pick(&[0.5, 0.35, 0.8]),
            amplitude_m: self.amplitude(),
        }
    }

    fn params(&mut self) -> ReferenceParams {
        let mut p = ReferenceParams::reference([P, self.pick(&[P, 2 * P])]);
        p.base_m = self.below(4097) as i64 - 2048;
        p.height = self.layer(HEIGHT_LATTICE_M);
        p.perturb = self.layer(DENSITY_LATTICE_M);
        let any = 1 + self.below(256) as i64;
        p.transition_m = self.pick(&[1, 1, 2, 3, 4, 8, any, 256]);
        // Half v1, half v2 with every stage-2..4 field random.
        if self.below(2) == 0 {
            let ramp = 1 + self.below(2048) as i64;
            p.stages = Some(Stages {
                overhang: self.layer(DENSITY_LATTICE_M),
                warp: self.layer(DENSITY_LATTICE_M),
                cave: self.layer(DENSITY_LATTICE_M),
                cave_threshold: self.below(256) as i64,
                cave_roof_m: self.amplitude() * self.pick(&[1, -1]),
                cave_ramp_m: self.pick(&[1, 4, 16, ramp]),
                cave_bottom_m: self.amplitude(),
                strata: self.layer(HEIGHT_LATTICE_M),
                topsoil_m: self.amplitude(),
                deep_level_m: self.below(4097) as i64 - 2048,
                deposits: None,
            });
            // Half of those v3: deposits, often in every cell.
            if self.below(2) == 0 {
                let mut noise = self.layer(DENSITY_LATTICE_M);
                noise.amplitude_m = self.pick(&[0, 1, 3, 6, 15]);
                let lo = 1 + self.below(15) as i64;
                let hi = lo + self.below((16 - lo) as u64) as i64;
                let any = self.below(257) as i64;
                if let Some(s) = p.stages.as_mut() {
                    s.deposits = Some(Deposits {
                        noise,
                        chance: self.pick(&[256, 256, 128, any]),
                        radius_min_m: lo,
                        radius_max_m: hi,
                    });
                }
            }
        }
        p
    }
}

/// `floor(x)` for the test's edge arithmetic (`as` casts and comparison).
fn floor(x: f64) -> i64 {
    let t = x as i64;
    if (t as f64) > x { t - 1 } else { t }
}

/// Origins the sweep cycles through: odd and lattice-misaligned, a chunk
/// straddling the world seam at `x = P` (and `z = 2P`, the larger period),
/// and the `+-2^32` limit.
const ORIGINS: [[i64; 3]; 5] = [
    [3, -509, -7],
    [P - 509, -512, 2 * P - 333],
    [(1 << 32) - 1021, 17, -(1 << 32) + 5],
    [-(1 << 32), -(1 << 32), 1 << 32],
    [-1001, 999, 77],
];

/// Classified and brute-force sections, counted.
#[derive(Default)]
struct Tally {
    air: u32,
    solid: u32,
    checked: u32,
}

/// The classification decides cost, never content: for every section it
/// classifies, generation without classification (the lattice path, itself
/// pinned to the per-voxel pipeline by `fast_path_is_the_pipeline`) gives
/// exactly that uniform section.
///
/// Sections are put on both sides of each classification edge, from the
/// test's own statement of the bounds (not the code's): at the edge, one to
/// three metres either side, and a quarter, half and whole margin into the
/// unclassified side, where a margin that is too small first misclassifies
/// (halved: half a margin in; off by a metre: one in; no transition term:
/// at the solid edge).
fn check_classification(descriptors: u64, columns: u64) -> Tally {
    let mut dice = Dice(descriptors);
    let mut tally = Tally::default();
    for n in 0..descriptors {
        let params = dice.params();
        let origin = ORIGINS[n.rem_euclid(ORIGINS.len() as u64) as usize];
        let d = ChunkDescriptor::new(
            ChunkId(n),
            origin,
            dice.next(),
            REFERENCE_STACK,
            params.encode(),
        )
        .unwrap();
        let g = Generator::new(&d);
        for c in 0..columns {
            // For the seam chunk, section x 15 spans x = P - 29 ..= P + 2 and
            // section z 10 spans z = 2P - 13 ..= 2P + 18: both straddle it.
            let (sx, sz) = if c == 0 {
                (15 + dice.below(2) as i64, 10)
            } else {
                (dice.below(32) as i64, dice.below(32) as i64)
            };
            // Off-grid in x and/or z (a section spanning two deposit cells
            // on that axis, `touching`'s general case): a quarter each way,
            // the rest cell-aligned. The seam chunk stays aligned.
            let mode = if c == 0 { 0 } else { dice.below(4) };
            let ex = if mode & 1 != 0 {
                1 + dice.below(31) as i64
            } else {
                0
            };
            let ez = if mode & 2 != 0 {
                1 + dice.below(31) as i64
            } else {
                0
            };
            let (x0, z0) = (origin[0] + 32 * sx + ex, origin[2] + 32 * sz + ez);
            let column = g.column_at(x0, z0);
            // The 3D term's bound: perturbation plus overhang (caves only
            // ever lower the field).
            let m =
                params.perturb.amplitude_m + params.stages.map_or(0, |s| s.overhang.amplitude_m);
            let t = params.transition_m;
            let slack = 1.0 / 1024.0;
            // Smallest y0 the bounds prove all air: max + m < y0.
            let air = floor(column.height.max + m as f64 + slack) + 1;
            // Largest y0 the bounds prove all solid: min - m >= y0 + 31 + t,
            // and, with caves on, every 3D node (top row below y0 + 39) at
            // least the cave bottom deep.
            let mut solid = floor(column.height.min - m as f64 - slack - t as f64) - 31;
            if let Some(s) = params.stages.filter(|s| s.cave.amplitude_m > 0) {
                let caves = floor(column.node_min - s.cave_bottom_m as f64 - m as f64 - 1.0) - 39;
                if caves < solid {
                    solid = caves;
                }
            }
            let mut offsets = std::vec![-3, -2, -1, 0, 1, 2, 3, m / 4, m / 2, m / 2 + 1, m];
            offsets.extend([m / 2 - 1, m + 1, -m / 2]);
            let mut ys: Vec<i64> = Vec::new();
            // Stage 4's no-dirt edge: largest y0 whose pre-cave field bound
            // (h_min - m - slack - y_max) is at least topsoil + s_max, and the
            // deep boundary's edges (y_max < db_min, y_min >= db_max).
            let mut edges = std::vec![air, solid];
            if let Some(s) = params.stages {
                let top = s.topsoil_m as f64 + column.s.max;
                edges.push(floor(column.height.min - m as f64 - slack - top) - 31);
                edges.push(floor(column.db.min) - 32);
                edges.push(floor(column.db.max) + 1);
            }
            for off in offsets {
                ys.push(air - off);
                for &e in &edges[1..] {
                    ys.push(e + off);
                }
            }
            // And a few anywhere in the band between, where the node-range
            // classification (test 2) decides.
            let band = (air - solid + 64) as u64;
            for _ in 0..4 {
                ys.push(solid - 32 + dice.below(band) as i64);
            }
            for y0 in ys {
                let o = [x0, y0, z0];
                tally.checked += 1;
                match g.classify_static(y0, &column) {
                    Some(Voxel::EMPTY) => tally.air += 1,
                    Some(_) => tally.solid += 1,
                    None => {}
                }
                assert_eq!(
                    bytes(g.section_at(o, &column, true)),
                    bytes(g.section_at(o, &column, false)),
                    "descriptor {n} {params:?} origin {o:?}"
                );
            }
        }
    }
    std::println!(
        "classified air {}, solid {}, checked {}",
        tally.air,
        tally.solid,
        tally.checked
    );
    tally
}

/// The debug-build size of the sweep below.
#[test]
fn classification_is_exact() {
    let t = check_classification(6, 2);
    assert!(t.air > 0 && t.solid > 0);
}

/// The full sweep: many descriptors, amplitudes to the limits, transitions
/// 1..=256, fBm and ridged, the origins in [`ORIGINS`].
#[test]
#[cfg_attr(debug_assertions, ignore = "release only: thousands of sections")]
fn classification_is_exact_sweep() {
    let t = check_classification(160, 2);
    assert!(t.air > 100 && t.solid > 100);
}

/// The static cave test's top node row is the section's highest: one row
/// above its last voxel row (`caves_absent`'s `+ 1`). Full-weight caves
/// (threshold 0, ramp 1, amplitude 2048) and no 3D surface term, so the
/// least height node's pre-cave depth is exact, and sections from two metres
/// past the test's own cave edge to a whole node row (8 m) before it: a
/// test one row short claims caves absent for the sections whose top node
/// row is in a cave, and settles them solid. C5 follow-up: the sweep above
/// left that mutation alive.
#[test]
fn cave_reach_includes_the_top_node_row() {
    let mut dice = Dice(0xCAFE);
    let mut caved = 0;
    for n in 0..6u64 {
        let mut p = ReferenceParams::reference_v2([P, P]);
        p.perturb.amplitude_m = 0;
        let Some(s) = p.stages.as_mut() else {
            unreachable!()
        };
        s.overhang.amplitude_m = 0;
        s.cave.amplitude_m = 2048;
        s.cave_threshold = 0;
        s.cave_ramp_m = 1;
        s.cave_roof_m = 0;
        s.cave_bottom_m = 24 + dice.below(577) as i64;
        let bottom = s.cave_bottom_m;
        let origin = ORIGINS[n.rem_euclid(ORIGINS.len() as u64) as usize];
        let d = ChunkDescriptor::new(ChunkId(n), origin, dice.next(), REFERENCE_STACK, p.encode())
            .unwrap();
        let g = Generator::new(&d);
        for _ in 0..4 {
            let (x0, z0) = (
                origin[0] + 32 * dice.below(32) as i64,
                origin[2] + 32 * dice.below(32) as i64,
            );
            let column = g.column_at(x0, z0);
            // Largest y0 whose every 3D node (top row below y0 + 39) is at
            // least the cave bottom deep, from the test's own statement.
            let edge = floor(column.node_min - bottom as f64 - 1.0) - 39;
            for y0 in edge - 2..=edge + 9 {
                let o = [x0, y0, z0];
                let fast = bytes(g.section_at(o, &column, true));
                let slow = bytes(g.section_at(o, &column, false));
                assert_eq!(fast, slow, "descriptor {n} origin {o:?} edge {edge}");
                caved += usize::from(y0 > edge && slow.len() > 8);
            }
        }
    }
    // The band past the edge really holds caves (non-uniform sections).
    std::println!("non-uniform sections past the edge: {caved}");
    assert!(caved > 10);
}

/// The cached, lattice-walking fast path equals the pipeline evaluated
/// directly at each position, bit for bit, including every voxel on the six
/// faces of a section (where its neighbours' values meet it). Lattice-aligned
/// and misaligned origins, the seam-straddling chunk, and `+-2^32`.
#[test]
fn fast_path_is_the_pipeline() {
    let mut cases = std::vec![
        (
            descriptor(),
            [(0, 16, 0), (31, 15, 31), (9, 16, 22), (17, 17, 4)]
        ),
        // v2: surface, overhang band, cave band, deep strata.
        (
            descriptor_v2(),
            [(5, 16, 5), (6, 15, 6), (5, 12, 7), (4, 10, 4)]
        ),
    ];
    for (n, origin) in ORIGINS.into_iter().enumerate() {
        // The v2 stages at every origin too, a section each (debug cost).
        let sy = match -origin[1] / 32 {
            s if s < 0 => 0,
            s if s > 31 => 31,
            s => s as u8,
        };
        check_fast_path(&descriptor_v2_at(n as u64, origin), &[(15, sy, 10)]);
    }
    for (n, origin) in ORIGINS.into_iter().enumerate() {
        // Sections through the surface (near noise-space y = 0) where the
        // origin allows; above it otherwise.
        let sy = match -origin[1] / 32 {
            s if s < 0 => 0,
            s if s > 31 => 31,
            s => s as u8,
        };
        cases.push((
            descriptor_at(n as u64, origin),
            [
                (15, sy, 31),
                (16, sy, 0),
                (0, sy.saturating_sub(1), 9),
                (31, sy, 31),
            ],
        ));
    }
    for (d, sections) in cases {
        check_fast_path(&d, &sections);
    }
}

fn check_fast_path(d: &ChunkDescriptor, sections: &[(u8, u8, u8)]) {
    let g = Generator::new(d);
    let [ox, oy, oz] = d.gen_origin();
    for &(sx, sy, sz) in sections {
        let s = g.generate(idx(sx, sy, sz));
        let check = |lx: u8, ly: u8, lz: u8| {
            let want = g.voxel_at(
                ox + 32 * i64::from(sx) + i64::from(lx),
                oy + 32 * i64::from(sy) + i64::from(ly),
                oz + 32 * i64::from(sz) + i64::from(lz),
            );
            assert_eq!(
                s.get(LocalPos::new(lx, ly, lz).unwrap()),
                want,
                "{sx} {sy} {sz} / {lx} {ly} {lz}"
            );
        };
        for a in 0..32 {
            for b in (0..32).step_by(3) {
                for face in [0, 31] {
                    check(face, a, b);
                    check(a, face, b);
                    check(a, b, face);
                }
            }
        }
        for n in (0..32 * 32 * 32).step_by(97) {
            let n: i32 = n;
            let (x, z) = (n.rem_euclid(32), n.div_euclid(32).rem_euclid(32));
            check(x as u8, (n / 1024) as u8, z as u8);
        }
    }
}

/// Same descriptor + index gives the same bytes whatever order sections are
/// generated in and whether the column cache is warm or cold. Both params
/// versions: every stage is a pure function of position and descriptor.
#[test]
fn order_independent() {
    order_independent_for(&descriptor());
    order_independent_for(&descriptor_v2());
    order_independent_for(&descriptor_v3());
}

fn order_independent_for(d: &ChunkDescriptor) {
    let d = d.clone();
    let mut indices: Vec<SectionIndex> = Vec::new();
    for sx in [0, 1, 30, 31] {
        for sz in [0, 2, 31] {
            for sy in [0, 14, 15, 16, 17, 18, 31] {
                indices.push(idx(sx, sy, sz));
            }
        }
    }
    let warm = Generator::new(&d);
    let forward: Vec<Vec<u8>> = indices.iter().map(|&i| bytes(warm.generate(i))).collect();
    // A deterministic shuffle (Fisher-Yates on Bulk rolls), fresh generator.
    let mut order: Vec<usize> = (0..indices.len()).collect();
    for k in (1..order.len()).rev() {
        let r = SimRng::roll(SEED, k as u64, 0, Purpose::bulk(0x5348_5546));
        order.swap(k, r.rem_euclid(k as u64 + 1) as usize);
    }
    let shuffled = Generator::new(&d);
    for &k in &order {
        assert_eq!(bytes(shuffled.generate(indices[k])), forward[k]);
        // Cold: a generator per section, through the public entry point.
        assert_eq!(bytes(generate_section(&d, indices[k])), forward[k]);
    }
    // Warm cache, second pass, reverse order.
    for k in (0..indices.len()).rev() {
        assert_eq!(bytes(warm.generate(indices[k])), forward[k]);
    }
}

/// The world wraps: positions `P` apart give the same field to the bit, a
/// chunk whose origin is a whole period away generates the same sections, and
/// the field is continuous across the seam (no jump larger than anywhere
/// else).
#[test]
fn wraps_across_the_world_seam() {
    for g in [
        Generator::new(&descriptor()),
        Generator::new(&descriptor_v2()),
        Generator::new(&descriptor_v3()),
    ] {
        for (x, z) in [(0, 0), (P - 1, 5), (3, P - 1), (P - 2, P - 3), (1234, 777)] {
            for y in [-90, -20, -3, 0, 4, 17] {
                let a = g.field_at(x, y, z);
                for (dx, dz) in [(P, 0), (0, P), (-P, -P), (3 * P, 0)] {
                    assert_eq!(a.to_bits(), g.field_at(x + dx, y, z + dz).to_bits());
                    assert_eq!(g.voxel_at(x, y, z), g.voxel_at(x + dx, y, z + dz));
                }
            }
        }
    }
    for (base, at) in [
        (
            descriptor(),
            descriptor_at as fn(u64, [i64; 3]) -> ChunkDescriptor,
        ),
        (descriptor_v2(), descriptor_v2_at),
        (descriptor_v3(), descriptor_v3_at),
    ] {
        let east = at(1, [P, -512, 0]);
        let west = at(2, [0, -512, -P]);
        for i in [idx(0, 16, 0), idx(31, 15, 7), idx(4, 17, 31), idx(9, 12, 9)] {
            let want = bytes(generate_section(&base, i));
            assert_eq!(bytes(generate_section(&east, i)), want);
            assert_eq!(bytes(generate_section(&west, i)), want);
        }
    }
    let g = Generator::new(&descriptor());
    // Continuity: the step across x = P - 1 | P is no larger than the largest
    // step between interior neighbours on the same rows.
    let (mut seam, mut interior) = (0.0, 0.0);
    for z in (0..64).step_by(3) {
        for y in -40..40 {
            let step = |x: i64| abs(g.field_at(x + 1, y, z) - g.field_at(x, y, z));
            let s = step(P - 1);
            if s > seam {
                seam = s;
            }
            for x in [P - 3, P - 2, P, P + 1, 100, 101] {
                let s = step(x);
                if s > interior {
                    interior = s;
                }
            }
        }
    }
    std::println!("max step: seam {seam}, interior {interior}");
    assert!(seam <= 2.0 * interior && seam < 8.0);
}

/// Bilinear and trilinear interpolation are continuous across lattice cells
/// and section borders: a unit step never jumps by more than the field's
/// slope allows, including from local 31 of one section to local 0 of the
/// next and across every lattice line.
#[test]
fn interpolation_is_continuous_across_section_borders() {
    let d = descriptor();
    let g = Generator::new(&d);
    let mut worst: f64 = 0.0;
    for z in [0, 31, 32, 33, 95, 96] {
        for y in [-8, -1, 0, 1, 31, 32] {
            for x in 0..200 {
                let s = abs(g.field_at(x + 1, y, z) - g.field_at(x, y, z));
                let t = abs(g.field_at(z, y, x + 1) - g.field_at(z, y, x));
                let u = abs(g.field_at(x, y + 1, z) - g.field_at(x, y, z));
                for v in [s, t, u] {
                    if v > worst {
                        worst = v;
                    }
                }
            }
        }
    }
    std::println!("worst unit step {worst} m");
    // Vertical steps are 1 m plus perturbation; horizontal ones the slope.
    assert!(worst < 4.0);
    // Lattice spacings divide the section edge, so section borders are
    // lattice lines and the step check above crosses both.
    assert_eq!(32 % HEIGHT_LATTICE_M, 0);
    assert_eq!(32 % DENSITY_LATTICE_M, 0);
}

/// Content depends on the descriptor alone (C4 accept). There is no adjacency
/// graph and no API that could take one: a chunk "moved" in the graph keeps
/// its descriptor, so the same descriptor -- here round-tripped through its
/// canonical bytes as if loaded elsewhere, and with a different id -- gives
/// the same sections, while a different noise-space origin does not.
#[test]
fn content_depends_only_on_the_descriptor() {
    let d = descriptor();
    let moved = ChunkDescriptor::decode(&d.encode()).unwrap();
    let renamed = descriptor_at(99, d.gen_origin());
    let elsewhere = descriptor_at(7, [1024, -512, 0]);
    let mut differs = false;
    for i in [
        idx(0, 16, 0),
        idx(13, 16, 29),
        idx(31, 0, 31),
        idx(2, 31, 2),
    ] {
        let want = bytes(generate_section(&d, i));
        assert_eq!(bytes(generate_section(&moved, i)), want);
        assert_eq!(bytes(generate_section(&renamed, i)), want);
        differs |= bytes(generate_section(&elsewhere, i)) != want;
    }
    assert!(differs);
}

fn hex(h: [u8; 32]) -> std::string::String {
    h.iter().map(|b| std::format!("{b:02x}")).collect()
}

/// Golden section leaf hashes (`section_leaf_hash` of the canonical bytes)
/// for [`descriptor`]: one above ground, one below, two through the surface.
/// Part of the C8 worldgen gate's inputs.
///
/// Produced on the reference platform (x86_64 Windows, Rust 1.95.0) from the
/// failure message, identical in debug and release; three-platform agreement
/// is CI's job (C8). Regenerate only for a deliberate change to worldgen
/// output, said so in the commit message, all three platforms agreeing before
/// merge. A changed hash without such a commit is a determinism bug.
const GOLDEN: [(u8, u8, u8, &str); 4] = [
    (
        3,
        31,
        9,
        "cd99547a62a6d3c42a21e12be8bf840b9dfd4fd52b0db08ca02b6215d32270b0",
    ),
    (
        3,
        0,
        9,
        "cee0c196af29017ac98a1a682240850c022279e130d7d5258b49663030ddbeea",
    ),
    (
        3,
        15,
        9,
        "32352b27966ba87cb0d6141d11d0d2f3e0df551bd6363ad0d529d5b77f0a3aed",
    ),
    (
        27,
        16,
        30,
        "b55d7c2df34978f6acfcf0a22222f07c138ff12195bb9f76cd1b298f1f845dab",
    ),
];

#[test]
fn golden_sections() {
    let d = descriptor();
    let got: Vec<std::string::String> = GOLDEN
        .iter()
        .map(|&(x, y, z, _)| {
            let mut s = generate_section(&d, idx(x, y, z));
            hex(section_leaf_hash(s.canonical()))
        })
        .collect();
    let kinds: Vec<Representation> = GOLDEN
        .iter()
        .map(|&(x, y, z, _)| generate_section(&d, idx(x, y, z)).representation())
        .collect();
    assert_eq!(kinds[0], Representation::Uniform, "above ground");
    assert_eq!(kinds[1], Representation::Uniform, "below ground");
    assert_eq!(kinds[2], Representation::Paletted, "surface");
    assert_eq!(kinds[3], Representation::Paletted, "surface");
    let want: Vec<&str> = GOLDEN.iter().map(|g| g.3).collect();
    assert_eq!(got, want, "worldgen output changed: got {got:#?}");
}

/// `|x|` by comparison and negation (the permitted form).
fn abs(x: f64) -> f64 {
    if x < 0.0 { -x } else { x }
}
