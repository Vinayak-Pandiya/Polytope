//! The persister: delta log, snapshots, compaction and load -- `PLAN.md` D3,
//! `SPEC.md` 10.1.
//!
//! # Records
//!
//! * One [`DeltaRecord`] per tick whose input is non-empty, body = the exact
//!   `TickInput` bytes the sim consumed (invariant 11: the input log is the
//!   replay source). Empty ticks are not stored; replay advances through them
//!   with empty input. Key = `world.tick()` before `advance_tick`.
//! * Each record carries the state root after its tick; the head carries the
//!   last committed tick and root, updated in the same commit as the deltas
//!   (and by each promotion), so the loader can detect a missing, reordered or
//!   damaged record, or a lost head.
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
//! snapshot costs one checkpoint interval of replay, not the chunk; the
//! [`LoadReport`] says so); then the deltas `>=` that snapshot's tick, each
//! checked against its recorded state root. After the log the world is advanced
//! through empty ticks to the head's last tick, which the log must not exceed
//! (and which can only be past the log if it is the current snapshot's), and its
//! state root must equal the head's. Ticks on disk are untrusted: a run of empty
//! ticks longer than [`MAX_EMPTY_GAP`] is [`PersistError::TickGap`], not
//! replayed. A head with no snapshot replays the whole log from the initial
//! world. No head is "fresh" only if the store is entirely empty: any snapshot
//! or delta without a head is [`PersistError::HeadMissing`]. If both slots fail
//! the current slot's error is returned. Trailing empty ticks after the head's
//! last tick are not in the log, so [`load_world`] takes the tick to end at; a
//! [`Persister::checkpoint`] at shutdown makes the saved tick explicit.
//!
//! The store keeps the head twice. When the two differ, one was damaged at rest,
//! and the load decides which: every field of a head is checked by loading with it
//! (seed and descriptor against the caller's, the slots by checksum, the last
//! commit by replaying to it), so both are tried and the one that holds up better
//! is used. The next head written replaces both.
//!
//! A checkpoint whose current slot a load would refuse (the same check, by the
//! same function) writes into that slot and keeps the good previous slot as
//! previous, so a bad slot is never kept as the fallback.
//!
//! # Class: sim
//!
//! As the rest of this crate. The store sees opaque bytes only.

use polytope_sim_core::{Hash, Schedule, TICK_HZ, TickInput, World, advance_tick};
/// The backend saves use, so the bridge needs no edge to the store crate.
pub use polytope_store::RedbStore;
use polytope_store::{
    ChunkKey, ChunkStore, DeltaRecord, Head, LastCommit, SNAPSHOT_SLOTS, SlotRef, Snapshot,
    StoreError,
};
use polytope_voxel::section_leaf_hash;
use polytope_worldgen::ChunkDescriptor;
use polytope_worldgen::layout::initial_chunk;

use crate::persist::{
    Component, PersistError, delta_input, delta_record, restore_snapshot, snapshot_world,
};

/// The longest run of empty ticks a load replays towards a tick read from disk:
/// 30 days at the sim's tick rate. A save spans less than this between
/// checkpoints; a damaged tick is almost surely beyond it.
const MAX_EMPTY_GAP: u64 = 30 * 24 * 60 * 60 * TICK_HZ;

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

/// The chunk's head record and its copy, as stored.
fn head_bytes<S: ChunkStore>(
    store: &S,
    chunk: ChunkKey,
) -> Result<[Option<Vec<u8>>; 2], PersistError> {
    Ok([
        store.get_head(chunk).map_err(store_err)?,
        store.get_head_copy(chunk).map_err(store_err)?,
    ])
}

fn decode_head(bytes: Option<&Vec<u8>>) -> Result<Option<Head>, PersistError> {
    Ok(bytes.map(|b| Head::decode(b)).transpose()?)
}

/// Advances `world` through empty ticks to `to`, a tick read from disk, refusing
/// a gap no real save has (see [`MAX_EMPTY_GAP`]).
fn advance_empty<C: Component + 'static>(
    world: &mut World<C>,
    schedule: Schedule<C>,
    to: u64,
) -> Result<(), PersistError> {
    let at = world.tick();
    if to.saturating_sub(at) > MAX_EMPTY_GAP {
        return Err(PersistError::TickGap { at, to });
    }
    let empty = TickInput::empty();
    while world.tick() < to {
        advance_tick(world, schedule, &empty);
    }
    Ok(())
}

/// The seed and initial-world chunk of the world saved in `store`, or `None` if
/// it holds none: what a caller has to know to build the descriptor and
/// [`Setup`] a load needs. When the head and its copy disagree, the one whose
/// descriptor is really its seed's is believed.
pub fn saved_world<S: ChunkStore>(store: &S) -> Result<Option<(u64, u32)>, PersistError> {
    let Some(&key) = store.chunks()?.first() else {
        return Ok(None);
    };
    let chunk = u32::try_from(key).map_err(|_| PersistError::DescriptorMismatch)?;
    let mut found = Err(PersistError::HeadMissing);
    for bytes in head_bytes(store, key)?.iter().flatten() {
        let head = Head::decode(bytes).map_err(PersistError::Record);
        if let Ok(h) = &head
            && initial_chunk(h.seed, chunk).is_some_and(|d| d.hash() == h.descriptor_hash)
        {
            return Ok(Some((h.seed, chunk)));
        }
        if found.is_err() {
            found = head.map(|h| (h.seed, chunk));
        }
    }
    found.map(Some)
}

/// What a load had to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct LoadReport {
    /// The head's current snapshot was unusable and the previous one was used.
    pub fell_back: bool,
    /// The head record was damaged and its copy was used.
    pub head_copy: bool,
}

/// Loads the chunk (see the module docs); [`load_world_report`] without the
/// report.
pub fn load_world<S: ChunkStore, C: Component + 'static>(
    store: &S,
    chunk: ChunkKey,
    descriptor: &ChunkDescriptor,
    setup: &Setup<C>,
    end_tick: Option<u64>,
) -> Result<World<C>, PersistError> {
    load_world_report(store, chunk, descriptor, setup, end_tick).map(|(w, _)| w)
}

/// Loads the chunk: the head's snapshot (falling back to the previous slot, else
/// the initial world when the head has no snapshot yet) plus the delta
/// records at or after its tick, replayed with the same inputs on the same
/// ticks, each verified against its recorded root, and the end state against
/// the head's last commit. `end_tick` advances through trailing empty ticks; it
/// must not be before the last replayed tick.
pub fn load_world_report<S: ChunkStore, C: Component + 'static>(
    store: &S,
    chunk: ChunkKey,
    descriptor: &ChunkDescriptor,
    setup: &Setup<C>,
    end_tick: Option<u64>,
) -> Result<(World<C>, LoadReport), PersistError> {
    load_and_head(store, chunk, descriptor, setup, end_tick).map(|(w, r, _)| (w, r))
}

type Loaded<C> = (World<C>, LoadReport, Option<Head>);

/// [`load_world_report`], and the head it went by: the record, unless that is
/// damaged and its copy does better.
fn load_and_head<S: ChunkStore, C: Component + 'static>(
    store: &S,
    chunk: ChunkKey,
    descriptor: &ChunkDescriptor,
    setup: &Setup<C>,
    end_tick: Option<u64>,
) -> Result<Loaded<C>, PersistError> {
    let load = |bytes: Option<&Vec<u8>>| {
        let head = decode_head(bytes)?;
        load_by_head(store, chunk, descriptor, setup, end_tick, head.as_ref())
            .map(|(w, r)| (w, r, head))
    };
    let [record, copy] = head_bytes(store, chunk)?;
    if copy.is_none() || copy == record {
        return load(record.as_ref());
    }
    // They differ, so one is damaged. How much of a head holds up: it loads, from
    // its current slot, and its previous slot would load too. That last one shows
    // in no load, and the next head written would carry it on.
    let holds = |loaded: &Result<Loaded<C>, PersistError>| match loaded {
        Err(_) => 0,
        Ok((_, r, _)) if r.fell_back => 1,
        Ok((_, _, Some(head))) => match &head.previous {
            Some(p)
                if load_slot(store, chunk, head.previous_slot(), p, descriptor, setup).is_err() =>
            {
                2
            }
            _ => 3,
        },
        Ok(_) => 3,
    };
    let (by_record, by_copy) = (load(record.as_ref()), load(copy.as_ref()));
    if holds(&by_copy) > holds(&by_record) {
        by_copy.map(|(w, r, h)| {
            (
                w,
                LoadReport {
                    head_copy: true,
                    ..r
                },
                h,
            )
        })
    } else {
        by_record
    }
}

fn load_by_head<S: ChunkStore, C: Component + 'static>(
    store: &S,
    chunk: ChunkKey,
    descriptor: &ChunkDescriptor,
    setup: &Setup<C>,
    end_tick: Option<u64>,
    head: Option<&Head>,
) -> Result<(World<C>, LoadReport), PersistError> {
    let mut report = LoadReport::default();
    let mut world = match head {
        None => {
            let any_snapshot = (0..SNAPSHOT_SLOTS).try_fold(false, |acc, s| {
                store
                    .get_snapshot(chunk, s)
                    .map(|b| acc || b.is_some())
                    .map_err(store_err)
            })?;
            if any_snapshot || !store.deltas_from(chunk, 0).map_err(store_err)?.is_empty() {
                return Err(PersistError::HeadMissing);
            }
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
            match &head.current {
                None => {
                    let mut w = (setup.fresh)();
                    (setup.initial)(&mut w);
                    w
                }
                Some(cur) => {
                    let first = load_slot(store, chunk, head.slot(), cur, descriptor, setup);
                    match (first, &head.previous) {
                        (Ok(w), _) => w,
                        (Err(e), None) => return Err(e),
                        (Err(e), Some(prev)) => {
                            let slot = head.previous_slot();
                            report.fell_back = true;
                            load_slot(store, chunk, slot, prev, descriptor, setup).map_err(|_| e)?
                        }
                    }
                }
            }
        }
    };
    for (key, bytes) in store.deltas_from(chunk, world.tick()).map_err(store_err)? {
        let record = DeltaRecord::decode(&bytes)?;
        if record.tick != key || record.tick < world.tick() {
            return Err(PersistError::BadLogOrder {
                key,
                tick: record.tick,
            });
        }
        advance_empty(&mut world, setup.schedule, record.tick)?;
        advance_tick(&mut world, setup.schedule, &delta_input(&record));
        if world.state_root() != record.root {
            return Err(PersistError::DeltaRoot { tick: record.tick });
        }
    }
    if let Some(head) = head {
        let last = head.last;
        if world.tick() > last.tick {
            return Err(PersistError::HeadBehindLog {
                last: last.tick,
                at: world.tick(),
            });
        }
        // Every flush leaves `last` right after the last record and every
        // promotion at the snapshot's tick, so past the log only the latter is
        // possible; anything else is a missing record or a damaged head.
        if world.tick() < last.tick && head.current.is_none_or(|c| c.tick != last.tick) {
            return Err(PersistError::HeadRoot { tick: last.tick });
        }
        advance_empty(&mut world, setup.schedule, last.tick)?;
        if world.state_root() != last.root {
            return Err(PersistError::HeadRoot { tick: last.tick });
        }
    }
    if let Some(end) = end_tick {
        if end < world.tick() {
            return Err(PersistError::EndBeforeLog {
                end,
                at: world.tick(),
            });
        }
        let empty = TickInput::empty();
        while world.tick() < end {
            advance_tick(&mut world, setup.schedule, &empty);
        }
    }
    Ok((world, report))
}

/// Drives a world's ticks and persists them to one chunk of a store.
pub struct Persister<S: ChunkStore, C: Component + 'static> {
    pub(crate) store: S,
    chunk: ChunkKey,
    descriptor: ChunkDescriptor,
    setup: Setup<C>,
    /// Checkpoint every this many ticks; `0` = only on explicit `checkpoint`.
    snapshot_every: u64,
    /// The seed and last state after the deltas queued since the last flush.
    pending: Option<(u64, LastCommit)>,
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
            pending: None,
        }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn into_store(self) -> S {
        self.store
    }

    /// Runs one tick of `world`, queueing its input as a delta record (with the
    /// state root after it) if non-empty. The queue is committed by
    /// [`flush`](Self::flush) or by the next checkpoint; checkpoints happen when
    /// the new tick is a multiple of `snapshot_every`. Returns the tick's state
    /// root.
    pub fn tick(&mut self, world: &mut World<C>, input: &TickInput) -> Result<Hash, PersistError> {
        let at = world.tick();
        let root = advance_tick(world, self.setup.schedule, input);
        self.record(world, at, input)?;
        if self.snapshot_every != 0 && world.tick().is_multiple_of(self.snapshot_every) {
            self.checkpoint(world)?;
        }
        Ok(root)
    }

    /// Queues the delta record of tick `at`, which `world` has just run with
    /// `input`, if the input is non-empty: [`tick`](Self::tick) for a caller that
    /// runs the tick itself.
    pub fn record(
        &mut self,
        world: &World<C>,
        at: u64,
        input: &TickInput,
    ) -> Result<(), PersistError> {
        if input.bytes().is_empty() {
            return Ok(());
        }
        let r = delta_record(at, world.state_root(), input)?;
        self.store.append_delta(self.chunk, r.tick, &r.encode());
        let last = LastCommit {
            tick: world.tick(),
            root: r.root,
        };
        self.pending = Some((world.seed(), last));
        Ok(())
    }

    /// The committed head, checked against this persister's seed and descriptor.
    fn checked_head(&self, seed: u64) -> Result<Option<Head>, PersistError> {
        let [record, copy] = head_bytes(&self.store, self.chunk)?;
        let head = if record == copy {
            decode_head(record.as_ref())?
        } else {
            // One is damaged; the next `put_head` replaces both, so it has to
            // build on the good one.
            load_and_head(&self.store, self.chunk, &self.descriptor, &self.setup, None)?.2
        };
        if let Some(h) = &head {
            if h.seed != seed {
                return Err(PersistError::SeedMismatch {
                    saved: h.seed,
                    given: seed,
                });
            }
            if h.descriptor_hash != self.descriptor.hash() {
                return Err(PersistError::DescriptorMismatch);
            }
        }
        Ok(head)
    }

    /// The head to build on: the committed one, or (nothing committed yet) a
    /// snapshotless head at the initial world.
    fn base_head(&self, seed: u64) -> Result<Head, PersistError> {
        if let Some(h) = self.checked_head(seed)? {
            return Ok(h);
        }
        let mut w = (self.setup.fresh)();
        (self.setup.initial)(&mut w);
        let genesis = LastCommit {
            tick: w.tick(),
            root: w.state_root(),
        };
        Ok(Head::new(
            0,
            seed,
            self.descriptor.hash(),
            None,
            None,
            genesis,
        )?)
    }

    /// Commits queued deltas, and in the same commit the head's last committed
    /// tick and root. A failed commit drops the queued deltas, here and in
    /// [`checkpoint`](Self::checkpoint), so the log then has a gap: go on with a new
    /// persister over the reopened store and a checkpoint, never with this one.
    pub fn flush(&mut self) -> Result<(), PersistError> {
        if let Some((seed, last)) = self.pending {
            let h = self.base_head(seed)?;
            let head = Head::new(
                h.slot(),
                seed,
                h.descriptor_hash,
                h.current,
                h.previous,
                last,
            )?;
            self.store.put_head(self.chunk, &head.encode());
        }
        self.store.commit().map_err(store_err)?;
        self.pending = None;
        Ok(())
    }

    /// Whether a load would accept `slot`: the same check, not a cheaper one,
    /// so a checkpoint never keeps a slot as the fallback that a load refuses.
    fn slot_loads(&self, slot: u8, want: &SlotRef) -> bool {
        load_slot(
            &self.store,
            self.chunk,
            slot,
            want,
            &self.descriptor,
            &self.setup,
        )
        .is_ok()
    }

    /// Snapshot into the spare slot, verify, promote, then compact (see the
    /// module docs). If a load would refuse the current slot, the
    /// snapshot replaces it and the good previous slot stays previous.
    pub fn checkpoint(&mut self, world: &World<C>) -> Result<(), PersistError> {
        self.flush()?;
        let old = self.base_head(world.seed())?;
        let tick = world.tick();
        let (chunk_root, state_root) = (world.chunk_root(), world.state_root());
        let (slot, keep) = match &old.current {
            Some(cur) if !self.slot_loads(old.slot(), cur) => (old.slot(), old.previous),
            cur => (old.spare_slot(), *cur),
        };
        let written = snapshot_world(world, &self.descriptor)?.encode();
        self.store.put_snapshot(self.chunk, slot, &written);
        if old.current.is_none() {
            // The first commit of a chunk with no deltas: the head goes with it.
            self.store.put_head(self.chunk, &old.encode());
        }
        self.store.commit().map_err(store_err)?;
        // A failure leaves the head, the other slot and every delta untouched.
        self.verify(slot, &written, chunk_root, state_root)?;

        let now = SlotRef {
            tick,
            checksum: checksum(&written),
        };
        let last = LastCommit {
            tick,
            root: state_root,
        };
        let head = Head::new(
            slot,
            world.seed(),
            self.descriptor.hash(),
            Some(now),
            keep,
            last,
        )?;
        self.store.put_head(self.chunk, &head.encode());
        self.store.commit().map_err(store_err)?;
        // Keep the log back to the previous snapshot, the load fallback.
        if let Some(prev) = keep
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

    /// [`load_world_report`] over this persister's store.
    pub fn load_report(
        &self,
        end_tick: Option<u64>,
    ) -> Result<(World<C>, LoadReport), PersistError> {
        load_world_report(
            &self.store,
            self.chunk,
            &self.descriptor,
            &self.setup,
            end_tick,
        )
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
mod integrity_tests;
#[cfg(test)]
mod tests;
