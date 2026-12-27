//! The generated world the sim thread is built on.

use crate::SourceFactory;
use polytope_worldgen::layout::initial_chunk;
use polytope_worldtool::WorldgenSections;

/// The section source of initial-world chunk `chunk` (`SPEC.md` 7.3, C8's
/// layout: a 4 x 4 torus, 16 chunks) generated from `seed`, or `None` past the
/// last chunk. Pass it as `BridgeConfig::source`. Presentation callers use this
/// instead of depending on worldgen: the bridge owns the sim side (`SPEC.md`
/// 11.2).
pub fn worldgen_source(seed: u64, chunk: u32) -> Option<SourceFactory> {
    let descriptor = initial_chunk(seed, chunk)?;
    Some(std::sync::Arc::new(move || {
        Box::new(WorldgenSections::new(&descriptor))
    }))
}

/// A world with nothing in it: starts at once, for client tests (a generated
/// world hashes 32768 sections before its first tick).
pub fn empty_source() -> SourceFactory {
    std::sync::Arc::new(|| Box::new(polytope_sim_core::EmptySections::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use polytope_voxel::SectionIndex;

    #[test]
    fn builds_sources_for_valid_chunks_only() {
        let source = worldgen_source(42, 0).unwrap();
        let _ = source().generate(SectionIndex::new(16, 16, 16).unwrap());
        assert!(worldgen_source(42, 16).is_none());
    }
}
