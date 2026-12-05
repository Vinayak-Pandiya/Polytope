//! Canonical encoding, the `ChunkStore` trait and the redb backend --
//! `SPEC.md` section 10. Empty until phase D.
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

mod record;

pub use record::{
    DELTA_VERSION, DEPOSIT_COUNTER_VERSION, DEPOSIT_SET_VERSION, DeltaRecord, DepositCounter,
    DepositSet, KIND_DELTA, KIND_DEPOSIT_COUNTER, KIND_DEPOSIT_SET, KIND_SNAPSHOT, MAX_DELTA_BODY,
    RecordError, SNAPSHOT_VERSION, Snapshot,
};
