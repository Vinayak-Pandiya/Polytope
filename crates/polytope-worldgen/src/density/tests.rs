//! Density pipeline tests: the quantization boundary, params, the uniform
//! classification, interpolation continuity, order independence and golden
//! section hashes. Under the same strict-`f64` policy as the code.

use super::{
    DENSITY_LATTICE_M, Generator, HEIGHT_LATTICE_M, Layer, ParamsError, REFERENCE_STACK,
    ReferenceParams, STONE, quantize, round_half_even, voxel_from_field,
};
use crate::descriptor::{ChunkDescriptor, ChunkId};
use crate::generate_section;

use polytope_rng::{Purpose, SimRng};
use polytope_voxel::{LocalPos, Representation, Section, SectionIndex, Voxel, section_leaf_hash};
use std::vec::Vec;

const SEED: u64 = 0x504F_4C59_544F_5045;
/// A 4 x 4 chunk world.
const P: i64 = 4 * 1024;

fn descriptor_at(id: u64, origin: [i64; 3]) -> ChunkDescriptor {
    let params = ReferenceParams::reference([P, P]).encode();
    ChunkDescriptor::new(ChunkId(id), origin, SEED, REFERENCE_STACK, params).unwrap()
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
    assert_eq!(voxel_from_field(0.0, 4.0), Voxel::new(STONE, 128).unwrap());
    assert_eq!(voxel_from_field(-1e-3, 4.0), Voxel::EMPTY);
    assert_eq!(voxel_from_field(4.0, 4.0), Voxel::new(STONE, 255).unwrap());
    assert_eq!(voxel_from_field(-4.0, 4.0), Voxel::EMPTY);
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
    e[0] = 2;
    assert_eq!(
        ReferenceParams::decode(&e),
        Err(ParamsError::UnknownVersion(2))
    );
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

/// Uniform classification only decides cost, never content: every section of
/// several columns, generated with and without it, has the same canonical
/// bytes. All 32 sections of a column are covered, so the sections just
/// inside and just outside the margin on both sides are among them; the test
/// also requires both kinds of uniform section to be classified, and some
/// surface sections, so a margin that never fires cannot pass.
#[test]
fn classification_is_exact() {
    let g = Generator::new(&descriptor());
    let (mut air, mut solid, mut surface) = (0, 0, 0);
    for (sx, sz) in [(0, 0), (31, 31), (5, 17), (12, 3), (20, 26), (31, 0)] {
        for sy in 0..32 {
            let i = idx(sx, sy, sz);
            let fast = g.generate(i);
            match fast.representation() {
                Representation::Uniform
                    if fast.get(LocalPos::new(0, 0, 0).unwrap()) == Voxel::EMPTY =>
                {
                    air += 1
                }
                Representation::Uniform => solid += 1,
                _ => surface += 1,
            }
            assert_eq!(
                bytes(fast),
                bytes(g.generate_inner(i, false)),
                "{sx} {sy} {sz}"
            );
        }
    }
    std::println!("air {air}, solid {solid}, surface {surface}");
    assert!(air > 0 && solid > 0 && surface > 0);
}

/// The cached, lattice-walking fast path equals the pipeline evaluated
/// directly at each position, bit for bit, including every voxel on the six
/// faces of a section (where its neighbours' values meet it).
#[test]
fn fast_path_is_the_pipeline() {
    let d = descriptor();
    let g = Generator::new(&d);
    let [ox, oy, oz] = d.gen_origin();
    for (sx, sy, sz) in [(0, 16, 0), (31, 15, 31), (9, 16, 22), (17, 17, 4)] {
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
/// generated in and whether the column cache is warm or cold.
#[test]
fn order_independent() {
    let d = descriptor();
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
    let g = Generator::new(&descriptor());
    for (x, z) in [(0, 0), (P - 1, 5), (3, P - 1), (P - 2, P - 3), (1234, 777)] {
        for y in [-20, -3, 0, 4, 17] {
            let a = g.field_at(x, y, z);
            for (dx, dz) in [(P, 0), (0, P), (-P, -P), (3 * P, 0)] {
                assert_eq!(a.to_bits(), g.field_at(x + dx, y, z + dz).to_bits());
            }
        }
    }
    let east = descriptor_at(1, [P, -512, 0]);
    let west = descriptor_at(2, [0, -512, -P]);
    for i in [idx(0, 16, 0), idx(31, 15, 7), idx(4, 17, 31)] {
        let want = bytes(generate_section(&descriptor(), i));
        assert_eq!(bytes(generate_section(&east, i)), want);
        assert_eq!(bytes(generate_section(&west, i)), want);
    }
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
