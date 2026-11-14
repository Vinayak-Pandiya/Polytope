//! Voxels, section storage, canonical form, section hashing and edit
//! application -- `SPEC.md` section 6. So far (B1-B3): voxels, section working
//! storage, the canonical section encoding, and section hashing with the voxel
//! branch of a chunk's subtree.
//!
//! # Class: sim
//!
//! Every M0 invariant applies, and so does every source rule of
//! `cargo xtask lint-determinism`. Voxel state is consensus state: it feeds the
//! chunk root, and at M2 it feeds collision.
//!
//! A section (32 m, 32^3 voxels) is the storage, hashing and meshing unit. A
//! chunk is the 1024 m shard made of 32^3 sections. The words are not
//! interchangeable here or anywhere else (`SPEC.md` section 4).
//!
//! Only the canonical form of a section is ever hashed or persisted, never its
//! working encoding (`SPEC.md` section 6.3). No serde derives on anything in
//! this crate: canonical encodings are hand-written and versioned.
//!
//! # Why this crate is `no_std`
//!
//! Same reason as `polytope-sim-core`: `HashMap` iteration, libm calls and
//! `Instant::now` become compile errors rather than lint findings. `alloc` is
//! linked because paletted sections need `Vec`.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

mod branch;
mod section;
mod voxel;

#[cfg(test)]
mod tests;

pub use branch::{
    BRANCH_DEPTH, Hash, HashCounts, SECTION_COUNT, SectionIndex, SectionIndexOutOfRange,
    VoxelBranch, branch_root_from_path, section_leaf_hash, verify,
};
pub use section::{
    CANONICAL_VERSION, DecodeError, LocalPos, MAX_PALETTE_LEN, PositionOutOfRange, Representation,
    SECTION_EDGE, SECTION_VOLUME, Section,
};
pub use voxel::{InvalidVoxel, MaterialId, Voxel};
