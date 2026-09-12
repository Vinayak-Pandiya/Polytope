//! Benchmarks against the `SPEC.md` section 9 budget -- PLAN.md C6.
//!
//! The budget is stated relative to `f64` and to libm, so this file calls both
//! deliberately. That is why it lives in a crate the determinism lint does not
//! police: nothing here ships, and nothing in the workspace depends on it.
//!
//! Each group measures our implementation and its baseline side by side, so the
//! ratio comes from one run on one machine rather than from two numbers taken
//! apart. Inputs are drawn from `black_box`ed slices, so a benchmark cannot be
//! turned into a constant fold, and every loop sums its results so nothing is
//! dead.
//!
//! Results and the budget verdict are written up in `BENCHMARKS.md`.

use criterion::{Criterion, criterion_group, criterion_main};
use polytope_fixed::{Fx, FxAng};
use std::hint::black_box;

/// A deterministic spread of inputs, so two runs measure the same work.
fn stream(n: usize) -> Vec<u64> {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    (0..n)
        .map(|_| {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            x
        })
        .collect()
}

/// `Fx` values spread over roughly +/-1000, away from the saturation edges so
/// the measurement is of the common path.
fn fx_inputs(n: usize) -> Vec<Fx> {
    stream(n)
        .into_iter()
        .map(|v| Fx::from_bits((v >> 22) as i64 - (1 << 41)))
        .collect()
}

/// The same magnitudes as `f64`, so the two sides do comparable work.
fn f64_inputs(n: usize) -> Vec<f64> {
    fx_inputs(n)
        .into_iter()
        .map(|v| v.to_bits() as f64 / 4_294_967_296.0)
        .collect()
}

const N: usize = 1024;

/// SPEC.md 9: `Fx` multiply within 5x of `f64` multiply.
fn multiply(c: &mut Criterion) {
    let mut group = c.benchmark_group("multiply");
    let fx = fx_inputs(N);
    let fl = f64_inputs(N);

    group.bench_function("fx", |b| {
        b.iter(|| {
            let mut acc = Fx::ONE;
            for pair in black_box(&fx).chunks_exact(2) {
                acc = acc.saturating_add(pair[0].saturating_mul(pair[1]));
            }
            acc
        });
    });
    group.bench_function("f64", |b| {
        b.iter(|| {
            let mut acc = 0.0f64;
            for pair in black_box(&fl).chunks_exact(2) {
                acc += pair[0] * pair[1];
            }
            acc
        });
    });
    group.finish();
}

/// SPEC.md 9: transcendentals within 3x of their libm equivalents.
///
/// Three rows per function: the fixed-point implementation, the strict-`f64`
/// one, and libm. The middle row is the one that answers "what does refusing
/// libm cost", which the budget does not ask for but the `f64` physics domain
/// will want to know at M2.
fn transcendentals(c: &mut Criterion) {
    let fx = fx_inputs(N);
    let fl = f64_inputs(N);
    let angles: Vec<FxAng> = stream(N)
        .into_iter()
        .map(|v| FxAng::from_bits(v as i32))
        .collect();
    // Positive inputs for sqrt and ln, and a modest range for exp.
    let positive_fx: Vec<Fx> = fx.iter().map(|v| v.saturating_abs()).collect();
    let positive_f64: Vec<f64> = fl.iter().map(|v| if *v < 0.0 { -*v } else { *v }).collect();
    let small_fx: Vec<Fx> = fx
        .iter()
        .map(|v| v.saturating_div(Fx::from_int(100)))
        .collect();
    let small_f64: Vec<f64> = fl.iter().map(|v| v / 100.0).collect();

    macro_rules! trio {
        ($name:literal, $ours:expr, $strict:expr, $libm:expr) => {{
            let mut group = c.benchmark_group($name);
            group.bench_function("fx", |b| b.iter($ours));
            group.bench_function("f64_strict", |b| b.iter($strict));
            group.bench_function("f64_libm", |b| b.iter($libm));
            group.finish();
        }};
    }

    trio!(
        "sin_cos",
        || {
            let mut acc = Fx::ZERO;
            for a in black_box(&angles) {
                let (s, c) = a.sin_cos();
                acc = acc.saturating_add(s).saturating_add(c);
            }
            acc
        },
        || {
            let mut acc = 0.0f64;
            for x in black_box(&fl) {
                let (s, c) = polytope_f64::sin_cos(*x);
                acc += s + c;
            }
            acc
        },
        || {
            let mut acc = 0.0f64;
            for x in black_box(&fl) {
                let (s, c) = x.sin_cos();
                acc += s + c;
            }
            acc
        }
    );

    trio!(
        "atan2",
        || {
            let mut acc = 0i64;
            for pair in black_box(&fx).chunks_exact(2) {
                acc += i64::from(FxAng::atan2(pair[0], pair[1]).to_bits());
            }
            acc
        },
        || {
            let mut acc = 0.0f64;
            for pair in black_box(&fl).chunks_exact(2) {
                acc += polytope_f64::atan2(pair[0], pair[1]);
            }
            acc
        },
        || {
            let mut acc = 0.0f64;
            for pair in black_box(&fl).chunks_exact(2) {
                acc += pair[0].atan2(pair[1]);
            }
            acc
        }
    );

    trio!(
        "sqrt",
        || {
            let mut acc = Fx::ZERO;
            for x in black_box(&positive_fx) {
                acc = acc.saturating_add(x.sqrt());
            }
            acc
        },
        || {
            let mut acc = 0.0f64;
            for x in black_box(&positive_f64) {
                acc += polytope_f64::sqrt(*x);
            }
            acc
        },
        || {
            let mut acc = 0.0f64;
            for x in black_box(&positive_f64) {
                acc += x.sqrt();
            }
            acc
        }
    );

    trio!(
        "exp",
        || {
            let mut acc = Fx::ZERO;
            for x in black_box(&small_fx) {
                acc = acc.saturating_add(x.exp());
            }
            acc
        },
        || {
            let mut acc = 0.0f64;
            for x in black_box(&small_f64) {
                acc += polytope_f64::exp(*x);
            }
            acc
        },
        || {
            let mut acc = 0.0f64;
            for x in black_box(&small_f64) {
                acc += x.exp();
            }
            acc
        }
    );

    trio!(
        "ln",
        || {
            let mut acc = Fx::ZERO;
            for x in black_box(&positive_fx) {
                acc = acc.saturating_add(x.ln());
            }
            acc
        },
        || {
            let mut acc = 0.0f64;
            for x in black_box(&positive_f64) {
                acc += polytope_f64::ln(*x);
            }
            acc
        },
        || {
            let mut acc = 0.0f64;
            for x in black_box(&positive_f64) {
                acc += x.ln();
            }
            acc
        }
    );
}

/// Not in the SPEC.md 9 budget, but the two numbers most likely to be asked
/// about later: the cost of a Provable roll against a Bulk one.
fn randomness(c: &mut Criterion) {
    use polytope_rng::{Purpose, SimRng};
    const BULK: Purpose = Purpose::bulk(1);
    const PROVABLE: Purpose = Purpose::provable(1);

    let mut group = c.benchmark_group("roll");
    group.bench_function("bulk", |b| {
        b.iter(|| {
            let mut acc = 0u64;
            for tick in 0..64u64 {
                acc ^= SimRng::roll(black_box(7), tick, 3, BULK);
            }
            acc
        });
    });
    group.bench_function("provable", |b| {
        b.iter(|| {
            let mut acc = 0u64;
            for tick in 0..64u64 {
                acc ^= SimRng::roll(black_box(7), tick, 3, PROVABLE);
            }
            acc
        });
    });
    group.finish();
}

criterion_group!(budget, multiply, transcendentals, randomness);
criterion_main!(budget);
