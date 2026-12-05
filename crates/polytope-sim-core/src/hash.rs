//! Canonical tree hashing -- PLAN.md D2, `SPEC.md` section 5.
//!
//! # Tree-shaped from the first commit
//!
//! A flat stream over all entities would work perfectly for replay comparison
//! and be useless at M8, where a commitment has to prove *one* entity's
//! inclusion without rehashing the world (`PROJECT.md` section 2.2). So the hash
//! is a tree: entity leaf, chunk subtree, world root. At M0 there is one chunk
//! and it is notional; structuring it anyway costs almost nothing now and means
//! this root *becomes* the M8 state Merkle root instead of being replaced by it.
//!
//! # What goes in, and in what order
//!
//! - Entities in ascending stable-ID order, never storage order.
//! - Each entity's fields in the order declared by `#[hash(n)]`, not the order
//!   they appear in the struct.
//! - Every value as little-endian raw integers. No `Debug`, no floats, no serde
//!   -- each of those would make the hash depend on a formatting decision.
//! - The root covers the tick number and the entity count. Nothing derived,
//!   nothing cached.
//!
//! # Domain separation
//!
//! Every hash is prefixed with a tag byte saying what kind of node it is, so a
//! leaf can never be read as an interior node or a root. Without it a tree of
//! one entity and that entity's own leaf would be the same 32 bytes, and at M8
//! these are commitments an adversary gets to choose inputs to.
//!
//! An interior level with an odd node count carries the last node up unchanged
//! rather than duplicating it. Duplication is the classic Merkle malleability
//! bug -- two different leaf sets producing one root. Carrying up is unambiguous
//! here because the leaf count is hashed into the chunk node, so a verifier
//! knows the exact shape of the tree it is checking.
//!
//! # M1: the chunk node gains voxel and deposit branches (M1 `SPEC.md` 6.4)
//!
//! ```text
//! entity branch   H(0x02 || chunk_index || leaf_count || entity subtree)   M0's chunk node, unchanged
//! voxel branch    sparse Merkle root, tags 0x10 / 0x11                     polytope-voxel (B3)
//! deposit leaf    H(0x12 || deposit_id (32 bytes) || remaining_le u32)
//! deposit branch  H(0x13 || deposit_count_le u32 || subtree over leaves in ascending id)
//! chunk node      H(0x14 || chunk_index_le || entity branch || voxel branch || deposit branch)
//! world           H(0x03 || tick || entity_count || subtree over chunk roots)   unchanged
//! ```
//!
//! What M0 called the chunk root *is* the entity branch: byte for byte the same
//! hash, so every M0 entity-branch property carries over untouched. A world
//! built without terrain ([`World::new`]) has no voxel or deposit branch at all
//! -- not empty ones -- and its chunk root is the entity branch itself. That
//! keeps every M0 root, and the testsim gates that quote them, bit-identical
//! (M1 `VERIFICATION.md` 1.2 "M0 regression ... unchanged", 2 "M0 gates still
//! green ... unchanged"). A world built with terrain ([`World::with_terrain`])
//! always uses the `0x14` node, even while its voxel and deposit branches are at
//! their defaults: which shape a world has is fixed at construction, never
//! decided by its content.
//!
//! The deposit subtree is the entity construction (pairing, odd node carried
//! up, empty = `0x04`) over deposit leaves, with the count bound in the `0x13`
//! node for the same reason the leaf count is bound in `0x02`. M1 `SPEC.md` 6.4
//! fixes the leaf and is silent on the tree; this is that decision.
//!
//! Inclusion proofs exist for all three: [`InclusionProof`] (entity),
//! [`SectionProof`] (voxel), [`DepositProof`] (deposit counter, C6), all
//! built from the same subtree path helpers.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use polytope_fixed::{Fx, FxAng, FxSmall};
use polytope_voxel::{SectionIndex, branch_root_from_path, section_leaf_hash};

use crate::entity::EntityId;
use crate::terrain::DepositId;
use crate::world::World;

/// A 32-byte BLAKE3 digest. State hashing only -- never randomness derivation,
/// which is `polytope-rng`'s job with a different hash (`SPEC.md` section 4.4).
pub type Hash = [u8; 32];

const TAG_LEAF: u8 = 0x00;
const TAG_NODE: u8 = 0x01;
const TAG_CHUNK: u8 = 0x02;
const TAG_WORLD: u8 = 0x03;
const TAG_EMPTY: u8 = 0x04;
// 0x10 and 0x11 are polytope-voxel's section leaf and voxel node.
const TAG_DEPOSIT_LEAF: u8 = 0x12;
const TAG_DEPOSIT_BRANCH: u8 = 0x13;
const TAG_CHUNK_BRANCHES: u8 = 0x14;

/// The single notional chunk of M0. The index is hashed in so that adding real
/// chunks at M7 extends the tree rather than redefining it.
pub const CHUNK_INDEX: u32 = 0;

/// Where a component writes its fields. Every method appends little-endian raw
/// bytes and nothing else.
#[derive(Debug)]
pub struct FieldSink {
    hasher: blake3::Hasher,
    /// When set, every byte written is also kept (see [`canonical_bytes`]).
    capture: Option<Vec<u8>>,
}

impl FieldSink {
    fn tagged(tag: u8) -> FieldSink {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&[tag]);
        FieldSink {
            hasher,
            capture: None,
        }
    }

    /// Every field write goes through here, so the hashed bytes and the
    /// captured bytes cannot differ.
    fn put(&mut self, bytes: &[u8]) {
        self.hasher.update(bytes);
        if let Some(c) = &mut self.capture {
            c.extend_from_slice(bytes);
        }
    }

    fn finish(self) -> Hash {
        *self.hasher.finalize().as_bytes()
    }

    fn hash(&mut self, value: &Hash) {
        self.put(value);
    }

    pub fn u64(&mut self, value: u64) {
        self.put(&value.to_le_bytes());
    }

    pub fn i64(&mut self, value: i64) {
        self.put(&value.to_le_bytes());
    }

    pub fn u32(&mut self, value: u32) {
        self.put(&value.to_le_bytes());
    }

    pub fn i32(&mut self, value: i32) {
        self.put(&value.to_le_bytes());
    }

    pub fn u16(&mut self, value: u16) {
        self.put(&value.to_le_bytes());
    }

    pub fn i16(&mut self, value: i16) {
        self.put(&value.to_le_bytes());
    }

    pub fn u8(&mut self, value: u8) {
        self.put(&[value]);
    }

    pub fn i8(&mut self, value: i8) {
        self.put(&value.to_le_bytes());
    }

    /// One byte, `0` or `1`. Spelled out rather than cast so the encoding is a
    /// decision rather than an accident of the representation.
    pub fn bool(&mut self, value: bool) {
        self.put(&[u8::from(value)]);
    }
}

/// The exact field bytes `component` feeds a leaf hash after the tag and id:
/// the component's canonical encoding, for snapshots (SPEC 10.1). A loader
/// decodes them with the component's own decoder.
pub fn canonical_bytes<C: CanonicalHash>(component: &C) -> Vec<u8> {
    let mut sink = FieldSink::tagged(TAG_LEAF);
    sink.capture = Some(Vec::new());
    component.hash_canonical(&mut sink);
    sink.capture.unwrap_or_default()
}

/// A component that can be hashed into a leaf, with its field order declared
/// rather than inherited from struct layout.
///
/// Derive it; see `polytope-hash-derive`. A hand-written impl can declare an
/// order too, but only the derive can fail the build when a field is left out.
pub trait CanonicalHash {
    fn hash_canonical(&self, sink: &mut FieldSink);
}

macro_rules! primitive {
    ($($ty:ty => $method:ident),* $(,)?) => {
        $(impl CanonicalHash for $ty {
            fn hash_canonical(&self, sink: &mut FieldSink) {
                sink.$method(*self);
            }
        })*
    };
}

primitive! {
    u64 => u64, i64 => i64, u32 => u32, i32 => i32,
    u16 => u16, i16 => i16, u8 => u8, i8 => i8, bool => bool,
}

/// The fixed-point types hash as their raw representation, which is the only
/// encoding of them that exists -- `Display` is for humans and is explicitly not
/// this (`SPEC.md` section 5).
impl CanonicalHash for Fx {
    fn hash_canonical(&self, sink: &mut FieldSink) {
        sink.i64(self.to_bits());
    }
}

impl CanonicalHash for FxSmall {
    fn hash_canonical(&self, sink: &mut FieldSink) {
        sink.i32(self.to_bits());
    }
}

impl CanonicalHash for FxAng {
    fn hash_canonical(&self, sink: &mut FieldSink) {
        sink.i32(self.to_bits());
    }
}

impl CanonicalHash for EntityId {
    fn hash_canonical(&self, sink: &mut FieldSink) {
        sink.u64(self.to_bits());
    }
}

/// Arrays hash element by element, in index order. Length is fixed by the type,
/// so it is not hashed -- there is no ambiguity to resolve.
impl<T: CanonicalHash, const N: usize> CanonicalHash for [T; N] {
    fn hash_canonical(&self, sink: &mut FieldSink) {
        for element in self {
            element.hash_canonical(sink);
        }
    }
}

/// One entity's leaf: its ID and its component fields.
pub fn leaf_hash<C: CanonicalHash>(id: EntityId, component: &C) -> Hash {
    let mut sink = FieldSink::tagged(TAG_LEAF);
    sink.u64(id.to_bits());
    component.hash_canonical(&mut sink);
    sink.finish()
}

fn node_hash(left: &Hash, right: &Hash) -> Hash {
    let mut sink = FieldSink::tagged(TAG_NODE);
    sink.hash(left);
    sink.hash(right);
    sink.finish()
}

fn empty_hash() -> Hash {
    FieldSink::tagged(TAG_EMPTY).finish()
}

/// One level up: pairs left to right, an odd last node carried up unchanged.
fn next_level(level: &[Hash]) -> Vec<Hash> {
    level
        .chunks(2)
        .map(|pair| match pair {
            [left, right] => node_hash(left, right),
            [odd] => *odd,
            _ => unreachable!("chunks(2) yields one or two"),
        })
        .collect()
}

/// Merkle root over `leaves`, pairing left to right and carrying an odd node up.
fn subtree_root(leaves: &[Hash]) -> Hash {
    if leaves.is_empty() {
        return empty_hash();
    }
    let mut level: Vec<Hash> = leaves.to_vec();
    while level.len() > 1 {
        level = next_level(&level);
    }
    level[0]
}

/// Sibling hashes, bottom-up, for leaf `index` under [`subtree_root`]. A level
/// where the node is carried up contributes nothing.
fn subtree_path(leaves: &[Hash], mut index: usize) -> Vec<Hash> {
    let mut siblings = Vec::new();
    let mut level = leaves.to_vec();
    while level.len() > 1 {
        if index ^ 1 < level.len() {
            siblings.push(level[index ^ 1]);
        }
        level = next_level(&level);
        index /= 2;
    }
    siblings
}

/// The [`subtree_root`] implied by `leaf` at `index` of `count` leaves, or
/// `None` if `count` is zero, `index` is not below `count`, or `siblings` is
/// too short or too long for that shape.
///
/// Walks the same level structure the builder did, deriving from `index` and
/// `count` whether each level had a sibling.
fn subtree_root_from_path(
    leaf: Hash,
    mut index: u32,
    mut count: u32,
    siblings: &[Hash],
) -> Option<Hash> {
    if count == 0 || index >= count {
        return None;
    }
    let mut current = leaf;
    let mut siblings = siblings.iter();
    while count > 1 {
        if index ^ 1 < count {
            let sibling = siblings.next()?;
            current = if index.is_multiple_of(2) {
                node_hash(&current, sibling)
            } else {
                node_hash(sibling, &current)
            };
        }
        index /= 2;
        count = count.div_ceil(2);
    }
    if siblings.next().is_some() {
        return None;
    }
    Some(current)
}

/// A chunk's subtree root, binding its index and leaf count. Since M1 this is
/// the chunk's *entity branch*; for a world without terrain it is still the
/// chunk root.
///
/// The count is what makes the odd-node rule unambiguous: a verifier that knows
/// the count knows the exact shape of the tree, so no two leaf sets can share a
/// root by being padded differently.
pub fn chunk_root(chunk_index: u32, leaves: &[Hash]) -> Hash {
    let mut sink = FieldSink::tagged(TAG_CHUNK);
    sink.u32(chunk_index);
    sink.u32(u32::try_from(leaves.len()).expect("chunk leaf count exceeds u32"));
    sink.hash(&subtree_root(leaves));
    sink.finish()
}

/// One deposit's leaf: its id and remaining counter (M1 `SPEC.md` 6.4, 7.6).
pub fn deposit_leaf_hash(id: DepositId, remaining: u32) -> Hash {
    let mut sink = FieldSink::tagged(TAG_DEPOSIT_LEAF);
    sink.hash(&id.0);
    sink.u32(remaining);
    sink.finish()
}

/// The deposit branch root over every counter, in ascending id order. Defined
/// for no counters: `H(0x13 || 0u32 || H(0x04))`.
pub fn deposit_branch_root(deposits: &BTreeMap<DepositId, u32>) -> Hash {
    let leaves: Vec<Hash> = deposits
        .iter()
        .map(|(&id, &remaining)| deposit_leaf_hash(id, remaining))
        .collect();
    let mut sink = FieldSink::tagged(TAG_DEPOSIT_BRANCH);
    sink.u32(u32::try_from(leaves.len()).expect("deposit count exceeds u32"));
    sink.hash(&subtree_root(&leaves));
    sink.finish()
}

/// The M1 chunk node over its three branches, positionally: entity, voxel,
/// deposit. `entity_branch` is [`chunk_root`] over the chunk's entity leaves.
pub fn chunk_node(
    chunk_index: u32,
    entity_branch: &Hash,
    voxel_branch: &Hash,
    deposit_branch: &Hash,
) -> Hash {
    let mut sink = FieldSink::tagged(TAG_CHUNK_BRANCHES);
    sink.u32(chunk_index);
    sink.hash(entity_branch);
    sink.hash(voxel_branch);
    sink.hash(deposit_branch);
    sink.finish()
}

/// The world root for one tick.
pub fn world_root(tick: u64, entity_count: u32, chunk_roots: &[Hash]) -> Hash {
    world_node(tick, entity_count, &subtree_root(chunk_roots))
}

fn world_node(tick: u64, entity_count: u32, inner: &Hash) -> Hash {
    let mut sink = FieldSink::tagged(TAG_WORLD);
    sink.u64(tick);
    sink.u32(entity_count);
    sink.hash(inner);
    sink.finish()
}

/// Everything needed to show one entity was in a world root, without the rest of
/// the world.
///
/// This is the property M8 depends on, and the test for it is what distinguishes
/// a real tree from a flat stream behind a tree-shaped API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InclusionProof {
    pub entity: EntityId,
    pub tick: u64,
    pub entity_count: u32,
    pub chunk_index: u32,
    /// Position of this entity's leaf in ascending-ID order.
    pub leaf_index: u32,
    /// Leaves in the chunk, needed to know the tree's shape.
    pub leaf_count: u32,
    /// Sibling hashes bottom-up. A level where this node was carried up
    /// contributes nothing, so this is shorter than the tree's depth in general.
    pub siblings: Vec<Hash>,
    /// The chunk's voxel and deposit branch roots, in that order, for a world
    /// with terrain; `None` for a world without, whose chunk root is the entity
    /// branch itself.
    pub branches: Option<[Hash; 2]>,
}

impl InclusionProof {
    /// The root this proof implies for `component`. Compare it against the root
    /// being checked; equality is the proof.
    pub fn verify<C: CanonicalHash>(&self, component: &C) -> Hash {
        let leaf = leaf_hash(self.entity, component);
        let Some(inner) =
            subtree_root_from_path(leaf, self.leaf_index, self.leaf_count, &self.siblings)
        else {
            // Short or over-long proof: return something that cannot match a
            // real root rather than panicking on untrusted input.
            return empty_hash();
        };

        let mut sink = FieldSink::tagged(TAG_CHUNK);
        sink.u32(self.chunk_index);
        sink.u32(self.leaf_count);
        sink.hash(&inner);
        let entity_branch = sink.finish();
        let chunk = match &self.branches {
            None => entity_branch,
            Some([voxel, deposit]) => chunk_node(self.chunk_index, &entity_branch, voxel, deposit),
        };

        world_root(self.tick, self.entity_count, &[chunk])
    }
}

/// Everything needed to show one section's canonical content is in a chunk
/// root and a world root, without the rest of the chunk or the world (M1
/// `SPEC.md` 6.4: the M8 property, for voxels).
///
/// Path, bottom-up: section leaf `H(0x10 || canonical)` -> voxel branch root
/// through `voxel_path` (B3's [`branch_root_from_path`]) -> chunk node `0x14`
/// with `entity_branch` and `deposit_branch` -> subtree over the world's chunk
/// roots through `chunk_siblings` (the M0 carry-up construction) -> world node
/// `0x03` with `tick` and `entity_count`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionProof {
    pub tick: u64,
    pub entity_count: u32,
    pub chunk_index: u32,
    pub section: SectionIndex,
    /// [`polytope_voxel::BRANCH_DEPTH`] siblings, bottom-up.
    pub voxel_path: Vec<Hash>,
    pub entity_branch: Hash,
    pub deposit_branch: Hash,
    /// This chunk's position among the world's chunk roots, and their count.
    pub chunk_position: u32,
    pub chunk_count: u32,
    /// World-level siblings, bottom-up; empty while there is one chunk.
    pub chunk_siblings: Vec<Hash>,
}

impl SectionProof {
    /// The chunk root this proof implies for a section whose canonical encoding
    /// is `canonical`, or `None` if the voxel path is malformed.
    pub fn chunk_root(&self, canonical: &[u8]) -> Option<Hash> {
        let leaf = section_leaf_hash(canonical);
        let voxel = branch_root_from_path(&leaf, self.section, &self.voxel_path)?;
        Some(chunk_node(
            self.chunk_index,
            &self.entity_branch,
            &voxel,
            &self.deposit_branch,
        ))
    }

    /// The world root this proof implies, or `None` if any path is malformed.
    /// Compare it against the root being checked; equality is the proof.
    pub fn world_root(&self, canonical: &[u8]) -> Option<Hash> {
        let chunk = self.chunk_root(canonical)?;
        let inner = subtree_root_from_path(
            chunk,
            self.chunk_position,
            self.chunk_count,
            &self.chunk_siblings,
        )?;
        Some(world_node(self.tick, self.entity_count, &inner))
    }
}

/// Everything needed to show one deposit counter is in a chunk root and a
/// world root (M1 `VERIFICATION.md` 1.2 "Deposit inclusion").
///
/// Path, bottom-up: deposit leaf `H(0x12 || id || remaining)` -> deposit
/// subtree through `siblings` (the M0 carry-up construction, leaves in
/// ascending id, `leaf_index` of `leaf_count`) -> deposit branch
/// `H(0x13 || leaf_count || subtree)` -> chunk node `0x14` with
/// `entity_branch` and `voxel_branch` -> world level exactly as
/// [`SectionProof`].
///
/// Only counters have leaves. A deposit never mined has none and no proof:
/// its remaining amount is its initial amount, which anyone holding the
/// descriptor derives from worldgen (`SPEC.md` 7.6). Proving such absence
/// against the root (adjacent leaves in id order) is left to M8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DepositProof {
    pub tick: u64,
    pub entity_count: u32,
    pub chunk_index: u32,
    pub deposit: DepositId,
    pub leaf_index: u32,
    pub leaf_count: u32,
    /// Deposit-subtree siblings, bottom-up.
    pub siblings: Vec<Hash>,
    pub entity_branch: Hash,
    pub voxel_branch: Hash,
    pub chunk_position: u32,
    pub chunk_count: u32,
    pub chunk_siblings: Vec<Hash>,
}

impl DepositProof {
    /// The chunk root this proof implies for the counter at `remaining`, or
    /// `None` if the deposit path is malformed.
    pub fn chunk_root(&self, remaining: u32) -> Option<Hash> {
        let leaf = deposit_leaf_hash(self.deposit, remaining);
        let inner = subtree_root_from_path(leaf, self.leaf_index, self.leaf_count, &self.siblings)?;
        let mut sink = FieldSink::tagged(TAG_DEPOSIT_BRANCH);
        sink.u32(self.leaf_count);
        sink.hash(&inner);
        let deposit_branch = sink.finish();
        Some(chunk_node(
            self.chunk_index,
            &self.entity_branch,
            &self.voxel_branch,
            &deposit_branch,
        ))
    }

    /// The world root this proof implies for the counter at `remaining`, or
    /// `None` if any path is malformed. Equality with the root is the proof.
    pub fn world_root(&self, remaining: u32) -> Option<Hash> {
        let chunk = self.chunk_root(remaining)?;
        let inner = subtree_root_from_path(
            chunk,
            self.chunk_position,
            self.chunk_count,
            &self.chunk_siblings,
        )?;
        Some(world_node(self.tick, self.entity_count, &inner))
    }
}

impl<C: CanonicalHash> World<C> {
    /// A proof that deposit `id`'s counter is in [`World::state_root`], or
    /// `None` for a world without terrain or a deposit never mined.
    pub fn deposit_proof(&self, id: DepositId) -> Option<DepositProof> {
        let terrain = self.terrain()?;
        let deposits = terrain.deposits();
        let leaf_index = deposits.keys().position(|&k| k == id)?;
        let leaves: Vec<Hash> = deposits
            .iter()
            .map(|(&id, &remaining)| deposit_leaf_hash(id, remaining))
            .collect();
        let entity_branch = chunk_root(CHUNK_INDEX, &self.leaves());
        let chunk_roots = [self.chunk_hash(entity_branch)];
        Some(DepositProof {
            tick: self.tick(),
            entity_count: self.entity_count(),
            chunk_index: CHUNK_INDEX,
            deposit: id,
            leaf_index: u32::try_from(leaf_index).expect("deposit index exceeds u32"),
            leaf_count: u32::try_from(leaves.len()).expect("deposit count exceeds u32"),
            siblings: subtree_path(&leaves, leaf_index),
            entity_branch,
            voxel_branch: terrain.voxel_root(),
            chunk_position: 0,
            chunk_count: 1,
            chunk_siblings: subtree_path(&chunk_roots, 0),
        })
    }
}

impl<C: CanonicalHash> World<C> {
    /// Leaves for every live entity, in ascending-ID order.
    fn leaves(&self) -> Vec<Hash> {
        self.iter()
            .map(|(id, component)| leaf_hash(id, component))
            .collect()
    }

    fn entity_count(&self) -> u32 {
        u32::try_from(self.len()).expect("entity count exceeds u32")
    }

    /// The chunk root over `entity_branch` and, with terrain, the other two.
    fn chunk_hash(&self, entity_branch: Hash) -> Hash {
        match self.terrain() {
            None => entity_branch,
            Some(terrain) => chunk_node(
                CHUNK_INDEX,
                &entity_branch,
                &terrain.voxel_root(),
                &terrain.deposit_root(),
            ),
        }
    }

    /// The chunk root: entity, voxel and deposit branches joined. What a
    /// snapshot records and a load must reproduce (`SPEC.md` 10.1).
    pub fn chunk_root(&self) -> Hash {
        self.chunk_hash(chunk_root(CHUNK_INDEX, &self.leaves()))
    }

    /// The state root for the tick currently being computed.
    pub fn state_root(&self) -> Hash {
        let entity_branch = chunk_root(CHUNK_INDEX, &self.leaves());
        world_root(
            self.tick(),
            self.entity_count(),
            &[self.chunk_hash(entity_branch)],
        )
    }

    /// A proof that `entity` is in [`World::state_root`], or `None` if it is not
    /// live.
    pub fn inclusion_proof(&self, entity: EntityId) -> Option<InclusionProof> {
        let leaves = self.leaves();
        let leaf_index = self.iter().position(|(id, _)| id == entity)?;

        Some(InclusionProof {
            entity,
            tick: self.tick(),
            entity_count: self.entity_count(),
            chunk_index: CHUNK_INDEX,
            leaf_index: u32::try_from(leaf_index).expect("leaf index exceeds u32"),
            leaf_count: u32::try_from(leaves.len()).expect("leaf count exceeds u32"),
            siblings: subtree_path(&leaves, leaf_index),
            branches: self
                .terrain()
                .map(|terrain| [terrain.voxel_root(), terrain.deposit_root()]),
        })
    }

    /// A proof that section `section`'s current canonical content is in
    /// [`World::state_root`], or `None` for a world without terrain.
    pub fn section_proof(&self, section: SectionIndex) -> Option<SectionProof> {
        let terrain = self.terrain()?;
        let entity_branch = chunk_root(CHUNK_INDEX, &self.leaves());
        let chunk_roots = [self.chunk_hash(entity_branch)];
        Some(SectionProof {
            tick: self.tick(),
            entity_count: self.entity_count(),
            chunk_index: CHUNK_INDEX,
            section,
            voxel_path: terrain.section_path(section),
            entity_branch,
            deposit_branch: terrain.deposit_root(),
            chunk_position: 0,
            chunk_count: 1,
            chunk_siblings: subtree_path(&chunk_roots, 0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A proof's position and count are checked: an index outside its count,
    /// or a zero count, fails; the in-range shapes still walk.
    #[test]
    fn subtree_path_rejects_positions_outside_the_count() {
        let leaf = [7u8; 32];
        assert_eq!(subtree_root_from_path(leaf, 0, 1, &[]), Some(leaf));
        assert_eq!(subtree_root_from_path(leaf, 12345, 1, &[]), None);
        assert_eq!(subtree_root_from_path(leaf, 1, 1, &[]), None);
        assert_eq!(subtree_root_from_path(leaf, 0, 0, &[]), None);
        assert_eq!(subtree_root_from_path(leaf, 3, 3, &[[0; 32]; 2]), None);
        // Index 2 of 3: no level-0 sibling (leaf 3 is past the end), one at level 1.
        assert!(subtree_root_from_path(leaf, 2, 3, &[[0; 32]; 1]).is_some());
    }
}
