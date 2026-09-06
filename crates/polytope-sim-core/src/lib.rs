//! Tick loop, entity storage and canonical state hashing.
//!
//! # Scaffolding versus convention
//!
//! The entity storage in this crate is a stand-in that Bevy ECS replaces at M1.
//! Do not grow it into a general-purpose ECS: it will be discarded and it will
//! fight Bevy (`PROJECT.md` section 2.7).
//!
//! The *conventions* around it are permanent and do carry into M1:
//! sorted-ID iteration, canonical field ordering, tree-shaped hashing, and the
//! tick loop contract. Invest in those, not in the container.
//!
//! # The state hash is a tree, from the first commit
//!
//! A flat BLAKE3 stream over all entities is the obvious implementation, works
//! perfectly for replay comparison, and is useless at M8, where a commitment has
//! to prove one entity's inclusion without rehashing the world.
//!
//! So the hash is built as entity leaf -> chunk subtree -> world root even though
//! M0 has exactly one notional chunk. It costs almost nothing now and it means
//! the M0 tick hash *becomes* the M8 state Merkle root instead of being replaced
//! by it (`PROJECT.md` section 2.2).
//!
//! # Why this crate is `no_std`
//!
//! Same reason as `polytope-fixed`: it makes `HashMap` iteration, libm calls and
//! `Instant::now` compile errors rather than lint findings. `alloc` is linked
//! because entity storage needs `Vec` and `BTreeMap`.
//!
//! File I/O for record/replay logs therefore lives in `polytope-testsim`, not
//! here. This crate produces and consumes logs in memory.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

// PLAN.md D1: stable u64 IDs, generation counters, sorted-ID iteration only.
// PLAN.md D2: canonical hashing derive with declared field order.
// PLAN.md D3: fixed 30 Hz tick loop, static system order.
// PLAN.md D4: record / replay producing a per-tick hash stream.
