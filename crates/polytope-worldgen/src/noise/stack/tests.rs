//! Fractal stack tests. Under the same strict-`f64` policy as the code.

use super::{Fractal, MAX_OCTAVES, Stack, StackError, StackSpec, Warp};
use crate::noise::tests::{abs, max, min};
use crate::noise::{Period, PeriodError, periodic2, periodic3};
use core::cell::Cell;
use polytope_rng::{Purpose, SimRng};
use std::vec::Vec;

std::thread_local! {
    static EVALUATIONS: Cell<u64> = const { Cell::new(0) };
}

/// Called once per octave evaluation by `Stack::combine` (test builds only).
pub(super) fn count_evaluation() {
    EVALUATIONS.with(|c| c.set(c.get() + 1));
}

/// Noise evaluations `f` performs on this thread.
fn evaluations(f: impl FnOnce() -> f64) -> u64 {
    let before = EVALUATIONS.with(Cell::get);
    f();
    EVALUATIONS.with(Cell::get) - before
}

const SEED: u64 = 0x504F_4C59_544F_5045;
/// A rectangular world, 16 x 12 chunks, so the two axes cannot be confused.
const PX: i64 = 16 * 1024;
const PZ: i64 = 12 * 1024;

fn spec(fractal: Fractal, seed: u64, octaves: usize) -> StackSpec {
    StackSpec {
        fractal,
        seed,
        octaves,
        wavelength_m: 1024,
        lacunarity: 2,
        gain: 0.5,
        period_m: [PX, PZ],
    }
}

fn stack(fractal: Fractal, seed: u64, octaves: usize) -> Stack {
    Stack::new(&spec(fractal, seed, octaves)).unwrap()
}

fn fbm() -> Stack {
    stack(Fractal::Fbm, SEED, 6)
}

fn ridged() -> Stack {
    stack(Fractal::Ridged, SEED ^ 1, 5)
}

/// A 4-octave fBm warped by 3-octave offsets of 256 m wavelength, 64 m deep.
fn warp() -> Warp {
    let offset = |seed| {
        Stack::new(&StackSpec {
            wavelength_m: 256,
            ..spec(Fractal::Fbm, seed, 3)
        })
        .unwrap()
    };
    Warp::new(
        stack(Fractal::Fbm, SEED ^ 2, 4),
        [offset(SEED ^ 3), offset(SEED ^ 4), offset(SEED ^ 5)],
        64.0,
    )
    .unwrap()
}

/// The six fields under test, as `(name, 2D?, f(x, y, z))` (2D ignores `y`).
type Field = (&'static str, std::boxed::Box<dyn Fn(f64, f64, f64) -> f64>);

fn fields() -> [Field; 7] {
    let (f, r, w) = (fbm(), ridged(), warp());
    let (f3, r3, w3, wh) = (f.clone(), r.clone(), w.clone(), w.clone());
    [
        ("fbm2", std::boxed::Box::new(move |x, _, z| f.sample2(x, z))),
        (
            "ridged2",
            std::boxed::Box::new(move |x, _, z| r.sample2(x, z)),
        ),
        (
            "warp2",
            std::boxed::Box::new(move |x, _, z| w.sample2(x, z)),
        ),
        (
            "fbm3",
            std::boxed::Box::new(move |x, y, z| f3.sample3(x, y, z)),
        ),
        (
            "ridged3",
            std::boxed::Box::new(move |x, y, z| r3.sample3(x, y, z)),
        ),
        (
            "warp3",
            std::boxed::Box::new(move |x, y, z| w3.sample3(x, y, z)),
        ),
        (
            "warp3h",
            std::boxed::Box::new(move |x, y, z| wh.sample3_horizontal(x, y, z)),
        ),
    ]
}

fn roll(n: u64, axis: u64) -> u64 {
    const SAMPLES: Purpose = Purpose::bulk(0x5354_4143_4B53); // "STACKS"
    SimRng::roll(SEED, n, axis, SAMPLES)
}

/// A coordinate in `[-scale, scale)` metres on a `2^-10` m grid, so adding any
/// multiple of the period up to `2^42` m is exact.
fn coord(n: u64, axis: u64, scale: i64) -> f64 {
    let span = 2 * scale as u64 * 1024;
    let r = roll(n, axis).rem_euclid(span) as i64 - scale * 1024;
    r as f64 * (1.0 / 1024.0)
}

/// Interesting single-axis positions: octave lattice points, the seam from
/// both sides, signed zero, negatives.
fn special(p: i64) -> [f64; 14] {
    let p = p as f64;
    [
        0.0,
        -0.0,
        1024.0,
        512.5,
        -32.0,
        0.5,
        p,
        p - 1.0,
        p - 1.0 / 1024.0,
        p + 1.0 / 1024.0,
        -1.0 / 1024.0,
        -p,
        p * 0.5 + 0.25,
        -3.75,
    ]
}

const SHIFTS: [i64; 6] = [1, -1, 2, -2, 1000, -1000];
const YS: [f64; 4] = [0.0, -300.5, 17.125, 511.0];

fn assert_same(a: f64, b: f64, what: &str) {
    assert_eq!(a.to_bits(), b.to_bits(), "{what}: {a} vs {b}");
}

#[test]
fn wrap_is_bit_identical() {
    let mut xs: Vec<f64> = special(PX).to_vec();
    let mut zs: Vec<f64> = special(PZ).to_vec();
    for n in 0..60 {
        xs.push(coord(n, 0, 3 * PX));
        zs.push(coord(n, 1, 3 * PZ));
    }
    for (name, f) in fields() {
        let ys: &[f64] = if name.ends_with('2') { &[0.0] } else { &YS };
        for (&x, &z) in xs.iter().zip(zs.iter().cycle()) {
            for &y in ys {
                let base = f(x, y, z);
                for &k in &SHIFTS {
                    let (x2, z2) = (x + (k * PX) as f64, z + (k * PZ) as f64);
                    assert_same(base, f(x2, y, z), name);
                    assert_same(base, f(x, y, z2), name);
                    assert_same(base, f(x2, y, z2), name);
                }
            }
        }
    }
}

#[test]
fn y_is_not_periodic() {
    for (name, f) in fields().into_iter().skip(3) {
        let mut same = 0;
        for n in 0..300 {
            let (x, y, z) = (coord(n, 0, PX), coord(n, 1, 500), coord(n, 2, PZ));
            let v = f(x, y, z);
            for dy in [PX, PZ, 1024] {
                same += usize::from(v == f(x, y + dy as f64, z));
            }
        }
        assert!(
            same < 5,
            "{name}: {same} of 900 samples repeated vertically"
        );
    }
}

/// Walking a line across the seam in tiny steps, the step that crosses it
/// changes the value no more than its neighbours do (C2's test, per stack).
#[test]
fn seam_is_continuous() {
    const H: f64 = 1.0 / 4096.0;
    for (name, f) in fields() {
        for n in 0..32 {
            let y = coord(n, 2, 500);
            for (axis, p, other) in [(0, PX, coord(n, 1, PZ)), (1, PZ, coord(n, 0, PX))] {
                let p = p as f64;
                let g = |t: f64| {
                    if axis == 0 {
                        f(t, y, other)
                    } else {
                        f(other, y, t)
                    }
                };
                let (a, b, c, d) = (g(p - 2.0 * H), g(p - H), g(p), g(p + H));
                let across = abs(c - b);
                let around = max(abs(b - a), abs(d - c));
                assert!(
                    across <= 2.0 * around + 1e-12,
                    "{name}: seam step {across} vs neighbours {around} (axis {axis}, n {n})"
                );
            }
        }
    }
}

/// No adaptive octave logic: exactly the declared octaves per sample, for
/// every sample, whatever the position.
#[test]
fn fixed_octave_count() {
    let mut positions: Vec<[f64; 3]> = Vec::new();
    for n in 0..200 {
        positions.push([coord(n, 0, 3 * PX), coord(n, 1, 600), coord(n, 2, 3 * PZ)]);
    }
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        positions.push([bad, 0.5, 0.5]);
        positions.push([0.5, bad, 0.5]);
    }
    positions.extend([
        [0.0, 0.0, 0.0],
        [PX as f64, 0.0, PZ as f64],
        [1.0e15, -1.0e9, -1.0e15],
        [-0.0, -0.0, -0.0],
    ]);
    for octaves in [1, 2, 7, MAX_OCTAVES] {
        let spec = StackSpec {
            wavelength_m: 1 << 15,
            period_m: [1 << 16, 1 << 16],
            ..spec(Fractal::Fbm, SEED, octaves)
        };
        for fractal in [Fractal::Fbm, Fractal::Ridged] {
            let s = Stack::new(&StackSpec { fractal, ..spec }).unwrap();
            for &[x, y, z] in &positions {
                assert_eq!(evaluations(|| s.sample2(x, z)), octaves as u64);
                assert_eq!(evaluations(|| s.sample3(x, y, z)), octaves as u64);
            }
        }
    }
    let w = warp();
    for &[x, y, z] in &positions {
        assert_eq!(evaluations(|| w.sample2(x, z)), 4 + 3 + 3);
        assert_eq!(evaluations(|| w.sample3(x, y, z)), 4 + 3 + 3 + 3);
    }
}

#[test]
fn construction_refuses_what_cannot_wrap_or_would_drop_an_octave() {
    use StackError::*;
    let base = spec(Fractal::Fbm, SEED, 4);
    let err = |s: StackSpec| Stack::new(&s).unwrap_err();
    assert_eq!(err(StackSpec { octaves: 0, ..base }), OctavesOutOfRange);
    assert_eq!(
        err(StackSpec {
            octaves: MAX_OCTAVES + 1,
            ..base
        }),
        OctavesOutOfRange
    );
    assert_eq!(
        err(StackSpec {
            lacunarity: 1,
            ..base
        }),
        LacunarityOutOfRange
    );
    assert_eq!(
        err(StackSpec {
            lacunarity: 0,
            ..base
        }),
        LacunarityOutOfRange
    );
    assert_eq!(
        err(StackSpec {
            lacunarity: -2,
            ..base
        }),
        LacunarityOutOfRange
    );
    // 1024 / 3 is not whole: the second octave fails.
    assert_eq!(
        err(StackSpec {
            lacunarity: 3,
            ..base
        }),
        WavelengthNotWhole { octave: 1 }
    );
    // 96 -> 48 -> 24 -> 12 -> 6 -> 3 -> 1.5: the sixth octave fails.
    assert_eq!(
        err(StackSpec {
            wavelength_m: 96,
            octaves: 7,
            period_m: [96 * 64, 96 * 32],
            ..base
        }),
        WavelengthNotWhole { octave: 6 }
    );
    // Halving below 1 m: 4 -> 2 -> 1 -> 0.5.
    assert_eq!(
        err(StackSpec {
            wavelength_m: 4,
            ..base
        }),
        WavelengthNotWhole { octave: 3 }
    );
    // The base wavelength does not divide the period (12 * 1024 / 5 * 1024).
    assert_eq!(
        err(StackSpec {
            wavelength_m: 5 * 1024,
            octaves: 1,
            ..base
        }),
        Period {
            octave: 0,
            error: PeriodError::NotWholeCells
        }
    );
    assert_eq!(
        err(StackSpec {
            wavelength_m: 0,
            ..base
        }),
        Period {
            octave: 0,
            error: PeriodError::WavelengthOutOfRange
        }
    );
    assert_eq!(
        err(StackSpec {
            period_m: [0, 1024],
            ..base
        }),
        Period {
            octave: 0,
            error: PeriodError::PeriodOutOfRange
        }
    );
    // Too many cells at the finest octave only.
    assert_eq!(
        err(StackSpec {
            period_m: [1 << 31, 1 << 31],
            wavelength_m: 4,
            octaves: 3,
            ..base
        }),
        Period {
            octave: 2,
            error: PeriodError::TooManyCells
        }
    );
    for gain in [0.0, -0.5, f64::NAN, f64::INFINITY] {
        assert_eq!(err(StackSpec { gain, ..base }), GainOutOfRange, "{gain}");
    }
    // An amplitude that underflows (1e-200^2) or overflows (1e200^2).
    assert_eq!(
        err(StackSpec {
            gain: 1e-200,
            ..base
        }),
        GainOutOfRange
    );
    assert_eq!(
        err(StackSpec {
            gain: 1e200,
            ..base
        }),
        GainOutOfRange
    );
    // Every amplitude normal, but the sum too close to overflow: a_1 n_1
    // would overflow where n_1 overshoots 1 (C3 tester finding).
    for (gain, octaves) in [(f64::MAX, 2), (f64::MAX / 1.5, 2), (1e154, 3)] {
        assert_eq!(
            err(StackSpec {
                gain,
                octaves,
                ..base
            }),
            GainOutOfRange,
            "{gain} x {octaves}"
        );
    }
    // Just inside: a sum of f64::MAX / 4 with two octaves.
    let s = Stack::new(&StackSpec {
        gain: f64::MAX / 4.0,
        octaves: 2,
        ..base
    })
    .unwrap();
    let over = 1.0 + 8.0 * f64::EPSILON;
    for n in [over, -over] {
        assert!(s.combine(|_| n).is_finite());
    }
    assert!(Stack::new(&StackSpec { gain: 1.0, ..base }).is_ok());
    assert!(
        Stack::new(&StackSpec {
            lacunarity: 4,
            ..base
        })
        .is_ok()
    );
    assert!(
        Stack::new(&StackSpec {
            octaves: MAX_OCTAVES,
            wavelength_m: 1 << 15,
            period_m: [1 << 15, 3 << 15],
            ..base
        })
        .is_ok()
    );

    let s = fbm();
    let other = Stack::new(&StackSpec {
        period_m: [PX, PX],
        ..spec(Fractal::Fbm, SEED, 2)
    })
    .unwrap();
    assert_eq!(
        Warp::new(s.clone(), [s.clone(), other, s.clone()], 1.0),
        Err(PeriodMismatch)
    );
    // Negative, NaN, infinite, and finite but large enough to displace a
    // position past 2^52 (C3 tester findings: 1e17 and f64::MAX were accepted).
    let room = 4_503_599_627_370_496.0 - PX as f64;
    for m in [
        -1.0,
        f64::NAN,
        f64::INFINITY,
        1e17,
        f64::MAX,
        room / 2.0 + 1.0,
    ] {
        assert_eq!(
            Warp::new(s.clone(), [s.clone(), s.clone(), s.clone()], m),
            Err(AmplitudeOutOfRange),
            "{m}"
        );
    }
    assert!(Warp::new(s.clone(), [s.clone(), s.clone(), s.clone()], room / 2.0).is_ok());
    assert!(Warp::new(s.clone(), [s.clone(), s.clone(), s], 0.0).is_ok());
}

/// `1 + 41 * 2^-53`: the documented fBm bound for `N <= 16` and C1/C2
/// overshoot `<= 8` ulp (module docs).
const FBM_BOUND: f64 = 1.0 + 41.0 / 9_007_199_254_740_992.0;

#[test]
fn range_bounds() {
    // A one-off 2M-sample release run is quoted in the commit message; 40k
    // keeps the debug run quick.
    const N: u64 = 40_000;
    let stats = |f: &dyn Fn(u64) -> f64| {
        let (mut lo, mut hi, mut sum) = (f64::MAX, f64::MIN, 0.0);
        for n in 0..N {
            let v = f(n);
            lo = min(lo, v);
            hi = max(hi, v);
            sum += v;
        }
        (lo, hi, sum / N as f64)
    };
    let pos = |n| (coord(n, 0, PX), coord(n, 1, 500), coord(n, 2, PZ));
    let (f, r) = (fbm(), ridged());
    for three in [false, true] {
        let (lo, hi, mean) = stats(&|n| {
            let (x, y, z) = pos(n);
            if three {
                f.sample3(x, y, z)
            } else {
                f.sample2(x, z)
            }
        });
        std::println!("fbm 3D {three}: [{lo}, {hi}] mean {mean}");
        assert!(-FBM_BOUND <= lo && hi <= FBM_BOUND, "fbm [{lo}, {hi}]");
        assert!(lo < -0.4 && hi > 0.4, "fbm range barely used: [{lo}, {hi}]");
        assert!(abs(mean) < 0.03, "fbm mean {mean}");

        let (lo, hi, mean) = stats(&|n| {
            let (x, y, z) = pos(n);
            if three {
                r.sample3(x, y, z)
            } else {
                r.sample2(x, z)
            }
        });
        std::println!("ridged 3D {three}: [{lo}, {hi}] mean {mean}");
        assert!((-1.0..=1.0).contains(&lo) && (-1.0..=1.0).contains(&hi));
        assert!(
            lo < -0.6 && hi > 0.3,
            "ridged range barely used: [{lo}, {hi}]"
        );
        // Ridged is skewed low (most of the field is between ridges).
        assert!(-0.7 < mean && mean < 0.0, "ridged mean {mean}");
    }
}

/// Ridged is exactly in `[-1, 1]` even where an octave overshoots 1: the C1
/// overshoot point as a one-octave stack's only octave would be ideal, but
/// stacks derive their own seeds, so check the extreme inputs directly.
#[test]
fn ridged_is_exactly_bounded_on_overshooting_noise() {
    let s = stack(Fractal::Ridged, SEED, 3);
    for n in [
        1.0 + 8.0 * f64::EPSILON,
        -1.0 - 8.0 * f64::EPSILON,
        1.0,
        -1.0,
        0.0,
        -0.0,
    ] {
        let v = s.combine(|_| n);
        assert!((-1.0..=1.0).contains(&v), "{n} -> {v}");
    }
    assert_eq!(s.combine(|_| 0.0), 1.0);
    let f = stack(Fractal::Fbm, SEED, 3);
    assert_eq!(f.combine(|_| 1.0), 1.0);
    assert_eq!(f.combine(|_| -1.0), -1.0);
}

#[test]
fn every_octave_contributes() {
    for fractal in [Fractal::Fbm, Fractal::Ridged] {
        for octaves in 2..=6 {
            let (a, b) = (
                stack(fractal, SEED, octaves),
                stack(fractal, SEED, octaves - 1),
            );
            let mut differ = 0;
            for n in 0..500 {
                let (x, y, z) = (coord(n, 0, PX), coord(n, 1, 500), coord(n, 2, PZ));
                differ += usize::from(a.sample2(x, z) != b.sample2(x, z));
                differ += usize::from(a.sample3(x, y, z) != b.sample3(x, y, z));
            }
            assert!(differ > 990, "{fractal:?} {octaves}: only {differ} of 1000");
        }
    }
    // The warp really displaces.
    let w = warp();
    let t = stack(Fractal::Fbm, SEED ^ 2, 4);
    let mut differ = 0;
    for n in 0..500 {
        let (x, z) = (coord(n, 0, PX), coord(n, 2, PZ));
        differ += usize::from(w.sample2(x, z) != t.sample2(x, z));
    }
    assert!(differ > 495, "warp displaced only {differ} of 500");
}

/// One octave adds nothing hidden: a one-octave fBm is its periodic function
/// at the octave's lattice phase (module docs, "Lattice phase"), bit for bit,
/// at any gain. `coord` is on a `2^-10` m grid, so adding the whole-metre phase
/// to the position is exact and this compares against the public C2 function,
/// not the shifted variant the stack itself calls.
#[test]
fn one_octave_fbm_is_the_periodic_function_at_its_phase() {
    for gain in [1.0, 0.5, 0.3] {
        let s = Stack::new(&StackSpec {
            gain,
            ..spec(Fractal::Fbm, SEED, 1)
        })
        .unwrap();
        let per = Period::new([PX, PZ], 1024).unwrap();
        let [h, k] = s.shifts[0].map(|m| m as f64);
        let v = s.y_offsets[0];
        assert!(
            h != 0.0 && k != 0.0 && v != 0.0,
            "phase drawn as 0: {h} {k} {v}"
        );
        for n in 0..2000 {
            let (x, y, z) = (coord(n, 0, 3 * PX), coord(n, 1, 500), coord(n, 2, 3 * PZ));
            let p2 = periodic2(s.seeds[0], x + h, z + k, &per);
            assert_same(s.sample2(x, z), p2, "2D");
            let p3 = periodic3(s.seeds[0], x + h, y + v, z + k, &per);
            assert_same(s.sample3(x, y, z), p3, "3D");
        }
        for (x, z) in [(0.0, 0.0), (-0.0, -0.0)] {
            assert_same(s.sample2(x, z), periodic2(s.seeds[0], h, k, &per), "2D");
        }
        assert_same(s.sample2(f64::NAN, 1.0), 0.0, "2D NaN");
    }
}

/// Pearson correlation of two fields over a sample.
/// Random `y` too, so a 3D comparison averages over lattice phase.
fn correlation(f: impl Fn(f64, f64, f64) -> f64, g: impl Fn(f64, f64, f64) -> f64) -> f64 {
    let (mut sf, mut sg, mut sff, mut sgg, mut sfg) = (0.0, 0.0, 0.0, 0.0, 0.0);
    const N: u64 = 20_000;
    for n in 0..N {
        let (x, y, z) = (coord(n, 0, PX), coord(n, 1, 500), coord(n, 2, PZ));
        let (a, b) = (f(x, y, z), g(x, y, z));
        sf += a;
        sg += b;
        sff += a * a;
        sgg += b * b;
        sfg += a * b;
    }
    let n = N as f64;
    (sfg / n - sf / n * sg / n) / ((sff / n - sf * sf / n / n) * (sgg / n - sg * sg / n / n)).sqrt()
}

/// Different seeds give uncorrelated stacks.
///
/// fBm: every pair `|r| < 0.03`. Ridged is built from `|n|`, and the mean of
/// `|n|` over seeds is a fixed pattern within each lattice cell (zero at every
/// vertex), so two ridged stacks correlate by that pattern's autocorrelation
/// at their relative lattice phase. Before the seed-derived phase (module docs,
/// "Lattice phase") every pair sat at lag 0, the maximum: seeds 1, 2
/// correlated at ~0.08 (2D) / ~0.14 (3D) at 1024 m. Now the lag is random, so
/// the correlation averages out over seed pairs (`|mean r| < 0.03`), but an
/// individual pair still lands wherever the autocorrelation is at its lag:
/// measured max `|r|` ~0.10 (2D) / ~0.09 (3D) over 24 pairs. Removing that
/// per-pair residue needs a change to the ridged formula or noise basis, not a
/// phase; the bound below pins the residue so it cannot grow back to lag 0.
#[test]
fn seeds_decorrelate_and_octave_seeds_are_distinct() {
    // 64 m base wavelength: tens of thousands of cells in the sample region,
    // so sampling noise (~0.007) is well below the bounds; at 1024 m a few
    // octave-0 cells dominate and sampling noise alone reaches ~0.05.
    let short = |fractal, seed| {
        Stack::new(&StackSpec {
            wavelength_m: 64,
            ..spec(fractal, seed, 4)
        })
        .unwrap()
    };
    const PAIRS: u64 = 16;
    for (fractal, per_pair) in [(Fractal::Fbm, 0.03), (Fractal::Ridged, 0.15)] {
        let (mut sum2, mut sum3) = (0.0, 0.0);
        for p in 0..PAIRS {
            let (a, b) = (short(fractal, 1000 + 2 * p), short(fractal, 1001 + 2 * p));
            let rho2 = correlation(|x, _, z| a.sample2(x, z), |x, _, z| b.sample2(x, z));
            let rho3 = correlation(|x, y, z| a.sample3(x, y, z), |x, y, z| b.sample3(x, y, z));
            for rho in [rho2, rho3] {
                assert!(
                    abs(rho) < per_pair,
                    "{fractal:?} pair {p} correlates: {rho}"
                );
            }
            (sum2, sum3) = (sum2 + rho2, sum3 + rho3);
        }
        let (mean2, mean3) = (sum2 / PAIRS as f64, sum3 / PAIRS as f64);
        std::println!("{fractal:?}: mean rho 2D {mean2}, 3D {mean3}");
        assert!(abs(mean2) < 0.03 && abs(mean3) < 0.03, "{fractal:?} biased");
        let a = short(fractal, 1);
        let same = correlation(|x, _, z| a.sample2(x, z), |x, _, z| a.sample2(x, z));
        assert!(same > 0.999);
    }
    let s = stack(Fractal::Fbm, SEED, core::cmp::min(MAX_OCTAVES, 10));
    let seeds = &s.seeds[..s.octaves];
    for (i, a) in seeds.iter().enumerate() {
        assert_ne!(*a, SEED);
        for b in &seeds[i + 1..] {
            assert_ne!(a, b);
        }
    }
    // Not `seed + i`: neighbouring stack seeds share no octave seed.
    let t = stack(Fractal::Fbm, SEED + 1, 10);
    for a in seeds {
        assert!(!t.seeds[..10].contains(a));
    }
}

/// Golden digests: FNV-1a over output bits on a grid of `special` positions
/// plus far-away and awkward ones, per field.
fn digests() -> [u64; 7] {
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
    ];
    let xs: Vec<f64> = special(PX).iter().chain(&extra).copied().collect();
    let zs: Vec<f64> = special(PZ).iter().chain(&extra).copied().collect();
    fields().map(|(name, f)| {
        let ys: &[f64] = if name.ends_with('2') {
            &[0.0]
        } else {
            &[0.0, -0.0, 31.5, -511.75, 512.0]
        };
        let mut h = FNV_OFFSET;
        for &x in &xs {
            for &z in &zs {
                for &y in ys {
                    h = fnv(h, f(x, y, z));
                }
            }
        }
        h
    })
}

/// Golden digests over [`digests`]' grid, in `fields()` order: fBm, ridged,
/// warp 2D, then 3D, then the horizontal-only 3D warp (added in C5).
///
/// Same procedure as `noise::tests::GOLDEN_2D`: produced on the reference
/// platform (x86_64 Windows, Rust 1.95.0) from the failure message, identical
/// in debug and release; three-platform agreement is CI's job (C8). Regenerate
/// only for a deliberate output change, said so in the commit message, with
/// all three platforms agreeing before merge. Last regenerated for the
/// seed-derived lattice phase (C4 follow-up); C1/C2 goldens unchanged by it.
const GOLDEN: [u64; 7] = [
    0x1C72_D517_2CF8_7E2C,
    0x98DA_5ABF_5D41_2157,
    0x1349_463A_CB1F_297D,
    0x9FE0_8861_CEAE_BF55,
    0xA6C6_7671_835D_4997,
    0x0D6A_B3CE_BC9E_55AD,
    0xBD2F_278E_D3D6_C944,
];

#[test]
fn golden_grid() {
    let got = digests();
    assert_eq!(got, GOLDEN, "stack output changed: got {:#018X?}", got);
}

/// Out-of-domain horizontal input (module docs, "Inputs at or beyond 2^63"):
/// deterministic, finite and in range, for every field.
#[test]
fn out_of_domain_input_is_finite_and_in_range() {
    let far = [1e19, -1e19, 9.3e18, f64::MAX, -f64::MAX, 4.6e15, -4.6e15];
    for (name, f) in fields() {
        for &x in &far {
            for &z in &[0.5, x] {
                let v = f(x, 17.125, z);
                assert!(
                    v.is_finite() && (-FBM_BOUND..=FBM_BOUND).contains(&v),
                    "{name} at {x}, {z}: {v}"
                );
                assert_same(v, f(x, 17.125, z), name);
            }
        }
    }
}

/// The 3D vertical offsets (module docs) keep a stack off its octave-0
/// lattice: without them every point of the regular `W_0` grid would be
/// exactly 0 (fBm) or 1 (ridged), since every octave's lattice contains
/// octave 0's. So that a lost or broken offset fails more than the golden
/// digest, nearly all grid points must differ from those values.
#[test]
fn stacks_are_not_degenerate_on_the_base_lattice() {
    for (fractal, degenerate) in [(Fractal::Fbm, 0.0), (Fractal::Ridged, 1.0)] {
        for octaves in [2, 5] {
            let s = stack(fractal, SEED, octaves);
            let w = 1024.0;
            let mut off = 0;
            for i in 0..6 {
                for j in -3..3 {
                    for k in 0..6 {
                        let v = s.sample3(i as f64 * w, j as f64 * w, k as f64 * w);
                        off += usize::from(v != degenerate);
                    }
                }
            }
            assert!(
                off >= 6 * 6 * 6 - 2,
                "{fractal:?} {octaves} octaves: only {off} of 216 lattice points off {degenerate}"
            );
        }
    }
}
