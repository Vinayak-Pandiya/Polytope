//! M1 `SPEC.md` section 15: "generate one surface-intersecting section
//! < 2 ms". A timing test rather than a benchmark so it can assert; it lives
//! here because the sim crates may not read a clock. Release only: debug
//! timings mean nothing.
//!
//! Every surface section is timed with a **cold** generator (column cache
//! empty), so its column is part of the cost; uniform sections are timed with
//! a warm one, the common case once a column has been touched. The C4
//! (v1), the C5 (v2: overhangs, caves, strata) and the C6 (v3: deposits)
//! reference params.

use polytope_voxel::{Representation, SectionIndex};
use polytope_worldgen::density::REFERENCE_STACK;
use polytope_worldgen::{ChunkDescriptor, ChunkId, Generator, ReferenceParams};
use std::time::{Duration, Instant};

fn descriptor(params: ReferenceParams) -> ChunkDescriptor {
    ChunkDescriptor::new(
        ChunkId(1),
        [0, -512, 0],
        42,
        REFERENCE_STACK,
        params.encode(),
    )
    .unwrap()
}

/// Prints median, p90 and max; returns `(median, p90)`. The max is reported
/// but never asserted: one scheduler hiccup under parallel tests (a 14 ms
/// outlier) says nothing about the generator.
fn stats(name: &str, mut t: Vec<Duration>) -> (Duration, Duration) {
    t.sort();
    let at = |q: usize| t[(t.len() - 1) * q / 100];
    println!(
        "{name}: n {}, median {:?}, p90 {:?}, max {:?}",
        t.len(),
        at(50),
        at(90),
        at(100)
    );
    (at(50), at(90))
}

fn time_sections(name: &str, d: &ChunkDescriptor) -> (Duration, Duration) {
    // Which sections of a column sample are surface sections: those that do
    // not generate uniform.
    let warm = Generator::new(d);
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
        let g = Generator::new(d);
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
    let timed = stats(&format!("{name}: non-uniform section, cold column"), cold);
    stats(&format!("{name}: uniform section, warm column"), flat);
    timed
}

#[test]
#[cfg_attr(debug_assertions, ignore = "timing is meaningful in release only")]
fn surface_section_under_budget() {
    let timed = [
        time_sections("v1", &descriptor(ReferenceParams::reference([4096, 4096]))),
        time_sections(
            "v2",
            &descriptor(ReferenceParams::reference_v2([4096, 4096])),
        ),
        time_sections(
            "v3",
            &descriptor(ReferenceParams::reference_v3([4096, 4096])),
        ),
    ];
    // The budget is a 2 ms median on the reference machine (SPEC 15), and the
    // printed numbers are what to compare against it. The asserts are a
    // regression tripwire with 2.5x headroom for a shared or loaded runner:
    // asserting the budget itself flaked under parallel load (D1 tester,
    // medians 2.8-3.9 ms on a saturated machine). The max is printed only.
    for (median, p90) in timed {
        assert!(median < Duration::from_millis(5), "median {median:?}");
        assert!(p90 < Duration::from_millis(10), "p90 {p90:?}");
    }
}

/// Every section of one chunk, one warm generator, in index order: what C7's
/// explicit path and C8's gate pay per chunk. Reported, not budgeted (SPEC 15
/// has no whole-chunk budget; SPEC 7.7 generates lazily).
#[test]
#[cfg_attr(debug_assertions, ignore = "timing is meaningful in release only")]
fn full_chunk_time() {
    for (name, params) in [
        ("v1", ReferenceParams::reference([4096, 4096])),
        ("v2", ReferenceParams::reference_v2([4096, 4096])),
        ("v3", ReferenceParams::reference_v3([4096, 4096])),
    ] {
        let g = Generator::new(&descriptor(params));
        let start = Instant::now();
        let mut uniform = 0;
        for x in 0..32 {
            for z in 0..32 {
                for y in 0..32 {
                    let s = g.generate(SectionIndex::new(x, y, z).unwrap());
                    uniform += usize::from(s.representation() == Representation::Uniform);
                }
            }
        }
        println!(
            "{name}: full chunk (32768 sections, {uniform} uniform) in {:?}",
            start.elapsed()
        );
    }
}
