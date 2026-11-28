//! M1 `SPEC.md` section 15: "generate one surface-intersecting section
//! < 2 ms". A timing test rather than a benchmark so it can assert; it lives
//! here because the sim crates may not read a clock. Release only: debug
//! timings mean nothing.
//!
//! Every surface section is timed with a **cold** generator (column cache
//! empty), so its heightfield column is part of the cost; uniform sections
//! are timed with a warm one, the common case once a column has been touched.

use polytope_voxel::{Representation, SectionIndex};
use polytope_worldgen::density::REFERENCE_STACK;
use polytope_worldgen::{ChunkDescriptor, ChunkId, Generator, ReferenceParams};
use std::time::{Duration, Instant};

fn descriptor() -> ChunkDescriptor {
    let params = ReferenceParams::reference([4096, 4096]).encode();
    ChunkDescriptor::new(ChunkId(1), [0, -512, 0], 42, REFERENCE_STACK, params).unwrap()
}

fn stats(name: &str, mut t: Vec<Duration>) -> Duration {
    t.sort();
    let at = |q: usize| t[(t.len() - 1) * q / 100];
    println!(
        "{name}: n {}, median {:?}, p90 {:?}, max {:?}",
        t.len(),
        at(50),
        at(90),
        at(100)
    );
    at(100)
}

#[test]
#[cfg_attr(debug_assertions, ignore = "timing is meaningful in release only")]
fn surface_section_under_budget() {
    let d = descriptor();
    // Which sections of a column sample are surface sections.
    let warm = Generator::new(&d);
    let mut surface = Vec::new();
    let mut uniform = Vec::new();
    for c in 0..64u8 {
        let (x, z) = ((c * 7) % 32, (c * 13 + 5) % 32);
        for y in 0..32 {
            let i = SectionIndex::new(x, y, z).unwrap();
            let s = warm.generate(i);
            if s.representation() == Representation::Uniform {
                uniform.push(i);
            } else {
                surface.push(i);
            }
        }
    }
    let mut cold = Vec::new();
    for &i in &surface {
        let g = Generator::new(&d);
        let start = Instant::now();
        std::hint::black_box(g.generate(i));
        cold.push(start.elapsed());
    }
    let mut flat = Vec::new();
    for &i in &uniform {
        let start = Instant::now();
        std::hint::black_box(warm.generate(i));
        flat.push(start.elapsed());
    }
    let worst = stats("surface section, cold column", cold);
    stats("uniform section, warm column", flat);
    // Generous: the budget is 2 ms on the reference machine; a shared CI
    // runner gets 2.5x before this fails. The printed median is the number to
    // compare against SPEC 15.
    assert!(
        worst < Duration::from_millis(5),
        "worst surface section {worst:?}"
    );
}
