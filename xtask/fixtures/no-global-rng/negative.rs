//! Negative fixture. Counter-derived: no state, no stream, no advancement order
//! to get wrong. The purpose tag is mandatory and carries the provability class
//! (SPEC.md 4.4).
#![allow(dead_code)]

use polytope_fixed::SimRng;

const PURPOSE_WANDER: u64 = 0x9E37_79B9;

pub fn wander(world_seed: u64, tick: u64, entity: u64) -> u64 {
    SimRng::bulk(world_seed, tick, entity, PURPOSE_WANDER)
}
