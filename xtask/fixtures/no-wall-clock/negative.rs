//! Negative fixture. A Duration is a value, not a reading. The tick length is a
//! constant, and 30 Hz is protocol rather than configuration (PROJECT.md 2.6).
#![allow(dead_code)]

use core::time::Duration;

pub const TICK: Duration = Duration::from_nanos(33_333_333);
