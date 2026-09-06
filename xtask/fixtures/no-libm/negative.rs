//! Negative fixture, strict-`f64` policy.
#![allow(dead_code)]

use polytope_fixed::tables;

/// `sqrt` is the one permitted intrinsic: IEEE-754 specifies it exactly, so it
/// is bit-identical on every conforming platform (SPEC.md 4.5).
pub fn magnitude(x: f64, y: f64) -> f64 {
    (x * x + y * y).sqrt()
}

/// Everything else comes from polytope-fixed's tables, never from the platform.
pub fn sine(x: f64) -> f64 {
    tables::sin_f64(x)
}
