//! The initial world's layout: chunk index to [`ChunkDescriptor`]
//! (`SPEC.md` 7.3, 7.4, `PLAN.md` C8).
//!
//! SPEC 5 leaves the horizontal extent to the adjacency graph and SPEC 7.4
//! only says "contiguous in noise space" for initial chunks. This is the
//! simplest rule consistent with C4-C6, chosen here:
//!
//! - The initial world is a [`GRID`] x [`GRID`] torus of chunks (1024 m each),
//!   so the period is [`PERIOD_M`] = 4096 m on both horizontal axes: a
//!   multiple of 1024 m, of 32 m, and of the v3 lattice spacings.
//! - Chunk index `k` sits at grid `(k % GRID, k / GRID)`; its id is `k`, its
//!   `gen_origin` is `[gx * 1024, -512, gz * 1024]` (the -512 m datum offset
//!   the C4-C7 tests use), params are [`ReferenceParams::reference_v3`].
//! - Chunks `3` and `0` (and `12` and `0`) are neighbours across the wrap seam.
//!
//! The index is a creation-time convenience for tools; the descriptor, not the
//! index, is what generation reads (invariant 14).

use crate::density::{REFERENCE_STACK, ReferenceParams};
use crate::descriptor::{ChunkDescriptor, ChunkId};

/// Chunks per horizontal axis of the initial world.
pub const GRID: u32 = 4;
/// Chunks in the initial world.
pub const CHUNK_COUNT: u32 = GRID * GRID;
/// Chunk edge in metres.
pub const CHUNK_M: i64 = 1024;
/// The world's horizontal period `[x, z]` in metres.
pub const PERIOD_M: [i64; 2] = [GRID as i64 * CHUNK_M, GRID as i64 * CHUNK_M];

/// The descriptor of initial-world chunk `index`, or `None` past
/// [`CHUNK_COUNT`].
pub fn initial_chunk(seed: u64, index: u32) -> Option<ChunkDescriptor> {
    if index >= CHUNK_COUNT {
        return None;
    }
    let (gx, gz) = (i64::from(index % GRID), i64::from(index / GRID));
    ChunkDescriptor::new(
        ChunkId(u64::from(index)),
        [gx * CHUNK_M, -CHUNK_M / 2, gz * CHUNK_M],
        seed,
        REFERENCE_STACK,
        ReferenceParams::reference_v3(PERIOD_M).encode(),
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_is_contiguous_and_bounded() {
        let d5 = initial_chunk(42, 5).unwrap();
        assert_eq!(d5.gen_origin(), [1024, -512, 1024]);
        assert_eq!(d5.id(), ChunkId(5));
        assert_eq!(initial_chunk(42, 3).unwrap().gen_origin()[0], 3072);
        assert!(initial_chunk(42, CHUNK_COUNT).is_none());
        assert_eq!(PERIOD_M[0] % CHUNK_M, 0);
    }
}
