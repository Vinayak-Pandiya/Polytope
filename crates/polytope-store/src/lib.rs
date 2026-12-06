//! Canonical encoding, the `ChunkStore` trait and the redb backend --
//! `SPEC.md` section 10.
//!
//! # Class: determinism-relevant
//!
//! Not a sim crate, so std is permitted. Its output is still consensus: a save
//! loaded on any platform must reproduce the saved chunk root exactly.
//!
//! Every persisted record is hand-encoded with a format version. No serde
//! derives on anything hashed or persisted as sim state (`SPEC.md` section
//! 10.2). The backend holds opaque canonical bytes; sim state is rebuilt from
//! them in declared key order, never in the backend's iteration order.

mod memory_store;
mod record;
mod redb_store;
mod store;
#[cfg(test)]
mod store_tests;

pub use memory_store::InMemoryStore;
pub use redb_store::RedbStore;
pub use store::{
    ChunkKey, ChunkStore, LAYOUT_VERSION, SNAPSHOT_SLOTS, StoreError, delta_key, head_key,
    snapshot_key,
};

pub use record::{
    DELTA_VERSION, DEPOSIT_COUNTER_VERSION, DEPOSIT_SET_VERSION, DeltaRecord, DepositCounter,
    DepositSet, HEAD_VERSION, Head, KIND_DELTA, KIND_DEPOSIT_COUNTER, KIND_DEPOSIT_SET, KIND_HEAD,
    KIND_SNAPSHOT, LastCommit, MAX_DELTA_BODY, RecordError, SNAPSHOT_VERSION, SlotRef, Snapshot,
};
