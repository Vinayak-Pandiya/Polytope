//! Negative fixture, strict-`f64` policy: the permitted-operation list of
//! `polytope-f64` (M0 SPEC.md 4.5), and look-alikes that must stay legal.
#![allow(dead_code)]

/// The four operations, `sqrt`, comparison and negation.
pub fn arithmetic(x: f64, y: f64) -> f64 {
    let s = (x * x + y * y).sqrt();
    if x < y { -s / 2.0 } else { s - 1.0 }
}

/// Negation-based absolute value and comparison-based min.
pub fn abs_and_min(x: f64, y: f64) -> f64 {
    let a = if x < 0.0 { -x } else { x };
    if a < y { a } else { y }
}

/// Reinterpretation, classification and `as` casts.
pub fn bits_and_casts(x: f64) -> i64 {
    if x.is_finite() && !x.is_nan() && x.is_normal() {
        f64::from_bits(x.to_bits()) as i64
    } else {
        0
    }
}

/// `Iterator::max()` and `min()` take no argument, unlike `f64::max(other)`.
pub fn iterator_extremes(v: &[u64]) -> u64 {
    v.iter().copied().max().unwrap_or(0) - v.iter().copied().min().unwrap_or(0)
}

/// Integer Euclidean remainder (`polytope-f64`'s own quadrant reduction).
pub fn quadrant(n: i32) -> i32 {
    n.rem_euclid(4)
}

/// `f64::MAX` is a constant, not the `max` method.
pub fn largest() -> f64 {
    f64::MAX
}
