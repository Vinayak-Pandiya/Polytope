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
//! # Deposits (C6, `SPEC.md` 7.6)
//!
//! The same seam answers deposit membership ([`SectionSource::deposit`]):
//! computed from the descriptor, never stored. The only deposit state in the
//! sim is the counter map `DepositId -> remaining`, one `u32` per deposit
//! ever mined, created on its first mine with worldgen's initial amount
//! ([`Terrain::mine_deposit`]). A voxel counts for a deposit iff worldgen
//! puts that deposit at its position *and* its current material is the
//! deposit's ore: ore mined out and replaced by stone does not count; ore
//! placed back inside a deposit does (there is no per-voxel provenance to
//! tell it apart, by design), and the counter's floor at 0 bounds that.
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
    HashCounts, LocalPos, MaterialId, Section, SectionIndex, Voxel, VoxelBranch, section_leaf_hash,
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

    /// The deposit worldgen puts at voxel `local` of section `index`, if any
    /// (`SPEC.md` 7.6: membership computed from the descriptor, never
    /// stored). Geometric: it does not look at the voxel's current content.
    /// Must be pure, like `generate`. The default is no deposits anywhere.
    fn deposit(&self, _index: SectionIndex, _local: LocalPos) -> Option<Deposit> {
        None
    }
}

/// A deposit as worldgen defines it, handed to the sim through
/// [`SectionSource::deposit`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Deposit {
    pub id: DepositId,
    /// The one ore material its voxels are generated as.
    pub ore: MaterialId,
    /// Initial remaining capacity, for its counter's lazy creation.
    pub amount: u32,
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

/// A deposit's identity, `hash(chunk_id, deposit_ordinal)` (`SPEC.md` 7.6),
/// derived by worldgen (`polytope_worldgen::deposit_id`); the sim only needs
/// it ordered and hashable.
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
    /// Recently generated unedited sections, so a run of single-voxel reads
    /// (collision, validation) generates each section once. A pure cache of
    /// `source.generate`: never consulted for a materialized section.
    read_cache: RefCell<Vec<(SectionIndex, Section)>>,
    read_next: Cell<usize>,
}

/// Sections `Terrain::voxel` keeps generated.
const READ_CACHE: usize = 8;

impl Terrain {
    pub fn new(source: Box<dyn SectionSource>) -> Terrain {
        Terrain {
            source,
            voxels: RefCell::new(VoxelBranch::new()),
            deposits: BTreeMap::new(),
            deposit_root: Cell::new(None),
            deposit_rehashes: Cell::new(0),
            read_cache: RefCell::new(Vec::new()),
            read_next: Cell::new(0),
        }
    }

    /// Whether `index` has been edited (is materialized).
    pub fn is_materialized(&self, index: SectionIndex) -> bool {
        self.voxels.borrow().get(index).is_some()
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
    /// it. An unedited section is generated once and kept in a small cache.
    pub fn voxel(&self, index: SectionIndex, local: LocalPos) -> Voxel {
        if let Some(section) = self.voxels.borrow().get(index) {
            return section.get(local);
        }
        let mut cache = self.read_cache.borrow_mut();
        if let Some((_, section)) = cache.iter().find(|(i, _)| *i == index) {
            return section.get(local);
        }
        let section = self.source.generate(index);
        let voxel = section.get(local);
        if cache.len() < READ_CACHE {
            cache.push((index, section));
        } else {
            let at = self.read_next.get() % READ_CACHE;
            cache[at] = (index, section);
            self.read_next.set(at + 1);
        }
        voxel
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

    /// Materialized (edited) section indices, ascending. What a snapshot
    /// stores (`SPEC.md` 10.1).
    pub fn materialized_indices(&self) -> Vec<SectionIndex> {
        self.voxels.borrow().indices().collect()
    }

    /// Installs `section` as the materialized content of `index`: the load
    /// path of a snapshot. The caller verifies the resulting root.
    pub fn install_section(&mut self, index: SectionIndex, section: Section) {
        self.voxels.get_mut().insert(index, section);
    }

    /// Every deposit counter, ascending id.
    pub fn deposit_counters(&self) -> impl Iterator<Item = (DepositId, u32)> + '_ {
        self.deposits
            .iter()
            .map(|(&id, &remaining)| (id, remaining))
    }

    /// Remaining capacity of `id`, or `None` if it has never been mined.
    pub fn deposit(&self, id: DepositId) -> Option<u32> {
        self.deposits.get(&id).copied()
    }

    /// How many deposit counters exist: the deposits ever mined. The sim's
    /// whole deposit state; there is no per-voxel deposit field.
    pub fn deposit_count(&self) -> usize {
        self.deposits.len()
    }

    /// The `Mine` hook (C6): voxel `local` of section `index`, currently of
    /// `material`, is about to be mined. If worldgen puts a deposit there and
    /// the voxel is still that deposit's ore, its counter is created on first
    /// mine with the deposit's initial amount and decremented, stopping at 0.
    /// Anything else (not in a deposit, or no longer its ore) touches no
    /// counter. Returns the deposit decremented, if any.
    pub fn mine_deposit(
        &mut self,
        index: SectionIndex,
        local: LocalPos,
        material: MaterialId,
    ) -> Option<DepositId> {
        let deposit = self.source.deposit(index, local)?;
        if deposit.ore != material {
            return None;
        }
        let remaining = self.deposit(deposit.id).unwrap_or(deposit.amount);
        self.set_deposit(deposit.id, remaining.saturating_sub(1));
        Some(deposit.id)
    }

    /// Every counter, ascending id: what the deposit branch hashes.
    pub(crate) fn deposits(&self) -> &BTreeMap<DepositId, u32> {
        &self.deposits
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
