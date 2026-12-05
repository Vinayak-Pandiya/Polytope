//! Entity identity -- PLAN.md D1.
//!
//! # IDs must be reproducible from the input log alone
//!
//! Entity IDs appear in Merkle commitments and circuit witnesses at M8
//! (`PROJECT.md` section 2.3), so assignment may not depend on allocation order,
//! a memory address, a wall clock, or a global counter that can drift. Here it
//! depends on exactly one thing: the sequence of spawns and despawns. Replay the
//! same log and every entity gets the same ID and the same generation.
//!
//! Generation counters have to be reproducible for the same reason. If two
//! replays of one log disagreed about the generation on a reused slot, the
//! commitment would differ and the replay gate would fail for a reason that takes
//! days to find.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;

/// A stable entity identity: a slot index and the generation of its occupant.
///
/// The index sits in the high 32 bits, so ordering an `EntityId` as a `u64`
/// orders by `(index, generation)` -- which is the ascending-ID order everything
/// in this crate iterates and hashes in.
///
/// Generation `0` is never handed out, so `EntityId::from_bits(0)` is not a
/// valid entity and a zeroed field cannot be mistaken for one.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct EntityId(u64);

impl EntityId {
    pub const fn from_bits(bits: u64) -> EntityId {
        EntityId(bits)
    }

    /// The canonical encoding: hashed and witnessed as this `u64`, little-endian.
    pub const fn to_bits(self) -> u64 {
        self.0
    }

    pub const fn index(self) -> u32 {
        (self.0 >> 32) as u32
    }

    pub const fn generation(self) -> u32 {
        self.0 as u32
    }

    const fn new(index: u32, generation: u32) -> EntityId {
        EntityId(((index as u64) << 32) | generation as u64)
    }
}

/// Hands out indices and tracks each slot's generation.
///
/// Occupancy is *not* tracked here. The world keeps its live IDs in one sorted
/// vector, so "is this ID live" is a binary search there, and duplicating the
/// answer in two places is how the two come to disagree.
#[derive(Debug, Default)]
pub(crate) struct Allocator {
    /// Generation of slot `i`'s current or next occupant. `0` marks a slot
    /// retired by generation exhaustion, which is never reused.
    generations: Vec<u32>,
    /// Vacant indices. A `BTreeSet` rather than a stack so that the lowest is
    /// always reused first: the live set stays packed toward low indices, which
    /// keeps this vector short and the IDs small. Either policy is
    /// deterministic; this one is also compact.
    free: BTreeSet<u32>,
}

impl Allocator {
    pub(crate) fn spawn(&mut self) -> EntityId {
        if let Some(index) = self.free.pop_first() {
            EntityId::new(index, self.generations[index as usize])
        } else {
            let index =
                u32::try_from(self.generations.len()).expect("entity index space exhausted");
            self.generations.push(1);
            EntityId::new(index, 1)
        }
    }

    pub(crate) fn despawn(&mut self, id: EntityId) {
        let slot = &mut self.generations[id.index() as usize];
        match slot.checked_add(1) {
            Some(next) => {
                *slot = next;
                self.free.insert(id.index());
            }
            // Generation exhausted after 2^32 - 1 reuses of this slot. Retire the
            // index rather than wrap: wrapping would eventually hand out an ID
            // equal to one already used, and a stale reference to the old entity
            // would silently resolve to the new one.
            None => *slot = 0,
        }
    }

    /// Rebuilds the allocator from saved slot generations and the live ids
    /// (ascending). A slot is free iff it is not live and not retired (`0`),
    /// which is exactly the state `spawn`/`despawn` leave, so the next spawns
    /// hand out the same ids as the saved world's would. `None` if a live id
    /// does not match its slot.
    pub(crate) fn restore(generations: Vec<u32>, live: &[EntityId]) -> Option<Allocator> {
        let mut occupied = BTreeSet::new();
        for id in live {
            let g = generations.get(id.index() as usize)?;
            if *g == 0 || *g != id.generation() || !occupied.insert(id.index()) {
                return None;
            }
        }
        let free = (0..generations.len() as u32)
            .filter(|i| !occupied.contains(i) && generations[*i as usize] != 0)
            .collect();
        Some(Allocator { generations, free })
    }

    /// The generation a slot would hand out next. Test and diagnostic use.
    pub(crate) fn generation_of(&self, index: u32) -> Option<u32> {
        self.generations.get(index as usize).copied()
    }

    pub(crate) fn slots(&self) -> usize {
        self.generations.len()
    }

    /// Test-only. Reaching the retirement branch honestly would take 2^32
    /// despawns of one slot, so the counter is placed there directly.
    #[cfg(test)]
    pub(crate) fn force_generation(&mut self, index: u32, generation: u32) {
        self.generations[index as usize] = generation;
    }
}
