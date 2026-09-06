//! Negative fixture: nothing here may be flagged.
#![allow(dead_code)]

use polytope_fixed::Fx;

pub struct Body {
    pub x: Fx,
    pub mass: Fx,
}

pub fn step(dt: Fx) -> Fx {
    // 9.81 in Q32.32, written as the integer it is. A decimal literal here
    // would be an f64 the moment it had a point in it.
    let gravity = Fx::from_bits(42_133_688_811);
    dt.saturating_mul(gravity)
}
