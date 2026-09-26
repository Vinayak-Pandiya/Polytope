//! Seed-driven fault injection -- PLAN.md G2.
//!
//! # Why the schedule is ours and not turmoil's
//!
//! Turmoil can inject faults itself: `set_fail_rate`, `set_message_latency_curve`
//! and friends. Every one of them is on `xtask`'s `FORBIDDEN_APIS` denylist, and
//! the reason is `VERIFICATION.md` deferral D1. Those entry points draw from
//! turmoil's own RNG, `Topology::delay` samples `Exp<f64>` through a ziggurat
//! rejection loop whose iteration count depends on a platform `exp()`, and rand
//! documents `SmallRng` as explicitly non-portable. The number of draws taken per
//! message -- and therefore the whole RNG stream position -- can differ between
//! platforms. A harness built on that could be deterministic on one machine and
//! silently not across three.
//!
//! So the fault pattern is derived here instead, from `SimRng`, and applied
//! through the manual controls turmoil leaves us: `hold`, `release`, `partition`,
//! `repair` and `set_link_latency`. Turmoil supplies a virtual clock and
//! in-memory sockets and nothing else. That is the containment D1 describes, and
//! PLAN.md G2 passing on three platforms is what closes it.
//!
//! # A pure function of `(seed, tick)`
//!
//! [`FaultSchedule::at`] reads no state and advances nothing. Ask it for tick
//! 900 without asking for tick 899 and you get the same answer, which is what
//! makes a scenario reproducible from its seed alone rather than from a
//! particular traversal. It is the same counter-based discipline `SPEC.md`
//! section 4.4 imposes on the simulation, for the same reason.
//!
//! # One purpose tag per fault class
//!
//! Four classes, four tags. `SPEC.md` section 4.4 guarantees that two rolls with
//! different tags on the same entity in the same tick never collide, so loss
//! cannot correlate with latency by construction. Sharing one tag and slicing
//! the bits would tie the classes together: change the loss threshold and the
//! latency pattern would move too, which is exactly the kind of coupling that
//! makes a fault-injection harness untrustworthy.
//!
//! All four are `Bulk`. A network fault is a property of the test harness, never
//! of simulation state an M8 circuit has to reproduce.

use polytope_sim_core::{EntityId, Purpose, SimRng};

/// Packet loss on the link.
const LOSS: Purpose = Purpose::bulk(0x4C4F_5353);
/// Added link latency, in whole ticks.
const LATENCY: Purpose = Purpose::bulk(0x4C41_5443);
/// Link partition.
const PARTITION: Purpose = Purpose::bulk(0x5041_5254);
/// Holding messages so they arrive out of order.
const REORDER: Purpose = Purpose::bulk(0x524F_5244);

/// The link a fault applies to.
///
/// One link at M0, but the derivation is keyed by it rather than by a constant,
/// so adding a third node later extends the schedule instead of redefining every
/// existing seed's fault pattern. Generation 1, because generation 0 is never a
/// live entity (`polytope-sim-core`'s allocator reserves it).
const LINK: EntityId = EntityId::from_bits(1);

/// How often each fault class fires, in percent, and how far latency can stretch.
///
/// Integer percentages rather than probabilities. netsim may use floats -- the
/// lint lifts the ban for this crate -- but a threshold comparison on a `u64`
/// roll needs no float at all, and not having one means the libm rule has
/// nothing to catch here even by accident.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultConfig {
    pub loss_percent: u32,
    pub partition_percent: u32,
    pub reorder_percent: u32,
    /// Added latency is uniform on `0..=max_latency_ticks` whole ticks.
    ///
    /// Whole ticks because that is the only resolution the simulation can
    /// observe: at 30 Hz lockstep a message either arrives before the next tick
    /// or it does not. Sub-tick latency would be a number the transcript could
    /// never show.
    pub max_latency_ticks: u32,
}

impl FaultConfig {
    /// No faults. The control against which every fault scenario is compared.
    pub const CLEAN: FaultConfig = FaultConfig {
        loss_percent: 0,
        partition_percent: 0,
        reorder_percent: 0,
        max_latency_ticks: 0,
    };

    pub const fn loss(percent: u32) -> FaultConfig {
        FaultConfig {
            loss_percent: percent,
            ..FaultConfig::CLEAN
        }
    }

    pub const fn partition(percent: u32) -> FaultConfig {
        FaultConfig {
            partition_percent: percent,
            ..FaultConfig::CLEAN
        }
    }

    pub const fn reorder(percent: u32) -> FaultConfig {
        FaultConfig {
            reorder_percent: percent,
            ..FaultConfig::CLEAN
        }
    }

    pub const fn latency(max_ticks: u32) -> FaultConfig {
        FaultConfig {
            max_latency_ticks: max_ticks,
            ..FaultConfig::CLEAN
        }
    }
}

/// What happens to the link on one tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    /// Messages sent this tick are dropped.
    pub lost: bool,
    /// The link is down this tick.
    pub partitioned: bool,
    /// Messages sent this tick are held, to be released later.
    pub held: bool,
    /// Additional link latency this tick, in whole ticks.
    pub latency_ticks: u32,
}

/// The fault pattern for a run, as a pure function of `(seed, tick)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultSchedule {
    seed: u64,
    config: FaultConfig,
}

impl FaultSchedule {
    pub const fn new(seed: u64, config: FaultConfig) -> FaultSchedule {
        FaultSchedule { seed, config }
    }

    pub const fn config(&self) -> FaultConfig {
        self.config
    }

    pub const fn seed(&self) -> u64 {
        self.seed
    }

    /// The faults for `tick`. Reads nothing, advances nothing.
    pub fn at(&self, tick: u64) -> Faults {
        Faults {
            lost: self.fires(tick, LOSS, self.config.loss_percent),
            partitioned: self.fires(tick, PARTITION, self.config.partition_percent),
            held: self.fires(tick, REORDER, self.config.reorder_percent),
            latency_ticks: if self.config.max_latency_ticks == 0 {
                0
            } else {
                // `+ 1` so the range is inclusive of the maximum; a config
                // asking for "up to 3 ticks" that could only ever produce 2
                // would be quietly wrong. Widened to `u64` *before* the add,
                // because `u32::MAX + 1` panics in debug and divides by zero in
                // release -- and this function is documented as total.
                (self.roll(tick, LATENCY) % (u64::from(self.config.max_latency_ticks) + 1)) as u32
            },
        }
    }

    fn roll(&self, tick: u64, purpose: Purpose) -> u64 {
        SimRng::roll(self.seed, tick, LINK.to_bits(), purpose)
    }

    /// `percent` of 100, from the roll's low decimal digits.
    ///
    /// `% 100` biases the outcome by about `2^-57`, which is not a number any
    /// test here can observe, and the alternative -- rejection sampling -- would
    /// make the number of draws depend on their values and hand back exactly the
    /// input-dependent iteration count this module exists to avoid.
    fn fires(&self, tick: u64, purpose: Purpose, percent: u32) -> bool {
        // Clamped rather than asserted: `at` is total, and a config asking for
        // 150% should mean "always" rather than panic inside a scenario.
        percent > 0 && self.roll(tick, purpose) % 100 < u64::from(percent.min(100))
    }
}
