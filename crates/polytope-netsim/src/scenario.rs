//! The two-node scenario driver -- PLAN.md G1 and G3.
//!
//! Two nodes each run their own simulation, and each tick they exchange the
//! per-tick state root that `polytope-sim-core` already produces. PLAN.md G3
//! calls that a "commitment"; `SPEC.md` does not define a commitment scheme for
//! M0, so this uses the root rather than inventing one.
//!
//! # Where the tick comes from
//!
//! Turmoil's virtual clock, and nothing else. Each node's loop body is one tick:
//! advance its world, send its root, drain whatever arrived, then sleep exactly
//! one tick. The driver steps turmoil once per tick between applying faults, so
//! a node's iteration and a network step are the same event.
//!
//! [`TICK`] is `tick_to_nanos(1)` -- the exact nanosecond count `SPEC.md`
//! section 6 defines, not a rounded 33 ms. Nothing here converts turmoil's
//! accumulated clock back into a tick number, so the drift that function exists
//! to avoid has no way in.
//!
//! No `Instant::now`, no `SystemTime`. The lint enforces that, and it is the one
//! rule in this crate whose violation would present as flakiness rather than as
//! a bug.
//!
//! # Why UDP
//!
//! Loss and reordering are not expressible over TCP: the stream would repair
//! them before the application saw anything, and a "packet loss" scenario would
//! test retransmission rather than the harness. Datagrams make a dropped message
//! a dropped message.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use polytope_sim_core::{
    CanonicalHash, Schedule, System, TickInput, World, advance_tick, tick_to_nanos,
};
use turmoil::net::UdpSocket;

use crate::faults::{FaultConfig, FaultSchedule, Faults};
use crate::transcript::{Event, FaultTally, Node, Record, Transcript};

/// One simulation tick, exactly (`SPEC.md` section 6).
pub const TICK: Duration = Duration::from_nanos(tick_to_nanos(1));

/// The port both nodes bind. Fixed, because a port chosen at run time would be
/// one more thing that could differ between runs.
const PORT: u16 = 9_000;

/// Extra latency, in ticks, applied to the messages of a reordered tick.
///
/// Reordering is implemented as a latency *spike*, not with turmoil's
/// `hold`/`release`. Hold is link-wide and releases FIFO, so everything it holds
/// is older than everything it does not: it delays, and it cannot invert. A
/// message given three extra ticks of latency, followed by one given none, is
/// genuinely overtaken -- turmoil fixes a message's delivery time when it is
/// sent, so the later message lands first.
///
/// Three rather than one so the spike outlives the following tick and the
/// inversion is unambiguous.
const REORDER_LATENCY_TICKS: u32 = 3;

/// What the link is doing on a tick.
///
/// Tracked explicitly because turmoil's controls do not compose -- `release`
/// sets both directions healthy and so silently heals a partition, and `repair`
/// undoes everything. Keeping the current state and moving to the wanted one
/// with an explicit transition is the only way to apply them without one
/// quietly undoing another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinkState {
    Healthy,
    Down,
}

/// The component the nodes hash into their commitments.
///
/// Deliberately trivial. This crate tests the *network* harness; the physics
/// fixture is `polytope-testsim`'s job, and netsim cannot depend on it
/// (`SPEC.md` section 2 gives netsim one edge, to `polytope-sim-core`). What
/// matters is that the root changes every tick, so a transcript of them is not a
/// constant.
#[derive(CanonicalHash, Clone, Copy, Debug)]
struct Counter {
    #[hash(0)]
    value: u64,
}

fn advance_counters(world: &mut World<Counter>, _input: &TickInput) {
    let tick = world.tick();
    for (id, counter) in world.iter_mut() {
        counter.value = counter
            .value
            .wrapping_add(tick)
            .wrapping_add(id.index() as u64);
    }
}

const SYSTEMS: &[System<Counter>] = &[advance_counters];

/// A node's own little world. Seeded per node, so the two exchange different
/// commitments and a received one can be told apart from a sent one.
fn build_world(seed: u64) -> World<Counter> {
    let mut world = World::new(seed);
    for i in 0..4u64 {
        world.spawn(Counter { value: seed ^ i });
    }
    world
}

/// The component values after `ticks` ticks, for the test that proves the
/// nodes' systems actually run.
///
/// A world root covers the tick number, so it moves every tick even with a
/// no-op schedule -- which means no assertion on the transcript can tell a
/// running system from a gutted one. This exposes what the systems control.
#[cfg(test)]
pub(crate) fn counter_values(seed: u64, ticks: u64) -> Vec<u64> {
    let mut world = build_world(seed);
    let schedule = Schedule::new(SYSTEMS);
    let input = TickInput::empty();
    for _ in 0..ticks {
        advance_tick(&mut world, schedule, &input);
    }
    world.iter().map(|(_, c)| c.value).collect()
}

/// A scenario: how long to run, what faults to inject, and under which seed.
#[derive(Clone, Copy, Debug)]
pub struct Scenario {
    pub seed: u64,
    pub ticks: u64,
    pub config: FaultConfig,
}

impl Scenario {
    pub const fn new(seed: u64, ticks: u64, config: FaultConfig) -> Scenario {
        Scenario {
            seed,
            ticks,
            config,
        }
    }

    /// Runs the scenario and returns what the nodes observed.
    ///
    /// Panics only if turmoil itself fails; a scenario that loses every message
    /// is a valid outcome and produces a transcript with no `Received` records.
    pub fn run(&self) -> Transcript {
        self.run_with_turmoil_seed(self.seed)
    }

    /// The same run, with turmoil's own RNG seeded independently.
    ///
    /// This exists so a test can prove the thing this crate's documentation
    /// claims: that turmoil's RNG has no influence on a transcript. Vary this
    /// seed and the output must not move. It is `pub(crate)` because it is a
    /// property to be tested, never a knob to be turned.
    pub(crate) fn run_with_turmoil_seed(&self, turmoil_seed: u64) -> Transcript {
        self.run_inner(turmoil_seed, true)
    }

    /// The same run with the link's latency left at turmoil's default, which is
    /// `Exp(5)` over 0-100ms drawn from turmoil's own RNG.
    ///
    /// This is a **positive control**, and it is the reason
    /// `turmoil_rng_does_not_reach_the_transcript` means anything. That test
    /// asserts a transcript does *not* move when `turmoil_seed` changes -- an
    /// assertion that passes just as happily if the seed never reaches turmoil
    /// at all. Independent QA demonstrated exactly that: replacing
    /// `.rng_seed(turmoil_seed)` with an expression that consumes the argument
    /// and discards it left all 22 tests green and `clippy -D warnings` clean.
    ///
    /// So the pair is: unpinned MUST move with the seed, pinned MUST NOT. The
    /// first proves the seed is plumbed through; only then does the second say
    /// what it claims.
    #[cfg(test)]
    pub(crate) fn run_unpinned(&self, turmoil_seed: u64) -> Transcript {
        self.run_inner(turmoil_seed, false)
    }

    fn run_inner(&self, turmoil_seed: u64, pin_latency: bool) -> Transcript {
        let schedule = FaultSchedule::new(self.seed, self.config);
        let records: Arc<Mutex<Vec<Record>>> = Arc::new(Mutex::new(Vec::new()));

        let mut sim = turmoil::Builder::new()
            .tick_duration(TICK)
            // Generous: the driver stops at `ticks`, and a simulation that ran
            // out of virtual time would look like a network fault.
            .simulation_duration(TICK * (self.ticks as u32 + 16))
            // Turmoil seeds its own RNG from this. Nothing in this harness may
            // draw from that RNG -- every fault comes from `FaultSchedule` --
            // and `turmoil_rng_does_not_reach_the_transcript` is what proves it
            // rather than assuming it.
            .rng_seed(turmoil_seed)
            .build();

        for node in [Node::A, Node::B] {
            let records = Arc::clone(&records);
            let ticks = self.ticks;
            let seed = self.seed;
            sim.host(node.name(), move || {
                let records = Arc::clone(&records);
                async move {
                    run_node(node, seed, ticks, records).await;
                    Ok(())
                }
            });
        }

        let tally = drive(&mut sim, &schedule, self.ticks, pin_latency);
        // Cloned out rather than unwrapped: turmoil keeps the host closures
        // alive after their software returns, so the `Arc` still has strong
        // references and `try_unwrap` would fail.
        let records = records.lock().expect("records mutex").clone();
        Transcript::finish(self.seed, self.ticks, records, tally)
    }
}

/// One node: advance, send, drain, sleep. Repeat.
async fn run_node(node: Node, seed: u64, ticks: u64, records: Arc<Mutex<Vec<Record>>>) {
    let socket = UdpSocket::bind((IpAddr::from(Ipv4Addr::UNSPECIFIED), PORT))
        .await
        .expect("bind the node's socket");
    let mut world = build_world(seed ^ u64::from(node.index()));
    let schedule = Schedule::new(SYSTEMS);
    let input = TickInput::empty();
    let mut buffer = [0u8; 32];
    // This node's own observation counter. Assigned at the moment of
    // observation, so it survives the transcript's canonical sort and keeps
    // arrival order recoverable.
    let mut seq = 0u32;

    for tick in 0..ticks {
        let commitment = advance_tick(&mut world, schedule, &input);

        // A send can fail while the link is partitioned. That is an observation,
        // not an error: the node learns its peer is unreachable, and the absence
        // of a `Sent` record is what the partition test looks for.
        if socket
            .send_to(&commitment, (node.peer().name(), PORT))
            .await
            .is_ok()
        {
            records.lock().expect("mutex").push(Record {
                tick,
                node,
                event: Event::Sent,
                seq,
                commitment,
            });
            seq += 1;
        }

        // Drain everything that arrived. More than one datagram can land on a
        // tick once held messages are released, which is the whole point of the
        // reordering scenario.
        loop {
            match socket.try_recv_from(&mut buffer) {
                Ok(_) => {
                    records.lock().expect("mutex").push(Record {
                        tick,
                        node,
                        event: Event::Received,
                        seq,
                        commitment: buffer,
                    });
                    seq += 1;
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        tokio::time::sleep(TICK).await;
    }
}

/// The driver: apply this tick's faults, then step the world forward one tick.
///
/// Every fault is applied through turmoil's *manual* controls. None of the
/// entry points that draw from turmoil's own RNG are used, and `xtask`'s
/// `FORBIDDEN_APIS` denylist is what keeps it that way.
fn drive(
    sim: &mut turmoil::Sim<'_>,
    schedule: &FaultSchedule,
    ticks: u64,
    pin_latency: bool,
) -> FaultTally {
    let a = Node::A.name();
    let b = Node::B.name();

    // PIN THE LINK BEFORE ANYTHING ELSE. This single line is load-bearing.
    //
    // A turmoil link that is never configured keeps its default latency:
    // `min 0ms, max 100ms, Exp(5)`. Every datagram then goes through
    // `Topology::delay` -> `Exp<f64>::sample`, a ziggurat rejection loop whose
    // iteration count depends on a platform `exp()` -- which is *verbatim* the
    // mechanism `VERIFICATION.md` deferral D1 says cannot be trusted across
    // platforms.
    //
    // The original version of this function only called `set_link_latency` when
    // the scheduled latency *changed* from its previous value, so a scenario
    // with no latency faults never called it at all and ran on turmoil's
    // sampler. Four of the five committed scenario digests moved when turmoil's
    // RNG seed changed, which is the defect exactly.
    //
    // The `FORBIDDEN_APIS` denylist cannot catch this: an omission is not a call
    // site. `turmoil_rng_does_not_reach_the_transcript` is what catches it.
    //
    // NOTE, because it is easy to get wrong when editing this: the call below is
    // *belt*, and `applied_latency`'s sentinel below is *braces*. The sentinel
    // is what actually holds the line -- `u32::MAX` forces the first loop
    // iteration to call `set_link_latency` before the first `sim.step()`, so
    // deleting this call alone changes nothing and every test still passes.
    // Independent QA confirmed that deletion is inert. Do not read a green
    // suite after removing one of them as evidence that the other is redundant.
    if pin_latency {
        sim.set_link_latency(a, b, Duration::ZERO);
    }

    let mut tally = FaultTally::default();
    let mut state = LinkState::Healthy;
    // `u32::MAX` forces the first loop iteration to assert the latency, which is
    // what actually keeps turmoil's sampler off the delivery path. `0` here is
    // the original Phase G defect: a scenario with no latency faults would never
    // call `set_link_latency` and would inherit turmoil's `Exp(5)` default.
    let mut applied_latency = if pin_latency { u32::MAX } else { 0 };

    for tick in 0..ticks {
        let Faults {
            lost,
            partitioned,
            held,
            latency_ticks,
        } = schedule.at(tick);

        // Loss and partition are the same mechanism -- an explicit partition
        // drops whatever is sent while it is up -- and differ only in how long
        // they last. They are counted separately so a scenario can prove which
        // one it exercised.
        let want = if lost || partitioned {
            LinkState::Down
        } else {
            LinkState::Healthy
        };
        if state != want {
            match want {
                LinkState::Down => sim.partition(a, b),
                LinkState::Healthy => sim.repair(a, b),
            }
            state = want;
        }
        if partitioned {
            tally.partitioned += 1;
        }
        if lost {
            tally.lost += 1;
        }

        // Reordering rides on the latency control: a spike this tick means this
        // tick's messages are overtaken by the next tick's.
        let want_latency = if held {
            latency_ticks + REORDER_LATENCY_TICKS
        } else {
            latency_ticks
        };
        if want_latency != applied_latency {
            sim.set_link_latency(a, b, TICK * want_latency);
            applied_latency = want_latency;
        }
        if held {
            tally.reordered += 1;
        }
        if latency_ticks > 0 {
            tally.delayed += 1;
        }

        sim.step().expect("turmoil step");
    }

    // No trailing repair: the hosts have already run their last tick, and a
    // repair with no `step` after it changes nothing. The partition scenario
    // proves the heal from a window inside the run instead, which is the
    // stronger evidence anyway -- it shows traffic stopping *and* resuming while
    // the harness is still watching.
    tally
}
