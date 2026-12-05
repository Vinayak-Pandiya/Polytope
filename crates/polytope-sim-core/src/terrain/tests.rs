//! M1 PLAN B4 acceptance: the chunk subtree with entity, voxel and deposit
//! branches. The M0 tests in `crate::tests` run unchanged beside these.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use std::format;

use polytope_voxel::{BRANCH_DEPTH, LocalPos, MaterialId, Section, SectionIndex, Voxel};

use crate::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, CanonicalHash)]
struct Tag {
    #[hash(0)]
    value: u64,
}

fn hex(hash: &Hash) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn terrain_world() -> World<Tag> {
    World::with_terrain(7, Box::new(EmptySections::new()))
}

fn section(x: u8, y: u8, z: u8) -> SectionIndex {
    SectionIndex::new(x, y, z).unwrap()
}

fn stone() -> Voxel {
    Voxel::new(MaterialId(1), 255).unwrap()
}

fn set_voxel(world: &mut World<Tag>, at: SectionIndex, pos: (u8, u8, u8), voxel: Voxel) {
    let pos = LocalPos::new(pos.0, pos.1, pos.2).unwrap();
    world.terrain_mut().unwrap().section_mut(at).set(pos, voxel);
}

fn set_deposit(world: &mut World<Tag>, id: u8, remaining: u32) {
    world
        .terrain_mut()
        .unwrap()
        .set_deposit(DepositId([id; 32]), remaining);
}

/// The chunk root, computed from the public pieces rather than by the world.
fn chunk_of(world: &World<Tag>) -> Hash {
    let leaves: Vec<Hash> = world.iter().map(|(id, c)| leaf_hash(id, c)).collect();
    let terrain = world.terrain().unwrap();
    chunk_node(
        CHUNK_INDEX,
        &chunk_root(CHUNK_INDEX, &leaves),
        &terrain.voxel_root(),
        &terrain.deposit_root(),
    )
}

fn blake(parts: &[&[u8]]) -> Hash {
    let mut h = blake3::Hasher::new();
    for part in parts {
        h.update(part);
    }
    *h.finalize().as_bytes()
}

// ---------------------------------------------------------------------------
// Documented roots
// ---------------------------------------------------------------------------

/// Voxel branch root of a chunk whose every section is uniform empty (the
/// `EmptySections` stand-in): `l = H(0x10 || canonical(uniform EMPTY))`, then
/// `l <- H(0x11 || l || l)` fifteen times.
const EMPTY_VOXEL_BRANCH: &str = "fb22eddeee7becdfb920e949cb42a702ba993661a5ce23763a7b664ac642246f";
/// Deposit branch with no counters: `H(0x13 || 0u32 || H(0x04))`.
const EMPTY_DEPOSIT_BRANCH: &str =
    "613ed664b2d6fce01d4ebfd99107cfd9b46e32c542bdd95e040596e0f56eb5d1";

#[test]
fn empty_branches_have_stable_documented_roots() {
    let world = terrain_world();
    let terrain = world.terrain().unwrap();

    let mut leaf = blake(&[&[0x10], Section::uniform(Voxel::EMPTY).canonical()]);
    for _ in 0..BRANCH_DEPTH {
        leaf = blake(&[&[0x11], &leaf, &leaf]);
    }
    assert_eq!(terrain.voxel_root(), leaf);
    assert_eq!(hex(&terrain.voxel_root()), EMPTY_VOXEL_BRANCH);

    let empty = blake(&[&[0x04]]);
    let deposits = blake(&[&[0x13], &0u32.to_le_bytes(), &empty]);
    assert_eq!(terrain.deposit_root(), deposits);
    assert_eq!(hex(&terrain.deposit_root()), EMPTY_DEPOSIT_BRANCH);
}

/// One small fixed scenario, pinned. Derivation, by hand from the tags:
///
/// - world seed 7, tick 0; one entity (id bits `1`, the first id handed
///   out) with `Tag { value: 42 }`;
/// - section (1, 2, 3) has stone (material 1, density 255) at local (0, 0, 0),
///   every other section uniform empty;
/// - deposit `[9; 32]` has 100 remaining.
///
/// `entity = H(0x02 || 0u32 || 1u32 || H(0x00 || id_le || 42u64))`,
/// `voxel` = depth-15 sparse Merkle with that one leaf differing,
/// `deposit = H(0x13 || 1u32 || H(0x12 || [9;32] || 100u32))`,
/// `chunk = H(0x14 || 0u32 || entity || voxel || deposit)`,
/// `world = H(0x03 || 0u64 || 1u32 || chunk)` (one chunk carries up unchanged).
const GOLDEN_SCENARIO_ROOT: &str =
    "b55a473ada32b2fba7081c4ffaf463af8b3e3f585c0bb05ce6776a2ef924f44f";

#[test]
fn golden_root_for_a_small_scenario() {
    let mut world = terrain_world();
    let id = world.spawn(Tag { value: 42 });
    let at = section(1, 2, 3);
    set_voxel(&mut world, at, (0, 0, 0), stone());
    set_deposit(&mut world, 9, 100);

    // Independent derivation.
    let id_bits = id.to_bits();
    assert_eq!(id_bits, 1, "fixture assumes the first id");
    let leaf = blake(&[&[0x00], &id_bits.to_le_bytes(), &42u64.to_le_bytes()]);
    let entity = blake(&[&[0x02], &0u32.to_le_bytes(), &1u32.to_le_bytes(), &leaf]);

    let mut edited = Section::uniform(Voxel::EMPTY);
    edited.set(LocalPos::new(0, 0, 0).unwrap(), stone());
    let mut current = blake(&[&[0x10], edited.canonical()]);
    let mut default = blake(&[&[0x10], Section::uniform(Voxel::EMPTY).canonical()]);
    for d in 0..BRANCH_DEPTH {
        current = if (at.bits() >> d) & 1 == 0 {
            blake(&[&[0x11], &current, &default])
        } else {
            blake(&[&[0x11], &default, &current])
        };
        default = blake(&[&[0x11], &default, &default]);
    }
    let deposit_leaf = blake(&[&[0x12], &[9; 32], &100u32.to_le_bytes()]);
    let deposit = blake(&[&[0x13], &1u32.to_le_bytes(), &deposit_leaf]);
    let chunk = blake(&[&[0x14], &0u32.to_le_bytes(), &entity, &current, &deposit]);
    let root = blake(&[&[0x03], &0u64.to_le_bytes(), &1u32.to_le_bytes(), &chunk]);

    assert_eq!(world.state_root(), root);
    assert_eq!(hex(&root), GOLDEN_SCENARIO_ROOT);
}

// ---------------------------------------------------------------------------
// Coverage and sensitivity
// ---------------------------------------------------------------------------

/// Golden deposit branch: three counters inserted out of id order, derived
/// here with raw BLAKE3 from the definition in `hash.rs` -- leaves in
/// ascending id, paired left to right, the odd third carried up:
///
/// `L(id, n) = H(0x12 || id || n_le)`, ids `[2;32]`, `[5;32]`, `[9;32]` with
/// 20, 50, 90 remaining; `inner = H(0x01 || H(0x01 || L2 || L5) || L9)`;
/// `branch = H(0x13 || 3u32 || inner)`. Three leaves so that reversed order
/// gives a different tree, not a mirrored pair.
#[test]
fn golden_deposit_branch_with_unsorted_inserts() {
    let mut world = terrain_world();
    set_deposit(&mut world, 9, 90);
    set_deposit(&mut world, 2, 20);
    set_deposit(&mut world, 5, 50);

    let leaf = |id: u8, n: u32| blake(&[&[0x12], &[id; 32], &n.to_le_bytes()]);
    let pair = blake(&[&[0x01], &leaf(2, 20), &leaf(5, 50)]);
    let inner = blake(&[&[0x01], &pair, &leaf(9, 90)]);
    let expected = blake(&[&[0x13], &3u32.to_le_bytes(), &inner]);

    let root = world.terrain().unwrap().deposit_root();
    assert_eq!(root, expected);
    assert_eq!(hex(&root), GOLDEN_DEPOSIT_BRANCH);
}

const GOLDEN_DEPOSIT_BRANCH: &str =
    "a9fc1f85cb99ec4d0a8b16cd1b9bf8225b37edd4b8b79ba63f113dad5aaea0ef";

/// The root moves when an entity, a voxel or a deposit counter changes -- and
/// not when an operation leaves the state as it was.
#[test]
fn world_root_covers_all_three_branches_and_only_state() {
    let base = || {
        let mut world = terrain_world();
        world.spawn(Tag { value: 1 });
        set_voxel(&mut world, section(0, 0, 0), (1, 1, 1), stone());
        set_deposit(&mut world, 3, 50);
        world
    };
    let root = base().state_root();
    assert_eq!(base().state_root(), root, "deterministic");

    let mut entity = base();
    let id = entity.iter().next().unwrap().0;
    entity.get_mut(id).unwrap().value = 2;
    assert_ne!(entity.state_root(), root, "entity");

    let mut voxel = base();
    set_voxel(&mut voxel, section(31, 31, 31), (0, 0, 0), stone());
    assert_ne!(voxel.state_root(), root, "voxel in a fresh section");

    let mut voxel_density = base();
    set_voxel(
        &mut voxel_density,
        section(0, 0, 0),
        (1, 1, 1),
        Voxel::new(MaterialId(1), 254).unwrap(),
    );
    assert_ne!(voxel_density.state_root(), root, "voxel density");

    let mut deposit = base();
    set_deposit(&mut deposit, 3, 49);
    assert_ne!(deposit.state_root(), root, "deposit counter");

    let mut new_deposit = base();
    set_deposit(&mut new_deposit, 4, 0);
    assert_ne!(new_deposit.state_root(), root, "a new (exhausted) counter");

    // No-ops: touching a section without writing, rewriting a voxel with its
    // own value, writing a counter's own value, editing back to generated.
    let mut noop = base();
    noop.state_root();
    noop.terrain_mut().unwrap().section_mut(section(5, 5, 5));
    set_voxel(&mut noop, section(0, 0, 0), (1, 1, 1), stone());
    set_deposit(&mut noop, 3, 50);
    set_voxel(&mut noop, section(6, 6, 6), (2, 2, 2), stone());
    set_voxel(&mut noop, section(6, 6, 6), (2, 2, 2), Voxel::EMPTY);
    assert_eq!(noop.state_root(), root, "no-op operations moved the root");
}

/// The same final state reached by different operation orders, with and
/// without roots taken in between, has one root.
#[test]
fn roots_are_independent_of_operation_order() {
    let a_sec = section(1, 0, 0);
    let b_sec = section(0, 9, 17);

    let mut first = terrain_world();
    first.spawn(Tag { value: 1 });
    first.spawn(Tag { value: 2 });
    set_voxel(&mut first, a_sec, (0, 0, 0), stone());
    set_voxel(&mut first, b_sec, (3, 4, 5), stone());
    set_deposit(&mut first, 1, 10);
    set_deposit(&mut first, 2, 20);

    let mut second = terrain_world();
    set_deposit(&mut second, 2, 99);
    second.state_root();
    set_voxel(&mut second, b_sec, (3, 4, 5), stone());
    second.spawn(Tag { value: 0 });
    set_deposit(&mut second, 1, 10);
    second.state_root();
    set_voxel(&mut second, a_sec, (7, 7, 7), stone());
    set_voxel(&mut second, a_sec, (0, 0, 0), stone());
    set_voxel(&mut second, a_sec, (7, 7, 7), Voxel::EMPTY);
    second.spawn(Tag { value: 0 });
    set_deposit(&mut second, 2, 20);
    for (n, (_, tag)) in second.iter_mut().enumerate() {
        tag.value = n as u64 + 1;
    }

    assert_eq!(first.state_root(), second.state_root());
}

/// A world without terrain keeps the M0 formula exactly.
#[test]
fn a_world_without_terrain_hashes_as_m0() {
    let mut world: World<Tag> = World::new(7);
    let id = world.spawn(Tag { value: 42 });
    let leaf = leaf_hash(id, &Tag { value: 42 });
    let m0 = world_root(0, 1, &[chunk_root(CHUNK_INDEX, &[leaf])]);
    assert_eq!(world.state_root(), m0);
    assert!(world.section_proof(section(0, 0, 0)).is_none());
    assert_eq!(world.inclusion_proof(id).unwrap().branches, None);

    // And the same entities with terrain hash differently: the shape is part
    // of what the root commits to.
    let mut with: World<Tag> = terrain_world();
    with.spawn(Tag { value: 42 });
    assert_ne!(with.state_root(), m0);
}

// ---------------------------------------------------------------------------
// Inclusion proofs
// ---------------------------------------------------------------------------

fn proof_fixture() -> World<Tag> {
    let mut world = terrain_world();
    for value in 0..5 {
        world.spawn(Tag { value });
    }
    set_voxel(&mut world, section(1, 2, 3), (4, 5, 6), stone());
    set_voxel(&mut world, section(1, 2, 4), (0, 0, 0), stone());
    set_deposit(&mut world, 1, 7);
    world
}

#[test]
fn section_proofs_verify_against_chunk_and_world_roots() {
    let world = proof_fixture();
    let root = world.state_root();
    let chunk = chunk_of(&world);
    assert_eq!(world_root(world.tick(), 5, &[chunk]), root);

    // Edited, edited neighbour, and never-edited sections.
    for at in [
        section(1, 2, 3),
        section(1, 2, 4),
        section(0, 0, 0),
        section(31, 31, 31),
    ] {
        let proof = world.section_proof(at).unwrap();
        let canonical = world.terrain().unwrap().section_canonical(at);
        assert_eq!(proof.voxel_path.len(), BRANCH_DEPTH);
        assert_eq!(proof.chunk_root(&canonical), Some(chunk), "{at:?} chunk");
        assert_eq!(proof.world_root(&canonical), Some(root), "{at:?} world");
    }
}

#[test]
fn section_proofs_reject_tampering_at_every_level() {
    let world = proof_fixture();
    let root = world.state_root();
    let at = section(1, 2, 3);
    let proof = world.section_proof(at).unwrap();
    let canonical = world.terrain().unwrap().section_canonical(at);
    assert_eq!(proof.world_root(&canonical), Some(root));
    let rejects = |p: &SectionProof, bytes: &[u8]| p.world_root(bytes) != Some(root);

    // Section leaf: other content under the same proof.
    let other = world.terrain().unwrap().section_canonical(section(1, 2, 4));
    assert!(rejects(&proof, &other), "section leaf");

    // Voxel path sibling, at the bottom and the top.
    for level in [0, BRANCH_DEPTH - 1] {
        let mut bad = proof.clone();
        bad.voxel_path[level][0] ^= 1;
        assert!(rejects(&bad, &canonical), "voxel sibling {level}");
    }

    // The other two branch roots.
    let mut bad = proof.clone();
    bad.entity_branch[0] ^= 1;
    assert!(rejects(&bad, &canonical), "entity branch");
    let mut bad = proof.clone();
    bad.deposit_branch[0] ^= 1;
    assert!(rejects(&bad, &canonical), "deposit branch");

    // Reused for another section or another chunk.
    let mut bad = proof.clone();
    bad.section = section(1, 2, 2);
    assert!(rejects(&bad, &canonical), "another section");
    let mut bad = proof.clone();
    bad.chunk_index = 1;
    assert!(rejects(&bad, &canonical), "another chunk");

    // World-node fields.
    let mut bad = proof.clone();
    bad.tick += 1;
    assert!(rejects(&bad, &canonical), "tick");
    let mut bad = proof.clone();
    bad.entity_count -= 1;
    assert!(rejects(&bad, &canonical), "entity count");

    // Malformed paths are rejected, not panicked on.
    let mut bad = proof.clone();
    bad.voxel_path.pop();
    assert_eq!(bad.world_root(&canonical), None);
    let mut bad = proof.clone();
    bad.chunk_siblings.push([0; 32]);
    assert_eq!(bad.world_root(&canonical), None);
}

/// The world-level step with more than one chunk root (M0 has one chunk; the
/// path machinery must already handle siblings), and tampering with one.
#[test]
fn section_proofs_compose_with_world_level_siblings() {
    let world = proof_fixture();
    let at = section(1, 2, 3);
    let canonical = world.terrain().unwrap().section_canonical(at);
    let chunk = chunk_of(&world);
    let neighbours = [blake(&[b"chunk b"]), blake(&[b"chunk c"])];
    let root = world_root(world.tick(), 5, &[neighbours[0], chunk, neighbours[1]]);

    // Position 1 of 3: sibling chunk 0 at level 0, carried-up chunk 2 at level 1.
    let mut proof = world.section_proof(at).unwrap();
    proof.chunk_position = 1;
    proof.chunk_count = 3;
    proof.chunk_siblings = alloc::vec![neighbours[0], neighbours[1]];
    assert_eq!(proof.world_root(&canonical), Some(root));

    let mut bad = proof.clone();
    bad.chunk_siblings[0][0] ^= 1;
    assert_ne!(
        bad.world_root(&canonical),
        Some(root),
        "world-level sibling"
    );
    let mut bad = proof.clone();
    bad.chunk_position = 0;
    assert_ne!(bad.world_root(&canonical), Some(root), "chunk position");
    // Position and count are part of the claim: a position at or past the
    // count, or a zero count, is no proof at all.
    let mut bad = proof.clone();
    bad.chunk_position = 3;
    assert_eq!(bad.world_root(&canonical), None, "position past the count");
    let mut bad = proof.clone();
    bad.chunk_count = 0;
    assert_eq!(bad.world_root(&canonical), None, "zero count");
}

#[test]
fn entity_proofs_verify_in_a_world_with_terrain() {
    let world = proof_fixture();
    let root = world.state_root();
    for (id, tag) in world.iter() {
        let proof = world.inclusion_proof(id).unwrap();
        assert_eq!(proof.verify(tag), root);
    }

    let (id, tag) = world.iter().nth(2).unwrap();
    let proof = world.inclusion_proof(id).unwrap();
    for branch in 0..2 {
        let mut bad = proof.clone();
        bad.branches.as_mut().unwrap()[branch][0] ^= 1;
        assert_ne!(bad.verify(tag), root, "branch {branch}");
    }
    let mut bad = proof.clone();
    bad.branches = None;
    assert_ne!(
        bad.verify(tag),
        root,
        "M0 shape claimed for a terrain world"
    );
}

// ---------------------------------------------------------------------------
// Incrementality
// ---------------------------------------------------------------------------

/// A voxel edit rehashes one leaf and its 15 ancestors and leaves the deposit
/// branch alone; an entity change touches neither; a deposit change rehashes
/// only the deposit branch. The entity branch has no cache to count: it is
/// recomputed per root exactly as at M0, independent of the other two.
#[test]
fn branches_rehash_independently() {
    let mut world = proof_fixture();
    world.state_root();
    let terrain = world.terrain().unwrap();
    let voxels = terrain.voxel_counts();
    let deposits = terrain.deposit_rehashes();

    // Single-voxel edit.
    set_voxel(&mut world, section(1, 2, 3), (9, 9, 9), stone());
    world.state_root();
    let terrain = world.terrain().unwrap();
    let after = terrain.voxel_counts();
    assert_eq!(after.leaves, voxels.leaves + 1);
    assert_eq!(after.nodes, voxels.nodes + BRANCH_DEPTH as u64);
    assert_eq!(after.defaults, voxels.defaults);
    assert_eq!(
        terrain.deposit_rehashes(),
        deposits,
        "voxel edit rehashed deposits"
    );

    // Entity change.
    let id = world.iter().next().unwrap().0;
    world.get_mut(id).unwrap().value = 1000;
    world.state_root();
    let terrain = world.terrain().unwrap();
    assert_eq!(
        terrain.voxel_counts(),
        after,
        "entity change rehashed voxels"
    );
    assert_eq!(terrain.deposit_rehashes(), deposits);

    // Deposit change.
    set_deposit(&mut world, 1, 6);
    world.state_root();
    let terrain = world.terrain().unwrap();
    assert_eq!(
        terrain.voxel_counts(),
        after,
        "deposit change rehashed voxels"
    );
    assert_eq!(terrain.deposit_rehashes(), deposits + 1);
}
