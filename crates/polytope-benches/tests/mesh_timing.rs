//! PLAN.md E5 / SPEC.md 15: `mesh_section_with_borders` on worldgen surface
//! sections against the 1 ms budget. Reported, not asserted tightly; release
//! only. It lives here because the bridge's presentation subtree may not read
//! a clock (determinism lint).

use polytope_bridge::present::mesh_section_with_borders;
use polytope_voxel::{Representation, Section, SectionIndex};
use polytope_worldgen::density::REFERENCE_STACK;
use polytope_worldgen::{ChunkDescriptor, ChunkId, Generator, ReferenceParams};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[test]
#[cfg_attr(debug_assertions, ignore = "timing is meaningful in release only")]
fn bordered_section_meshing_time() {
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
    for &[x, y, z] in &picks {
        for k in 0..27i64 {
            ensure(
                &mut cache,
                &g,
                [x + k % 3 - 1, y + k / 9 - 1, z + k / 3 % 3 - 1],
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
    let mut t: Vec<Duration> = picks
        .iter()
        .map(|&c| {
            let start = Instant::now();
            std::hint::black_box(mesh_section_with_borders(get(c).unwrap(), |d| {
                get([0, 1, 2].map(|a| c[a] + i64::from(d[a])))
            }));
            start.elapsed()
        })
        .collect();
    t.sort();
    let q = |p: usize| t[(t.len() - 1) * p / 100];
    println!(
        "mesh_section_with_borders: n {}, median {:?}, p90 {:?}, max {:?}",
        t.len(),
        q(50),
        q(90),
        q(100)
    );
    assert!(q(90) < Duration::from_millis(5), "p90 {:?}", q(90));
}
