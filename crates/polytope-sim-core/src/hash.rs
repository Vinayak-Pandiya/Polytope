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

use alloc::vec::Vec;

use polytope_fixed::{Fx, FxAng, FxSmall};

use crate::entity::EntityId;
use crate::world::World;

/// A 32-byte BLAKE3 digest. State hashing only -- never randomness derivation,
/// which is `polytope-rng`'s job with a different hash (`SPEC.md` section 4.4).
pub type Hash = [u8; 32];

const TAG_LEAF: u8 = 0x00;
const TAG_NODE: u8 = 0x01;
const TAG_CHUNK: u8 = 0x02;
const TAG_WORLD: u8 = 0x03;
const TAG_EMPTY: u8 = 0x04;

/// The single notional chunk of M0. The index is hashed in so that adding real
/// chunks at M7 extends the tree rather than redefining it.
pub const CHUNK_INDEX: u32 = 0;

/// Where a component writes its fields. Every method appends little-endian raw
/// bytes and nothing else.
#[derive(Debug)]
pub struct FieldSink {
    hasher: blake3::Hasher,
}

impl FieldSink {
    fn tagged(tag: u8) -> FieldSink {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&[tag]);
        FieldSink { hasher }
    }

    fn finish(self) -> Hash {
        *self.hasher.finalize().as_bytes()
    }

    pub fn u64(&mut self, value: u64) {
        self.hasher.update(&value.to_le_bytes());
    }

    pub fn i64(&mut self, value: i64) {
        self.hasher.update(&value.to_le_bytes());
    }

    pub fn u32(&mut self, value: u32) {
        self.hasher.update(&value.to_le_bytes());
    }

    pub fn i32(&mut self, value: i32) {
        self.hasher.update(&value.to_le_bytes());
    }

    pub fn u16(&mut self, value: u16) {
        self.hasher.update(&value.to_le_bytes());
    }

    pub fn i16(&mut self, value: i16) {
        self.hasher.update(&value.to_le_bytes());
    }

    pub fn u8(&mut self, value: u8) {
        self.hasher.update(&[value]);
    }

    pub fn i8(&mut self, value: i8) {
        self.hasher.update(&value.to_le_bytes());
    }

    /// One byte, `0` or `1`. Spelled out rather than cast so the encoding is a
    /// decision rather than an accident of the representation.
    pub fn bool(&mut self, value: bool) {
        self.hasher.update(&[u8::from(value)]);
    }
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
    sink.hasher.update(left);
    sink.hasher.update(right);
    sink.finish()
}

fn empty_hash() -> Hash {
    FieldSink::tagged(TAG_EMPTY).finish()
}

/// Merkle root over `leaves`, pairing left to right and carrying an odd node up.
fn subtree_root(leaves: &[Hash]) -> Hash {
    if leaves.is_empty() {
        return empty_hash();
    }
    let mut level: Vec<Hash> = leaves.to_vec();
    while level.len() > 1 {
        let mut next = Vec::with_capacity(level.len().div_ceil(2));
        for pair in level.chunks(2) {
            next.push(match pair {
                [left, right] => node_hash(left, right),
                [odd] => *odd,
                _ => unreachable!("chunks(2) yields one or two"),
            });
        }
        level = next;
    }
    level[0]
}

/// A chunk's subtree root, binding its index and leaf count.
///
/// The count is what makes the odd-node rule unambiguous: a verifier that knows
/// the count knows the exact shape of the tree, so no two leaf sets can share a
/// root by being padded differently.
pub fn chunk_root(chunk_index: u32, leaves: &[Hash]) -> Hash {
    let mut sink = FieldSink::tagged(TAG_CHUNK);
    sink.u32(chunk_index);
    sink.u32(u32::try_from(leaves.len()).expect("chunk leaf count exceeds u32"));
    let inner = subtree_root(leaves);
    sink.hasher.update(&inner);
    sink.finish()
}

/// The world root for one tick.
pub fn world_root(tick: u64, entity_count: u32, chunk_roots: &[Hash]) -> Hash {
    let mut sink = FieldSink::tagged(TAG_WORLD);
    sink.u64(tick);
    sink.u32(entity_count);
    let inner = subtree_root(chunk_roots);
    sink.hasher.update(&inner);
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
}

impl InclusionProof {
    /// The root this proof implies for `component`. Compare it against the root
    /// being checked; equality is the proof.
    ///
    /// Walks the same level structure the builder did, deriving from
    /// `leaf_index` and `leaf_count` whether each level had a sibling.
    pub fn verify<C: CanonicalHash>(&self, component: &C) -> Hash {
        let mut current = leaf_hash(self.entity, component);
        let mut index = self.leaf_index;
        let mut count = self.leaf_count;
        let mut siblings = self.siblings.iter();

        while count > 1 {
            if index ^ 1 < count {
                let Some(sibling) = siblings.next() else {
                    // Short proof: return something that cannot match a real
                    // root rather than panicking on untrusted input.
                    return empty_hash();
                };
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
            return empty_hash(); // over-long proof
        }

        let mut sink = FieldSink::tagged(TAG_CHUNK);
        sink.u32(self.chunk_index);
        sink.u32(self.leaf_count);
        sink.hasher.update(&current);
        let chunk = sink.finish();

        world_root(self.tick, self.entity_count, &[chunk])
    }
}

impl<C: CanonicalHash> World<C> {
    /// Leaves for every live entity, in ascending-ID order.
    fn leaves(&self) -> Vec<Hash> {
        self.iter()
            .map(|(id, component)| leaf_hash(id, component))
            .collect()
    }

    /// The state root for the tick currently being computed.
    pub fn state_root(&self) -> Hash {
        let count = u32::try_from(self.len()).expect("entity count exceeds u32");
        let chunk = chunk_root(CHUNK_INDEX, &self.leaves());
        world_root(self.tick(), count, &[chunk])
    }

    /// A proof that `entity` is in [`World::state_root`], or `None` if it is not
    /// live.
    pub fn inclusion_proof(&self, entity: EntityId) -> Option<InclusionProof> {
        let leaves = self.leaves();
        let leaf_index = self.iter().position(|(id, _)| id == entity)?;

        let mut siblings = Vec::new();
        let mut level = leaves.clone();
        let mut index = leaf_index;
        while level.len() > 1 {
            if index ^ 1 < level.len() {
                siblings.push(level[index ^ 1]);
            }
            let mut next = Vec::with_capacity(level.len().div_ceil(2));
            for pair in level.chunks(2) {
                next.push(match pair {
                    [left, right] => node_hash(left, right),
                    [odd] => *odd,
                    _ => unreachable!("chunks(2) yields one or two"),
                });
            }
            level = next;
            index /= 2;
        }

        Some(InclusionProof {
            entity,
            tick: self.tick(),
            entity_count: u32::try_from(self.len()).expect("entity count exceeds u32"),
            chunk_index: CHUNK_INDEX,
            leaf_index: u32::try_from(leaf_index).expect("leaf index exceeds u32"),
            leaf_count: u32::try_from(leaves.len()).expect("leaf count exceeds u32"),
            siblings,
        })
    }
}
