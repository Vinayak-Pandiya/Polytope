//! Tests for E1 and E1b.
//!
//! Organised by what they establish, not by what they touch:
//!
//! 1. **Acceptance** -- PLAN.md E1 and E1b, literally.
//! 2. **The simulation is not vacuous** -- every system demonstrably changes the
//!    outcome, and collisions actually occur. A fixture that produced a stable
//!    hash stream by doing nothing would pass every other test here.
//! 3. **The broadphase is exact** -- it finds the same pairs the naive loop does.
//! 4. **Determinism and replay** -- PLAN.md D3 and D4 through this fixture.
//! 5. **Hashing** -- PLAN.md D2 through a component with a hand-declared order.
//! 6. **The two variants differ only numerically** -- same entities, same
//!    population, same events, different numbers.
//!
//! Almost every test is generic over [`Scalar`] and instantiated twice, for the
//! same reason `sim.rs` is: a test written once cannot cover one variant better
//! than the other.

use polytope_fixed::Fx;
use polytope_sim_core::{
    EntityId, Recording, ReplayError, Schedule, System, TickInput, World, replay,
};

use crate::body::Body;
use crate::input::{self, Event, IMPULSE_SCALE};
use crate::scalar::{Scalar, Vec2};
use crate::sim::{self, BODY_COUNT, BOX_HALF, CELL_SIZE, MAX_SPEED};
use crate::strict_f64::F64;

/// PLAN.md E1 and E1b: "runs 10,000 ticks".
const ACCEPTANCE_TICKS: u64 = 10_000;

/// Enough ticks for bodies to fall, collide and settle into a pattern, without
/// paying for a full acceptance run in every test.
const SHORT_TICKS: u64 = 1_000;

const SEED: u64 = 0x504F_4C59_544F_5045;

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/// What a run produces besides its hash stream.
#[derive(Debug, Default)]
struct Stats {
    /// Ticks on which at least one body had a value at the numeric type's edge.
    saturated_ticks: usize,
    /// Ticks on which at least one body was outside the box.
    escaped_ticks: usize,
    /// Total overlapping pairs observed across sampled ticks.
    contacts: usize,
    /// Greatest per-axis speed seen, in units of 1/1024.
    peak_speed_milli: i64,
    /// Greatest total kinetic energy seen (sum of |v|^2), in units of 1/1024.
    peak_energy_milli: i64,
    /// Entity count at the end of each tick.
    population: Vec<usize>,
}

/// Drives a world and collects both the hash stream and the invariant evidence.
///
/// The checks live here rather than in the simulation because a fixture that
/// policed its own invariants would be able to pass by never reaching them.
fn run<S: Scalar>(
    world: &mut World<Body<S>>,
    schedule: Schedule<Body<S>>,
    recording: &Recording,
    ticks: u64,
) -> (Vec<[u8; 32]>, Stats) {
    let mut stats = Stats::default();
    let mut stream = Vec::with_capacity(ticks as usize);

    for _ in 0..ticks {
        let tick = world.tick();
        let input = recording.input(tick).expect("recording is long enough");
        stream.push(polytope_sim_core::advance_tick(world, schedule, input));

        let mut saturated = false;
        let mut escaped = false;
        let mut energy = S::ZERO;
        for (_, body) in world.iter() {
            saturated |= body.is_saturated();
            let limit = S::from_int(BOX_HALF) - body.radius;
            escaped |= body.position.x.abs() > limit || body.position.y.abs() > limit;
            energy = energy + body.velocity.length_squared();
            let speed = body.velocity.x.abs().max_of(body.velocity.y.abs());
            stats.peak_speed_milli = stats.peak_speed_milli.max(milli(speed));
        }
        stats.saturated_ticks += usize::from(saturated);
        stats.escaped_ticks += usize::from(escaped);
        stats.peak_energy_milli = stats.peak_energy_milli.max(milli(energy));
        stats.population.push(world.len());

        // Contact counting is O(n^2), so it is sampled rather than run every
        // tick. It only has to establish that collisions happen at all.
        if tick.is_multiple_of(64) {
            stats.contacts += contacts(world);
        }
    }
    (stream, stats)
}

/// Overlapping pairs, counted naively. Test-side on purpose: it must not share
/// the broadphase it is used to check.
fn contacts<S: Scalar>(world: &World<Body<S>>) -> usize {
    let bodies: Vec<Body<S>> = world.iter().map(|(_, body)| *body).collect();
    let mut total = 0;
    for i in 0..bodies.len() {
        for j in (i + 1)..bodies.len() {
            let offset = bodies[j].position - bodies[i].position;
            let contact = bodies[i].radius + bodies[j].radius;
            if offset.length_squared() < contact * contact {
                total += 1;
            }
        }
    }
    total
}

/// A scalar as thousandths, so the two variants report comparable magnitudes
/// without either of them having to name the other's type.
fn milli<S: Scalar>(value: S) -> i64 {
    i64::from((value * S::from_int(1024)).floor_to_int())
}

/// A log of empty ticks: one entry per tick, because a missing entry is a
/// replay error rather than a no-op (`SPEC.md` section 6).
fn quiet_log(ticks: u64) -> Recording {
    Recording::new(SEED, (0..ticks).map(|_| TickInput::empty()).collect())
}

/// A log that actually does things: periodic impulses, and a spawn/despawn
/// cycle that keeps the population moving.
fn busy_log(ticks: u64) -> Recording {
    let inputs = (0..ticks)
        .map(|tick| {
            let mut events = Vec::new();
            if tick % 7 == 0 {
                // The allocator hands out index i, generation 1, for the first
                // BODY_COUNT spawns -- reproducible from the log alone.
                let target = EntityId::from_bits(((tick % u64::from(BODY_COUNT)) << 32) | 1);
                events.push(Event::Impulse {
                    entity: target,
                    dx: 3 * IMPULSE_SCALE,
                    dy: 5 * IMPULSE_SCALE,
                });
            }
            if tick % 100 == 37 {
                events.push(Event::Spawn {
                    x: (tick as i32 % 200 - 100) * IMPULSE_SCALE,
                    y: 64 * IMPULSE_SCALE,
                    vx: -2 * IMPULSE_SCALE,
                    vy: 0,
                });
            }
            if tick % 100 == 83 {
                events.push(Event::Despawn {
                    entity: EntityId::from_bits((u64::from(BODY_COUNT) << 32) | 1),
                });
            }
            input::encode(&events)
        })
        .collect();
    Recording::new(SEED, inputs)
}

fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// 1. Acceptance -- PLAN.md E1 and E1b
// ---------------------------------------------------------------------------

/// The pinned final world root after [`ACCEPTANCE_TICKS`] on [`quiet_log`].
///
/// This is PLAN.md F1/F2's cross-platform gate, available before the gate
/// exists: every CI platform runs this assertion, so a numeric difference
/// between Windows, Linux and macOS fails here rather than waiting for the
/// artifact comparison job. It is also what makes "produces a stable hash
/// stream" a property rather than a claim -- stability across runs, machines and
/// time, checked by one constant.
///
/// Changing the simulation changes these. That is intended: the fixture's output
/// is protocol for as long as the gate quotes it.
const E1_FINAL_ROOT: &str = "4d12e95c110f3561a6ff01aa509ad89c61c8e673eb4e9fce7372f2be83c3859f";
const E1B_FINAL_ROOT: &str = "84bfb251551c7ef8c0f2766d5bacc181decc68aae214bbd2b45ddce260b5c118";

fn acceptance<S: Scalar>(
    world: &mut World<Body<S>>,
    schedule: Schedule<Body<S>>,
    expected_root: &str,
    label: &str,
) {
    let log = quiet_log(ACCEPTANCE_TICKS);
    let (stream, stats) = run(world, schedule, &log, ACCEPTANCE_TICKS);

    assert_eq!(
        stream.len(),
        ACCEPTANCE_TICKS as usize,
        "{label}: stream length"
    );

    // PLAN.md E1: "without saturation events".
    assert_eq!(
        stats.saturated_ticks, 0,
        "{label}: {} tick(s) had a value at the edge of the numeric type",
        stats.saturated_ticks
    );

    // The walls are the only thing keeping the sim bounded, so an escape is a
    // finding even though it is not, strictly, saturation.
    assert_eq!(stats.escaped_ticks, 0, "{label}: bodies left the box");

    // Not vacuous: bodies really are colliding over the run.
    assert!(
        stats.contacts > 100,
        "{label}: only {} contacts sampled -- the pairwise solver may be idle",
        stats.contacts
    );

    // Population is fixed on a quiet log.
    assert!(
        stats.population.iter().all(|&n| n == BODY_COUNT as usize),
        "{label}: population changed without any spawn or despawn event"
    );

    // Every tick root differs from the one before: the world is still moving at
    // tick 10,000, so the stream is not a repeated constant.
    let repeats = stream.windows(2).filter(|w| w[0] == w[1]).count();
    assert_eq!(repeats, 0, "{label}: {repeats} consecutive identical roots");

    // Velocities do not run away. `MAX_SPEED` is applied during `integrate`, so
    // a collision impulse later in the same tick can carry a body above it --
    // but only by the relative speed of the pair, which is itself capped. A
    // hard ceiling well above the cap is what distinguishes "briefly over" from
    // "diverging", and it is the fixture's form of `PROJECT.md` section 2.4's
    // movement bound.
    let ceiling = i64::from(4 * MAX_SPEED) * 1024;
    assert!(
        stats.peak_speed_milli < ceiling,
        "{label}: peak per-axis speed {} milli exceeded {ceiling}",
        stats.peak_speed_milli
    );

    // Elastic collisions conserve kinetic energy, so total energy should hover
    // rather than climb. A runaway would show here long before it saturated.
    assert!(
        stats.peak_energy_milli > 0,
        "{label}: no kinetic energy at all -- nothing is moving"
    );

    let final_root = hex(stream.last().expect("non-empty"));
    assert_eq!(
        final_root, expected_root,
        "{label}: final root moved.\n  peak speed  {} milli\n  peak energy {} milli\n  contacts    {}",
        stats.peak_speed_milli, stats.peak_energy_milli, stats.contacts
    );
}

#[test]
fn e1_fixed_point_meets_its_acceptance_criterion() {
    let mut world = crate::fixed::build_world(SEED, BODY_COUNT);
    acceptance(&mut world, crate::fixed::schedule(), E1_FINAL_ROOT, "E1");
}

#[test]
fn e1b_strict_f64_meets_its_acceptance_criterion() {
    let mut world = crate::strict_f64::build_world(SEED, BODY_COUNT);
    acceptance(
        &mut world,
        crate::strict_f64::schedule(),
        E1B_FINAL_ROOT,
        "E1b",
    );
}

// ---------------------------------------------------------------------------
// 2. The simulation is not vacuous
// ---------------------------------------------------------------------------

/// Every system in the schedule changes the outcome.
///
/// Without this a broken solver is indistinguishable from a working one: the
/// hash stream would still be stable, still be bit-identical across platforms,
/// and still pass every acceptance criterion, while testing nothing. Each
/// ablated schedule omits exactly one system and must produce a different
/// stream.
#[test]
fn every_system_changes_the_outcome() {
    type B = crate::fixed::FixedBody;
    const ALL: &[System<B>] = &[
        sim::apply_input::<Fx>,
        sim::integrate::<Fx>,
        sim::collide_pairs::<Fx>,
        sim::collide_walls::<Fx>,
    ];
    const NO_INPUT: &[System<B>] = &[
        sim::integrate::<Fx>,
        sim::collide_pairs::<Fx>,
        sim::collide_walls::<Fx>,
    ];
    const NO_INTEGRATE: &[System<B>] = &[
        sim::apply_input::<Fx>,
        sim::collide_pairs::<Fx>,
        sim::collide_walls::<Fx>,
    ];
    const NO_PAIRS: &[System<B>] = &[
        sim::apply_input::<Fx>,
        sim::integrate::<Fx>,
        sim::collide_walls::<Fx>,
    ];
    const NO_WALLS: &[System<B>] = &[
        sim::apply_input::<Fx>,
        sim::integrate::<Fx>,
        sim::collide_pairs::<Fx>,
    ];

    let log = busy_log(SHORT_TICKS);
    let baseline = {
        let mut world = crate::fixed::build_world(SEED, BODY_COUNT);
        replay(&mut world, Schedule::new(ALL), &log, SHORT_TICKS).expect("baseline")
    };

    for (name, systems) in [
        ("apply_input", NO_INPUT),
        ("integrate", NO_INTEGRATE),
        ("collide_pairs", NO_PAIRS),
        ("collide_walls", NO_WALLS),
    ] {
        let mut world = crate::fixed::build_world(SEED, BODY_COUNT);
        let ablated = replay(&mut world, Schedule::new(systems), &log, SHORT_TICKS)
            .expect("ablated run completes");
        assert_ne!(
            baseline, ablated,
            "removing {name} did not change the hash stream, so nothing tests it"
        );
    }

    // And the full schedule really is the one the variants use.
    assert_eq!(crate::fixed::schedule().systems().len(), ALL.len());
    assert_eq!(
        crate::strict_f64::schedule().systems().len(),
        ALL.len(),
        "the two variants must run the same number of systems"
    );
}

/// The declared system order is protocol, not a preference.
///
/// Collision response depends on the state it runs against, so resolving walls
/// before pairs is a different simulation from resolving pairs before walls --
/// even though both schedules contain the same four systems. `SPEC.md` section 6
/// makes the order a declared static list for exactly this reason, and this is
/// the test that the declaration carries weight.
#[test]
fn system_order_is_protocol() {
    type B = crate::fixed::FixedBody;
    const DECLARED: &[System<B>] = &[
        sim::apply_input::<Fx>,
        sim::integrate::<Fx>,
        sim::collide_pairs::<Fx>,
        sim::collide_walls::<Fx>,
    ];
    const WALLS_FIRST: &[System<B>] = &[
        sim::apply_input::<Fx>,
        sim::integrate::<Fx>,
        sim::collide_walls::<Fx>,
        sim::collide_pairs::<Fx>,
    ];
    const INPUT_LAST: &[System<B>] = &[
        sim::integrate::<Fx>,
        sim::collide_pairs::<Fx>,
        sim::collide_walls::<Fx>,
        sim::apply_input::<Fx>,
    ];

    let log = busy_log(SHORT_TICKS);
    let stream = |systems| {
        let mut world = crate::fixed::build_world(SEED, BODY_COUNT);
        replay(&mut world, Schedule::new(systems), &log, SHORT_TICKS).expect("run")
    };

    let declared = stream(DECLARED);
    assert_ne!(
        declared,
        stream(WALLS_FIRST),
        "swapping the two collision systems did not change the outcome"
    );
    assert_ne!(
        declared,
        stream(INPUT_LAST),
        "moving input to the end of the tick did not change the outcome"
    );

    // The declared order really is the one the variants ship.
    assert_eq!(
        crate::fixed::schedule().systems(),
        DECLARED,
        "the schedule under test is not the one E1 uses"
    );
}

/// Bodies collide with the walls, not just with each other.
///
/// Checked by sign changes in velocity at the boundary rather than by counting
/// inside `collide_walls`, so the test does not depend on the implementation it
/// is checking.
#[test]
fn bodies_bounce_off_the_walls() {
    let mut world = crate::fixed::build_world(SEED, BODY_COUNT);
    let log = quiet_log(SHORT_TICKS);
    let mut at_wall = 0;

    for tick in 0..SHORT_TICKS {
        polytope_sim_core::advance_tick(
            &mut world,
            crate::fixed::schedule(),
            log.input(tick).unwrap(),
        );
        for (_, body) in world.iter() {
            let limit = Fx::from_int(BOX_HALF) - body.radius;
            if body.position.x.abs() == limit || body.position.y.abs() == limit {
                at_wall += 1;
            }
        }
    }
    assert!(
        at_wall > 100,
        "only {at_wall} wall contacts in {SHORT_TICKS} ticks -- gravity should drive \
         every body into the floor"
    );
}

// ---------------------------------------------------------------------------
// 3. The broadphase is exact
// ---------------------------------------------------------------------------

/// A cell must be wider than the widest possible contact, or the 3x3
/// neighbourhood can miss a touching pair.
///
/// The widest contact is twice the largest radius `radius_from` can return,
/// which is `(2048 + 1023) / 4096` -- just under 0.75. This is the assertion
/// that fails if that range is ever widened.
#[test]
fn cell_size_covers_every_contact() {
    let widest = (0..4096u64)
        .map(crate::sim::radius_from::<Fx>)
        .fold(Fx::ZERO, |a, b| a.max_of(b));
    let contact = widest + widest;
    assert!(
        contact < Fx::from_int(CELL_SIZE),
        "widest contact {contact} is not inside one cell of {CELL_SIZE}"
    );
}

/// The grid finds exactly the pairs the naive double loop would resolve.
///
/// The argument that it must is in `sim.rs`; this is the check that the argument
/// holds on a world the simulation actually produces, including after bodies
/// have clustered against the floor.
#[test]
fn grid_finds_every_naive_pair() {
    let mut world = crate::fixed::build_world(SEED, BODY_COUNT);
    let log = quiet_log(SHORT_TICKS);
    let _ = replay(&mut world, crate::fixed::schedule(), &log, SHORT_TICKS).expect("run");

    let bodies: Vec<crate::fixed::FixedBody> = world.iter().map(|(_, b)| *b).collect();

    // Every pair the naive loop would consider a contact.
    let mut naive: Vec<(usize, usize)> = Vec::new();
    for i in 0..bodies.len() {
        for j in (i + 1)..bodies.len() {
            let offset = bodies[j].position - bodies[i].position;
            let contact = bodies[i].radius + bodies[j].radius;
            if offset.length_squared() < contact * contact {
                naive.push((i, j));
            }
        }
    }

    let mut found: Vec<(usize, usize)> = Vec::new();
    let grid = crate::sim::Grid::build(&bodies);
    grid.for_each_pair(bodies.len(), |i, j| {
        let offset = bodies[j].position - bodies[i].position;
        let contact = bodies[i].radius + bodies[j].radius;
        if offset.length_squared() < contact * contact {
            found.push((i, j));
        }
    });

    found.sort_unstable();
    assert_eq!(
        naive, found,
        "the broadphase and the naive loop disagree about which pairs are in contact"
    );
    assert!(
        !naive.is_empty(),
        "no contacts in this world, so the comparison proves nothing"
    );
}

/// Each candidate pair is offered once, with the lower index first.
#[test]
fn grid_offers_each_pair_once_and_ordered() {
    let mut world = crate::fixed::build_world(SEED, BODY_COUNT);
    let log = quiet_log(200);
    let _ = replay(&mut world, crate::fixed::schedule(), &log, 200).expect("run");

    let bodies: Vec<crate::fixed::FixedBody> = world.iter().map(|(_, b)| *b).collect();
    let mut seen: Vec<(usize, usize)> = Vec::new();
    crate::sim::Grid::build(&bodies).for_each_pair(bodies.len(), |i, j| {
        assert!(i < j, "pair ({i}, {j}) is not ordered");
        seen.push((i, j));
    });

    let before = seen.len();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(before, seen.len(), "a pair was offered more than once");
}

// ---------------------------------------------------------------------------
// 4. Determinism and replay
// ---------------------------------------------------------------------------

fn streams_match<S: Scalar>(
    build: fn(u64, u32) -> World<Body<S>>,
    schedule: Schedule<Body<S>>,
    label: &str,
) {
    let log = busy_log(SHORT_TICKS);

    let mut first = build(SEED, BODY_COUNT);
    let a = replay(&mut first, schedule, &log, SHORT_TICKS).expect("first run");
    let mut second = build(SEED, BODY_COUNT);
    let b = replay(&mut second, schedule, &log, SHORT_TICKS).expect("second run");
    assert_eq!(
        a, b,
        "{label}: the same seed and log gave two different streams"
    );

    // A different seed must diverge on the very first tick: placement is seeded.
    let other_log = Recording::new(SEED ^ 1, log.inputs.clone());
    let mut third = build(SEED ^ 1, BODY_COUNT);
    let c = replay(&mut third, schedule, &other_log, SHORT_TICKS).expect("third run");
    assert_ne!(
        a[0], c[0],
        "{label}: a different seed gave the same first root"
    );

    // The log matters too, so the stream is not a function of the seed alone.
    let quiet = quiet_log(SHORT_TICKS);
    let mut fourth = build(SEED, BODY_COUNT);
    let d = replay(&mut fourth, schedule, &quiet, SHORT_TICKS).expect("fourth run");
    assert_ne!(
        a, d,
        "{label}: the input log did not affect the hash stream"
    );
}

#[test]
fn e1_replays_identically() {
    streams_match(crate::fixed::build_world, crate::fixed::schedule(), "E1");
}

#[test]
fn e1b_replays_identically() {
    streams_match(
        crate::strict_f64::build_world,
        crate::strict_f64::schedule(),
        "E1b",
    );
}

/// A log that runs out is an error, never a run of empty ticks (`SPEC.md`
/// section 6). A short log that silently succeeded would agree with the full log
/// on every tick it did have, which is the most expensive possible way to fail.
#[test]
fn a_short_log_is_a_replay_error() {
    let mut world = crate::fixed::build_world(SEED, BODY_COUNT);
    let log = quiet_log(10);
    let error = replay(&mut world, crate::fixed::schedule(), &log, 20).unwrap_err();
    assert_eq!(
        error,
        ReplayError::MissingInput {
            tick: 10,
            entries: 10
        }
    );
}

#[test]
fn a_seed_mismatch_is_a_replay_error() {
    let mut world = crate::fixed::build_world(SEED ^ 0xFF, BODY_COUNT);
    let log = quiet_log(4);
    let error = replay(&mut world, crate::fixed::schedule(), &log, 4).unwrap_err();
    assert!(matches!(error, ReplayError::SeedMismatch { .. }));
}

// ---------------------------------------------------------------------------
// 5. Hashing -- PLAN.md D2 through this component
// ---------------------------------------------------------------------------

/// Every field of [`Body`] reaches the leaf hash.
///
/// This is what stands in for the derive's compile-time completeness check,
/// which `Body<S>` cannot have because the derive rejects generics (see
/// `body.rs`). A field added to the struct and left out of `hash_canonical`
/// fails here.
fn every_field_reaches_the_leaf<S: Scalar>(label: &str) {
    // Two distinct values, named as rationals rather than literals: this file is
    // under the float ban, so the `f64` variant's perturbation cannot be spelled
    // here as a float. `Scalar::ratio` is how both variants name a constant.
    let one = S::ONE;
    let two = S::ratio(3, 2);
    let id = EntityId::from_bits((7 << 32) | 1);
    let base = Body::new(Vec2::new(one, one), Vec2::new(one, one), one);
    let root = polytope_sim_core::leaf_hash(id, &base);

    let mutations: [(&str, Body<S>); 5] = [
        (
            "position.x",
            Body {
                position: Vec2::new(two, one),
                ..base
            },
        ),
        (
            "position.y",
            Body {
                position: Vec2::new(one, two),
                ..base
            },
        ),
        (
            "velocity.x",
            Body {
                velocity: Vec2::new(two, one),
                ..base
            },
        ),
        (
            "velocity.y",
            Body {
                velocity: Vec2::new(one, two),
                ..base
            },
        ),
        (
            "radius",
            Body {
                radius: two,
                ..base
            },
        ),
    ];
    for (field, mutated) in mutations {
        assert_ne!(
            root,
            polytope_sim_core::leaf_hash(id, &mutated),
            "{label}: changing {field} did not change the leaf hash"
        );
    }

    // And the entity ID is bound in, so two bodies with equal components are
    // still distinguishable.
    assert_ne!(
        root,
        polytope_sim_core::leaf_hash(EntityId::from_bits((8 << 32) | 1), &base),
        "{label}: the entity ID is not part of the leaf"
    );
}

#[test]
fn e1_hashes_every_field() {
    every_field_reaches_the_leaf::<Fx>("E1");
}

#[test]
fn e1b_hashes_every_field() {
    every_field_reaches_the_leaf::<F64>("E1b");
}

/// An inclusion path for one body verifies against the live world root, without
/// touching the rest of the world. This is the property M8 depends on.
#[test]
fn inclusion_proofs_verify_against_the_live_root() {
    let mut world = crate::fixed::build_world(SEED, BODY_COUNT);
    let log = busy_log(200);
    let _ = replay(&mut world, crate::fixed::schedule(), &log, 200).expect("run");

    let root = world.state_root();
    let sample: Vec<(EntityId, crate::fixed::FixedBody)> =
        world.iter().map(|(id, b)| (id, *b)).step_by(97).collect();
    assert!(sample.len() > 3, "sample too small to be meaningful");

    for (id, body) in &sample {
        let proof = world.inclusion_proof(*id).expect("live entity has a proof");
        assert_eq!(proof.verify(body), root, "proof for {id:?} did not verify");

        // A perturbed body must not verify: one ULP of position is enough.
        let tampered = crate::fixed::FixedBody {
            position: Vec2::new(body.position.x + Fx::EPSILON, body.position.y),
            ..*body
        };
        assert_ne!(
            proof.verify(&tampered),
            root,
            "a one-ULP change to {id:?} still verified"
        );
    }
}

/// Spawning and despawning changes the entity count, which changes the shape of
/// the Merkle tree -- reaching the odd-node carry-up that a fixed population
/// never exercises. Proofs must still verify at every shape.
#[test]
fn population_churn_keeps_proofs_verifiable() {
    let mut world = crate::fixed::build_world(SEED, 8);
    let mut counts = Vec::new();

    for tick in 0..24u64 {
        let events = if tick % 3 == 0 {
            vec![Event::Spawn {
                x: (tick as i32 * 7 % 100) * IMPULSE_SCALE,
                y: 32 * IMPULSE_SCALE,
                vx: 0,
                vy: 0,
            }]
        } else if tick % 3 == 1 {
            vec![Event::Despawn {
                entity: EntityId::from_bits(((tick % 8) << 32) | 1),
            }]
        } else {
            Vec::new()
        };
        polytope_sim_core::advance_tick(
            &mut world,
            crate::fixed::schedule(),
            &input::encode(&events),
        );
        // Taken after the tick counter moved, so that it carries the same tick
        // number `inclusion_proof` stamps into the proof. The root `advance_tick`
        // returns is the previous tick's and would never verify.
        let root = world.state_root();
        counts.push(world.len());
        for (id, body) in world.iter() {
            let proof = world.inclusion_proof(id).expect("live entity");
            assert_eq!(
                proof.verify(body),
                root,
                "proof failed at population {}",
                world.len()
            );
        }
    }

    let odd = counts.iter().filter(|n| !n.is_multiple_of(2)).count();
    assert!(odd > 0, "population never became odd: {counts:?}");
    assert!(
        counts.iter().any(|&n| n > 8),
        "spawns never took effect: {counts:?}"
    );
    assert!(
        counts.windows(2).any(|pair| pair[1] < pair[0]),
        "the population never fell, so no despawn took effect: {counts:?}"
    );
}

// ---------------------------------------------------------------------------
// 6. The two variants differ only numerically
// ---------------------------------------------------------------------------

/// The same seed and log must give both variants the same *entities* at every
/// tick, even though the numbers differ.
///
/// This is what makes PLAN.md E1b's promise checkable. If the two ever disagreed
/// about which bodies exist, the divergence would be in the logic rather than in
/// the arithmetic, and E1b's whole diagnostic value would be gone.
#[test]
fn both_variants_agree_on_structure() {
    let log = busy_log(SHORT_TICKS);
    let mut fixed_world = crate::fixed::build_world(SEED, BODY_COUNT);
    let mut float_world = crate::strict_f64::build_world(SEED, BODY_COUNT);

    for tick in 0..SHORT_TICKS {
        let input = log.input(tick).unwrap();
        polytope_sim_core::advance_tick(&mut fixed_world, crate::fixed::schedule(), input);
        polytope_sim_core::advance_tick(&mut float_world, crate::strict_f64::schedule(), input);

        let fixed_ids: Vec<EntityId> = fixed_world.iter().map(|(id, _)| id).collect();
        let float_ids: Vec<EntityId> = float_world.iter().map(|(id, _)| id).collect();
        assert_eq!(
            fixed_ids, float_ids,
            "the variants disagreed about the entity set at tick {tick}"
        );
    }

    // ...and they must not produce the same *hashes*, or one of them is not
    // running the arithmetic it claims to.
    assert_ne!(
        fixed_world.state_root(),
        float_world.state_root(),
        "the two variants produced the same root, which no two numeric types should"
    );
}

// ---------------------------------------------------------------------------
// 7. The input codec
// ---------------------------------------------------------------------------

#[test]
fn events_round_trip() {
    let events = vec![
        Event::Impulse {
            entity: EntityId::from_bits(0xDEAD_BEEF_0000_0001),
            dx: -12345,
            dy: i32::MAX,
        },
        Event::Spawn {
            x: i32::MIN,
            y: 0,
            vx: 7,
            vy: -7,
        },
        Event::Despawn {
            entity: EntityId::from_bits(u64::MAX),
        },
    ];
    assert_eq!(input::decode(&input::encode(&events)), events);
    assert_eq!(input::decode(&TickInput::empty()), Vec::new());
}

/// A log is a file, so malformed bytes are expected input rather than a bug.
/// Decoding must be total and deterministic -- never a panic, and never a
/// different answer on a different platform.
#[test]
fn malformed_input_never_panics() {
    let good = input::encode(&[
        Event::Impulse {
            entity: EntityId::from_bits(1),
            dx: 1,
            dy: 2,
        },
        Event::Despawn {
            entity: EntityId::from_bits(2),
        },
    ]);

    // Every truncation decodes to some prefix of the events, and never panics.
    for cut in 0..good.bytes().len() {
        let truncated = TickInput::new(good.bytes()[..cut].to_vec());
        let decoded = input::decode(&truncated);
        assert!(decoded.len() <= 2);
        assert_eq!(
            decoded,
            input::decode(&truncated),
            "decoding is not a function"
        );
    }

    // Unknown tags and arbitrary noise end the stream rather than desynchronising.
    for noise in [
        vec![0xFF],
        vec![0x00; 64],
        vec![0x01, 0x02, 0x03],
        (0u8..255).collect(),
    ] {
        let _ = input::decode(&TickInput::new(noise));
    }

    // And a malformed tail does not discard the events before it.
    let mut with_tail = good.bytes().to_vec();
    with_tail.push(0x01);
    assert_eq!(input::decode(&TickInput::new(with_tail)).len(), 2);
}

/// A `Spawn` event resolves its radius through the **Provable** path, so a
/// spawn exercises Poseidon over Goldilocks inside a tick.
#[test]
fn spawned_bodies_get_a_provable_radius() {
    let mut world = crate::fixed::build_world(SEED, 4);
    let spawn = input::encode(&[Event::Spawn {
        x: 0,
        y: 0,
        vx: 0,
        vy: 0,
    }]);

    let mut radii = Vec::new();
    for _ in 0..8 {
        polytope_sim_core::advance_tick(&mut world, crate::fixed::schedule(), &spawn);
        let newest = world
            .iter()
            .map(|(id, b)| (id, *b))
            .last()
            .expect("spawned");
        radii.push(newest.1.radius);
    }

    // In range, and not all the same -- a constant would mean the roll is not
    // reaching the body.
    for radius in &radii {
        assert!(*radius >= Fx::from_ratio(1, 2) && *radius < Fx::from_ratio(3, 4));
    }
    let mut unique = radii.clone();
    unique.sort_unstable();
    unique.dedup();
    assert!(
        unique.len() > 1,
        "every spawn produced the same radius: {radii:?}"
    );
}

/// The saturation detector reports saturation.
///
/// Mutation testing found this gap: setting `F64::is_saturated` to `false`
/// outright left the whole suite green, because a healthy run never saturates.
/// An acceptance criterion that reads "runs without saturation events" is only
/// worth anything if the detector would have said so, and nothing else here
/// reaches it.
#[test]
fn saturation_is_actually_detected() {
    // E1: the two values saturating `Fx` arithmetic clamps to.
    assert!(Fx::MAX.is_saturated());
    assert!(Fx::MIN.is_saturated());
    assert!(!Fx::ZERO.is_saturated());
    assert!(!Fx::ONE.is_saturated());
    assert!(!(-Fx::ONE).is_saturated());
    // Reached by arithmetic rather than named, so the detector is checked
    // against the clamp that actually occurs.
    assert!((Fx::MAX * Fx::from_int(2)).is_saturated());
    assert!((Fx::ONE / Fx::ZERO).is_saturated());

    // E1b: every non-finite value, however it is reached.
    assert!(!F64::ZERO.is_saturated());
    assert!(!F64::ONE.is_saturated());
    assert!((F64::ONE / F64::ZERO).is_saturated(), "+inf");
    assert!((-F64::ONE / F64::ZERO).is_saturated(), "-inf");
    assert!((F64::ZERO / F64::ZERO).is_saturated(), "NaN");
    // Repeated squaring, so the overflow is reached by arithmetic rather than
    // by naming `f64::INFINITY` -- which would test the constant, not the check.
    let mut huge = F64::ratio(i32::MAX, 1);
    for _ in 0..8 {
        huge = huge * huge;
    }
    assert!(huge.is_saturated(), "overflow to infinity");

    // And a body carrying one reports it.
    let bad = Body::new(
        Vec2::new(F64::ONE / F64::ZERO, F64::ZERO),
        Vec2::zero(),
        F64::ONE,
    );
    assert!(bad.is_saturated());
    let good = Body::new(Vec2::zero(), Vec2::zero(), F64::ONE);
    assert!(!good.is_saturated());
}

// ---------------------------------------------------------------------------
// 9. The recording format and the recorded scenario -- PLAN.md E2
// ---------------------------------------------------------------------------

/// Every shape a recording can take survives the round trip byte for byte.
#[test]
fn log_files_round_trip() {
    use crate::logfile::{LogFile, Variant};

    let cases = [
        // No ticks at all. `record` refuses to write one, but the reader must
        // still handle it rather than indexing into an empty stream.
        LogFile::new(Variant::Fixed, 0, Recording::new(0, Vec::new()), Vec::new()),
        // Empty inputs: the common case, since most ticks carry no events.
        LogFile::new(
            Variant::StrictF64,
            512,
            Recording::new(u64::MAX, vec![TickInput::empty(); 3]),
            vec![[0u8; 32], [0xFF; 32], [0x5A; 32]],
        ),
        // A tick carrying every event type, and one carrying a large payload.
        LogFile::new(
            Variant::Fixed,
            7,
            Recording::new(
                0x0123_4567_89AB_CDEF,
                vec![
                    input::encode(&[
                        Event::Impulse {
                            entity: EntityId::from_bits((1 << 32) | 1),
                            dx: i32::MIN,
                            dy: i32::MAX,
                        },
                        Event::Spawn {
                            x: 1,
                            y: -1,
                            vx: 0,
                            vy: 2,
                        },
                        Event::Despawn {
                            entity: EntityId::from_bits(u64::MAX),
                        },
                    ]),
                    TickInput::new(vec![0xAB; 4096]),
                ],
            ),
            vec![[1u8; 32], [2u8; 32]],
        ),
    ];

    for (n, case) in cases.iter().enumerate() {
        let bytes = case.to_bytes();
        let parsed = LogFile::from_bytes(&bytes).unwrap_or_else(|e| panic!("case {n}: {e:#}"));
        assert_eq!(&parsed, case, "case {n} did not survive the round trip");
        assert_eq!(parsed.to_bytes(), bytes, "case {n} re-encodes differently");
    }
}

/// The reader rejects every malformed encoding, and never panics.
///
/// `tests/cli.rs` drives these through the binary; this covers the shapes that
/// are awkward to produce as a file, and pins the error text the binary relies
/// on.
#[test]
fn malformed_log_files_are_rejected() {
    use crate::logfile::{LogFile, Variant};

    let good = LogFile::new(
        Variant::Fixed,
        4,
        Recording::new(1, vec![TickInput::empty(); 2]),
        vec![[3u8; 32]; 2],
    )
    .to_bytes();

    // Every truncation is an error rather than a panic or a short read.
    for cut in 0..good.len() {
        let err = LogFile::from_bytes(&good[..cut])
            .expect_err("a truncated log must not parse")
            .to_string();
        assert!(!err.is_empty(), "truncation at {cut} gave an empty error");
    }

    // Dropping the last root leaves a file too small for its declared tick
    // count, which the size sanity check rejects before any `Vec` is sized from
    // that count -- the point of having the check.
    let mut short_stream = good.clone();
    short_stream.truncate(good.len() - 32);
    let err = format!("{:#}", LogFile::from_bytes(&short_stream).unwrap_err());
    assert!(err.contains("cannot fit"), "unexpected error: {err}");

    // To reach the stream check itself the file has to be large enough to pass
    // that sanity check and still run out of roots, which needs a fat input.
    let padded = LogFile::new(
        Variant::Fixed,
        4,
        Recording::new(1, vec![TickInput::new(vec![0u8; 200]), TickInput::empty()]),
        vec![[3u8; 32]; 2],
    )
    .to_bytes();
    let err = format!(
        "{:#}",
        LogFile::from_bytes(&padded[..padded.len() - 32]).unwrap_err()
    );
    assert!(
        err.contains("no recorded root for tick 1"),
        "unexpected error: {err}"
    );

    // An input length that runs past the end of the file.
    let mut huge_input = good.clone();
    huge_input[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(
        format!("{:#}", LogFile::from_bytes(&huge_input).unwrap_err()).contains("truncated"),
        "an oversized input length was not reported"
    );
}

/// The scenario is a pure function of `(seed, tick)`, which is what lets every
/// platform record the same log and lets one log drive both variants.
#[test]
fn the_scenario_is_reproducible_and_variant_free() {
    use crate::scenario;

    for seed in [0u64, 1, 42, u64::MAX] {
        for tick in [0u64, 1, 7, 101, 103, 707, 10_000] {
            assert_eq!(
                scenario::events_for(seed, tick),
                scenario::events_for(seed, tick),
                "seed {seed} tick {tick} is not a function"
            );
        }
    }

    assert_ne!(
        scenario::record_inputs(1, 64),
        scenario::record_inputs(2, 64),
        "the seed does not reach the scenario"
    );

    // One log drives both variants: identical inputs, different streams.
    let recording = Recording::new(21, scenario::record_inputs(21, SHORT_TICKS));
    let mut fixed_world = crate::fixed::build_world(21, BODY_COUNT);
    let mut float_world = crate::strict_f64::build_world(21, BODY_COUNT);
    let a = replay(
        &mut fixed_world,
        crate::fixed::schedule(),
        &recording,
        SHORT_TICKS,
    )
    .expect("E1 replays the shared log");
    let b = replay(
        &mut float_world,
        crate::strict_f64::schedule(),
        &recording,
        SHORT_TICKS,
    )
    .expect("E1b replays the shared log");
    assert_eq!(a.len(), b.len());
    assert_ne!(a, b, "both variants produced the same stream from one log");
}

/// The recorded scenario reaches all three event types, names entities that
/// exist, and demonstrably changes the run.
///
/// A scenario that only emitted impulses, or that named entities the world never
/// had, would make `record` produce a log whose replay tests almost nothing.
#[test]
fn the_scenario_exercises_every_event() {
    use crate::scenario;

    let (mut impulses, mut spawns, mut despawns) = (0, 0, 0);
    let mut targets = Vec::new();
    for tick in 0..1_000u64 {
        for event in scenario::events_for(4242, tick) {
            match event {
                Event::Impulse { entity, .. } => {
                    impulses += 1;
                    targets.push(entity);
                }
                Event::Spawn { .. } => spawns += 1,
                Event::Despawn { entity } => {
                    despawns += 1;
                    targets.push(entity);
                }
            }
        }
    }
    assert!(impulses > 200, "only {impulses} impulses in 1000 ticks");
    assert!(spawns > 5, "only {spawns} spawns in 1000 ticks");
    assert!(despawns > 5, "only {despawns} despawns in 1000 ticks");

    // Every named entity is one the allocator hands out for the initial
    // population: index below BODY_COUNT, generation 1.
    for target in &targets {
        assert!(
            target.index() < BODY_COUNT,
            "event names index {} beyond the initial {BODY_COUNT}",
            target.index()
        );
        assert_eq!(
            target.generation(),
            1,
            "event names a non-initial generation"
        );
    }

    // And the events actually land.
    let with_events = {
        let recording = Recording::new(4242, scenario::record_inputs(4242, 200));
        let mut world = crate::fixed::build_world(4242, BODY_COUNT);
        replay(&mut world, crate::fixed::schedule(), &recording, 200).expect("run")
    };
    let without = {
        let recording = Recording::new(4242, vec![TickInput::empty(); 200]);
        let mut world = crate::fixed::build_world(4242, BODY_COUNT);
        replay(&mut world, crate::fixed::schedule(), &recording, 200).expect("run")
    };
    assert_ne!(
        with_events, without,
        "the scenario had no effect on the run"
    );
}

// ---------------------------------------------------------------------------
// 10. The cross-platform gate artifact -- PLAN.md F1
// ---------------------------------------------------------------------------

/// A trace survives the round trip, including the tick where the entity set
/// changes and the id list has to be written out again.
#[test]
fn traces_round_trip() {
    use crate::logfile::{LogFile, Variant};
    use crate::trace::Trace;

    // A recording with a spawn and a despawn, so the id list changes mid-run and
    // both branches of the id-delta encoding are exercised.
    let inputs: Vec<TickInput> = (0..12u64)
        .map(|tick| {
            let events = match tick {
                4 => vec![Event::Spawn {
                    x: 0,
                    y: 0,
                    vx: 0,
                    vy: 0,
                }],
                8 => vec![Event::Despawn {
                    entity: EntityId::from_bits(1),
                }],
                _ => Vec::new(),
            };
            input::encode(&events)
        })
        .collect();

    for variant in [Variant::Fixed, Variant::StrictF64] {
        let recording = Recording::new(3, inputs.clone());
        let file = LogFile::new(variant, 6, recording, vec![[0u8; 32]; 12]);
        let trace = crate::trace::build(&file, "test/release").expect("build");

        assert_eq!(trace.ticks.len(), 12);
        assert_eq!(trace.variant, variant);
        assert_eq!(trace.label, "test/release");

        // The population really does change, or the id-delta path is untested.
        let counts: Vec<usize> = trace.ticks.iter().map(|t| t.ids.len()).collect();
        assert!(
            counts.windows(2).any(|w| w[0] != w[1]),
            "the entity set never changed: {counts:?}"
        );

        let bytes = trace.to_bytes();
        let parsed = Trace::from_bytes(&bytes).expect("parse");
        assert_eq!(parsed, trace, "{variant:?} did not survive the round trip");
        assert_eq!(
            parsed.to_bytes(),
            bytes,
            "{variant:?} re-encodes differently"
        );

        // Every tick carries one digest per entity, and the ids are sorted.
        for (tick, entry) in trace.ticks.iter().enumerate() {
            assert_eq!(entry.digests.len(), entry.ids.len(), "tick {tick}");
            assert!(entry.ids.windows(2).all(|w| w[0] < w[1]), "tick {tick}");
        }
    }
}

/// The trace's roots are the same roots `replay` produces, so the gate compares
/// the thing the rest of the harness is built on rather than a parallel one.
#[test]
fn trace_roots_match_the_replay_stream() {
    use crate::logfile::{LogFile, Variant};

    let recording = Recording::new(17, crate::scenario::record_inputs(17, 120));
    let file = LogFile::new(Variant::Fixed, 32, recording.clone(), Vec::new());
    let trace = crate::trace::build(&file, "test").expect("build");

    let mut world = crate::sim::build_world::<Fx>(17, 32);
    let stream = replay(&mut world, crate::fixed::schedule(), &recording, 120).expect("replay");

    let from_trace: Vec<[u8; 32]> = trace.ticks.iter().map(|t| t.root).collect();
    assert_eq!(
        from_trace, stream,
        "the trace and the replay stream disagree"
    );
}

/// An artifact arrives from another machine, so reading one is untrusted input.
#[test]
fn malformed_traces_are_rejected() {
    use crate::logfile::{LogFile, Variant};
    use crate::trace::Trace;

    let file = LogFile::new(
        Variant::Fixed,
        4,
        Recording::new(1, vec![TickInput::empty(); 6]),
        Vec::new(),
    );
    let good = crate::trace::build(&file, "x").expect("build").to_bytes();

    // Every truncation is an error, never a panic.
    for cut in 0..good.len() {
        assert!(
            Trace::from_bytes(&good[..cut]).is_err(),
            "a trace truncated to {cut} bytes parsed"
        );
    }

    let mut magic = good.clone();
    magic[0] = b'X';
    assert!(
        format!("{:#}", Trace::from_bytes(&magic).unwrap_err()).contains("bad magic"),
        "bad magic was not reported"
    );

    let mut version = good.clone();
    version[8] = 7;
    assert!(
        format!("{:#}", Trace::from_bytes(&version).unwrap_err()).contains("version 7"),
        "a future version was not reported"
    );

    let mut variant = good.clone();
    variant[9] = 4;
    assert!(
        format!("{:#}", Trace::from_bytes(&variant).unwrap_err()).contains("unknown variant"),
        "an unknown variant was not reported"
    );

    let mut ticks = good.clone();
    ticks[12..20].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(
        format!("{:#}", Trace::from_bytes(&ticks).unwrap_err()).contains("cannot fit"),
        "an absurd tick count was not reported"
    );

    let mut trailing = good.clone();
    trailing.push(0);
    assert!(
        format!("{:#}", Trace::from_bytes(&trailing).unwrap_err()).contains("trailing"),
        "trailing bytes were not reported"
    );
}

/// The recording fingerprint distinguishes logs, so the gate refuses to compare
/// traces of different runs instead of reporting a divergence at tick 0.
#[test]
fn the_recording_fingerprint_distinguishes_logs() {
    use crate::trace::fingerprint;

    assert_eq!(fingerprint(b""), fingerprint(b""));
    assert_ne!(fingerprint(b"a"), fingerprint(b"b"));
    assert_ne!(fingerprint(b"ab"), fingerprint(b"ba"));

    let a = Recording::new(1, crate::scenario::record_inputs(1, 8));
    let b = Recording::new(2, crate::scenario::record_inputs(2, 8));
    let fa = fingerprint(
        &crate::logfile::LogFile::new(crate::logfile::Variant::Fixed, 4, a, Vec::new()).to_bytes(),
    );
    let fb = fingerprint(
        &crate::logfile::LogFile::new(crate::logfile::Variant::Fixed, 4, b, Vec::new()).to_bytes(),
    );
    assert_ne!(fa, fb, "two different recordings share a fingerprint");
}

/// The population a long run reaches is bounded.
///
/// This is the test the million-tick long run would have needed to exist. A
/// despawn names slot `n` at generation 1, so it stops landing once that slot
/// has been recycled; without a bound on spawning the world grows forever, the
/// collision cost grows with the square of the population, and
/// `VERIFICATION.md` section 1.4's long run measures growth instead of the long
/// trajectory it is for. It ran for over seven hours of CPU before this bound
/// existed.
///
/// Run with a small initial population rather than the full 512: the growth is a
/// property of the event cadences and is identical either way, and cost scales
/// with population, so this stays cheap enough to run on every push.
#[test]
fn a_long_run_keeps_its_population_bounded() {
    const LONG: u64 = crate::scenario::SPAWN_WINDOW + 5_000;
    const START: u32 = 16;

    let recording = Recording::new(9, crate::scenario::record_inputs(9, LONG));
    let mut world = crate::fixed::build_world(9, START);

    let mut peak = 0usize;
    for tick in 0..LONG {
        polytope_sim_core::advance_tick(
            &mut world,
            crate::fixed::schedule(),
            recording.input(tick).expect("input"),
        );
        peak = peak.max(world.len());
    }

    // Spawns fire every SPAWN_EVERY ticks until the window closes, and nothing
    // removes them afterwards, so this is the ceiling the cadences imply.
    let ceiling = START as usize
        + (crate::scenario::SPAWN_WINDOW / crate::scenario::SPAWN_EVERY) as usize
        + 1;
    assert!(
        peak <= ceiling,
        "population reached {peak}, above the {ceiling} the spawn window allows"
    );

    // And the run past the window must not still be growing.
    let after_window = world.len();
    assert!(
        after_window <= ceiling,
        "population is {after_window} after the window closed, above {ceiling}"
    );

    // Not vacuous: spawns must actually have happened, or the bound is trivial.
    assert!(
        peak > START as usize,
        "no spawn ever landed, so the bound proves nothing"
    );
}

/// No spawn is emitted after the window closes. The cheap, exact half of the
/// property `a_long_run_keeps_its_population_bounded` measures behaviourally.
/// `SPAWN_WINDOW` is protocol for how long a run takes, so it is pinned.
///
/// Both population tests derive their bounds from the constant, so raising it
/// leaves them green while re-introducing the regression it exists to prevent:
/// independent QA measured 20_000 -> 100_000 taking the pair from 1.4s to 33.3s
/// with nothing asserting. The value is also load-bearing in a second way --
/// it must stay above every tick count the suite uses, or the committed E1/E1b
/// digests would move.
#[test]
fn the_spawn_window_is_pinned_above_every_test_tick_count() {
    use crate::scenario::SPAWN_WINDOW;
    assert_eq!(
        SPAWN_WINDOW, 20_000,
        "SPAWN_WINDOW is pinned: raising it lengthens every long run, and lowering          it below ACCEPTANCE_TICKS would move the committed digests"
    );
    // A const assertion: both sides are constants, so this is checked at compile
    // time and clippy is right that a runtime `assert!` would be dead weight.
    // Lowering the window below the acceptance run would move the committed
    // E1/E1b roots.
    const {
        assert!(
            SPAWN_WINDOW > ACCEPTANCE_TICKS,
            "the spawn window must close after the acceptance run, or the committed              digests change"
        )
    };
}

#[test]
fn spawns_stop_at_the_window() {
    use crate::scenario::{SPAWN_WINDOW, events_for};

    let mut before = 0;
    let mut after = 0;
    for tick in 0..(SPAWN_WINDOW + 2_000) {
        for event in events_for(4242, tick) {
            if matches!(event, Event::Spawn { .. }) {
                if tick < SPAWN_WINDOW {
                    before += 1;
                } else {
                    after += 1;
                }
            }
        }
    }
    assert!(before > 100, "only {before} spawns inside the window");
    assert_eq!(after, 0, "{after} spawn(s) emitted after the window closed");
}

/// Each variant in the sweep really drives its own scalar type.
///
/// `ALL_VARIANTS.len() == 2` is not coverage. Independent QA pointed the
/// `StrictF64` arm of `check_seed` at `Fx` and the whole suite stayed green: an
/// injected defect reachable only from the `f64` path went undetected while the
/// CLI still printed `variants: fixed, f64`. The nightly would have swept
/// fixed-point twice and reported coverage of both.
///
/// E1 and E1b are different numeric types, so their roots must differ. If they
/// ever match, one arm is dispatching to the other.
#[test]
fn the_sweep_drives_a_distinct_variant_for_each_name() {
    use crate::fuzz::{ALL_VARIANTS, final_root};

    let (seed, ticks, bodies) = (31, 120, 24);
    let mut roots = Vec::new();
    for variant in ALL_VARIANTS {
        let root = final_root(seed, ticks, bodies, variant)
            .unwrap_or_else(|| panic!("{} produced no root", variant.name()));
        roots.push((variant, root));
    }

    assert_eq!(roots.len(), 2, "the sweep must cover two variants");
    assert_ne!(
        roots[0].1,
        roots[1].1,
        "{} and {} produced the same root, so one arm is dispatching to the other          and half the sweep is a duplicate of the other half",
        roots[0].0.name(),
        roots[1].0.name()
    );

    // And the names must be distinct, or the label lies even if the dispatch is
    // right.
    assert_ne!(roots[0].0.name(), roots[1].0.name());
}

/// The fuzz reports a saturated body rather than only computing one.
///
/// `saturation_is_actually_detected` proves `Fx`/`F64::is_saturated` work.
/// Nothing proved any caller acts on them: replacing the fuzz's check with
/// `is_saturated() && false` left the whole suite green. The same gap, one layer
/// up, that mutation testing found one layer down.
#[test]
fn the_fuzz_reports_a_saturated_body() {
    use crate::fuzz::saturation_finding;

    let healthy = Body::new(Vec2::zero(), Vec2::zero(), Fx::ONE);
    assert!(
        saturation_finding(&healthy, 7).is_none(),
        "a healthy body was reported as saturated"
    );

    let saturated = Body::new(Vec2::new(Fx::MAX, Fx::ZERO), Vec2::zero(), Fx::ONE);
    let what = saturation_finding(&saturated, 7).expect("a saturated body must be reported");
    assert!(
        what.contains("saturat"),
        "the finding does not say what went wrong: {what}"
    );
}

// ---------------------------------------------------------------------------
// 8. Parameters
// ---------------------------------------------------------------------------

/// The lattice has to hold exactly the body count, or placement wraps and two
/// bodies start on the same point.
#[test]
fn parameters_are_consistent() {
    assert_eq!(BODY_COUNT, 512, "PLAN.md E1 specifies 512 bodies");
    assert_eq!(
        (2 * BOX_HALF) % CELL_SIZE,
        0,
        "the grid must tile the box exactly"
    );
    const { assert!(MAX_SPEED > 0) };
    assert_eq!(sim::SOLVER_ITERATIONS, 2, "fixed at compile time");
}

// ---------------------------------------------------------------------------
// 11. The nightly replay fuzz -- PLAN.md H1
// ---------------------------------------------------------------------------

/// The comparison the whole fuzz rests on must be seen failing.
///
/// Everything else in `fuzz` is plumbing around `check_streams`; if it cannot
/// report a divergence then a nightly that sweeps ten thousand seeds proves
/// exactly nothing, and does it slowly.
#[test]
fn the_fuzz_comparison_catches_a_corrupted_stream() {
    use crate::fuzz::check_streams;

    let recorded: Vec<[u8; 32]> = (0..64u8).map(|i| [i; 32]).collect();
    assert!(check_streams(&recorded, &recorded).is_ok());

    // One flipped bit, anywhere, is a finding that names its tick.
    for tick in [0usize, 1, 37, 63] {
        let mut replayed = recorded.clone();
        replayed[tick][0] ^= 0x01;
        let (at, what) =
            check_streams(&recorded, &replayed).expect_err("a flipped bit must be reported");
        assert_eq!(at, tick as u64, "the wrong tick was named");
        assert!(what.contains("diverged"), "{what}");
    }

    // The FIRST divergence is the one reported, not the last.
    let mut replayed = recorded.clone();
    replayed[10][0] ^= 0xFF;
    replayed[50][0] ^= 0xFF;
    assert_eq!(check_streams(&recorded, &replayed).unwrap_err().0, 10);

    // A short stream is a finding, not a pass on the prefix it does have.
    let (at, what) =
        check_streams(&recorded, &recorded[..32]).expect_err("a truncated replay must be reported");
    assert_eq!(at, 32);
    assert!(what.contains("replayed 32"), "{what}");
}

/// A finding has to be reproducible from what it prints, or it is a rumour.
#[test]
fn a_finding_reproduces_itself() {
    use crate::fuzz::Finding;

    let finding = Finding {
        seed: 0xDEAD_BEEF,
        ticks: 1234,
        bodies: 77,
        variant: crate::logfile::Variant::StrictF64,
        tick: Some(99),
        what: "saturated".into(),
    };
    let repro = finding.reproduce();
    for needle in [
        "--seed 3735928559",
        "--ticks 1234",
        "--bodies 77",
        "--variant f64",
    ] {
        assert!(
            repro.contains(needle),
            "reproduction omits {needle}:\n{repro}"
        );
    }
    assert!(repro.contains("replay --log repro.log --verify"), "{repro}");
    assert!(format!("{finding}").contains("tick 99"));
}

/// The sweep is a pure function of its inputs, so a reported seed reproduces.
#[test]
fn the_sweep_is_reproducible_and_covers_both_variants() {
    use crate::fuzz::{self, ALL_VARIANTS};

    let mut seen_first = Vec::new();
    let a = fuzz::sweep(7, 3, 120, 24, &ALL_VARIANTS, |seed, _| {
        seen_first.push(seed)
    });
    let mut seen_second = Vec::new();
    let b = fuzz::sweep(7, 3, 120, 24, &ALL_VARIANTS, |seed, _| {
        seen_second.push(seed)
    });

    assert_eq!(a, b, "the sweep is not a function of its inputs");
    assert_eq!(seen_first, vec![7, 8, 9], "seeds are not swept in order");
    assert_eq!(seen_first, seen_second);
    assert!(a.is_empty(), "clean seeds reported findings: {a:?}");
    assert_eq!(ALL_VARIANTS.len(), 2, "the sweep must cover E1 and E1b");
}
