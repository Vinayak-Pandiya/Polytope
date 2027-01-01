//! PLAN.md E5 / SPEC.md 15: the meshing budget on worldgen surface sections, as
//! a regression tripwire; release only. Single-threaded. It lives here because
//! the bridge's presentation subtree may not read a clock (determinism lint).
//!
//! The budget (SPEC 15) is "mesh one section, LOD 0 < 1 ms", printed here and
//! judged in BENCHMARKS.md. The asserts are at least three times what a loaded
//! machine measured, so only a regression fails them. "Edit -> visible on the
//! first presented frame" is timed as the worst single-voxel edit, a section
//! corner, which dirties the 8 sections whose bordered fields read that voxel.
//!
//! `cargo test -p polytope-benches --release --test mesh_timing -- --nocapture`

use polytope_bridge::present::mesh_section_with_borders;
use polytope_voxel::{Representation, Section, SectionIndex};
use polytope_worldgen::density::REFERENCE_STACK;
use polytope_worldgen::{ChunkDescriptor, ChunkId, Generator, ReferenceParams};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Median and p90 of `t`, printed with the max under `what`.
fn quantiles(what: &str, mut t: Vec<Duration>) -> (Duration, Duration) {
    t.sort();
    let q = |p: usize| t[(t.len() - 1) * p / 100];
    println!(
        "{what}: n {}, median {:?}, p90 {:?}, max {:?}",
        t.len(),
        q(50),
        q(90),
        q(100)
    );
    (q(50), q(90))
}

#[test]
#[cfg_attr(debug_assertions, ignore = "timing is meaningful in release only")]
fn meshing_has_not_regressed() {
    let d = ChunkDescriptor::new(
        ChunkId(1),
        [0, -512, 0],
        42,
        REFERENCE_STACK,
        ReferenceParams::reference_v3([4096, 4096]).encode(),
    )
    .unwrap();
    let g = Generator::new(&d);
    let mut cache: BTreeMap<u16, Section> = BTreeMap::new();
    fn ensure(cache: &mut BTreeMap<u16, Section>, g: &Generator, p: [i64; 3]) {
        if p.iter().all(|v| (0..32).contains(v)) {
            let i = SectionIndex::new(p[0] as u8, p[1] as u8, p[2] as u8).unwrap();
            cache.entry(i.bits()).or_insert_with(|| g.generate(i));
        }
    }
    let mut picks = Vec::new();
    for c in 0..64u8 {
        let (x, z) = (i64::from(c * 7 % 32), i64::from((c * 13 + 5) % 32));
        for y in 0..32 {
            ensure(&mut cache, &g, [x, y, z]);
            let i = SectionIndex::new(x as u8, y as u8, z as u8).unwrap();
            if cache[&i.bits()].representation() != Representation::Uniform {
                picks.push([x, y, z]);
            }
        }
    }
    picks.truncate(200);
    // Each pick, the 7 sections past it, and all of their neighbours.
    for &[x, y, z] in &picks {
        for k in 0..64i64 {
            ensure(
                &mut cache,
                &g,
                [x + k % 4 - 1, y + k / 16 - 1, z + k / 4 % 4 - 1],
            );
        }
    }
    let get = |p: [i64; 3]| {
        p.iter().all(|v| (0..32).contains(v)).then(|| {
            &cache[&SectionIndex::new(p[0] as u8, p[1] as u8, p[2] as u8)
                .unwrap()
                .bits()]
        })
    };
    let mesh = |c: [i64; 3]| {
        if let Some(s) = get(c) {
            std::hint::black_box(mesh_section_with_borders(s, |d| {
                get([0, 1, 2].map(|a| c[a] + i64::from(d[a])))
            }));
        }
    };
    let time = |f: &dyn Fn()| {
        let start = Instant::now();
        f();
        start.elapsed()
    };

    let one = picks.iter().map(|&c| time(&|| mesh(c))).collect();
    let (median, p90) = quantiles("mesh one section, LOD 0", one);
    let edit = picks
        .iter()
        .map(|&c| {
            time(&|| {
                for k in 0..8i64 {
                    mesh([c[0] + (k & 1), c[1] + (k >> 1 & 1), c[2] + (k >> 2)]);
                }
            })
        })
        .collect();
    let (edit_median, edit_p90) = quantiles("remesh after a corner edit (8 sections)", edit);

    println!(
        "budget, LOD 0 median < 1 ms: {}",
        if median < Duration::from_millis(1) {
            "met"
        } else {
            "NOT MET"
        }
    );
    assert!(median < Duration::from_millis(3), "median {median:?}");
    assert!(p90 < Duration::from_millis(10), "p90 {p90:?}");
    assert!(edit_median < Duration::from_millis(25), "{edit_median:?}");
    assert!(edit_p90 < Duration::from_millis(60), "{edit_p90:?}");
}
