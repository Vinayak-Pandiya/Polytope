//! PLAN.md C7: whole-chunk root, explicit vs on-demand default leaves. Its own
//! test binary, so its multi-second run does not share cores with
//! `worldgen_timing`'s per-section budget test.

use polytope_voxel::{VoxelBranch, section_leaf_hash};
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

/// An unedited chunk's root through the on-demand default leaves
/// equals the root of explicitly generating and hashing all 32,768 sections
/// (one warm generator each way), v1, v2 and v3. Timings are printed; the
/// assertion is only that on-demand is not slower beyond noise: the
/// non-uniform sections, which cost the same either way, dominate (C7 report).
#[test]
#[cfg_attr(debug_assertions, ignore = "timing is meaningful in release only")]
fn on_demand_root_matches_explicit_and_is_not_slower() {
    for (name, params) in [
        ("v1", ReferenceParams::reference([4096, 4096])),
        ("v2", ReferenceParams::reference_v2([4096, 4096])),
        ("v3", ReferenceParams::reference_v3([4096, 4096])),
    ] {
        let g = Generator::new(&descriptor(params));
        let start = Instant::now();
        let explicit = VoxelBranch::new().root(|i| section_leaf_hash(g.generate(i).canonical()));
        let explicit_t = start.elapsed();
        let g = Generator::new(&descriptor(params));
        let start = Instant::now();
        let fast = VoxelBranch::new().root(|i| g.default_leaf(i));
        let fast_t = start.elapsed();
        println!("{name}: chunk root explicit {explicit_t:?}, on-demand {fast_t:?}");
        assert_eq!(fast, explicit, "{name}");
        assert!(fast_t < explicit_t.mul_f64(1.5), "{name}");
    }
}
