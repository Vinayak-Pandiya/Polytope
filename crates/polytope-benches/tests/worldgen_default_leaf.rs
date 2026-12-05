//! PLAN.md C7: whole-chunk root, explicit vs on-demand default leaves. Its own
//! test binary, so its multi-second run does not share cores with
//! `worldgen_timing`'s per-section budget test.

use polytope_voxel::{SectionIndex, VoxelBranch, section_leaf_hash};
use polytope_worldgen::density::REFERENCE_STACK;
use polytope_worldgen::{ChunkDescriptor, ChunkId, Generator, ReferenceParams};
use std::time::Instant;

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

/// Every 61st section: 538 of the chunk's 32,768, the same uniform/non-uniform
/// mix, at every height. The unclassified baseline is too slow for a full chunk.
fn sample() -> impl Iterator<Item = SectionIndex> {
    (0..32768u32)
        .step_by(61)
        .map(|k| SectionIndex::from_bits(k as u16).unwrap())
}

/// PLAN.md C7, v1/v2/v3, release only. Printed rows, per version:
/// - full chunk root, on-demand vs classified generate (one warm generator
///   each): roots must be equal; the time is only printed (the classifier is
///   shared, so there is nothing to win there).
/// - the acceptance baseline: explicitly generating every section voxel by
///   voxel (classification off), canonicalizing and hashing, on the sample
///   above (a full unclassified chunk takes minutes). Leaves must be equal
///   and on-demand must be at least 1.5x faster on the same sample.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing is meaningful in release only")]
fn on_demand_matches_unclassified_explicit_and_is_faster() {
    for (name, params) in [
        ("v1", ReferenceParams::reference([4096, 4096])),
        ("v2", ReferenceParams::reference_v2([4096, 4096])),
        ("v3", ReferenceParams::reference_v3([4096, 4096])),
    ] {
        let d = descriptor(params);
        let g = Generator::new(&d);
        let start = Instant::now();
        let classified = VoxelBranch::new().root(|i| section_leaf_hash(g.generate(i).canonical()));
        let classified_t = start.elapsed();
        let g = Generator::new(&d);
        let start = Instant::now();
        let fast = VoxelBranch::new().root(|i| g.default_leaf(i));
        let fast_t = start.elapsed();
        println!("{name}: chunk root classified {classified_t:?}, on-demand {fast_t:?}");
        assert_eq!(fast, classified, "{name}");

        let g = Generator::new(&d);
        let start = Instant::now();
        let explicit: Vec<_> = sample()
            .map(|i| section_leaf_hash(g.generate_inner(i, false).canonical()))
            .collect();
        let explicit_t = start.elapsed();
        let g = Generator::new(&d);
        let start = Instant::now();
        let on_demand: Vec<_> = sample().map(|i| g.default_leaf(i)).collect();
        let on_demand_t = start.elapsed();
        println!(
            "{name}: {} sections, unclassified explicit {explicit_t:?}, on-demand {on_demand_t:?}",
            explicit.len()
        );
        assert_eq!(on_demand, explicit, "{name}");
        assert!(on_demand_t * 3 < explicit_t * 2, "{name}");
    }
}
