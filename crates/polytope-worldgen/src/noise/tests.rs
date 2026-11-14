//! Noise tests. Inside `src/noise`, so under the same strict-`f64` policy as
//! the code they test.

use super::{INPUT_LIMIT, noise2, noise3};
use polytope_rng::{Purpose, SimRng};

const SEED: u64 = 0x504F_4C59_544F_5045;

/// Sample coordinates for the golden grid: lattice-ish integers, halves,
/// awkward decimals, negatives, chunk boundaries (1024 m), and the edge of the
/// documented input domain.
const COORDS: [f64; 40] = [
    0.0,
    -0.0,
    0.5,
    -0.5,
    1.0,
    -1.0,
    1.5,
    -2.5,
    0.1,
    -0.1,
    0.25,
    0.333_333_333_333_333_3,
    -0.75,
    2.593_741_852_963_111,
    -3.312_799_215_402_684,
    7.0,
    -13.37,
    31.999_999,
    32.0,
    -32.0,
    100.25,
    -511.5,
    512.0,
    1023.999,
    1024.0,
    -1024.0,
    4096.5,
    -65_536.125,
    123_456.789,
    -987_654.321,
    1_048_576.0,
    -16_777_216.5,
    268_435_456.75,
    -536_870_912.0,
    1_073_741_823.5,
    -1_073_741_823.25,
    INPUT_LIMIT,
    -INPUT_LIMIT,
    0.366_025_403_784_438_6,
    -0.211_324_865_405_187_13,
];

/// FNV-1a over the little-endian bytes of each output's `to_bits`. Raw bits,
/// so signed zeros and last-ulp differences all count.
fn fnv(acc: u64, value: f64) -> u64 {
    value.to_bits().to_le_bytes().iter().fold(acc, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}
const FNV_OFFSET: u64 = 0xCBF2_9CE4_8422_2325;

fn digest_2d() -> u64 {
    let mut h = FNV_OFFSET;
    for &x in &COORDS {
        for &y in &COORDS {
            h = fnv(h, noise2(SEED, x, y));
        }
    }
    h
}

/// 40^3 = 64,000 points.
fn digest_3d() -> u64 {
    let mut h = FNV_OFFSET;
    for &x in &COORDS {
        for &y in &COORDS {
            for &z in &COORDS {
                h = fnv(h, noise3(SEED, x, y, z));
            }
        }
    }
    h
}

/// Golden digests over the `COORDS` grid.
///
/// # How these were produced, and how to change them
///
/// Produced by running this test on the reference platform (x86_64 Windows,
/// Rust 1.95.0) with placeholder values and copying the `got` digests from the
/// failure message. Identical in debug and release, which `cargo test` in both
/// profiles checks. Cross-platform agreement is **not yet verified**: that is
/// CI's job (`PLAN.md` C1 accept, then the C8 worldgen gate).
///
/// Regenerate only when the noise output is changed *on purpose*: say why in
/// the commit message, take the new digests from the failure message, and have
/// all three platforms agree before merging. A digest that changed without such
/// a commit is a determinism bug, not a stale golden.
const GOLDEN_2D: u64 = 0x885D_38AF_593F_F514;
const GOLDEN_3D: u64 = 0xA87F_E831_A783_3697;

#[test]
fn golden_grid() {
    let (got_2d, got_3d) = (digest_2d(), digest_3d());
    assert_eq!(
        (got_2d, got_3d),
        (GOLDEN_2D, GOLDEN_3D),
        "noise output changed: got 2D {got_2d:#018X}, 3D {got_3d:#018X}"
    );
}

#[test]
fn same_inputs_same_bits() {
    for &x in &COORDS {
        for &y in &COORDS {
            assert_eq!(noise2(SEED, x, y).to_bits(), noise2(SEED, x, y).to_bits());
            assert_eq!(
                noise3(SEED, x, y, 0.5).to_bits(),
                noise3(SEED, x, y, 0.5).to_bits()
            );
        }
    }
}

/// A uniform coordinate in `[-scale, scale)` from a Bulk roll. Integer to
/// float is exact for 53 bits; the multiply is the only rounding.
fn coord(n: u64, axis: u64, scale: f64) -> f64 {
    const SAMPLES: Purpose = Purpose::bulk(0x5445_5354);
    let r = SimRng::roll(SEED, n, axis, SAMPLES) >> 11;
    (r as f64 * (1.0 / 4_503_599_627_370_496.0) - 1.0) * scale
}

#[test]
fn range_is_bounded_and_centred() {
    // A one-off 30M-sample release run (seed SEED, same coordinates) observed
    // 2D [-0.9999965, 0.9999988] and 3D [-0.99985, 0.99989]: the reference
    // normalisers are nearly tight, and still hold with 3D's complete vertex
    // set. 200k keeps the debug run quick.
    const N: u64 = 200_000;
    let (mut lo2, mut hi2, mut sum2) = (0.0, 0.0, 0.0);
    let (mut lo3, mut hi3, mut sum3) = (0.0, 0.0, 0.0);
    for n in 0..N {
        let (x, y, z) = (
            coord(n, 0, 1000.0),
            coord(n, 1, 1000.0),
            coord(n, 2, 1000.0),
        );
        let v2 = noise2(SEED, x, y);
        let v3 = noise3(SEED, x, y, z);
        for (v, lo, hi, sum) in [
            (v2, &mut lo2, &mut hi2, &mut sum2),
            (v3, &mut lo3, &mut hi3, &mut sum3),
        ] {
            assert!(
                (-1.0..=1.0).contains(&v),
                "out of range: {v} at {x}, {y}, {z}"
            );
            if v < *lo {
                *lo = v;
            }
            if v > *hi {
                *hi = v;
            }
            *sum += v;
        }
    }
    // The normalisers should make the range actually used, not just bounded.
    for (lo, hi, sum) in [(lo2, hi2, sum2), (lo3, hi3, sum3)] {
        assert!(lo < -0.6 && hi > 0.6, "range barely used: [{lo}, {hi}]");
        let mean = sum / N as f64;
        assert!(-0.01 < mean && mean < 0.01, "mean {mean}");
    }
}

#[test]
fn small_step_small_change() {
    const STEP: f64 = 1.0 / 65_536.0;
    for n in 0..20_000 {
        let (x, y, z) = (coord(n, 0, 500.0), coord(n, 1, 500.0), coord(n, 2, 500.0));
        let d2 = noise2(SEED, x + STEP, y) - noise2(SEED, x, y);
        let d3 = noise3(SEED, x, y, z + STEP) - noise3(SEED, x, y, z);
        for d in [d2, d3] {
            assert!(-0.001 < d && d < 0.001, "jump {d} at {x}, {y}, {z}");
        }
    }
}

/// The "fast" variant's whole claim is that its few candidate vertices are
/// every vertex within the falloff radius. Check it against brute force over
/// the surrounding block of lattice points (summed in a different order, so
/// compared to a tolerance, not bits).
#[test]
fn candidate_vertices_are_all_vertices_in_range() {
    use super::{
        GRAD_3D_A, GRAD_3D_B, RSQUARED_2D, RSQUARED_3D, SKEW_2D, UNSKEW_2D, floor, grad2, grad3,
        noise3_unrotated, pow4,
    };
    for n in 0..20_000 {
        let (x, y, z) = (coord(n, 0, 300.0), coord(n, 1, 300.0), coord(n, 2, 300.0));

        let s = SKEW_2D * (x + y);
        let (xs, ys) = (x + s, y + s);
        let mut brute2 = 0.0;
        for i in floor(xs) - 1..=floor(xs) + 2 {
            for j in floor(ys) - 1..=floor(ys) + 2 {
                let (u, v) = (xs - i as f64, ys - j as f64);
                let t = (u + v) * UNSKEW_2D;
                let (dx, dy) = (u + t, v + t);
                let a = RSQUARED_2D - dx * dx - dy * dy;
                if a > 0.0 {
                    brute2 += pow4(a) * grad2(SEED, i, j, dx, dy);
                }
            }
        }
        let d2 = noise2(SEED, x, y) - brute2;
        assert!(-1e-12 < d2 && d2 < 1e-12, "2D missed a vertex at {x}, {y}");

        let r = [x, y, z];
        let mut brute3 = 0.0;
        for (lattice, offset) in [(GRAD_3D_A, 0.0), (GRAD_3D_B, 0.5)] {
            let p = r.map(|c| c - offset);
            let base = p.map(floor);
            for di in -1..=2 {
                for dj in -1..=2 {
                    for dk in -1..=2 {
                        let b = [base[0] + di, base[1] + dj, base[2] + dk];
                        let d = [0, 1, 2].map(|a| p[a] - b[a] as f64);
                        let a = RSQUARED_3D - d[0] * d[0] - d[1] * d[1] - d[2] * d[2];
                        if a > 0.0 {
                            brute3 += pow4(a) * grad3(SEED, lattice, b[0], b[1], b[2], d);
                        }
                    }
                }
            }
        }
        let d3 = noise3_unrotated(SEED, r) - brute3;
        assert!(-1e-12 < d3 && d3 < 1e-12, "3D missed a vertex at {r:?}");
    }
}

#[test]
fn seed_changes_output() {
    let mut differ = 0;
    for n in 0..1000 {
        let (x, y, z) = (coord(n, 0, 100.0), coord(n, 1, 100.0), coord(n, 2, 100.0));
        if noise2(1, x, y) != noise2(2, x, y) {
            differ += 1;
        }
        if noise3(1, x, y, z) != noise3(2, x, y, z) {
            differ += 1;
        }
    }
    assert!(
        differ > 1900,
        "only {differ} of 2000 samples changed with the seed"
    );
}

#[test]
fn non_finite_input_gives_zero() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(noise2(SEED, bad, 1.25).to_bits(), 0.0f64.to_bits());
        assert_eq!(noise3(SEED, 1.25, bad, 3.5).to_bits(), 0.0f64.to_bits());
    }
}
