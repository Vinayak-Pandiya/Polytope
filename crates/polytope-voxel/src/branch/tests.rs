//! PLAN B3 acceptance: a single-voxel edit rehashes only its path; an inclusion
//! path verifies against the voxel-branch root (chunk and world root are B4).

use std::{collections::BTreeSet, vec::Vec};

use super::*;
use crate::{LocalPos, MaterialId, SECTION_VOLUME, Voxel};

// --- stand-in generators ----------------------------------------------------

/// Generators are pure functions of the index, like worldgen will be.
type Generator = fn(SectionIndex) -> Section;

fn all_empty(_: SectionIndex) -> Section {
    Section::uniform(Voxel::EMPTY)
}

/// A different uniform material in every section, so no two default leaves
/// (and no two default subtrees) are equal.
fn varied(i: SectionIndex) -> Section {
    Section::uniform(vox(i.bits() + 1, 255))
}

fn defaults(generator: Generator) -> impl FnMut(SectionIndex) -> Hash {
    move |i| section_leaf_hash(generator(i).canonical())
}

fn vox(material: u16, density: u8) -> Voxel {
    Voxel::new(MaterialId(material), density).unwrap()
}

fn idx(bits: u16) -> SectionIndex {
    SectionIndex::from_bits(bits).unwrap()
}

fn pos(i: usize) -> LocalPos {
    LocalPos::from_index(i).unwrap()
}

fn edit(b: &mut VoxelBranch, generator: Generator, section: u16, voxel: usize, v: Voxel) {
    b.section_mut(idx(section), || generator(idx(section)))
        .set(pos(voxel), v);
}

/// A branch with its first root taken.
fn built(generator: Generator) -> VoxelBranch {
    let mut b = VoxelBranch::new();
    b.root(defaults(generator));
    b
}

/// Counts spent by one `root` call.
fn rehash(b: &mut VoxelBranch, generator: Generator) -> HashCounts {
    let before = b.counts();
    b.root(defaults(generator));
    let after = b.counts();
    HashCounts {
        leaves: after.leaves - before.leaves,
        defaults: after.defaults - before.defaults,
        nodes: after.nodes - before.nodes,
    }
}

fn counts(leaves: u64, nodes: u64) -> HashCounts {
    HashCounts {
        leaves,
        defaults: 0,
        nodes,
    }
}

/// Distinct interior nodes on the paths from `leaves` to the root, computed
/// from the key bits alone: the expected node count for one rehash.
fn ancestors(leaves: &[u16]) -> u64 {
    let mut set = BTreeSet::new();
    for &k in leaves {
        for d in 1..=BRANCH_DEPTH {
            set.insert((d, k >> d));
        }
    }
    set.len() as u64
}

/// xorshift64*, enough to shuffle tests deterministically.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

// --- reference implementation -----------------------------------------------

/// Independent of `VoxelBranch` and of `node_hash`: tags spelled out again.
fn ref_node(left: &Hash, right: &Hash) -> Hash {
    let mut h = blake3::Hasher::new();
    h.update(&[0x11]);
    h.update(left);
    h.update(right);
    *h.finalize().as_bytes()
}

/// Hashes all 32,768 leaves and folds the full tree.
fn brute_root(b: &VoxelBranch, generator: Generator) -> Hash {
    let mut level: Vec<Hash> = (0..SECTION_COUNT as u16)
        .map(|k| {
            let mut s = b.get(idx(k)).cloned().unwrap_or_else(|| generator(idx(k)));
            let mut h = blake3::Hasher::new();
            h.update(&[0x10]);
            h.update(s.canonical());
            *h.finalize().as_bytes()
        })
        .collect();
    while level.len() > 1 {
        level = level.chunks(2).map(|p| ref_node(&p[0], &p[1])).collect();
    }
    level[0]
}

// --- section index ----------------------------------------------------------

#[test]
fn section_index_layout_is_x_then_z_then_y() {
    assert_eq!(SectionIndex::new(1, 0, 0).unwrap().bits(), 1);
    assert_eq!(SectionIndex::new(0, 0, 1).unwrap().bits(), 32);
    assert_eq!(SectionIndex::new(0, 1, 0).unwrap().bits(), 1024);
    assert_eq!(SectionIndex::new(31, 31, 31).unwrap().bits(), 32767);
    for k in 0..SECTION_COUNT as u16 {
        let i = idx(k);
        assert_eq!(SectionIndex::new(i.x(), i.y(), i.z()), Ok(i));
    }
    assert_eq!(SectionIndex::from_bits(32768), None);
    for (x, y, z) in [(32, 0, 0), (0, 32, 0), (0, 0, 32), (255, 255, 255)] {
        assert_eq!(
            SectionIndex::new(x, y, z),
            Err(SectionIndexOutOfRange { x, y, z })
        );
    }
}

// --- rehash counts ------------------------------------------------------------

#[test]
fn first_root_hashes_every_leaf_once() {
    let mut b = VoxelBranch::new();
    edit(&mut b, varied, 5, 0, Voxel::EMPTY);
    b.root(defaults(varied));
    assert_eq!(
        b.counts(),
        HashCounts {
            leaves: 1,
            defaults: SECTION_COUNT as u64 - 1,
            nodes: SECTION_COUNT as u64 - 1,
        }
    );
}

#[test]
fn root_without_edits_rehashes_nothing() {
    let mut b = built(varied);
    assert_eq!(rehash(&mut b, varied), counts(0, 0));
}

#[test]
fn single_voxel_edit_rehashes_one_leaf_and_fifteen_nodes() {
    let mut b = built(varied);
    edit(&mut b, varied, 12345, 678, vox(9, 9));
    assert_eq!(rehash(&mut b, varied), counts(1, 15));
    assert_eq!(b.root(defaults(varied)), brute_root(&b, varied));
}

#[test]
fn two_edits_in_one_section_rehash_one_path() {
    let mut b = built(varied);
    edit(&mut b, varied, 777, 1, vox(9, 9));
    edit(&mut b, varied, 777, 30000, vox(10, 10));
    assert_eq!(rehash(&mut b, varied), counts(1, 15));
}

#[test]
fn sibling_sections_share_their_whole_path() {
    // 6 and 7 differ in bit 0 only: one parent, so every one of the 15
    // interior nodes is shared.
    let mut b = built(varied);
    edit(&mut b, varied, 6, 0, vox(9, 9));
    edit(&mut b, varied, 7, 0, vox(9, 9));
    assert_eq!(rehash(&mut b, varied), counts(2, 15));
}

#[test]
fn cousin_sections_share_fourteen_ancestors() {
    // 4 and 6 differ in bit 1: distinct parents, then 14 shared ancestors.
    let mut b = built(varied);
    edit(&mut b, varied, 4, 0, vox(9, 9));
    edit(&mut b, varied, 6, 0, vox(9, 9));
    assert_eq!(rehash(&mut b, varied), counts(2, 2 + 14));
}

#[test]
fn far_apart_sections_share_only_the_root() {
    // 0 and 32767 differ in bit 14: two full paths that meet at the root.
    let mut b = built(varied);
    edit(&mut b, varied, 0, 0, vox(9, 9));
    edit(&mut b, varied, 32767, 0, vox(9, 9));
    assert_eq!(rehash(&mut b, varied), counts(2, 14 + 14 + 1));
}

#[test]
fn random_edit_sets_rehash_exactly_the_union_of_their_paths() {
    let mut rng = Rng(0x5EED_0001);
    let mut b = built(varied);
    for round in 0..20 {
        let n = 1 + rng.below(40);
        let keys: Vec<u16> = (0..n).map(|_| rng.below(SECTION_COUNT) as u16).collect();
        for &k in &keys {
            edit(
                &mut b,
                varied,
                k,
                rng.below(SECTION_VOLUME),
                vox(round + 1, 1),
            );
        }
        let distinct = keys.iter().collect::<BTreeSet<_>>().len() as u64;
        assert_eq!(rehash(&mut b, varied), counts(distinct, ancestors(&keys)));
    }
}

// --- root behaviour -----------------------------------------------------------

#[test]
fn root_is_independent_of_edit_order_and_of_intermediate_roots() {
    // Distinct (section, voxel) targets, so every order means the same world.
    let mut rng = Rng(0x5EED_0002);
    let edits: Vec<(u16, usize, Voxel)> = (0..60)
        .map(|k| {
            let section = [3, 3, 3, 4, 1000, 32767][k % 6];
            (section, k * 541, vox(k as u16 + 1, 7))
        })
        .collect();
    let mut expected = None;
    for _ in 0..6 {
        let mut order = edits.clone();
        for i in (1..order.len()).rev() {
            order.swap(i, rng.below(i + 1));
        }
        let mut b = VoxelBranch::new();
        for (section, voxel, v) in order {
            edit(&mut b, varied, section, voxel, v);
            if rng.below(4) == 0 {
                b.root(defaults(varied));
            }
        }
        let root = b.root(defaults(varied));
        assert_eq!(*expected.get_or_insert(root), root);
    }
}

#[test]
fn every_single_voxel_change_changes_the_root_and_reverting_restores_it() {
    for generator in [all_empty as Generator, varied] {
        let mut b = built(generator);
        let original = b.root(defaults(generator));
        let mut seen = BTreeSet::from([original]);
        for (section, voxel, v) in [
            (0, 0, vox(1, 0)),
            (0, 0, vox(1, 1)),
            (0, 1, vox(1, 1)),
            (1, 0, vox(1, 1)),
            (32767, 32767, vox(65535, 255)),
            (1024, 1024, Voxel::EMPTY),
        ] {
            let before = generator(idx(section)).get(pos(voxel));
            if before == v {
                continue;
            }
            edit(&mut b, generator, section, voxel, v);
            let changed = b.root(defaults(generator));
            assert!(seen.insert(changed), "root repeated for {section}/{voxel}");
            edit(&mut b, generator, section, voxel, before);
            assert_eq!(b.root(defaults(generator)), original);
        }
    }
}

#[test]
fn restored_section_hashes_as_never_edited() {
    for generator in [all_empty as Generator, varied] {
        let never = built(generator).root(defaults(generator));
        let mut b = built(generator);
        let original = generator(idx(99)).get(pos(5));
        edit(&mut b, generator, 99, 5, vox(42, 42));
        edit(&mut b, generator, 99, 6, vox(43, 43));
        b.root(defaults(generator));
        edit(&mut b, generator, 99, 5, original);
        edit(&mut b, generator, 99, 6, original);
        assert_eq!(b.root(defaults(generator)), never);
        // Stays materialized: documented on VoxelBranch.
        assert!(b.get(idx(99)).is_some());
    }
}

#[test]
fn brute_force_reference_equals_incremental_root() {
    // Each reference fold is 65,535 hashes; keep debug runs short.
    let scenarios = if cfg!(debug_assertions) { 2 } else { 12 };
    let mut rng = Rng(0x5EED_0003);
    for scenario in 0..scenarios {
        let generator = if scenario % 2 == 0 { varied } else { all_empty };
        let mut b = VoxelBranch::new();
        for _ in 0..3 {
            for _ in 0..1 + rng.below(8) {
                let section = rng.below(SECTION_COUNT) as u16;
                let v = vox(1 + rng.below(5) as u16, rng.below(256) as u8);
                edit(&mut b, generator, section, rng.below(SECTION_VOLUME), v);
            }
            if rng.below(2) == 0 {
                b.root(defaults(generator));
            }
        }
        assert_eq!(b.root(defaults(generator)), brute_root(&b, generator));
    }
}

// --- inclusion proofs ---------------------------------------------------------

fn leaf_of(b: &VoxelBranch, generator: Generator, k: u16) -> Hash {
    let mut s = b.get(idx(k)).cloned().unwrap_or_else(|| generator(idx(k)));
    section_leaf_hash(s.canonical())
}

#[test]
fn proofs_verify_for_edited_and_default_sections() {
    let mut b = built(varied);
    edit(&mut b, varied, 2000, 3, vox(9, 9));
    edit(&mut b, varied, 2001, 3, vox(9, 9));
    let root = b.root(defaults(varied));
    for k in [2000, 2001, 2002, 0, 32767, 16384] {
        let path = b.prove(idx(k), defaults(varied));
        assert_eq!(path.len(), BRANCH_DEPTH);
        assert!(verify(&leaf_of(&b, varied, k), idx(k), &path, &root), "{k}");
    }
    // Proving takes the root first, so it sees edits made since.
    edit(&mut b, varied, 2000, 4, vox(9, 9));
    let path = b.prove(idx(2000), defaults(varied));
    let root = b.root(defaults(varied));
    assert!(verify(&leaf_of(&b, varied, 2000), idx(2000), &path, &root));
}

/// `prove` must bring the tree up to date itself: after a sibling (level 0) or
/// cousin (level 1) edit, the proven section's own path changes even though
/// its content does not. Checked against the brute-force root, not `root()`.
#[test]
fn proof_after_editing_a_sibling_or_cousin_verifies_against_the_new_root() {
    for other in [2001u16, 2002] {
        let mut b = built(varied);
        edit(&mut b, varied, other, 7, vox(9, 9));
        let path = b.prove(idx(2000), defaults(varied));
        let root = brute_root(&b, varied);
        assert!(
            verify(&leaf_of(&b, varied, 2000), idx(2000), &path, &root),
            "{other}"
        );
    }
}

#[test]
fn prove_on_a_fresh_branch_before_any_root() {
    let mut b = VoxelBranch::new();
    edit(&mut b, varied, 5, 1, vox(9, 9));
    let path = b.prove(idx(4), defaults(varied));
    let root = brute_root(&b, varied);
    assert!(verify(&leaf_of(&b, varied, 4), idx(4), &path, &root));
}

/// Edits made before the first root are covered by it, so the dirty set must
/// be empty afterwards.
#[test]
fn edits_before_the_first_root_are_not_rehashed_again() {
    let mut b = VoxelBranch::new();
    edit(&mut b, varied, 12345, 678, vox(9, 9));
    edit(&mut b, varied, 3, 1, vox(9, 9));
    b.root(defaults(varied));
    assert_eq!(rehash(&mut b, varied), counts(0, 0));
}

#[test]
fn tampered_proofs_fail() {
    let mut b = built(varied);
    edit(&mut b, varied, 1234, 0, vox(9, 9));
    let root = b.root(defaults(varied));
    let k = 1234;
    let leaf = leaf_of(&b, varied, k);
    let path = b.prove(idx(k), defaults(varied));
    assert!(verify(&leaf, idx(k), &path, &root));

    assert!(
        !verify(&leaf_of(&b, varied, k + 1), idx(k), &path, &root),
        "wrong leaf"
    );
    let mut wrong_root = root;
    wrong_root[31] ^= 1;
    assert!(!verify(&leaf, idx(k), &path, &wrong_root), "wrong root");
    for d in 0..BRANCH_DEPTH {
        let mut p = path.clone();
        p[d][0] ^= 0x80;
        assert!(!verify(&leaf, idx(k), &p, &root), "flipped sibling {d}");
    }
    assert!(
        !verify(&leaf, idx(k), &path[..BRANCH_DEPTH - 1], &root),
        "truncated"
    );
    let mut long = path.clone();
    long.push([0; 32]);
    assert!(!verify(&leaf, idx(k), &long, &root), "extended");
    assert_eq!(branch_root_from_path(&leaf, idx(k), &long), None);
    assert_eq!(branch_root_from_path(&leaf, idx(k), &[]), None);
}

/// Every single-bit neighbour of `k`, plus a stride across the whole key space.
fn other_indices(k: u16) -> impl Iterator<Item = u16> {
    (0..BRANCH_DEPTH)
        .map(move |d| k ^ (1 << d))
        .chain((0..SECTION_COUNT as u16).step_by(97))
        .filter(move |&j| j != k)
}

#[test]
fn a_proof_for_one_index_does_not_verify_for_another() {
    // With distinct default leaves.
    let mut b = built(varied);
    let root = b.root(defaults(varied));
    let leaf = leaf_of(&b, varied, 300);
    let path = b.prove(idx(300), defaults(varied));
    for j in other_indices(300) {
        assert!(!verify(&leaf, idx(j), &path, &root), "{j}");
    }

    // With every default equal, an unedited tree is the same from every
    // position, so position is only observable once something differs: here
    // the edited section itself.
    let mut b = built(all_empty);
    edit(&mut b, all_empty, 300, 0, vox(9, 9));
    let root = b.root(defaults(all_empty));
    let leaf = leaf_of(&b, all_empty, 300);
    let path = b.prove(idx(300), defaults(all_empty));
    for j in other_indices(300) {
        assert!(!verify(&leaf, idx(j), &path, &root), "{j}");
    }
}

// --- golden -----------------------------------------------------------------

/// Pins tags, leaf encoding, key layout and child order.
///
/// Derivation, independent of `VoxelBranch`:
/// - `e0 = BLAKE3(0x10 || 01 00 00 00 00)` -- the leaf of a uniform-empty
///   section (canonical v1, kind 0, material 0 LE, density 0);
///   `e(d+1) = BLAKE3(0x11 || e(d) || e(d))` -- an all-empty subtree.
/// - All defaults empty: the root is `e15`.
/// - Then section `(x, y, z) = (1, 2, 3)` (key `1 | 3 << 5 | 2 << 10 = 2145`)
///   gets voxel `(4, 5, 6)` set to material 7, density 200. Its leaf is
///   BLAKE3(0x10 || its canonical bytes); folding it up with sibling `e(d)` at
///   level `d`, on the right when bit `d` of 2145 is set, gives the root.
#[test]
fn golden_root() {
    let mut e = Vec::new();
    let mut h = blake3::Hasher::new();
    h.update(&[0x10, 1, 0, 0, 0, 0]);
    e.push(*h.finalize().as_bytes());
    for d in 0..BRANCH_DEPTH {
        e.push(ref_node(&e[d], &e[d]));
    }

    let mut b = VoxelBranch::new();
    assert_eq!(b.root(defaults(all_empty)), e[BRANCH_DEPTH]);

    let i = SectionIndex::new(1, 2, 3).unwrap();
    assert_eq!(i.bits(), 2145);
    b.section_mut(i, || all_empty(i))
        .set(LocalPos::new(4, 5, 6).unwrap(), vox(7, 200));
    let root = b.root(defaults(all_empty));

    let mut current = leaf_of(&b, all_empty, 2145);
    for (d, sibling) in e.iter().take(BRANCH_DEPTH).enumerate() {
        current = if (2145 >> d) & 1 == 0 {
            ref_node(&current, sibling)
        } else {
            ref_node(sibling, &current)
        };
    }
    assert_eq!(root, current);

    assert_eq!(
        hex(&e[BRANCH_DEPTH]),
        "fb22eddeee7becdfb920e949cb42a702ba993661a5ce23763a7b664ac642246f"
    );
    assert_eq!(
        hex(&root),
        "5c25cffa28101766b5b26a727c2cdd637a440eebff6c0b4cc183f3686f1ffe4f"
    );
}

fn hex(h: &Hash) -> std::string::String {
    use std::fmt::Write;
    let mut s = std::string::String::new();
    for byte in h {
        write!(s, "{byte:02x}").unwrap();
    }
    s
}
