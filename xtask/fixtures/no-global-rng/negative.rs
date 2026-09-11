//! Negative fixture. Counter-derived: no state, no stream, no advancement order
//! to get wrong. The purpose tag is mandatory and carries the provability class
//! (SPEC.md 4.4).
#![allow(dead_code)]

use polytope_rng::{Purpose, SimRng};

const WANDER: Purpose = Purpose::bulk(0x9E37_79B9);

pub fn wander(world_seed: u64, tick: u64, entity: u64) -> u64 {
    SimRng::roll(world_seed, tick, entity, WANDER)
}
