//! Phase D acceptance tests: PLAN.md D1-D4 and `VERIFICATION.md` section 1.3.

use alloc::vec::Vec;
use std::vec;

use polytope_fixed::Fx;
use polytope_rng::Purpose;

use crate::*;

/// The test fixture component. Two fields, declared out of order on purpose: the
/// hash must depend on the `#[hash(n)]` indices and not on this layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, CanonicalHash)]
struct Body {
    #[hash(1)]
    velocity: Fx,
    #[hash(0)]
    position: Fx,
}

impl Body {
    fn new(position: i32, velocity: i32) -> Body {
        Body {
            position: Fx::from_int(position),
            velocity: Fx::from_int(velocity),
        }
    }
}

const GRAVITY: Purpose = Purpose::bulk(0x6752_6176);

fn apply_gravity(world: &mut World<Body>, _input: &TickInput) {
    for (_, body) in world.iter_mut() {
        body.velocity = body.velocity.saturating_sub(Fx::from_ratio(1, 100));
    }
}

fn integrate(world: &mut World<Body>, _input: &TickInput) {
    for (_, body) in world.iter_mut() {
        body.position = body.position.saturating_add(body.velocity);
    }
}

/// Reads the input, so a recording's bytes actually reach the state.
fn apply_input(world: &mut World<Body>, input: &TickInput) {
    let nudge = i32::from(input.bytes().first().copied().unwrap_or(0));
    for (_, body) in world.iter_mut() {
        body.velocity = body
            .velocity
            .saturating_add(Fx::from_ratio(i64::from(nudge), 1000));
    }
}

/// Rolls, so that the world seed reaches the state. Takes the roller before
/// `iter_mut`, which is the pattern [`World::roller`] exists to allow.
fn jitter(world: &mut World<Body>, _input: &TickInput) {
    let roller = world.roller();
    for (id, body) in world.iter_mut() {
        let roll = roller.roll(id, GRAVITY);
        let delta = Fx::from_ratio(i64::from(roll as u8 % 7) - 3, 1000);
        body.velocity = body.velocity.saturating_add(delta);
    }
}

const SCHEDULE: Schedule<Body> = Schedule::new(&[apply_gravity, apply_input, integrate]);

/// The same, plus randomness. Used where the seed has to matter.
const SEEDED: Schedule<Body> = Schedule::new(&[apply_gravity, apply_input, jitter, integrate]);

fn world_with(count: u32) -> World<Body> {
    let mut world = World::new(0x5EED);
    for i in 0..count {
        world.spawn(Body::new(i as i32, 0));
    }
    world
}

// ---------------------------------------------------------------------------
// D1 -- entity storage
// ---------------------------------------------------------------------------

/// D1 acceptance: insertion order does not affect iteration order.
#[test]
fn iteration_is_by_ascending_id_whatever_the_insertion_order() {
    let mut forward = World::new(1);
    let a = forward.spawn(Body::new(1, 0));
    let b = forward.spawn(Body::new(2, 0));
    let c = forward.spawn(Body::new(3, 0));

    // Same entities, inserted in a different order by despawning and respawning
    // the middle one last.
    let mut shuffled = World::new(1);
    let a2 = shuffled.spawn(Body::new(1, 0));
    let b2 = shuffled.spawn(Body::new(0, 0));
    let c2 = shuffled.spawn(Body::new(3, 0));
    shuffled.despawn(b2);
    let b3 = shuffled.spawn(Body::new(2, 0));
    // The freed slot is the lowest free index, so it comes back in the middle.
    assert_eq!(b3.index(), b2.index());

    let order: Vec<u32> = forward.iter().map(|(id, _)| id.index()).collect();
    assert_eq!(order, vec![a.index(), b.index(), c.index()]);
    let order: Vec<u32> = shuffled.iter().map(|(id, _)| id.index()).collect();
    assert_eq!(order, vec![a2.index(), b3.index(), c2.index()]);
    assert!(order.windows(2).all(|w| w[0] < w[1]), "ascending");
}

/// D1 acceptance: a spawn/despawn cycle never hands back an ID with a stale
/// generation, and the stale ID stops resolving.
#[test]
fn reused_slots_get_a_fresh_generation() {
    let mut world = World::new(1);
    let first = world.spawn(Body::new(7, 0));
    assert_eq!(first.generation(), 1);

    world.despawn(first);
    let second = world.spawn(Body::new(8, 0));

    assert_eq!(second.index(), first.index(), "the slot is reused");
    assert_ne!(
        second.generation(),
        first.generation(),
        "with a new generation"
    );
    assert_ne!(second, first);

    // The stale handle resolves to nothing, not to the new occupant.
    assert!(!world.contains(first));
    assert_eq!(world.get(first), None);
    assert_eq!(world.get(second).map(|b| b.position), Some(Fx::from_int(8)));
    assert_eq!(
        world.despawn(first),
        None,
        "despawning a stale id is a no-op"
    );
}

/// Generations climb monotonically per slot, so no pair (index, generation) is
/// ever handed out twice.
#[test]
fn generations_never_repeat_for_a_slot() {
    let mut world = World::new(1);
    let mut seen = Vec::new();
    for _ in 0..64 {
        let id = world.spawn(Body::new(0, 0));
        seen.push(id);
        world.despawn(id);
    }
    let mut sorted = seen.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), seen.len(), "an id was handed out twice");
    assert!(
        seen.windows(2)
            .all(|w| w[0].generation() < w[1].generation())
    );
}

/// A slot whose generation counter is exhausted is retired rather than wrapped.
/// Wrapping would eventually re-mint a live entity's ID, and a stale handle to
/// the old one would silently resolve to the new.
#[test]
fn an_exhausted_slot_is_retired_not_wrapped() {
    let mut world = World::new(1);
    let id = world.spawn(Body::new(0, 0));
    // The slot has to be vacant for the forced generation to be handed out, so
    // free it first and then place the counter at its last usable value.
    world.despawn(id);
    world.force_generation(id.index(), u32::MAX);
    let last = world.spawn(Body::new(1, 0));
    assert_eq!(last.index(), id.index());
    assert_eq!(
        last.generation(),
        u32::MAX,
        "the last generation this slot can hand out"
    );

    world.despawn(last);
    // The retired index is not reused: the next spawn gets a new slot.
    let next = world.spawn(Body::new(2, 0));
    assert_ne!(next.index(), last.index());
    assert_eq!(world.generation_of(last.index()), Some(0), "retired");
}

#[test]
fn lookup_and_mutation_find_the_right_entity() {
    let mut world = world_with(8);
    let ids: Vec<EntityId> = world.iter().map(|(id, _)| id).collect();
    for (expected, id) in ids.iter().enumerate() {
        assert_eq!(
            world.get(*id).unwrap().position,
            Fx::from_int(expected as i32)
        );
    }
    world.get_mut(ids[3]).unwrap().position = Fx::from_int(99);
    assert_eq!(world.get(ids[3]).unwrap().position, Fx::from_int(99));
    assert_eq!(world.len(), 8);
}

// ---------------------------------------------------------------------------
// D2 -- canonical tree hashing (VERIFICATION.md 1.3)
// ---------------------------------------------------------------------------

/// Declaration order is irrelevant; declared index order is everything.
#[derive(CanonicalHash)]
struct Reordered {
    #[hash(0)]
    position: Fx,
    #[hash(1)]
    velocity: Fx,
}

/// Same fields, indices swapped. This one must hash differently.
#[derive(CanonicalHash)]
struct Renumbered {
    #[hash(1)]
    position: Fx,
    #[hash(0)]
    velocity: Fx,
}

/// VERIFICATION.md 1.3: reordering struct fields in source does not change the
/// hash unless the *declared* order changes.
#[test]
fn field_order_follows_declared_indices_not_layout() {
    let id = EntityId::from_bits(0x1_0000_0001);
    let body = Body {
        position: Fx::from_int(3),
        velocity: Fx::from_int(5),
    };
    let reordered = Reordered {
        position: Fx::from_int(3),
        velocity: Fx::from_int(5),
    };
    let renumbered = Renumbered {
        position: Fx::from_int(3),
        velocity: Fx::from_int(5),
    };

    // `Body` declares velocity first and position second; `Reordered` declares
    // them the other way round. Same indices, so the same hash.
    assert_eq!(leaf_hash(id, &body), leaf_hash(id, &reordered));
    // Swapping the indices is a protocol change, and it shows.
    assert_ne!(leaf_hash(id, &body), leaf_hash(id, &renumbered));
}

/// VERIFICATION.md 1.3: building the same world by different insertion orders
/// yields one root.
///
/// The two worlds below end up with the same three IDs, including one on a
/// reused slot, but reach them in different orders: the first appends the reused
/// slot's entity before the others exist, the second inserts it at the front of a
/// populated vector. Only the final set may matter.
#[test]
fn the_root_is_independent_of_insertion_order() {
    let components = |id: EntityId| Body::new(id.index() as i32, id.generation() as i32);

    // Reused slot first, then the rest appended in ascending order.
    let mut reuse_first: World<Body> = World::new(9);
    let scratch = reuse_first.spawn(Body::new(0, 0));
    reuse_first.despawn(scratch);
    let ids = [
        reuse_first.spawn(Body::new(0, 0)),
        reuse_first.spawn(Body::new(0, 0)),
        reuse_first.spawn(Body::new(0, 0)),
    ];
    for (id, body) in reuse_first.iter_mut() {
        *body = components(id);
    }

    // Same three IDs, but the reused slot is filled last and lands at the front.
    let mut reuse_last: World<Body> = World::new(9);
    let scratch = reuse_last.spawn(Body::new(0, 0));
    reuse_last.spawn(Body::new(0, 0));
    reuse_last.spawn(Body::new(0, 0));
    reuse_last.despawn(scratch);
    reuse_last.spawn(Body::new(0, 0));
    for (id, body) in reuse_last.iter_mut() {
        *body = components(id);
    }

    let left: Vec<EntityId> = reuse_first.iter().map(|(id, _)| id).collect();
    let right: Vec<EntityId> = reuse_last.iter().map(|(id, _)| id).collect();
    assert_eq!(left, right, "the two worlds must hold the same ids");
    assert_eq!(left, ids.to_vec());
    assert_eq!(reuse_first.state_root(), reuse_last.state_root());
}

/// VERIFICATION.md 1.3: changing any single component value changes the root.
#[test]
fn the_root_is_sensitive_to_every_field() {
    let base = world_with(5);
    let root = base.state_root();

    for field in 0..2 {
        let mut world = world_with(5);
        let id = world.iter().nth(2).unwrap().0;
        let body = world.get_mut(id).unwrap();
        if field == 0 {
            body.position = body.position.saturating_add(Fx::EPSILON);
        } else {
            body.velocity = body.velocity.saturating_add(Fx::EPSILON);
        }
        assert_ne!(
            world.state_root(),
            root,
            "field {field} does not reach the root"
        );
    }

    // And to the things the root binds besides components.
    let mut more = world_with(6);
    assert_ne!(more.state_root(), root, "entity count");
    more.advance();
    let advanced = more.state_root();
    more.despawn(more.iter().last().unwrap().0);
    assert_ne!(more.state_root(), advanced);

    let mut later = world_with(5);
    later.advance();
    assert_ne!(later.state_root(), root, "tick number");
}

/// VERIFICATION.md 1.3: an inclusion path for a single entity verifies against
/// the root without rehashing the world. This is what makes the hash a tree
/// rather than a stream behind a tree-shaped API.
#[test]
fn inclusion_proofs_verify_for_every_entity() {
    // Odd, even, one, two and a non-power-of-two count: the carried-up odd node
    // is where a Merkle implementation usually goes wrong.
    for count in [1, 2, 3, 5, 8, 13] {
        let world = world_with(count);
        let root = world.state_root();
        for (id, body) in world.iter() {
            let proof = world.inclusion_proof(id).expect("live entity");
            assert_eq!(proof.verify(body), root, "count {count}, entity {id:?}");
        }
    }
}

#[test]
fn inclusion_proofs_reject_tampering() {
    let world = world_with(7);
    let root = world.state_root();
    let (id, body) = world.iter().nth(3).unwrap();
    let proof = world.inclusion_proof(id).unwrap();

    // A different component value under the same proof.
    let mut altered = *body;
    altered.position = altered.position.saturating_add(Fx::EPSILON);
    assert_ne!(proof.verify(&altered), root);

    // A tampered sibling.
    let mut bad = proof.clone();
    bad.siblings[0][0] ^= 1;
    assert_ne!(bad.verify(body), root);

    // A proof claiming the wrong position in the tree.
    let mut moved = proof.clone();
    moved.leaf_index += 1;
    assert_ne!(moved.verify(body), root);

    // Truncated and over-long proofs are rejected rather than panicking.
    let mut short = proof.clone();
    short.siblings.pop();
    assert_ne!(short.verify(body), root);
    let mut long = proof.clone();
    long.siblings.push([0; 32]);
    assert_ne!(long.verify(body), root);

    assert_eq!(world.inclusion_proof(EntityId::from_bits(0)), None);
}

/// Domain separation: a one-entity chunk must not hash to that entity's leaf, and
/// the tags must keep the levels apart.
#[test]
fn node_kinds_are_domain_separated() {
    let world = world_with(1);
    let (id, body) = world.iter().next().unwrap();
    let leaf = leaf_hash(id, body);
    let chunk = chunk_root(CHUNK_INDEX, &[leaf]);
    let root = world_root(0, 1, &[chunk]);

    assert_ne!(leaf, chunk);
    assert_ne!(chunk, root);
    assert_ne!(leaf, root);
    assert_eq!(root, world.state_root());
}

#[test]
fn an_empty_world_has_a_defined_root() {
    let world: World<Body> = World::new(3);
    let root = world.state_root();
    assert_ne!(root, [0; 32]);
    // Distinct from a world with one entity, and from a later tick.
    assert_ne!(root, world_with(1).state_root());
    let mut later: World<Body> = World::new(3);
    later.advance();
    assert_ne!(root, later.state_root());
}

// ---------------------------------------------------------------------------
// D3 -- tick loop
// ---------------------------------------------------------------------------

/// Systems run in the order the schedule declares. `integrate` runs after
/// `apply_gravity`, so the first tick's position already includes that tick's
/// velocity change; the reverse order would lag by one tick.
#[test]
fn systems_run_in_declared_order() {
    let mut world = World::new(1);
    let id = world.spawn(Body::new(0, 0));
    step(&mut world, SCHEDULE, &TickInput::empty());

    let body = *world.get(id).unwrap();
    assert_eq!(body.velocity, Fx::from_ratio(-1, 100));
    assert_eq!(body.position, body.velocity, "integrate ran after gravity");

    const REVERSED: Schedule<Body> = Schedule::new(&[integrate, apply_input, apply_gravity]);
    let mut other = World::new(1);
    let other_id = other.spawn(Body::new(0, 0));
    step(&mut other, REVERSED, &TickInput::empty());
    assert_eq!(
        other.get(other_id).unwrap().position,
        Fx::ZERO,
        "lags by a tick"
    );
}

/// D3 acceptance: a missing log entry produces a replay error, not a silent
/// no-op. A short log that ran as empty ticks would agree with the full log on
/// every tick it did have, which is the most expensive way to be wrong.
#[test]
fn a_missing_input_is_an_error() {
    let recording = Recording::new(7, vec![TickInput::empty(); 3]);
    let mut world = World::new(7);
    world.spawn(Body::new(0, 0));

    let err = replay(&mut world, SCHEDULE, &recording, 5).expect_err("log is short");
    assert_eq!(
        err,
        ReplayError::MissingInput {
            tick: 3,
            entries: 3
        }
    );
    // The ticks before the gap still ran; the error is about the gap, not a
    // refusal to start.
    assert_eq!(world.tick(), 3);

    assert!(replay(&mut world, SCHEDULE, &recording, 0).is_ok());
}

#[test]
fn a_seed_mismatch_is_an_error() {
    let recording = Recording::new(7, vec![TickInput::empty(); 2]);
    let mut world = World::new(8);
    let err = replay(&mut world, SCHEDULE, &recording, 2).expect_err("seeds differ");
    assert_eq!(
        err,
        ReplayError::SeedMismatch {
            world: 8,
            recording: 7
        }
    );
    assert_eq!(world.tick(), 0, "nothing ran");
}

/// 30 Hz exactly, with no accumulator to drift. A rounded 33_333_333 ns step
/// would lose a millisecond every 30 million ticks -- eleven days of simulation.
#[test]
fn tick_time_is_exact() {
    assert_eq!(TICK_HZ, 30);
    assert_eq!(tick_to_nanos(0), 0);
    assert_eq!(tick_to_nanos(30), 1_000_000_000);
    assert_eq!(tick_to_nanos(30 * 3600), 3_600_000_000_000);
    for tick in 0..10_000u64 {
        assert_eq!(tick_to_nanos(tick), tick * 1_000_000_000 / 30);
    }
    // A naive rounded step drifts; this does not.
    assert_ne!(tick_to_nanos(30_000_000), 30_000_000 * 33_333_333);
}

#[test]
fn rolls_come_from_the_worlds_own_seed_and_tick() {
    let mut world = World::new(0xABC);
    let id = world.spawn(Body::new(0, 0));
    let first = world.roller().roll(id, GRAVITY);

    world.advance();
    assert_ne!(
        world.roller().roll(id, GRAVITY),
        first,
        "the tick is an input"
    );

    let other = World::<Body>::new(0xABD);
    assert_ne!(
        other.roller().roll(id, GRAVITY),
        first,
        "the seed is an input"
    );
    assert!(world.roller().roll_unit(id, GRAVITY) < Fx::ONE);
}

// ---------------------------------------------------------------------------
// D4 -- record / replay
// ---------------------------------------------------------------------------

fn recording_of(ticks: u64, seed: u64) -> Recording {
    // Inputs vary per tick, so a replay that ignored them would diverge.
    let inputs = (0..ticks)
        .map(|t| {
            if t % 3 == 0 {
                TickInput::empty()
            } else {
                TickInput::new(vec![(t % 251) as u8])
            }
        })
        .collect();
    Recording::new(seed, inputs)
}

/// D4 acceptance: record then replay on the same machine yields identical hash
/// streams for 10,000 ticks.
#[test]
fn replay_reproduces_the_hash_stream_over_ten_thousand_ticks() {
    const TICKS: u64 = 10_000;
    let recording = recording_of(TICKS, 0xD4);

    let mut first = World::new(0xD4);
    for i in 0..16 {
        first.spawn(Body::new(i, i));
    }
    let recorded = replay(&mut first, SEEDED, &recording, TICKS).unwrap();

    let mut second = World::new(0xD4);
    for i in 0..16 {
        second.spawn(Body::new(i, i));
    }
    let replayed = replay(&mut second, SEEDED, &recording, TICKS).unwrap();

    assert_eq!(recorded.len(), TICKS as usize);
    assert_eq!(recorded, replayed);
    assert_eq!(first.tick(), TICKS);
}

/// The stream is sensitive to the things it must be sensitive to: the seed, the
/// inputs, and the starting state.
#[test]
fn the_hash_stream_distinguishes_different_runs() {
    const TICKS: u64 = 64;
    let base = recording_of(TICKS, 1);

    let run = |recording: &Recording, bodies: i32| {
        let mut world = World::new(recording.world_seed);
        for i in 0..bodies {
            world.spawn(Body::new(i, i));
        }
        // The seeded schedule: without a system that rolls, the seed could not
        // reach the state and this test would be asserting nothing.
        replay(&mut world, SEEDED, recording, TICKS).unwrap()
    };

    let reference = run(&base, 4);
    assert_ne!(reference, run(&recording_of(TICKS, 2), 4), "seed");
    assert_ne!(reference, run(&base, 5), "entity count");

    let mut different_inputs = base.clone();
    different_inputs.inputs[10] = TickInput::new(vec![200]);
    let altered = run(&different_inputs, 4);
    assert_eq!(
        reference[..10],
        altered[..10],
        "earlier ticks are unaffected"
    );
    assert_ne!(reference[10], altered[10], "the changed tick differs");
    assert_ne!(reference, altered);
}

/// Every root in a stream is labelled with its own tick, so two ticks with
/// identical entity state still hash differently.
#[test]
fn each_root_binds_its_tick_number() {
    let recording = Recording::new(5, vec![TickInput::empty(); 4]);
    // No systems: the entity state never changes across ticks.
    const IDLE: Schedule<Body> = Schedule::new(&[]);
    let mut world = World::new(5);
    world.spawn(Body::new(1, 0));

    let stream = replay(&mut world, IDLE, &recording, 4).unwrap();
    let mut sorted = stream.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        stream.len(),
        "identical state, distinct roots"
    );
}

/// `restore_state` rebuilds tick, entities and allocator so that the restored
/// world hashes and spawns like the original; a non-fresh world is refused.
#[test]
fn restore_state_reproduces_world_and_allocator() {
    let mut a: World<Body> = World::new(3);
    let ids: Vec<EntityId> = (0..4).map(|i| a.spawn(Body::new(i, 1))).collect();
    a.despawn(ids[1]);
    a.despawn(ids[3]);
    for _ in 0..5 {
        advance_tick(&mut a, Schedule::new(&[]), &TickInput::empty());
    }
    let gens: Vec<u32> = (0..a.slots() as u32)
        .map(|i| a.generation_of(i).unwrap())
        .collect();
    let ents: Vec<(EntityId, Body)> = a.iter().map(|(i, b)| (i, *b)).collect();

    let mut b: World<Body> = World::new(3);
    b.restore_state(a.tick(), gens.clone(), ents.clone())
        .unwrap();
    assert_eq!(b.tick(), 5);
    assert_eq!(b.state_root(), a.state_root());
    // Same future ids: lowest free slot first, bumped generation.
    assert_eq!(b.spawn(Body::new(9, 9)), a.spawn(Body::new(9, 9)));
    assert_eq!(b.spawn(Body::new(8, 8)), a.spawn(Body::new(8, 8)));
    assert_eq!(b.state_root(), a.state_root());

    // Not fresh: tick, entities, or slot history.
    assert_eq!(
        b.restore_state(0, gens.clone(), ents.clone()),
        Err(RestoreError::NotFresh)
    );
    let mut c: World<Body> = World::new(3);
    c.spawn(Body::new(0, 0));
    assert_eq!(
        c.restore_state(0, gens.clone(), ents.clone()),
        Err(RestoreError::NotFresh)
    );
    // Bad: generation mismatch, out-of-range slot, unsorted ids.
    let mut d: World<Body> = World::new(3);
    let mut bad = gens.clone();
    bad[0] += 1;
    assert_eq!(
        d.restore_state(1, bad, ents.clone()),
        Err(RestoreError::BadEntities)
    );
    assert_eq!(
        d.restore_state(1, vec![], ents.clone()),
        Err(RestoreError::BadEntities)
    );
    let mut rev = ents.clone();
    rev.reverse();
    assert_eq!(
        d.restore_state(1, gens, rev),
        Err(RestoreError::BadEntities)
    );
    assert_eq!(d.tick(), 0);
    assert!(d.is_empty());
}

/// Generation 0 is never handed out, so a live entity in a generation-0 slot is
/// a corrupt save, even when the entity id's own generation (0) agrees with it.
#[test]
fn restore_state_rejects_a_generation_zero_live_slot() {
    let mut w: World<Body> = World::new(3);
    let ghost = (EntityId::from_bits(0), Body::new(1, 1));
    assert_eq!(
        w.restore_state(1, vec![0], vec![ghost]),
        Err(RestoreError::BadEntities)
    );
    assert!(w.is_empty());
    assert_eq!(w.slots(), 0);
}

#[test]
fn canonical_bytes_are_the_hashed_fields() {
    let b = Body::new(2, 3);
    let mut want = Fx::from_int(2).to_bits().to_le_bytes().to_vec();
    want.extend_from_slice(&Fx::from_int(3).to_bits().to_le_bytes());
    assert_eq!(canonical_bytes(&b), want);
}
