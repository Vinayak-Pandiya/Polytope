//! Negative fixture, determinism-relevant policy.
//!
//! Turmoil supplies the virtual clock and the in-memory sockets, and nothing
//! else. The fault schedule is generated from polytope-rng's counter-based
//! randomness and applied as scripted events at declared ticks, so the pattern is a
//! function of the seed alone and never of turmoil's float sampling.
//!
//! `set_link_latency` is the permitted latency call because it pins min equal to
//! max, which makes the sampled multiplier irrelevant to the result.
#![allow(dead_code)]

use core::time::Duration;

use polytope_rng::{Purpose, SimRng};

const PARTITION: Purpose = Purpose::bulk(0x5150_1E9D);

pub struct ScriptedFault {
    pub tick: u64,
    pub hold: bool,
}

/// Deterministic by construction: the schedule is a pure function of the seed.
pub fn schedule(world_seed: u64, ticks: u64) -> Vec<ScriptedFault> {
    (0..ticks)
        .filter_map(|tick| {
            let roll = SimRng::roll(world_seed, tick, 0, PARTITION);
            (roll % 100 < 5).then_some(ScriptedFault {
                tick,
                hold: roll % 2 == 0,
            })
        })
        .collect()
}

pub fn apply(sim: &turmoil::Sim<'_>, fault: &ScriptedFault) {
    sim.set_link_latency("a", "b", Duration::from_millis(20));
    if fault.hold {
        sim.hold("a", "b");
    } else {
        sim.release("a", "b");
    }
}
