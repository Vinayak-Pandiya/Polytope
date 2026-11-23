//! Periodic noise tests. Under the same strict-`f64` policy as the code.

use super::{Period, PeriodError, periodic2, periodic3};
use crate::noise::tests::{abs, max, min};
use crate::noise::{noise2, noise3};
use core::f64::consts::FRAC_1_SQRT_2;
use polytope_rng::{Purpose, SimRng};

/// A named 2D field for `isotropy_report`.
type Field<'a> = (&'static str, &'a dyn Fn(f64, f64) -> f64);

const SEED: u64 = 0x504F_4C59_544F_5045;
/// A rectangular world, 16 x 12 chunks, so the two axes cannot be confused.
const PX: i64 = 16 * 1024;
const PZ: i64 = 12 * 1024;
const W: i64 = 64;

fn period() -> Period {
    Period::new([PX, PZ], W).unwrap()
}

fn roll(n: u64, axis: u64) -> u64 {
    const SAMPLES: Purpose = Purpose::bulk(0x5045_5254); // "PERT"
    SimRng::roll(SEED, n, axis, SAMPLES)
}

/// A coordinate in `[-scale, scale)` metres on a `2^-10` m grid, so adding any
/// multiple of the period up to `2^42` m is exact.
fn coord(n: u64, axis: u64, scale: i64) -> f64 {
    let span = 2 * scale as u64 * 1024;
    let r = roll(n, axis).rem_euclid(span) as i64 - scale * 1024;
    r as f64 * (1.0 / 1024.0)
}

/// Interesting single-axis positions: lattice points, half-lattice points,
/// the seam from both sides, signed zero, negatives.
fn special(p: i64) -> [f64; 16] {
    let p = p as f64;
    let w = W as f64;
    [
        0.0,
        -0.0,
        w,
        w * 0.5,
        -w * 0.5,
        1.0,
        0.5,
        p,
        p - 1.0,
        p - 1.0 / 1024.0,
        p + 1.0 / 1024.0,
        -1.0 / 1024.0,
        -p,
        p * 0.5 + 0.25,
        -3.75,
        7.0 * w + 0.125,
    ]
}

const SHIFTS: [i64; 6] = [1, -1, 2, -2, 1000, -1000];

fn assert_same(a: f64, b: f64, what: &str) {
    assert_eq!(a.to_bits(), b.to_bits(), "{what}: {a} vs {b}");
}

#[test]
fn wrap_is_bit_identical() {
    let per = period();
    let mut xs: std::vec::Vec<f64> = special(PX).to_vec();
    let mut zs: std::vec::Vec<f64> = special(PZ).to_vec();
    for n in 0..200 {
        xs.push(coord(n, 0, 3 * PX));
        zs.push(coord(n, 1, 3 * PZ));
    }
    for (&x, &z) in xs.iter().zip(zs.iter().cycle()) {
        for &k in &SHIFTS {
            let (x2, z2) = (x + (k * PX) as f64, z + (k * PZ) as f64);
            let base = periodic2(SEED, x, z, &per);
            assert_same(base, periodic2(SEED, x2, z, &per), "2D x");
            assert_same(base, periodic2(SEED, x, z2, &per), "2D z");
            assert_same(base, periodic2(SEED, x2, z2, &per), "2D xz");
            for y in [0.0, -300.5, 17.125, 511.0, -512.0] {
                let base = periodic3(SEED, x, y, z, &per);
                assert_same(base, periodic3(SEED, x2, y, z, &per), "3D x");
                assert_same(base, periodic3(SEED, x, y, z2, &per), "3D z");
                assert_same(base, periodic3(SEED, x2, y, z2, &per), "3D xz");
            }
        }
    }
}

#[test]
fn signed_zero_is_zero() {
    let per = period();
    assert_same(
        periodic2(SEED, -0.0, -0.0, &per),
        periodic2(SEED, 0.0, 0.0, &per),
        "2D",
    );
    assert_same(
        periodic3(SEED, -0.0, -0.0, -0.0, &per),
        periodic3(SEED, 0.0, 0.0, 0.0, &per),
        "3D",
    );
}

/// The four fields this file looks at, as a function of one varying horizontal
/// coordinate `t` along the seam-crossing axis and a fixed other one.
fn line(axis: usize, other: f64, y: Option<f64>, t: f64) -> f64 {
    let per = period();
    let (x, z) = if axis == 0 { (t, other) } else { (other, t) };
    match y {
        None => periodic2(SEED, x, z, &per),
        Some(y) => periodic3(SEED, x, y, z, &per),
    }
}

/// "A mesh across the wrap seam shows no discontinuity", testably: walking a
/// line across the seam in tiny steps, the step that crosses it changes the
/// value no more than its neighbours do, and the one-sided derivatives on
/// either side of it agree.
#[test]
fn seam_is_continuous_in_value_and_gradient() {
    const H: f64 = 1.0 / 4096.0;
    for n in 0..64 {
        for (axis, p, other) in [(0, PX, coord(n, 1, PZ)), (1, PZ, coord(n, 0, PX))] {
            for y in [None, Some(coord(n, 2, 500))] {
                let p = p as f64;
                let f = |t: f64| line(axis, other, y, t);
                // Seam at t = p (equivalently t = 0).
                let (a, b, c, d) = (f(p - 2.0 * H), f(p - H), f(p), f(p + H));
                let across = abs(c - b);
                let around = max(abs(b - a), abs(d - c));
                assert!(
                    across <= 2.0 * around + 1e-12,
                    "seam step {across} vs neighbours {around} (axis {axis}, n {n})"
                );
                let (left, right) = ((b - a) / H, (d - c) / H);
                // Left and right difference quotients are 2H apart, so agree
                // to O(H f''); the field varies on the scale of W metres.
                assert!(
                    abs(left - right) < 1e-3,
                    "gradient jump {left} vs {right} (axis {axis}, n {n})"
                );
            }
        }
    }
}

/// The same bound as the seam test, everywhere: tiny steps make tiny changes.
#[test]
fn small_step_small_change() {
    const H: f64 = 1.0 / 4096.0;
    let per = period();
    for n in 0..20_000 {
        let (x, y, z) = (coord(n, 0, PX), coord(n, 1, 500), coord(n, 2, PZ));
        let d2 = periodic2(SEED, x + H, z, &per) - periodic2(SEED, x, z, &per);
        let d3 = periodic3(SEED, x, y, z + H, &per) - periodic3(SEED, x, y, z, &per);
        for d in [d2, d3] {
            assert!(abs(d) < 1e-3, "jump {d} at {x}, {y}, {z}");
        }
    }
}

#[test]
fn y_is_not_periodic() {
    let per = period();
    let mut same = 0;
    for n in 0..1000 {
        let (x, y, z) = (coord(n, 0, PX), coord(n, 1, 500), coord(n, 2, PZ));
        let v = periodic3(SEED, x, y, z, &per);
        for dy in [PX, PZ, W, 1024] {
            if v == periodic3(SEED, x, y + dy as f64, z, &per) {
                same += 1;
            }
        }
    }
    assert!(same < 10, "{same} of 4000 samples repeated vertically");
}

#[test]
fn range_is_bounded_and_centred() {
    const N: u64 = 200_000;
    let per = period();
    for three in [false, true] {
        let (mut lo, mut hi, mut sum) = (0.0f64, 0.0f64, 0.0);
        for n in 0..N {
            let (x, y, z) = (coord(n, 0, PX), coord(n, 1, 500), coord(n, 2, PZ));
            let v = if three {
                periodic3(SEED, x, y, z, &per)
            } else {
                periodic2(SEED, x, z, &per)
            };
            assert!(abs(v) <= 1.0 + 1e-12, "out of range: {v}");
            lo = min(lo, v);
            hi = max(hi, v);
            sum += v;
        }
        let mean = sum / N as f64;
        assert!(lo < -0.6 && hi > 0.6, "range barely used: [{lo}, {hi}]");
        assert!(abs(mean) < 0.01, "mean {mean}");
    }
}

#[test]
fn seed_changes_output() {
    let per = period();
    let mut differ = 0;
    for n in 0..1000 {
        let (x, y, z) = (coord(n, 0, PX), coord(n, 1, 500), coord(n, 2, PZ));
        differ += usize::from(periodic2(1, x, z, &per) != periodic2(2, x, z, &per));
        differ += usize::from(periodic3(1, x, y, z, &per) != periodic3(2, x, y, z, &per));
    }
    assert!(differ > 1900, "only {differ} of 2000 changed with the seed");
}

#[test]
fn non_finite_input_gives_zero() {
    let per = period();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_same(periodic2(SEED, bad, 1.25, &per), 0.0, "2D");
        assert_same(periodic2(SEED, 1.25, bad, &per), 0.0, "2D");
        assert_same(periodic3(SEED, 1.25, bad, 3.5, &per), 0.0, "3D");
        assert_same(periodic3(SEED, bad, 1.25, 3.5, &per), 0.0, "3D");
    }
}

#[test]
fn constructor_refuses_what_cannot_wrap() {
    use PeriodError::*;
    assert_eq!(Period::new([1024, 1024], 0), Err(WavelengthOutOfRange));
    assert_eq!(Period::new([1024, 1024], -64), Err(WavelengthOutOfRange));
    assert_eq!(Period::new([0, 1024], 64), Err(PeriodOutOfRange));
    assert_eq!(Period::new([1024, -1024], 64), Err(PeriodOutOfRange));
    assert_eq!(Period::new([1 << 53, 1024], 64), Err(PeriodOutOfRange));
    assert_eq!(Period::new([1024, 1000], 64), Err(NotWholeCells));
    assert_eq!(Period::new([3 * 1024, 1024], 2048), Err(NotWholeCells));
    assert_eq!(Period::new([1 << 40, 1024], 1), Err(TooManyCells));
    assert!(Period::new([1, 1], 1).is_ok());
    assert!(Period::new([3 * 1024, 1024], 1024).is_ok());
    assert!(Period::new([1 << 52, 1 << 52], 1 << 22).is_ok());
}

/// Golden grid: `special` positions on both axes (seam-adjacent points
/// included) plus decimals and far-away positions.
fn digest() -> (u64, u64) {
    const FNV_OFFSET: u64 = 0xCBF2_9CE4_8422_2325;
    let fnv = |acc: u64, v: f64| {
        v.to_bits().to_le_bytes().iter().fold(acc, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01B3)
        })
    };
    let extra = [
        2.593_741_852_963_111,
        -13.37,
        123_456.789,
        -987_654.321,
        1_099_511_627_776.5,
        -4_503_599_627_370_495.0,
    ];
    let xs: std::vec::Vec<f64> = special(PX).iter().chain(&extra).copied().collect();
    let zs: std::vec::Vec<f64> = special(PZ).iter().chain(&extra).copied().collect();
    let per = period();
    let (mut h2, mut h3) = (FNV_OFFSET, FNV_OFFSET);
    for &x in &xs {
        for &z in &zs {
            h2 = fnv(h2, periodic2(SEED, x, z, &per));
            for y in [0.0, -0.0, 31.5, -511.75, 512.0, 1_000_000.25] {
                h3 = fnv(h3, periodic3(SEED, x, y, z, &per));
            }
        }
    }
    (h2, h3)
}

/// Golden digests over the grid in [`digest`].
///
/// Same procedure as `noise::tests::GOLDEN_2D`: produced on the reference
/// platform (x86_64 Windows, Rust 1.95.0) from the failure message, identical
/// in debug and release; three-platform agreement is CI's job (C8). Regenerate
/// only for a deliberate output change, said so in the commit message, with
/// all three platforms agreeing before merge.
const GOLDEN_P2: u64 = 0x8F1A_22AA_7AC0_518F;
const GOLDEN_P3: u64 = 0x8A97_C335_DE96_7135;

#[test]
fn golden_grid() {
    let (h2, h3) = digest();
    assert_eq!(
        (h2, h3),
        (GOLDEN_P2, GOLDEN_P3),
        "periodic noise output changed: got 2D {h2:#018X}, 3D {h3:#018X}"
    );
}

/// Directional statistics on a horizontal slice, each as max/min over 24
/// directions (7.5 degree steps), at step `h`: the variance of the first
/// difference of `f`, of the second difference of `f`, and of the first
/// difference of `|f|`. Isotropic noise gives 1 for all three.
///
/// The first two are near-blind to 4-fold (cubic) anisotropy -- a rank-2
/// tensor with 4-fold symmetry is isotropic -- so the `|f|` one, which sees the
/// shape of the zero set (what ridged stacks are made of), is the one that
/// finds the unrotated lattice's axes.
fn anisotropy(f: &dyn Fn(f64, f64) -> f64, h: f64, samples: u64) -> [f64; 3] {
    const DIRS: usize = 24;
    let mut v = [[0.0f64; DIRS]; 3];
    for n in 0..samples {
        let (x, z) = (coord(n, 3, 1000), coord(n, 4, 1000));
        let c = f(x, z);
        for (d, &(u, w)) in DIR_TABLE.iter().enumerate() {
            let (p, m) = (f(x + h * u, z + h * w), f(x - h * u, z - h * w));
            let r = abs(p) - abs(c);
            v[0][d] += (p - c) * (p - c);
            v[1][d] += (p - 2.0 * c + m) * (p - 2.0 * c + m);
            v[2][d] += r * r;
        }
    }
    v.map(|v| {
        let (lo, hi) = v
            .iter()
            .fold((f64::MAX, 0.0f64), |(lo, hi), &a| (min(lo, a), max(hi, a)));
        hi / lo
    })
}

/// Unit vectors at 0, 7.5, ..., 172.5 degrees, correctly rounded.
const DIR_TABLE: [(f64, f64); 24] = [
    (1.0, 0.0),
    (0.991_444_861_373_810_4, 0.130_526_192_220_051_6),
    (0.965_925_826_289_068_3, 0.258_819_045_102_520_8),
    (0.923_879_532_511_286_7, 0.382_683_432_365_089_8),
    (0.866_025_403_784_438_6, 0.5),
    (0.793_353_340_291_235_2, 0.608_761_429_008_720_7),
    (FRAC_1_SQRT_2, FRAC_1_SQRT_2),
    (0.608_761_429_008_720_7, 0.793_353_340_291_235_2),
    (0.5, 0.866_025_403_784_438_6),
    (0.382_683_432_365_089_8, 0.923_879_532_511_286_7),
    (0.258_819_045_102_520_8, 0.965_925_826_289_068_3),
    (0.130_526_192_220_051_6, 0.991_444_861_373_810_4),
    (0.0, 1.0),
    (-0.130_526_192_220_051_6, 0.991_444_861_373_810_4),
    (-0.258_819_045_102_520_8, 0.965_925_826_289_068_3),
    (-0.382_683_432_365_089_8, 0.923_879_532_511_286_7),
    (-0.5, 0.866_025_403_784_438_6),
    (-0.608_761_429_008_720_7, 0.793_353_340_291_235_2),
    (-FRAC_1_SQRT_2, FRAC_1_SQRT_2),
    (-0.793_353_340_291_235_2, 0.608_761_429_008_720_7),
    (-0.866_025_403_784_438_6, 0.5),
    (-0.923_879_532_511_286_7, 0.382_683_432_365_089_8),
    (-0.965_925_826_289_068_3, 0.258_819_045_102_520_8),
    (-0.991_444_861_373_810_4, 0.130_526_192_220_051_6),
];

/// Measures the cost of the unrotated lattice against C1, at a quarter and a
/// half lattice cell. Prints the numbers
/// (`cargo test --release -p polytope-worldgen isotropy -- --nocapture`) and
/// bounds the periodic ones so a regression shows. Sampling noise at this
/// count is about +-0.02; a 400k-sample release run gave the figures quoted in
/// the commit message.
#[test]
fn isotropy_report() {
    const SAMPLES: u64 = 30_000;
    // Every field at one lattice cell per input unit.
    let per = Period::new([1 << 20, 1 << 20], 1).unwrap();
    let fields: [Field; 4] = [
        ("noise2", &|x, z| noise2(SEED, x, z)),
        ("noise3 xz", &|x, z| noise3(SEED, x, 0.37, z)),
        ("periodic2", &|x, z| periodic2(SEED, x, z, &per)),
        ("periodic3 xz", &|x, z| periodic3(SEED, x, 0.37, z, &per)),
    ];
    for (name, f) in fields {
        for h in [0.25, 0.5] {
            let [d1, d2, ab] = anisotropy(f, h, SAMPLES);
            std::println!("{name:>12} h {h}: f' {d1:.4}  f'' {d2:.4}  |f|' {ab:.4}");
            if name.starts_with("periodic") {
                for r in [d1, d2, ab] {
                    assert!(r < 1.08, "{name} anisotropy {r} at h {h}");
                }
            }
        }
    }
}
