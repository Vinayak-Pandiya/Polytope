//! The persister: delta log, snapshots, compaction and load -- `PLAN.md` D3,
//! `SPEC.md` 10.1.
//!
//! # Records
//!
//! * One [`DeltaRecord`] per tick whose input is non-empty, body = the exact
//!   `TickInput` bytes the sim consumed (invariant 11: the input log is the
//!   replay source). Empty ticks are not stored; replay advances through them
//!   with empty input. Key = `world.tick()` before `advance_tick`.
//! * A snapshot at tick `T` is the state before tick `T`'s input. Replay after
//!   it starts at records with tick `>= T`.
//!
//! # Slots, head and compaction (never delete before promotion)
//!
//! A chunk has two snapshot slots and a [`Head`] record naming the current one
//! with a checksum of its whole encoded bytes, the world seed and the descriptor
//! hash. [`Persister::checkpoint`]:
//! 1. commit queued deltas;
//! 2. write the new snapshot into the NON-current slot and commit (the head
//!    still names the old slot, so nothing observable changed);
//! 3. VERIFY: read the stored bytes back, decode them, restore them into a
//!    fresh world and compare chunk and state roots with the live world's, and
//!    require the bytes to equal what was written;
//! 4. on failure return the error: the head was never touched, so there is
//!    nothing to roll back, and no delta was ever deleted;
//! 5. on success PROMOTE: one commit replaces the head (new slot current, old
//!    current becomes `previous`). This single atomic write is the switch;
//! 6. only then queue `delete_deltas_through(previous.tick - 1)` and commit:
//!    deltas are kept back to the *previous* snapshot's tick so the fallback
//!    (below) always has its log.
//!
//! A kill anywhere leaves a head that names a slot verified at promotion, plus
//! every delta from that slot onward; both slots' snapshots are state-before
//! tick `T` so they replay to the same root.
//!
//! # Load
//!
//! The head's seed and descriptor must match the caller's. Then: the current
//! slot, if its bytes match the head's checksum and restore to the saved chunk
//! root; otherwise the previous slot under the same rules (a corrupt current
//! snapshot costs one checkpoint interval of replay, not the chunk); then the
//! deltas `>=` that snapshot's tick. If both fail the current slot's error is
//! returned. A store with no head (nothing ever checkpointed) loads the initial
//! world plus the whole log. Trailing empty ticks after the last record are not
//! in the log, so [`load_world`] takes the tick to end at; a
//! [`Persister::checkpoint`] at shutdown makes the saved tick explicit.
//!
//! # Class: sim
//!
//! As the rest of this crate. The store sees opaque bytes only.

use polytope_sim_core::{Hash, Schedule, TickInput, World, advance_tick};
use polytope_store::{ChunkKey, ChunkStore, DeltaRecord, Head, SlotRef, Snapshot, StoreError};
use polytope_voxel::section_leaf_hash;
use polytope_worldgen::ChunkDescriptor;

use crate::persist::{
    Component, PersistError, delta_input, delta_record, restore_snapshot, snapshot_world,
};

type InitialFn<C> = Box<dyn Fn(&mut World<C>)>;

/// How to build the world being persisted.
pub struct Setup<C: 'static> {
    pub schedule: Schedule<C>,
    /// A bare world: terrain source for the descriptor, no entities, tick 0.
    pub fresh: Box<dyn Fn() -> World<C>>,
    /// Spawns the initial entities into a bare world (used when no snapshot
    /// exists yet).
    pub initial: InitialFn<C>,
}

fn store_err(e: StoreError) -> PersistError {
    PersistError::Store(e)
}

/// Checksum of a snapshot's whole encoded bytes. voxel's domain-separated
/// BLAKE3 over arbitrary bytes (the only hash the store/worldtool graph
/// reaches without a new dependency); the domain tag is irrelevant here.
fn checksum(bytes: &[u8]) -> [u8; 32] {
    section_leaf_hash(bytes)
}

/// Restores slot `slot` of the chunk, which must match `want` byte for byte.
fn load_slot<S: ChunkStore, C: Component + 'static>(
    store: &S,
    chunk: ChunkKey,
    slot: u8,
    want: &SlotRef,
    descriptor: &ChunkDescriptor,
    setup: &Setup<C>,
) -> Result<World<C>, PersistError> {
    let bytes = store
        .get_snapshot(chunk, slot)
        .map_err(store_err)?
        .ok_or(PersistError::MissingSnapshot(slot))?;
    if checksum(&bytes) != want.checksum {
        return Err(PersistError::Checksum(slot));
    }
    let snap = Snapshot::decode(&bytes)?;
    if snap.tick != want.tick {
        return Err(PersistError::Checksum(slot));
    }
    let mut world = (setup.fresh)();
    restore_snapshot(&mut world, descriptor, &snap)?;
    Ok(world)
}

fn read_head<S: ChunkStore>(store: &S, chunk: ChunkKey) -> Result<Option<Head>, PersistError> {
    store
        .get_head(chunk)
        .map_err(store_err)?
        .map(|b| Head::decode(&b).map_err(PersistError::from))
        .transpose()
}

/// Loads the chunk: the head's snapshot (falling back to the previous slot, else
/// the initial world when there is no head) plus the delta
/// records at or after its tick, replayed with the same inputs on the same
/// ticks. `end_tick` advances through trailing empty ticks; it must not be
/// before the last replayed tick.
pub fn load_world<S: ChunkStore, C: Component + 'static>(
    store: &S,
    chunk: ChunkKey,
    descriptor: &ChunkDescriptor,
    setup: &Setup<C>,
    end_tick: Option<u64>,
) -> Result<World<C>, PersistError> {
    let mut world = match read_head(store, chunk)? {
        None => {
            let mut w = (setup.fresh)();
            (setup.initial)(&mut w);
            w
        }
        Some(head) => {
            let given = (setup.fresh)().seed();
            if head.seed != given {
                return Err(PersistError::SeedMismatch {
                    saved: head.seed,
                    given,
                });
            }
            if head.descriptor_hash != descriptor.hash() {
                return Err(PersistError::DescriptorMismatch);
            }
            let cur = load_slot(store, chunk, head.slot(), &head.current, descriptor, setup);
            match (cur, &head.previous) {
                (Ok(w), _) => w,
                (Err(e), None) => return Err(e),
                (Err(e), Some(prev)) => {
                    let slot = head.previous_slot();
                    load_slot(store, chunk, slot, prev, descriptor, setup).map_err(|_| e)?
                }
            }
        }
    };
    let empty = TickInput::empty();
    for (key, bytes) in store.deltas_from(chunk, world.tick()).map_err(store_err)? {
        let record = DeltaRecord::decode(&bytes)?;
        if record.tick != key || record.tick < world.tick() {
            return Err(PersistError::BadLogOrder {
                key,
                tick: record.tick,
            });
        }
        while world.tick() < record.tick {
            advance_tick(&mut world, setup.schedule, &empty);
        }
        advance_tick(&mut world, setup.schedule, &delta_input(&record));
    }
    if let Some(end) = end_tick {
        if end < world.tick() {
            return Err(PersistError::EndBeforeLog {
                end,
                at: world.tick(),
            });
        }
        while world.tick() < end {
            advance_tick(&mut world, setup.schedule, &empty);
        }
    }
    Ok(world)
}

/// Drives a world's ticks and persists them to one chunk of a store.
pub struct Persister<S: ChunkStore, C: Component + 'static> {
    pub(crate) store: S,
    chunk: ChunkKey,
    descriptor: ChunkDescriptor,
    setup: Setup<C>,
    /// Checkpoint every this many ticks; `0` = only on explicit `checkpoint`.
    snapshot_every: u64,
}

impl<S: ChunkStore, C: Component + 'static> Persister<S, C> {
    pub fn new(
        store: S,
        chunk: ChunkKey,
        descriptor: ChunkDescriptor,
        setup: Setup<C>,
        snapshot_every: u64,
    ) -> Self {
        Self {
            store,
            chunk,
            descriptor,
            setup,
            snapshot_every,
        }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn into_store(self) -> S {
        self.store
    }

    /// Runs one tick of `world`, queueing its input as a delta record if
    /// non-empty. The queue is committed by [`flush`](Self::flush) or by the
    /// next checkpoint; checkpoints happen when the new tick is a multiple of
    /// `snapshot_every`. Returns the tick's state root.
    pub fn tick(&mut self, world: &mut World<C>, input: &TickInput) -> Result<Hash, PersistError> {
        if !input.bytes().is_empty() {
            let r = delta_record(world.tick(), input)?;
            self.store.append_delta(self.chunk, r.tick, &r.encode());
        }
        let root = advance_tick(world, self.setup.schedule, input);
        if self.snapshot_every != 0 && world.tick().is_multiple_of(self.snapshot_every) {
            self.checkpoint(world)?;
        }
        Ok(root)
    }

    /// Commits queued deltas.
    pub fn flush(&mut self) -> Result<(), PersistError> {
        self.store.commit().map_err(store_err)
    }

    /// Snapshot into the spare slot, verify, promote, then compact (see the
    /// module docs).
    pub fn checkpoint(&mut self, world: &World<C>) -> Result<(), PersistError> {
        self.flush()?;
        let old = read_head(&self.store, self.chunk)?;
        if let Some(h) = &old {
            if h.seed != world.seed() {
                return Err(PersistError::SeedMismatch {
                    saved: h.seed,
                    given: world.seed(),
                });
            }
            if h.descriptor_hash != self.descriptor.hash() {
                return Err(PersistError::DescriptorMismatch);
            }
        }
        let tick = world.tick();
        let (chunk_root, state_root) = (world.chunk_root(), world.state_root());
        let slot = old.map_or(0, |h| h.previous_slot());
        let written = snapshot_world(world, &self.descriptor)?.encode();
        self.store.put_snapshot(self.chunk, slot, &written);
        self.store.commit().map_err(store_err)?;
        // A failure leaves the head, the other slot and every delta untouched.
        self.verify(slot, &written, chunk_root, state_root)?;

        let now = SlotRef {
            tick,
            checksum: checksum(&written),
        };
        let head = Head::new(
            slot,
            world.seed(),
            self.descriptor.hash(),
            now,
            old.map(|h| h.current),
        )?;
        self.store.put_head(self.chunk, &head.encode());
        self.store.commit().map_err(store_err)?;
        // Keep the log back to the previous snapshot, the load fallback.
        if let Some(prev) = old.map(|h| h.current)
            && prev.tick > 0
        {
            self.store.delete_deltas_through(self.chunk, prev.tick - 1);
            self.store.commit().map_err(store_err)?;
        }
        Ok(())
    }

    /// The stored snapshot, decoded and restored into a fresh world, has the
    /// live world's roots, and is byte-identical to what was written (the
    /// roots do not cover everything a snapshot holds, e.g. allocator slots).
    fn verify(
        &self,
        slot: u8,
        written: &[u8],
        chunk_root: Hash,
        state_root: Hash,
    ) -> Result<(), PersistError> {
        let bytes = self
            .store
            .get_snapshot(self.chunk, slot)
            .map_err(store_err)?
            .ok_or(PersistError::VerifyMismatch)?;
        let wrap = |e: PersistError| PersistError::Verify(Box::new(e));
        let snap = Snapshot::decode(&bytes).map_err(|e| wrap(e.into()))?;
        let mut w = (self.setup.fresh)();
        restore_snapshot(&mut w, &self.descriptor, &snap).map_err(wrap)?;
        if bytes != written || w.chunk_root() != chunk_root || w.state_root() != state_root {
            return Err(PersistError::VerifyMismatch);
        }
        Ok(())
    }

    /// [`load_world`] over this persister's store.
    pub fn load(&self, end_tick: Option<u64>) -> Result<World<C>, PersistError> {
        load_world(
            &self.store,
            self.chunk,
            &self.descriptor,
            &self.setup,
            end_tick,
        )
    }
}

#[cfg(test)]
mod crash_tests;
#[cfg(test)]
mod tests;
