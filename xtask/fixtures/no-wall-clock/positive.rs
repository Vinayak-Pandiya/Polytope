//! Positive fixture. Wall time is an input that differs on every run, so a tick
//! that reads it is not replayable.
#![allow(dead_code)]

use std::time::Instant;

pub fn elapsed_nanos(start: Instant) -> u128 {
    start.elapsed().as_nanos()
}

pub fn since_epoch_nanos() -> u128 {
    std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap().as_nanos()
}
