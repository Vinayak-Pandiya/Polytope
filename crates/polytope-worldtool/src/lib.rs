//! The worldgen-backed [`SectionSource`]: the seam between `polytope-sim-core`'s
//! voxel branch and `polytope-worldgen` (PLAN.md C4).
//!
//! # Why it lives here
//!
//! sim-core declares [`SectionSource`] and must not depend on worldgen
//! (`DECLARED_INTERNAL_EDGES` in `xtask/src/lint.rs`; worldgen's manifest
//! keeps the door open for sim-core to sit above it one day, so worldgen must
//! not depend on sim-core either). This crate already depends on both, and is
//! where the C8 gate's chunk roots will be computed, so the impl lives here
//! and no layering edge changes. The bridge will need the same source at
//! phase F: that is the moment to choose between a `sim-core -> worldgen` or
//! `bridge -> worldgen` edge, deliberately, in the lint table.
//!
//! # Class: sim
//!
//! As the binary: every source rule of the determinism lint applies.

use polytope_sim_core::SectionSource;
use polytope_voxel::{Section, SectionIndex};
use polytope_worldgen::{ChunkDescriptor, Generator};

/// Generated sections of one chunk, `worldgen(descriptor, section_index)`.
///
/// `default_leaf` is the trait's naive one (hash of the generated canonical
/// bytes); C7 brings the fast on-demand path.
#[derive(Debug)]
pub struct WorldgenSections {
    generator: Generator,
}

impl WorldgenSections {
    pub fn new(descriptor: &ChunkDescriptor) -> Self {
        Self {
            generator: Generator::new(descriptor),
        }
    }
}

impl SectionSource for WorldgenSections {
    fn generate(&self, index: SectionIndex) -> Section {
        self.generator.generate(index)
    }
}

#[cfg(test)]
mod tests {
    use super::WorldgenSections;
    use polytope_sim_core::{SectionSource, Terrain};
    use polytope_voxel::{LocalPos, SectionIndex, section_leaf_hash};
    use polytope_worldgen::density::REFERENCE_STACK;
    use polytope_worldgen::{ChunkDescriptor, ChunkId, ReferenceParams, generate_section};

    fn descriptor() -> ChunkDescriptor {
        let params = ReferenceParams::reference([4096, 4096]).encode();
        ChunkDescriptor::new(ChunkId(3), [0, -512, 0], 42, REFERENCE_STACK, params).unwrap()
    }

    /// Through the seam, sim-core sees exactly worldgen's sections: the same
    /// default leaf as hashing `generate_section` directly, and the same
    /// voxels when it reads an unedited section.
    #[test]
    fn terrain_sees_generated_sections() {
        let d = descriptor();
        let terrain = Terrain::new(Box::new(WorldgenSections::new(&d)));
        let source = WorldgenSections::new(&d);
        for (x, y, z) in [(0, 0, 0), (5, 15, 9), (5, 16, 9), (31, 31, 31)] {
            let index = SectionIndex::new(x, y, z).unwrap();
            let mut want = generate_section(&d, index);
            assert_eq!(
                source.default_leaf(index),
                section_leaf_hash(want.canonical())
            );
            assert_eq!(terrain.section_canonical(index), want.canonical());
            for l in [0, 13, 31] {
                let local = LocalPos::new(l, 31 - l, l).unwrap();
                assert_eq!(terrain.voxel(index, local), want.get(local));
            }
        }
    }
}
