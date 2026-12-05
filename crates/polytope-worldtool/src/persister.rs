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
//! # Compaction protocol (never delete before verification)
//!
//! [`Persister::checkpoint`]:
//! 1. commit queued deltas;
//! 2. record the live state/chunk roots, queue the new snapshot, commit;
//! 3. VERIFY: read the stored bytes back, decode them, restore them into a
//!    fresh world and compare chunk and state roots with the live world's;
//! 4. only on success queue `delete_deltas_through(T - 1)` and commit.
//!
//! On any failure in 3 no delete is ever queued, every delta stays, and the
//! previous snapshot is put back (with none, the tick-0 snapshot of the
//! initial world); the error is returned.
//! Steps 2 and 4 are separate commits on purpose: a kill between them leaves a
//! verified-or-unverified new snapshot *plus* all deltas, which loads to the
//! same root either way (deltas below `T` are skipped on load).
//!
//! # Load
//!
//! Newest snapshot, else the initial world, then the deltas `>=` its tick.
//! Trailing empty ticks after the last record are not in the log, so
//! [`load_world`] takes the tick to end at; a [`Persister::checkpoint`] at
//! shutdown makes the saved tick explicit.
//!
//! # Class: sim
//!
//! As the rest of this crate. The store sees opaque bytes only.

use polytope_sim_core::{Hash, Schedule, TickInput, World, advance_tick};
use polytope_store::{ChunkKey, ChunkStore, DeltaRecord, Snapshot, StoreError};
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

/// Loads the chunk: newest snapshot (else the initial world) plus the delta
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
    let mut world = (setup.fresh)();
    match store.get_snapshot(chunk).map_err(store_err)? {
        Some(bytes) => restore_snapshot(&mut world, descriptor, &Snapshot::decode(&bytes)?)?,
        None => (setup.initial)(&mut world),
    }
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

    /// Snapshot, verify, then compact (see the module docs).
    pub fn checkpoint(&mut self, world: &World<C>) -> Result<(), PersistError> {
        self.flush()?;
        let tick = world.tick();
        let (chunk_root, state_root) = (world.chunk_root(), world.state_root());
        let previous = self.store.get_snapshot(self.chunk).map_err(store_err)?;
        let snap = snapshot_world(world, &self.descriptor)?;
        let written = snap.encode();
        self.store.put_snapshot(self.chunk, &written);
        self.store.commit().map_err(store_err)?;

        if let Err(e) = self.verify(&written, chunk_root, state_root) {
            // Keep every delta, and put a good snapshot back: the old one, or
            // (the trait cannot delete a snapshot) the tick-0 snapshot of the
            // initial world, which with the whole log still present is the
            // same as having no snapshot.
            let back = match previous {
                Some(old) => old,
                None => {
                    let mut w = (self.setup.fresh)();
                    (self.setup.initial)(&mut w);
                    snapshot_world(&w, &self.descriptor)?.encode()
                }
            };
            self.store.put_snapshot(self.chunk, &back);
            self.store.commit().map_err(store_err)?;
            return Err(e);
        }
        if tick > 0 {
            self.store.delete_deltas_through(self.chunk, tick - 1);
            self.store.commit().map_err(store_err)?;
        }
        Ok(())
    }

    /// The stored snapshot, decoded and restored into a fresh world, has the
    /// live world's roots, and is byte-identical to what was written (the
    /// roots do not cover everything a snapshot holds, e.g. allocator slots).
    fn verify(
        &self,
        written: &[u8],
        chunk_root: Hash,
        state_root: Hash,
    ) -> Result<(), PersistError> {
        let bytes = self
            .store
            .get_snapshot(self.chunk)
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
mod tests;
