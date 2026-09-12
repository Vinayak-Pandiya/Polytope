//! The third `SPEC.md` section 9 bullet -- PLAN.md E1 and E1b.
//!
//! "`polytope-testsim` at 512 bodies sustains >= 1000 ticks/second
//! single-threaded on the reference machine." `SPEC.md` recorded that this was
//! "not measurable until Phase E"; E1 and E1b are Phase E, so it is measurable
//! now and this is the measurement.
//!
//! Both variants run the same recording through `replay`, which is the same
//! path the replay gate uses -- so what is measured is a whole tick including
//! the state root, not just the solver.

use criterion::{Criterion, criterion_group, criterion_main};
use polytope_sim_core::{Recording, TickInput, replay};
use polytope_testsim::sim::BODY_COUNT;
use polytope_testsim::{fixed, strict_f64};
use std::hint::black_box;

/// Long enough to be past the opening fall and into steady collision traffic,
/// short enough that Criterion can take a useful number of samples.
const TICKS: u64 = 300;

const SEED: u64 = 0x504F_4C59_544F_5045;

fn quiet(ticks: u64) -> Recording {
    Recording::new(SEED, (0..ticks).map(|_| TickInput::empty()).collect())
}

fn toy_simulation(c: &mut Criterion) {
    let recording = quiet(TICKS);
    let mut group = c.benchmark_group("section 9: testsim tick rate");
    // One "element" is one tick, so Criterion reports ticks/second directly and
    // the budget can be read off without arithmetic.
    group.throughput(criterion::Throughput::Elements(TICKS));

    group.bench_function("E1 fixed-point, 512 bodies", |b| {
        b.iter(|| {
            let mut world = fixed::build_world(SEED, BODY_COUNT);
            let stream = replay(&mut world, fixed::schedule(), black_box(&recording), TICKS)
                .expect("replay");
            black_box(stream.len())
        });
    });

    group.bench_function("E1b strict-f64, 512 bodies", |b| {
        b.iter(|| {
            let mut world = strict_f64::build_world(SEED, BODY_COUNT);
            let stream = replay(
                &mut world,
                strict_f64::schedule(),
                black_box(&recording),
                TICKS,
            )
            .expect("replay");
            black_box(stream.len())
        });
    });

    group.finish();
}

criterion_group!(benches, toy_simulation);
criterion_main!(benches);
