//! M1 `SPEC.md` section 15: "generate one surface-intersecting section
//! < 2 ms" (PLAN.md C4). Surface sections with a cold and a warm heightfield
//! column cache, and a uniform section with a warm one.

use criterion::{Criterion, criterion_group, criterion_main};
use polytope_voxel::SectionIndex;
use polytope_worldgen::density::REFERENCE_STACK;
use polytope_worldgen::{ChunkDescriptor, ChunkId, Generator, ReferenceParams};
use std::hint::black_box;

fn worldgen(c: &mut Criterion) {
    let params = ReferenceParams::reference([4096, 4096]).encode();
    let d = ChunkDescriptor::new(ChunkId(1), [0, -512, 0], 42, REFERENCE_STACK, params).unwrap();
    // A surface section and an all-air one of the same column (see the
    // timing test for how surface sections are found).
    let surface = SectionIndex::new(5, 16, 9).unwrap();
    let air = SectionIndex::new(5, 31, 9).unwrap();
    let mut group = c.benchmark_group("C4 worldgen");
    group.bench_function("surface section, cold column", |b| {
        b.iter(|| black_box(Generator::new(&d).generate(surface)))
    });
    let warm = Generator::new(&d);
    group.bench_function("surface section, warm column", |b| {
        b.iter(|| black_box(warm.generate(surface)))
    });
    group.bench_function("uniform section, warm column", |b| {
        b.iter(|| black_box(warm.generate(air)))
    });
    group.finish();
}

criterion_group!(benches, worldgen);
criterion_main!(benches);
