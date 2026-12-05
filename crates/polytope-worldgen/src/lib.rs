//! Noise, the density pipeline, chunk descriptors and deposits (stage 5,
//! `density::deposit`) -- `SPEC.md`
//! section 7.
//!
//! # Where floats are legal
//!
//! Only under `src/noise` and `src/density`, which the lint holds to the
//! strict-`f64` policy
//! (`SPEC.md` section 7.2: noise is strict `f64`; the density pipeline ends
//! in the quantization boundary, which has to touch floats). Everything else in this
//! crate stays under the float ban, so the quantization from noise to `u8`
//! density and `MaterialId` (`SPEC.md` section 7.2) has to be a declared
//! boundary rather than something a float can leak past.
//!
//! # Class: sim
//!
//! Worldgen output is sim state: every client regenerates terrain from the seed
//! and must agree on every voxel. Every noise function, density stage and
//! deposit rule is therefore subject to the full determinism lint, and no
//! third-party noise crate may be used (`SPEC.md` section 7.1).
//!
//! Worldgen is `f(descriptor, section_index)`, never `f(chunk_coordinates)`:
//! chunks are hot-insertable, and a coordinate-keyed generator would change the
//! terrain of every chunk whose coordinate shifted (`SPEC.md` section 7.4).
//!
//! # Why this crate is `no_std`
//!
//! Same reason as `polytope-sim-core`. `alloc` is linked because noise stacks
//! and the density pipeline need `Vec`.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod density;
pub mod descriptor;
pub mod layout;
pub mod noise;

pub use density::{Deposit, Deposits, Generator, ReferenceParams, Stages, deposit_id};
pub use descriptor::{BlendProfile, ChunkDescriptor, ChunkId, DescriptorError, StackId};

use polytope_voxel::{Section, SectionIndex};

/// Worldgen: the generated content of section `index` of the chunk described
/// by `descriptor` (`SPEC.md` 6.5, 7.4). The only way to produce generated
/// voxels; it takes no chunk coordinate and no neighbour, so a chunk's
/// content cannot depend on where it sits in the adjacency graph.
///
/// Builds a fresh [`Generator`]. Callers generating many sections of one chunk
/// keep a [`Generator`] instead, which caches heightfield columns and gives
/// the same sections.
pub fn generate_section(descriptor: &ChunkDescriptor, index: SectionIndex) -> Section {
    Generator::new(descriptor).generate(index)
}
