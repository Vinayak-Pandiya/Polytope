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
//! The voxel and deposit branches: the materialized sections and the deposit
//! counters. Entities are not in a snapshot (SPEC 10.1 lists only sections and
//! deposits), so [`restore_snapshot`] installs into a world the caller has
//! already built with the right descriptor's source and entities, and the
//! chunk-root check at the end is the proof the result is the saved chunk.
//!
//! # Class: sim
//!
//! As the rest of this crate: every source rule of the determinism lint applies.

use polytope_sim_core::{CanonicalHash, DepositId, TickInput, World, decode_commands};
use polytope_store::{DeltaRecord, DepositCounter, RecordError, Snapshot};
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
    /// A section that passed the store's check but not voxel's (cannot happen
    /// unless the two disagree; kept so it can never be a panic).
    Section(DecodeError),
    /// The delta body is not a valid edit wire stream.
    BadEditBody,
    /// After installing everything, the chunk root is not the saved one.
    RootMismatch {
        saved: [u8; 32],
        loaded: [u8; 32],
    },
}

impl From<RecordError> for PersistError {
    fn from(e: RecordError) -> Self {
        PersistError::Record(e)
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
    Ok(Snapshot::new(
        world.tick(),
        world.chunk_root(),
        descriptor.hash(),
        sections,
        deposits,
    )?)
}

/// Installs `snapshot` into a fresh `world` (built with `descriptor`'s source)
/// and verifies the chunk root equals the saved one: the persistence gate
/// (`SPEC.md` 10.1). On `RootMismatch` the world holds the loaded state and
/// must be discarded.
pub fn restore_snapshot<C: CanonicalHash>(
    world: &mut World<C>,
    descriptor: &ChunkDescriptor,
    snapshot: &Snapshot,
) -> Result<(), PersistError> {
    if snapshot.descriptor_hash != descriptor.hash() {
        return Err(PersistError::DescriptorMismatch);
    }
    let terrain = world.terrain_mut().ok_or(PersistError::NoTerrain)?;
    if !terrain.materialized_indices().is_empty() || terrain.deposit_count() != 0 {
        return Err(PersistError::NotFresh);
    }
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

/// The delta record for tick `tick`'s edit input. An input with no commands
/// has no record (an empty body is refused by the store).
pub fn delta_record(tick: u64, input: &TickInput) -> Result<DeltaRecord, PersistError> {
    Ok(DeltaRecord::new(tick, input.bytes().to_vec())?)
}

/// The tick input a delta record replays, checked to be a valid edit stream.
pub fn delta_input(record: &DeltaRecord) -> Result<TickInput, PersistError> {
    let input = TickInput::new(record.body().to_vec());
    decode_commands(&input).map_err(|_| PersistError::BadEditBody)?;
    Ok(input)
}

#[cfg(test)]
mod tests;
