//! Tick loop, entity storage and canonical tree hashing -- PLAN.md phase D.
//!
//! # Scaffolding versus convention
//!
//! The entity storage here is a stand-in that Bevy ECS replaces at M1. Do not
//! grow it into a general-purpose ECS: it will be discarded and it will fight
//! Bevy (`PROJECT.md` section 2.7). It holds one component type, has no
//! archetypes and no queries, and that is deliberate.
//!
//! The *conventions* around it are permanent and do carry into M1:
//!
//! - iteration by ascending stable ID, never storage order;
//! - field order declared by `#[hash(n)]`, never struct layout;
//! - a tree-shaped state hash, not a flat stream;
//! - one input log entry per tick, and a missing one is an error.
//!
//! Invest in those, not in the container.
//!
//! # The state hash is a tree, from the first commit
//!
//! A flat BLAKE3 stream over all entities is the obvious implementation, works
//! perfectly for replay comparison, and is useless at M8, where a commitment has
//! to prove one entity's inclusion without rehashing the world.
//!
//! So the hash is built as entity leaf -> chunk subtree -> world root even though
//! M0 has exactly one notional chunk. It costs almost nothing now and it means
//! the M0 tick root *becomes* the M8 state Merkle root instead of being replaced
//! by it (`PROJECT.md` section 2.2). [`InclusionProof`] is the part that proves
//! the shape is real rather than a tree-shaped API over a stream.
//!
//! # Why this crate is `no_std`
//!
//! Same reason as `polytope-fixed`: it makes `HashMap` iteration, libm calls and
//! `Instant::now` compile errors rather than lint findings. `alloc` is linked
//! because entity storage needs `Vec` and `BTreeSet`.
//!
//! File I/O for record/replay logs therefore lives in `polytope-testsim`, not
//! here. This crate produces and consumes recordings in memory.

#![no_std]

extern crate alloc;

// So that `#[derive(CanonicalHash)]`, which emits `::polytope_sim_core::` paths,
// also works inside this crate's own tests.
extern crate self as polytope_sim_core;

#[cfg(test)]
extern crate std;

mod edit;
mod entity;
mod hash;
mod player;
mod terrain;
mod tick;
mod world;

pub use edit::{
    Actor, CHUNK_EDGE, Control, INPUT_VERSION, InputCommand, MAX_FILL_VOLUME, PLACE_DENSITY, REACH,
    RejectReason, Rejection, SOLID_DENSITY, VoxelCoord, Y_MIN, apply_command, apply_edits,
    decode_commands, encode_commands, within_reach,
};
pub use entity::EntityId;
pub use hash::{
    CHUNK_INDEX, CanonicalHash, DepositProof, FieldSink, Hash, InclusionProof, SectionProof,
    canonical_bytes, chunk_node, chunk_root, deposit_branch_root, deposit_leaf_hash, leaf_hash,
    world_root,
};
pub use player::{EYE_HEIGHT, POS_FRAC_BITS, Player, step_players};
pub use polytope_hash_derive::CanonicalHash;
// The voxel vocabulary an `InputCommand` is written in.
pub use polytope_voxel::{MaterialId, Voxel};
pub use terrain::{Deposit, DepositId, EmptySections, SectionSource, Terrain};
// Re-exported rather than making consumers depend on `polytope-rng` directly.
// `SPEC.md` section 2 gives `polytope-testsim` exactly two edges, `-fixed` and
// `-sim-core`, and `polytope-netsim` exactly one, `-sim-core`, so a system that
// wants to roll has to reach `Purpose` through here. Widening the declared graph
// to hand out a type this crate already depends on would be the wrong repair.
//
// `SimRng` is here for `polytope-netsim`: a fault schedule has to be a pure
// function of `(seed, tick)` with no world to hang a `Roller` off, and `Roller`
// is deliberately constructible only from a `World`. Without this, the netsim
// harness could name a `Purpose` and not roll it.
pub use polytope_rng::{Class, Purpose, SimRng};
pub use tick::{
    Recording, ReplayError, Schedule, System, TICK_HZ, TickInput, advance_tick, replay, step,
    tick_to_nanos,
};
pub use world::{RestoreError, Roller, World};

#[cfg(test)]
mod tests;
