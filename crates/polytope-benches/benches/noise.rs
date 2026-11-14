//! PLAN.md C1: OpenSimplex2 ns/sample, measured, not yet budgeted (`SPEC.md`
//! section 15 budgets worldgen as a whole, later).

use criterion::{Criterion, criterion_group, criterion_main};
use polytope_worldgen::noise::{noise2, noise3};
use std::hint::black_box;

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
}

criterion_group!(benches, noise);
criterion_main!(benches);
