//! PLAN.md C1, C2 and C3: OpenSimplex2, periodic noise and fractal stack
//! ns/sample, measured, not yet budgeted (`SPEC.md` section 15 budgets
//! worldgen as a whole, later).

use criterion::{Criterion, criterion_group, criterion_main};
use polytope_worldgen::noise::{
    Fractal, Period, Stack, StackSpec, Warp, noise2, noise3, periodic2, periodic3,
};
use std::hint::black_box;

/// A named 2D / 3D field under benchmark.
type Named2<'a> = (&'static str, &'a dyn Fn(f64, f64) -> f64);
type Named3<'a> = (&'static str, &'a dyn Fn(f64, f64, f64) -> f64);

const SEED: u64 = 0x504F_4C59_544F_5045;
/// Samples per iteration; spread over many cells so the lattice hash is hit.
const N: u64 = 4096;

fn noise(c: &mut Criterion) {
    let mut group = c.benchmark_group("C1 OpenSimplex2");
    group.throughput(criterion::Throughput::Elements(N));
    group.bench_function("noise2", |b| {
        b.iter(|| {
            let mut acc = 0.0;
            for i in 0..N {
                let x = i as f64 * 0.173;
                acc += noise2(black_box(SEED), x, x * 0.61 - 40.0);
            }
            black_box(acc)
        })
    });
    group.bench_function("noise3", |b| {
        b.iter(|| {
            let mut acc = 0.0;
            for i in 0..N {
                let x = i as f64 * 0.173;
                acc += noise3(black_box(SEED), x, x * 0.37 - 20.0, x * 0.61 - 40.0);
            }
            black_box(acc)
        })
    });
    group.finish();

    // Same sample positions, one cell per metre so the lattice is walked at
    // the same rate as C1's, on a 16-chunk square world.
    let per = Period::new([16 * 1024, 16 * 1024], 1).unwrap();
    let mut group = c.benchmark_group("C2 periodic");
    group.throughput(criterion::Throughput::Elements(N));
    group.bench_function("periodic2", |b| {
        b.iter(|| {
            let mut acc = 0.0;
            for i in 0..N {
                let x = i as f64 * 0.173;
                acc += periodic2(black_box(SEED), x, x * 0.61 - 40.0, &per);
            }
            black_box(acc)
        })
    });
    group.bench_function("periodic3", |b| {
        b.iter(|| {
            let mut acc = 0.0;
            for i in 0..N {
                let x = i as f64 * 0.173;
                acc += periodic3(black_box(SEED), x, x * 0.37 - 20.0, x * 0.61 - 40.0, &per);
            }
            black_box(acc)
        })
    });
    group.finish();

    // C3: same sample positions, metres, on the same world.
    let stack = |fractal, seed, octaves, wavelength_m| {
        Stack::new(&StackSpec {
            fractal,
            seed,
            octaves,
            wavelength_m,
            lacunarity: 2,
            gain: 0.5,
            period_m: [16 * 1024, 16 * 1024],
        })
        .unwrap()
    };
    let fbm4 = stack(Fractal::Fbm, SEED, 4, 1024);
    let fbm8 = stack(Fractal::Fbm, SEED, 8, 1024);
    let ridged4 = stack(Fractal::Ridged, SEED, 4, 1024);
    // 4-octave target, three 2-octave offset stacks.
    let offset = |seed| stack(Fractal::Fbm, seed, 2, 256);
    let warp = Warp::new(
        fbm4.clone(),
        [offset(SEED ^ 1), offset(SEED ^ 2), offset(SEED ^ 3)],
        32.0,
    )
    .unwrap();
    let mut group = c.benchmark_group("C3 stacks");
    group.throughput(criterion::Throughput::Elements(N));
    let two: [Named2; 4] = [
        ("fbm2 4 oct", &|x, z| fbm4.sample2(x, z)),
        ("fbm2 8 oct", &|x, z| fbm8.sample2(x, z)),
        ("ridged2 4 oct", &|x, z| ridged4.sample2(x, z)),
        ("warp2 4+2x2 oct", &|x, z| warp.sample2(x, z)),
    ];
    for (name, f) in two {
        group.bench_function(name, |b| {
            b.iter(|| {
                let mut acc = 0.0;
                for i in 0..N {
                    let x = black_box(i as f64 * 0.173);
                    acc += f(x, x * 0.61 - 40.0);
                }
                black_box(acc)
            })
        });
    }
    let three: [Named3; 4] = [
        ("fbm3 4 oct", &|x, y, z| fbm4.sample3(x, y, z)),
        ("fbm3 8 oct", &|x, y, z| fbm8.sample3(x, y, z)),
        ("ridged3 4 oct", &|x, y, z| ridged4.sample3(x, y, z)),
        ("warp3 4+3x2 oct", &|x, y, z| warp.sample3(x, y, z)),
    ];
    for (name, f) in three {
        group.bench_function(name, |b| {
            b.iter(|| {
                let mut acc = 0.0;
                for i in 0..N {
                    let x = black_box(i as f64 * 0.173);
                    acc += f(x, x * 0.37 - 20.0, x * 0.61 - 40.0);
                }
                black_box(acc)
            })
        });
    }
    group.finish();
}

criterion_group!(benches, noise);
criterion_main!(benches);
