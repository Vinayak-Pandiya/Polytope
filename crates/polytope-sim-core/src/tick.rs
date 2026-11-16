//! The tick loop and replay -- PLAN.md D3 and D4, `SPEC.md` section 6.
//!
//! # 30 Hz is protocol, not a convenience
//!
//! Netcode submission windows, VDF chain cadence and rollback depth are all
//! expressed in ticks (`PROJECT.md` section 2.6), so the rate is a constant and
//! not a setting. A configurable tick rate is a configurable protocol.
//!
//! Time is the tick number. Nothing here reads a clock, and there is no
//! accumulator to drift: tick `n` *is* `n / 30` seconds by definition. Callers
//! that need wall time -- the turmoil harness driving its virtual clock -- get it
//! from [`tick_to_nanos`], which is exact rather than a rounded nanosecond step
//! multiplied out.
//!
//! # One input entry per tick
//!
//! Even an empty one. A missing entry is a replay error and never a silent
//! no-op: a log that quietly ran short would produce a shorter hash stream that
//! still matched on every tick it did have, which is the most expensive possible
//! way to fail.

use alloc::vec::Vec;

use crate::hash::{CanonicalHash, Hash};
use crate::world::World;

/// Ticks per second. Fixed (`SPEC.md` section 6).
pub const TICK_HZ: u64 = 30;

/// Nanoseconds elapsed at the start of `tick`, exactly.
///
/// `1/30` s is not a whole number of nanoseconds, so multiplying a rounded step
/// would drift -- about a millisecond per 30 million ticks, which is eleven days
/// of simulation. Splitting the division keeps it exact and avoids overflowing
/// before year 580.
pub const fn tick_to_nanos(tick: u64) -> u64 {
    (tick / TICK_HZ) * 1_000_000_000 + (tick % TICK_HZ) * 1_000_000_000 / TICK_HZ
}

/// One system: a plain function pointer, so a schedule is data and cannot
/// capture state.
pub type System<C> = fn(&mut World<C>, &TickInput);

/// Systems in a declared static order.
///
/// A slice, run front to back. No dynamic scheduling and no dependency-graph
/// inference in M0 (`SPEC.md` section 6): the order is whatever the slice says,
/// which makes it reviewable in one place and identical on every machine.
#[derive(Debug)]
pub struct Schedule<C: 'static> {
    systems: &'static [System<C>],
}

// Written out rather than derived: a derived `Copy` would demand `C: Copy`, and a
// schedule is a slice of function pointers whose copyability has nothing to do
// with the component type.
impl<C: 'static> Clone for Schedule<C> {
    fn clone(&self) -> Schedule<C> {
        *self
    }
}

impl<C: 'static> Copy for Schedule<C> {}

impl<C: 'static> Schedule<C> {
    pub const fn new(systems: &'static [System<C>]) -> Schedule<C> {
        Schedule { systems }
    }

    pub fn systems(&self) -> &'static [System<C>] {
        self.systems
    }
}

/// One tick's input, opaque to this crate.
///
/// `polytope-sim-core` has no business knowing what an input means; it only has
/// to feed the same bytes in the same order on every replay.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TickInput {
    bytes: Vec<u8>,
}

impl TickInput {
    pub fn new(bytes: Vec<u8>) -> TickInput {
        TickInput { bytes }
    }

    /// An input that carries nothing. Still an entry: see the module docs.
    pub fn empty() -> TickInput {
        TickInput::default()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Everything needed to reproduce a run: the world seed and one input per tick.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recording {
    pub world_seed: u64,
    pub inputs: Vec<TickInput>,
}

impl Recording {
    pub fn new(world_seed: u64, inputs: Vec<TickInput>) -> Recording {
        Recording { world_seed, inputs }
    }

    pub fn input(&self, tick: u64) -> Option<&TickInput> {
        self.inputs.get(usize::try_from(tick).ok()?)
    }

    pub fn ticks(&self) -> u64 {
        self.inputs.len() as u64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// The log ran out. Reported rather than treated as an empty tick.
    MissingInput { tick: u64, entries: u64 },
    /// The world was built with a different seed than the recording. Every
    /// counter-derived roll would differ, so the streams could not match.
    SeedMismatch { world: u64, recording: u64 },
}

/// Runs one tick: every system in declared order, then the tick counter.
///
/// The state root is taken by the caller *before* advancing, so that the root for
/// tick `n` describes the state at the end of tick `n`.
pub fn step<C: CanonicalHash>(world: &mut World<C>, schedule: Schedule<C>, input: &TickInput) {
    world.clear_rejections();
    for system in schedule.systems() {
        system(world, input);
    }
}

/// Runs one whole tick: every system in declared order, then the state root,
/// then the tick counter.
///
/// The order is the contract. The root for tick `n` describes the state at the
/// *end* of tick `n`, so it is taken after the systems and before the counter
/// moves; a caller that hand-rolled this and advanced first would produce a
/// stream offset by one tick and matching nobody.
///
/// [`replay`] is this function in a loop. It is public because a caller that
/// wants to observe the world between ticks -- a test asserting an invariant, a
/// harness sampling state -- would otherwise have to reimplement the contract,
/// and `World::advance` is deliberately not public so that it cannot.
pub fn advance_tick<C: CanonicalHash>(
    world: &mut World<C>,
    schedule: Schedule<C>,
    input: &TickInput,
) -> Hash {
    step(world, schedule, input);
    let root = world.state_root();
    world.advance();
    root
}

/// Drives `world` through `ticks` ticks of `recording`, returning the per-tick
/// state root stream.
///
/// The stream is the replay gate's subject: two platforms agree if and only if
/// these byte sequences are identical.
pub fn replay<C: CanonicalHash>(
    world: &mut World<C>,
    schedule: Schedule<C>,
    recording: &Recording,
    ticks: u64,
) -> Result<Vec<Hash>, ReplayError> {
    if world.seed() != recording.world_seed {
        return Err(ReplayError::SeedMismatch {
            world: world.seed(),
            recording: recording.world_seed,
        });
    }

    let mut stream = Vec::with_capacity(usize::try_from(ticks).unwrap_or(0));
    for _ in 0..ticks {
        let tick = world.tick();
        let input = recording.input(tick).ok_or(ReplayError::MissingInput {
            tick,
            entries: recording.ticks(),
        })?;
        stream.push(advance_tick(world, schedule, input));
    }
    Ok(stream)
}
