//! Section hashing and the voxel branch -- `SPEC.md` sections 6.4 and 6.5,
//! PLAN B3.
//!
//! # Hashes
//!
//! ```text
//! section leaf   BLAKE3(0x10 || Section::canonical())
//! voxel node     BLAKE3(0x11 || left || right)        (32 + 32 bytes)
//! ```
//!
//! The tags follow `polytope-sim-core`'s `hash.rs` convention (one leading tag
//! byte per node kind) with values disjoint from its `0x00..=0x04`, so no voxel
//! hash can be read as an entity leaf, entity node, chunk, world or empty node,
//! or the other way round. There is no empty/sentinel tag: an absent section
//! hashes as its generated value (`SPEC.md` 6.4), never as a placeholder.
//!
//! # Tree
//!
//! A sparse Merkle tree of fixed depth 15 keyed by [`SectionIndex`]. The leaf
//! for key `k` sits at position `k` of the bottom level; at level `d` (`0` =
//! leaves) bit `d` of the key says whether the node is a right child. So the
//! bottom pairs are x-neighbours and the root's two children split on the top
//! bit of y. Every leaf exists: a materialized (edited) section hashes its own
//! canonical form, every other one takes its *default leaf* -- the hash of its
//! generated section, which the caller supplies (`SPEC.md` 6.5).
//!
//! The depth is fixed, so node hashes do not bind level or count: the shape is
//! known to every verifier, and the leaf/node tags already keep the kinds apart.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    vec,
    vec::Vec,
};

use crate::section::Section;

/// A 32-byte BLAKE3 digest. Same type as `polytope-sim-core`'s `Hash`.
pub type Hash = [u8; 32];

const TAG_SECTION_LEAF: u8 = 0x10;
const TAG_VOXEL_NODE: u8 = 0x11;

/// Levels between a section leaf and the voxel-branch root: 15 bits of key.
pub const BRANCH_DEPTH: usize = 15;

/// Sections in a chunk (32^3), and leaves in its voxel branch.
pub const SECTION_COUNT: usize = 1 << BRANCH_DEPTH;

/// Which section of a chunk, 5 bits per axis.
///
/// `bits = x | z << 5 | y << 10`: the voxel scan order of `SPEC.md` 6.3
/// (x fastest, then z, then y) one level up. SPEC 6.4 fixes "15 bits, 5 per
/// axis" and is silent on the layout; this is that decision.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct SectionIndex(u16);

/// A section coordinate outside `0..32`. Rejected, never wrapped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SectionIndexOutOfRange {
    pub x: u8,
    pub y: u8,
    pub z: u8,
}

impl SectionIndex {
    pub const fn new(x: u8, y: u8, z: u8) -> Result<Self, SectionIndexOutOfRange> {
        if x >= 32 || y >= 32 || z >= 32 {
            return Err(SectionIndexOutOfRange { x, y, z });
        }
        Ok(Self(x as u16 | ((z as u16) << 5) | ((y as u16) << 10)))
    }

    /// `None` at or past 2^15.
    pub const fn from_bits(bits: u16) -> Option<Self> {
        if bits as usize >= SECTION_COUNT {
            return None;
        }
        Some(Self(bits))
    }

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn x(self) -> u8 {
        (self.0 & 31) as u8
    }

    pub const fn z(self) -> u8 {
        ((self.0 >> 5) & 31) as u8
    }

    pub const fn y(self) -> u8 {
        (self.0 >> 10) as u8
    }
}

/// A section's leaf hash from its canonical encoding. Default-leaf sources
/// must use this on the generated section's [`Section::canonical`], or a
/// restored section will not hash as never-edited.
pub fn section_leaf_hash(canonical: &[u8]) -> Hash {
    let mut h = blake3::Hasher::new();
    h.update(&[TAG_SECTION_LEAF]);
    h.update(canonical);
    *h.finalize().as_bytes()
}

fn node_hash(left: &Hash, right: &Hash) -> Hash {
    let mut h = blake3::Hasher::new();
    h.update(&[TAG_VOXEL_NODE]);
    h.update(left);
    h.update(right);
    *h.finalize().as_bytes()
}

/// Hashes a [`VoxelBranch`] has computed since it was created.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct HashCounts {
    /// Section leaves hashed from a materialized section's canonical form.
    pub leaves: u64,
    /// Default leaves asked of the caller's source.
    pub defaults: u64,
    /// Interior voxel nodes.
    pub nodes: u64,
}

/// The voxel branch of one chunk's subtree (`SPEC.md` 6.4): the materialized
/// sections and the sparse Merkle tree over all 32,768 of them.
///
/// A section is materialized by its first [`VoxelBranch::section_mut`] and
/// stays materialized, even if edited back to its generated content. That is
/// harmless to the root (its leaf then equals its default leaf) and keeps the
/// branch from needing the generator to decide eviction; persistence (phase
/// D) may evict such sections.
#[derive(Clone, Debug, Default)]
pub struct VoxelBranch {
    sections: BTreeMap<SectionIndex, Section>,
    /// Sections handed out mutably since the last root.
    dirty: BTreeSet<SectionIndex>,
    /// Heap layout: `[1]` is the root, node `n` has children `2n`, `2n + 1`,
    /// leaf `k` is at `SECTION_COUNT + k`. Empty until the first root.
    // ponytail: every node of the tree cached, 2 MiB per branch once a root
    // has been taken, and the first root asks for all 32,768 default leaves.
    // C7 owns the fast on-demand default path; cache only default subtree
    // roots there if memory per loaded chunk matters.
    tree: Vec<Hash>,
    counts: HashCounts,
}

impl VoxelBranch {
    pub fn new() -> Self {
        Self::default()
    }

    /// The materialized section at `index`, or `None` if it was never edited.
    pub fn get(&self, index: SectionIndex) -> Option<&Section> {
        self.sections.get(&index)
    }

    /// Materialized section indices, ascending: the declared order every
    /// persisted sequence uses (`SPEC.md` 10).
    pub fn indices(&self) -> impl Iterator<Item = SectionIndex> + '_ {
        self.sections.keys().copied()
    }

    /// Installs `section` as the materialized content at `index` (loading a
    /// snapshot), marking it dirty.
    pub fn insert(&mut self, index: SectionIndex, section: Section) {
        self.dirty.insert(index);
        self.sections.insert(index, section);
    }

    /// The section at `index` for editing, materialized from `generated` on
    /// first access. Marks it dirty whether or not it is then written.
    pub fn section_mut(
        &mut self,
        index: SectionIndex,
        generated: impl FnOnce() -> Section,
    ) -> &mut Section {
        self.dirty.insert(index);
        self.sections.entry(index).or_insert_with(generated)
    }

    pub fn counts(&self) -> HashCounts {
        self.counts
    }

    /// The voxel-branch root. Rehashes only the dirty leaves and the paths
    /// from them to the root, each shared ancestor once.
    ///
    /// `default_leaf(i)` must be [`section_leaf_hash`] of the canonical form of
    /// section `i` as generated, and must not change for the branch's life.
    /// Each index is asked at most once; the answers are cached.
    pub fn root(&mut self, mut default_leaf: impl FnMut(SectionIndex) -> Hash) -> Hash {
        let leaf0 = SECTION_COUNT;
        if self.tree.is_empty() {
            self.tree = vec![[0; 32]; 2 * leaf0];
            for k in 0..leaf0 {
                self.tree[leaf0 + k] = self.leaf(SectionIndex(k as u16), &mut default_leaf);
            }
            for n in (1..leaf0).rev() {
                self.tree[n] = self.node(n);
            }
            self.dirty.clear();
            return self.tree[1];
        }
        let dirty = core::mem::take(&mut self.dirty);
        let mut level = BTreeSet::new();
        for index in dirty {
            let n = leaf0 + usize::from(index.0);
            self.tree[n] = self.leaf(index, &mut default_leaf);
            level.insert(n / 2);
        }
        for _ in 0..BRANCH_DEPTH {
            for &n in &level {
                self.tree[n] = self.node(n);
            }
            level = level.iter().map(|n| n / 2).collect();
        }
        self.tree[1]
    }

    /// The inclusion path of section `index`: [`BRANCH_DEPTH`] sibling hashes,
    /// bottom-up, against [`VoxelBranch::root`]. Brings the root up to date
    /// first.
    pub fn prove(
        &mut self,
        index: SectionIndex,
        default_leaf: impl FnMut(SectionIndex) -> Hash,
    ) -> Vec<Hash> {
        self.root(default_leaf);
        let mut n = SECTION_COUNT + usize::from(index.0);
        let mut path = Vec::with_capacity(BRANCH_DEPTH);
        for _ in 0..BRANCH_DEPTH {
            path.push(self.tree[n ^ 1]);
            n /= 2;
        }
        path
    }

    fn leaf(
        &mut self,
        index: SectionIndex,
        default_leaf: &mut impl FnMut(SectionIndex) -> Hash,
    ) -> Hash {
        match self.sections.get_mut(&index) {
            Some(section) => {
                self.counts.leaves += 1;
                section_leaf_hash(section.canonical())
            }
            None => {
                self.counts.defaults += 1;
                default_leaf(index)
            }
        }
    }

    fn node(&mut self, n: usize) -> Hash {
        self.counts.nodes += 1;
        node_hash(&self.tree[2 * n], &self.tree[2 * n + 1])
    }
}

/// The voxel-branch root implied by `leaf` at `index` with sibling `path`
/// (bottom-up), or `None` if the path is not exactly [`BRANCH_DEPTH`] long.
///
/// This is the composable half of a proof: B4 hashes the result into the
/// chunk subtree and continues up to the world root with sim-core's siblings.
pub fn branch_root_from_path(leaf: &Hash, index: SectionIndex, path: &[Hash]) -> Option<Hash> {
    if path.len() != BRANCH_DEPTH {
        return None;
    }
    let mut current = *leaf;
    for (d, sibling) in path.iter().enumerate() {
        current = if (index.0 >> d) & 1 == 0 {
            node_hash(&current, sibling)
        } else {
            node_hash(sibling, &current)
        };
    }
    Some(current)
}

/// Whether `path` proves `leaf` is section `index` under `branch_root`.
pub fn verify(leaf: &Hash, index: SectionIndex, path: &[Hash], branch_root: &Hash) -> bool {
    branch_root_from_path(leaf, index, path) == Some(*branch_root)
}

#[cfg(test)]
mod tests;
