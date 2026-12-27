//! Glue between a [`World`] and `polytope-store`'s records -- `PLAN.md` D1/D3,
//! `SPEC.md` section 10.
//!
//! The store crate holds ids, roots and edit bodies as opaque bytes and has no
//! edge to sim-core or worldgen (`DECLARED_INTERNAL_EDGES`), so the code that
//! turns a world into a [`Snapshot`], and a snapshot back into a world, lives
//! here, next to the crates it joins. Everything is read and written in
//! declared key order (ascending section index, ascending deposit id, ascending
//! tick), never in any container's incidental order.
//!
//! # What a snapshot restores
//!
//! Everything the chunk root covers: the materialized sections, the deposit
//! counters, and (snapshot v2) the entities with their allocator slots, plus
//! the tick. [`restore_snapshot`] installs into a *freshly constructed* world
//! (no entities, tick 0, no materialized sections) built with the right
//! descriptor's source; the chunk-root check at the end is the proof the result
//! is the saved chunk. Components are stored as their canonical field bytes and
//! rebuilt through [`Component::decode`].
//!
//! # The delta log is the full tick input
//!
//! A delta record's body is the exact `TickInput` bytes the sim consumed at
//! `record.tick` (edits now; movement and anything else later), never a
//! resolved edit (invariant 11). Ticks with an empty input have no record.
//! `record.tick` is the world tick at which the input was consumed, i.e.
//! `world.tick()` just before `advance_tick`; a snapshot at tick `T` is the
//! state before tick `T`'s input, so replay starts at records `>= T`.
//!
//! # Class: sim
//!
//! As the rest of this crate: every source rule of the determinism lint applies.

use std::fmt;

use polytope_sim_core::{
    CanonicalHash, DepositId, EntityId, Hash, Player, RestoreError, TickInput, World,
    canonical_bytes,
};
use polytope_store::{DeltaRecord, DepositCounter, RecordError, Snapshot, StoreError};
use polytope_voxel::{DecodeError, Section};
use polytope_worldgen::ChunkDescriptor;

/// Why a snapshot or delta record was refused on the way into a world.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum PersistError {
    Record(RecordError),
    /// The world has no terrain.
    NoTerrain,
    /// The world already has materialized sections or deposit counters.
    NotFresh,
    /// The snapshot names a different descriptor than the one supplied.
    DescriptorMismatch,
    /// The chunk was saved under a different world seed.
    SeedMismatch {
        saved: u64,
        given: u64,
    },
    /// A snapshot slot named by the head holds no record.
    MissingSnapshot(u8),
    /// A snapshot slot's bytes do not match the checksum (or tick) the head
    /// recorded when it was promoted.
    Checksum(u8),
    /// A section that passed the store's check but not voxel's (cannot happen
    /// unless the two disagree; kept so it can never be a panic).
    Section(DecodeError),
    /// The store failed.
    Store(StoreError),
    /// A delta record whose tick disagrees with its key, or precedes the
    /// world's tick.
    BadLogOrder {
        key: u64,
        tick: u64,
    },
    /// No head, but the store holds a snapshot or delta: the head was lost.
    HeadMissing,
    /// After applying the delta at `tick`, the state root is not the one the
    /// record carries (a missing earlier record or a damaged body).
    DeltaRoot {
        tick: u64,
    },
    /// The log runs past the head's last committed tick (`last`, `at` = the
    /// world tick reached): the head is stale.
    HeadBehindLog {
        last: u64,
        at: u64,
    },
    /// Replay did not reach the head's last tick with its state root (a missing
    /// trailing record, a damaged one, or a damaged head).
    HeadRoot {
        tick: u64,
    },
    /// The next tick on disk (`to`) is implausibly far past the replayed world
    /// (`at`): a damaged or hostile record.
    TickGap {
        at: u64,
        to: u64,
    },
    /// `end_tick` is before the last replayed record.
    EndBeforeLog {
        end: u64,
        at: u64,
    },
    /// A just-written snapshot did not read back as the live world's state
    /// (the cause: decode or restore failure).
    Verify(Box<PersistError>),
    /// ... or restored to different roots.
    VerifyMismatch,
    /// `World::restore_state` refused (not fresh, or ids/slots inconsistent).
    Restore(RestoreError),
    /// A component's bytes did not decode (entity id).
    BadComponent(u64),
    /// After installing everything, the chunk root is not the saved one.
    RootMismatch {
        saved: [u8; 32],
        loaded: [u8; 32],
    },
}

/// What a player can do something about is said in words; anything else means the
/// file is damaged, and names the check that failed.
impl fmt::Display for PersistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(e) => write!(f, "{e}"),
            Self::SeedMismatch { saved, given } => write!(
                f,
                "this save is of the world with seed {saved}, not seed {given}"
            ),
            Self::DescriptorMismatch => write!(
                f,
                "this save was made with a different world generation or chunk than this build \
                 uses for it; saves are not converted, so start a new world or use the build \
                 that wrote it"
            ),
            Self::Record(RecordError::UnknownVersion { version, .. }) => write!(
                f,
                "this save holds a record of format version {version}, which this build does not \
                 read; saves are not converted, so start a new world or use the build that \
                 wrote it"
            ),
            Self::Verify(_) | Self::VerifyMismatch => write!(
                f,
                "the snapshot did not read back as it was written ({self:?})"
            ),
            _ => write!(f, "this save is damaged ({self:?})"),
        }
    }
}

impl std::error::Error for PersistError {}

impl From<StoreError> for PersistError {
    fn from(e: StoreError) -> Self {
        PersistError::Store(e)
    }
}

impl From<RecordError> for PersistError {
    fn from(e: RecordError) -> Self {
        PersistError::Record(e)
    }
}

/// A component that can be persisted: its canonical field bytes (the
/// [`CanonicalHash`] fields, see [`canonical_bytes`]) decode back to it.
/// `decode` must accept exactly what `canonical_bytes` produces.
pub trait Component: CanonicalHash + Sized {
    fn decode(bytes: &[u8]) -> Option<Self>;
}

impl Component for Player {
    fn decode(bytes: &[u8]) -> Option<Self> {
        Player::decode(bytes)
    }
}

/// The snapshot of `world`'s chunk at its current tick: every materialized
/// section as canonical bytes (never the working encoding, invariant 10),
/// every deposit counter, and the chunk root.
pub fn snapshot_world<C: CanonicalHash>(
    world: &World<C>,
    descriptor: &ChunkDescriptor,
) -> Result<Snapshot, PersistError> {
    let terrain = world.terrain().ok_or(PersistError::NoTerrain)?;
    let sections = terrain
        .materialized_indices()
        .into_iter()
        .map(|i| (i, terrain.section_canonical(i)))
        .collect();
    let deposits = terrain
        .deposit_counters()
        .map(|(id, remaining)| DepositCounter {
            id: id.0,
            remaining,
        })
        .collect();
    let slots = (0..world.slots() as u32)
        .filter_map(|i| world.generation_of(i))
        .collect();
    let entities = world
        .iter()
        .map(|(id, c)| (id.to_bits(), canonical_bytes(c)))
        .collect();
    Ok(Snapshot::new(
        world.tick(),
        world.chunk_root(),
        descriptor.hash(),
        sections,
        deposits,
    )?
    .with_entities(slots, entities)?)
}

/// Installs `snapshot` into a fresh `world` (built with `descriptor`'s source,
/// no entities, tick 0), setting its tick to the snapshot's, and verifies the chunk root equals the saved one: the persistence gate
/// (`SPEC.md` 10.1). On `RootMismatch` the world holds the loaded state and
/// must be discarded.
pub fn restore_snapshot<C: Component>(
    world: &mut World<C>,
    descriptor: &ChunkDescriptor,
    snapshot: &Snapshot,
) -> Result<(), PersistError> {
    if snapshot.descriptor_hash != descriptor.hash() {
        return Err(PersistError::DescriptorMismatch);
    }
    let terrain = world.terrain().ok_or(PersistError::NoTerrain)?;
    if !terrain.materialized_indices().is_empty() || terrain.deposit_count() != 0 {
        return Err(PersistError::NotFresh);
    }
    let mut entities = Vec::new();
    for (id, bytes) in snapshot.entities() {
        let c = C::decode(bytes).ok_or(PersistError::BadComponent(*id))?;
        // Strict: the bytes must be what the component would re-encode to.
        if canonical_bytes(&c) != *bytes {
            return Err(PersistError::BadComponent(*id));
        }
        entities.push((EntityId::from_bits(*id), c));
    }
    world
        .restore_state(snapshot.tick, snapshot.slots().to_vec(), entities)
        .map_err(PersistError::Restore)?;
    let terrain = world.terrain_mut().ok_or(PersistError::NoTerrain)?;
    for (index, bytes) in snapshot.sections() {
        let section = Section::from_canonical(bytes).map_err(PersistError::Section)?;
        terrain.install_section(*index, section);
    }
    for c in snapshot.deposits() {
        terrain.set_deposit(DepositId(c.id), c.remaining);
    }
    let loaded = world.chunk_root();
    if loaded != snapshot.chunk_root {
        return Err(PersistError::RootMismatch {
            saved: snapshot.chunk_root,
            loaded,
        });
    }
    Ok(())
}

/// The delta record for the input consumed at `tick`. An empty input has no
/// record (an empty body is refused by the store).
/// `root` is the state root after the input was applied.
pub fn delta_record(tick: u64, root: Hash, input: &TickInput) -> Result<DeltaRecord, PersistError> {
    Ok(DeltaRecord::new(tick, root, input.bytes().to_vec())?)
}

/// The tick input a delta record replays: its bytes, uninterpreted (the sim's
/// systems decode them, exactly as live).
pub fn delta_input(record: &DeltaRecord) -> TickInput {
    TickInput::new(record.body().to_vec())
}

#[cfg(test)]
pub(crate) mod tests;
