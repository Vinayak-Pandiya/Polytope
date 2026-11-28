//! The voxel and deposit branches of the chunk -- M1 PLAN B4, `SPEC.md` 6.4.
//!
//! [`Terrain`] is the sim state a world with terrain carries besides its
//! entities: the chunk's [`VoxelBranch`] and its deposit counters. Hash layout
//! and the M0-compatibility rule are in `hash.rs`.
//!
//! # The generated-default seam
//!
//! An unedited section hashes as its *generated* content (`SPEC.md` 6.5), so the
//! voxel branch needs a source of generated sections. sim-core must not depend
//! on worldgen yet, so the source is a [`SectionSource`] the world is built
//! with. Two exist: [`EmptySections`] (every section uniform empty, the
//! stand-in for tests) and `polytope-worldtool`'s `WorldgenSections` (C4: the
//! real worldgen, behind this seam so no layering edge had to change).
//!
//! # Why the caches sit behind `Cell`/`RefCell`
//!
//! [`World::state_root`](crate::World::state_root) takes `&self` (M0 API, used
//! by every M0 test unchanged), but the voxel branch rehashes incrementally,
//! which needs `&mut` to its node cache. The cells hold *only* hash caches: no
//! sim state is reachable through them, and they are never borrowed
//! re-entrantly. The cost is that `World` is `Send` but not `Sync`.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::fmt;

use polytope_voxel::{
    HashCounts, LocalPos, Section, SectionIndex, Voxel, VoxelBranch, section_leaf_hash,
};

use crate::hash::{Hash, deposit_branch_root};

/// Generated sections for one chunk: `worldgen(descriptor, section_index)`.
///
/// Must be pure: the same index always yields the same section for the life of
/// the world, or the voxel branch's cached default leaves go stale.
pub trait SectionSource: fmt::Debug + Send {
    fn generate(&self, index: SectionIndex) -> Section;

    /// [`section_leaf_hash`] of the generated section's canonical form.
    /// Override only with a faster path to the same value (C7).
    fn default_leaf(&self, index: SectionIndex) -> Hash {
        section_leaf_hash(self.generate(index).canonical())
    }
}

/// The stand-in source until worldgen: every section uniform empty.
#[derive(Debug)]
pub struct EmptySections {
    leaf: Hash,
}

impl EmptySections {
    pub fn new() -> EmptySections {
        EmptySections {
            leaf: section_leaf_hash(Section::uniform(Voxel::EMPTY).canonical()),
        }
    }
}

impl Default for EmptySections {
    fn default() -> EmptySections {
        EmptySections::new()
    }
}

impl SectionSource for EmptySections {
    fn generate(&self, _index: SectionIndex) -> Section {
        Section::uniform(Voxel::EMPTY)
    }

    fn default_leaf(&self, _index: SectionIndex) -> Hash {
        self.leaf
    }
}

/// A deposit's identity, `hash(chunk_id, deposit_ordinal)` (`SPEC.md` 7.6).
/// Derivation is C6's; B4 only needs it ordered and hashable.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct DepositId(pub Hash);

/// The voxel and deposit branches of the world's one chunk.
#[derive(Debug)]
pub struct Terrain {
    source: Box<dyn SectionSource>,
    voxels: RefCell<VoxelBranch>,
    /// Remaining capacity per mined deposit. Lazily created (C6): a deposit
    /// with no entry has never been mined.
    deposits: BTreeMap<DepositId, u32>,
    deposit_root: Cell<Option<Hash>>,
    deposit_rehashes: Cell<u64>,
}

impl Terrain {
    pub fn new(source: Box<dyn SectionSource>) -> Terrain {
        Terrain {
            source,
            voxels: RefCell::new(VoxelBranch::new()),
            deposits: BTreeMap::new(),
            deposit_root: Cell::new(None),
            deposit_rehashes: Cell::new(0),
        }
    }

    /// Section `index` for editing, materialized from the source on first
    /// access. Marks it dirty whether or not it is then written.
    pub fn section_mut(&mut self, index: SectionIndex) -> &mut Section {
        let source = &self.source;
        self.voxels
            .get_mut()
            .section_mut(index, || source.generate(index))
    }

    /// The current voxel at `local` in section `index`, without materializing
    /// it.
    // ponytail: generates the whole section to read one voxel of an unedited
    // one, and an accepted edit then generates it again in `section_mut`.
    // Free for EmptySections; one cached generation if worldgen makes it hot.
    pub fn voxel(&self, index: SectionIndex, local: LocalPos) -> Voxel {
        match self.voxels.borrow().get(index) {
            Some(section) => section.get(local),
            None => self.source.generate(index).get(local),
        }
    }

    /// Section `index`'s current canonical encoding: its materialized content
    /// if edited, else its generated content. What a [`SectionProof`] verifies.
    ///
    /// [`SectionProof`]: crate::SectionProof
    pub fn section_canonical(&self, index: SectionIndex) -> Vec<u8> {
        let materialized = self.voxels.borrow().get(index).cloned();
        let mut section = materialized.unwrap_or_else(|| self.source.generate(index));
        section.canonical().to_vec()
    }

    /// Remaining capacity of `id`, or `None` if it has never been mined.
    pub fn deposit(&self, id: DepositId) -> Option<u32> {
        self.deposits.get(&id).copied()
    }

    /// Sets `id`'s remaining capacity, creating its counter if needed.
    pub fn set_deposit(&mut self, id: DepositId, remaining: u32) {
        if self.deposits.insert(id, remaining) != Some(remaining) {
            self.deposit_root.set(None);
        }
    }

    /// The voxel branch root, rehashing only dirty paths.
    pub fn voxel_root(&self) -> Hash {
        let source = &self.source;
        self.voxels
            .borrow_mut()
            .root(|index| source.default_leaf(index))
    }

    /// The deposit branch root, rehashed only after a counter changed.
    pub fn deposit_root(&self) -> Hash {
        if let Some(root) = self.deposit_root.get() {
            return root;
        }
        let root = deposit_branch_root(&self.deposits);
        self.deposit_root.set(Some(root));
        self.deposit_rehashes.set(self.deposit_rehashes.get() + 1);
        root
    }

    /// Voxel-branch hashing done so far (B3's counters).
    pub fn voxel_counts(&self) -> HashCounts {
        self.voxels.borrow().counts()
    }

    /// How many sections are materialized. Test-only: scans every index.
    #[cfg(test)]
    pub(crate) fn materialized_count(&self) -> usize {
        let voxels = self.voxels.borrow();
        (0..polytope_voxel::SECTION_COUNT as u16)
            .filter(|&b| SectionIndex::from_bits(b).is_some_and(|i| voxels.get(i).is_some()))
            .count()
    }

    /// Times the deposit branch has been rehashed.
    pub fn deposit_rehashes(&self) -> u64 {
        self.deposit_rehashes.get()
    }

    pub(crate) fn section_path(&self, index: SectionIndex) -> Vec<Hash> {
        let source = &self.source;
        self.voxels
            .borrow_mut()
            .prove(index, |i| source.default_leaf(i))
    }
}

#[cfg(test)]
mod tests;
