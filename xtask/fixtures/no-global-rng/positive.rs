//! Positive fixture. A global RNG has state, and state has an advancement order
//! that depends on how many times it happened to be called.
#![allow(dead_code)]

pub fn roll() -> u64 {
    rand::thread_rng().next_u64()
}

pub fn coin() -> bool {
    rand::random()
}
