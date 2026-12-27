//! The `ChunkStore` trait -- `SPEC.md` section 10.3, `PLAN.md` D2.
//!
//! The store holds opaque bytes (D1 record encodings). It never decodes them,
//! and this file and both backends import nothing from voxel or sim-core
//! (checked by a test in `store_tests.rs`).
//!
//! # Key layout
//!
//! Integers in keys are fixed-width **big-endian**, so byte order is numeric
//! order. redb orders `&[u8]` keys lexicographically, and
//! `BTreeMap<[u8; N], _>` likewise; both therefore iterate in ascending
//! (chunk, tick) order, which is the declared order. Nothing here depends on
//! insertion order or hashing.
//!
//! | table       | key                                  | value                  |
//! |-------------|--------------------------------------|------------------------|
//! | `meta`      | `b"layout"`                          | layout version, 1 byte |
//! | `snapshots` | chunk `u64` BE ++ slot `u8` (9)      | Snapshot record bytes  |
//! | `heads`     | chunk `u64` BE (8 bytes)             | Head record bytes      |
//! | `head_copies` | as `heads`                         | the same bytes again   |
//! | `deltas`    | chunk `u64` BE ++ tick `u64` BE (16) | DeltaRecord bytes      |
//!
//! A chunk has two snapshot **slots** (0 and 1) and a **head**: a small record,
//! opaque here, naming the slot that is current. A new snapshot is written to
//! the non-current slot (invisible: the head still names the old one), and only
//! a later commit of the head makes it current. That switch is the single
//! atomic promotion; see the persister for the protocol.
//!
//! Everything else in a chunk hangs off its head, so every `put_head` writes it
//! twice, in the same commit: the two can only differ if one was damaged at rest.
//! The store does not compare them; telling which is good takes a load.
//!
//! `chunk` is the raw `ChunkId` value (a 1024 m chunk, never a 32 m section).
//! SPEC 10 gives no key layout; this table is this crate's decision.
//!
//! # Transactions and crash semantics
//!
//! Writes are queued and take effect only at [`ChunkStore::commit`], which
//! applies the whole batch atomically: all of it is visible or none. Reads see
//! committed state only (a queued write is invisible until commit). On redb
//! the batch is one write transaction with immediate durability, so a process
//! killed mid-commit leaves the previous committed state (redb's copy-on-write
//! commit; D4 tests this). If any queued operation fails at commit, nothing
//! is applied and the queue is cleared.
//!
//! # Append order
//!
//! `append_delta(chunk, tick, ..)` requires `tick` strictly greater than the
//! highest tick currently in that chunk's log, checked at commit in queue
//! order; otherwise commit fails with [`StoreError::NonMonotonicTick`]. The
//! log is append-only, so an out-of-order or duplicate tick is a caller bug,
//! not something to silently reorder or overwrite. (After compaction empties a
//! log, any tick is accepted again; D3 owns not doing that.)

use std::fmt;

/// Raw `ChunkId`; the store does not interpret it.
pub type ChunkKey = u64;

/// Version 2: two snapshot slots per chunk and the `heads` table. Version 3: the
/// `head_copies` table.
pub const LAYOUT_VERSION: u8 = 3;

/// Snapshot slots per chunk.
pub const SNAPSHOT_SLOTS: u8 = 2;

pub fn snapshot_key(chunk: ChunkKey, slot: u8) -> [u8; 9] {
    let mut k = [0u8; 9];
    k[..8].copy_from_slice(&chunk.to_be_bytes());
    k[8] = slot;
    k
}

pub fn head_key(chunk: ChunkKey) -> [u8; 8] {
    chunk.to_be_bytes()
}

pub fn delta_key(chunk: ChunkKey, tick: u64) -> [u8; 16] {
    let mut k = [0u8; 16];
    k[..8].copy_from_slice(&chunk.to_be_bytes());
    k[8..].copy_from_slice(&tick.to_be_bytes());
    k
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// An append whose tick is not above the chunk's highest logged tick.
    NonMonotonicTick {
        chunk: ChunkKey,
        last: u64,
        tick: u64,
    },
    /// A snapshot slot `>= SNAPSHOT_SLOTS`.
    BadSlot(u8),
    /// The file's layout version is not [`LAYOUT_VERSION`].
    LayoutVersion(u8),
    /// The backend failed (I/O, corruption); message only, no redb types leak.
    Backend(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonMonotonicTick { chunk, last, tick } => write!(
                f,
                "delta tick {tick} for chunk {chunk} is not above the logged tick {last}"
            ),
            Self::BadSlot(s) => write!(f, "snapshot slot {s} out of range"),
            Self::LayoutVersion(v) => write!(
                f,
                "this save has store layout version {v}, and this build reads only version \
                 {LAYOUT_VERSION}; saves are not converted, so start a new world or use the \
                 build that wrote it"
            ),
            Self::Backend(m) => write!(f, "store backend: {m}"),
        }
    }
}

impl std::error::Error for StoreError {}

pub trait ChunkStore {
    /// Queue replacing the chunk's snapshot in `slot` (`< SNAPSHOT_SLOTS`;
    /// commit fails otherwise).
    fn put_snapshot(&mut self, chunk: ChunkKey, slot: u8, bytes: &[u8]);
    /// Queue replacing the chunk's head record and its copy.
    fn put_head(&mut self, chunk: ChunkKey, bytes: &[u8]);
    /// Queue a delta record at `tick` (see "Append order").
    fn append_delta(&mut self, chunk: ChunkKey, tick: u64, bytes: &[u8]);
    /// Queue deleting the chunk's deltas with tick `<= tick` (compaction).
    fn delete_deltas_through(&mut self, chunk: ChunkKey, tick: u64);
    /// Apply the queue atomically and durably.
    fn commit(&mut self) -> Result<(), StoreError>;
    /// Drop the queue without applying it.
    fn discard(&mut self);

    /// Committed snapshot bytes in `slot`, if any.
    fn get_snapshot(&self, chunk: ChunkKey, slot: u8) -> Result<Option<Vec<u8>>, StoreError>;
    /// Committed head record bytes, if any.
    fn get_head(&self, chunk: ChunkKey) -> Result<Option<Vec<u8>>, StoreError>;
    /// The copy of the committed head record, if any.
    fn get_head_copy(&self, chunk: ChunkKey) -> Result<Option<Vec<u8>>, StoreError>;
    /// Committed deltas with tick `>= from_tick`, ascending by tick.
    fn deltas_from(
        &self,
        chunk: ChunkKey,
        from_tick: u64,
    ) -> Result<Vec<(u64, Vec<u8>)>, StoreError>;
    /// Chunks holding a snapshot, head or any delta, ascending, no duplicates.
    fn chunks(&self) -> Result<Vec<ChunkKey>, StoreError>;
}

/// A queued write, shared by the backends.
#[derive(Debug, Clone)]
pub(crate) enum Op {
    Snapshot(ChunkKey, u8, Vec<u8>),
    Head(ChunkKey, Vec<u8>),
    Delta(ChunkKey, u64, Vec<u8>),
    DeleteThrough(ChunkKey, u64),
}
