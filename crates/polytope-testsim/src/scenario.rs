//! What a recorded run contains -- PLAN.md E2.
//!
//! `record` needs an input log, and an empty one would make the recording
//! pointless: the run would be a pure function of the seed, the log could be
//! thrown away, and D4's record/replay round trip would be testing the tick
//! counter. So `record` authors a scenario -- impulses, spawns and despawns on a
//! fixed cadence, with parameters that vary by tick.
//!
//! # This is authoring, not simulation randomness
//!
//! [`scenario_bits`] is a small integer mixer, and it is deliberately *not*
//! `SimRng`. The distinction matters:
//!
//! - `SimRng` is protocol. It derives values the simulation consumes, both
//!   variants must agree on it, and an M8 circuit may have to reproduce it.
//! - This is a scenario author. It picks what the player does, once, at record
//!   time. Its output is immediately frozen into the log's bytes, and every
//!   replay afterwards reads those bytes rather than re-deriving them.
//!
//! Changing this function changes what future recordings contain and changes
//! nothing about existing ones, which is exactly the property that tells you it
//! is not protocol. `SPEC.md` section 8's no-global-rng rule bans `thread_rng`
//! and `random()` -- a pure function of `(seed, tick)` is neither.
//!
//! # The scenario does not depend on world state
//!
//! Events name entities by the ID the allocator deterministically assigns, never
//! by looking at the live set. That keeps the log a pure function of
//! `(seed, ticks)`, which buys two things: every platform's `record` produces
//! byte-identical logs, and **one log drives both variants**, so E1 and E1b can
//! be compared on identical inputs rather than on two logs that merely look
//! alike.
//!
//! A despawn naming an entity that is already gone is a no-op by design (see
//! `input.rs`). The log is authoritative about what was requested; the world is
//! authoritative about what exists.
//!
//! That no-op is also why [`SPAWN_WINDOW`] exists: despawns stop landing once the
//! initial entities are used up, so unbounded spawning would grow the world
//! without limit over a long run.

use polytope_sim_core::{EntityId, TickInput};

use crate::input::{self, Event, IMPULSE_SCALE};
use crate::sim::BODY_COUNT;

/// Ticks between impulses, spawns and despawns. Coprime with each other and
/// with 100, so the three cadences drift against one another instead of always
/// landing on the same tick.
const IMPULSE_EVERY: u64 = 7;
pub const SPAWN_EVERY: u64 = 101;
const DESPAWN_EVERY: u64 = 103;

/// Spawns stop after this tick, so the population is bounded.
///
/// # Why this exists
///
/// A despawn names `initial_entity(n)` -- slot `n`, generation 1 -- because the
/// scenario is a pure function of `(seed, tick)` and cannot look at the world to
/// find a live entity. Once slot `n` has been despawned once, its generation
/// moves on and that ID never matches again, so despawns become permanent
/// no-ops after the first few thousand ticks while spawns would otherwise
/// continue forever.
///
/// Measured before this bound existed: 512 bodies at tick 0, 907 at tick 80,000,
/// extrapolating to about 5,400 at a million. Collision cost grows with the
/// square of the population once the grid's cells are sharing bodies, and the
/// state root hashes every entity every tick, so `VERIFICATION.md` section 1.4's
/// million-tick long run took over seven hours of CPU and was still going --
/// and it was measuring population growth rather than the long trajectory it is
/// supposed to measure.
///
/// The window is above every tick count the test suite uses, so bounding it
/// changes no committed digest. Raising it above `SPAWN_EVERY * BODY_COUNT`
/// would reintroduce the growth.
pub const SPAWN_WINDOW: u64 = 20_000;

/// Strongest impulse, in whole world units per tick.
const IMPULSE_REACH: i32 = 6;

/// A deterministic bit pattern for `(seed, tick)`.
///
/// SplitMix64's finalising mixer. Used here to spread scenario parameters, not
/// to derive anything the simulation treats as random -- see the module docs.
fn scenario_bits(seed: u64, tick: u64) -> u64 {
    let mut z = seed
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(tick.wrapping_mul(0xBF58_476D_1CE4_E5B9));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The entity the allocator hands out for the `n`th of the initial spawns.
///
/// Index `n`, generation 1 -- `polytope-sim-core`'s allocator assigns indices in
/// order from empty, so this is reproducible from the log alone
/// (`PROJECT.md` section 2.3) without the scenario having to look at the world.
fn initial_entity(n: u64) -> EntityId {
    EntityId::from_bits((n << 32) | 1)
}

/// The events for one tick.
pub fn events_for(seed: u64, tick: u64) -> Vec<Event> {
    let bits = scenario_bits(seed, tick);
    let mut events = Vec::new();

    if tick.is_multiple_of(IMPULSE_EVERY) {
        // Two bodies per impulse tick, so pairs are perturbed into each other
        // rather than only being nudged one at a time.
        for which in 0..2u64 {
            let target = initial_entity((bits >> (which * 16)) % u64::from(BODY_COUNT));
            let dx = signed(bits >> (32 + which * 8), IMPULSE_REACH);
            let dy = signed(bits >> (40 + which * 8), IMPULSE_REACH);
            events.push(Event::Impulse {
                entity: target,
                dx,
                dy,
            });
        }
    }

    if tick.is_multiple_of(SPAWN_EVERY) && tick < SPAWN_WINDOW {
        events.push(Event::Spawn {
            x: signed(bits >> 16, crate::sim::BOX_HALF / 2),
            y: signed(bits >> 24, crate::sim::BOX_HALF / 2),
            vx: signed(bits >> 48, IMPULSE_REACH),
            vy: signed(bits >> 56, IMPULSE_REACH),
        });
    }

    if tick.is_multiple_of(DESPAWN_EVERY) {
        events.push(Event::Despawn {
            entity: initial_entity((bits >> 8) % u64::from(BODY_COUNT)),
        });
    }

    events
}

/// The low byte of `bits` mapped to `[-reach, reach)` in `IMPULSE_SCALE` units.
fn signed(bits: u64, reach: i32) -> i32 {
    let byte = (bits & 0xFF) as i32 - 128;
    byte * reach * IMPULSE_SCALE / 128
}

/// The whole input log for a run.
pub fn record_inputs(seed: u64, ticks: u64) -> Vec<TickInput> {
    (0..ticks)
        .map(|tick| input::encode(&events_for(seed, tick)))
        .collect()
}
