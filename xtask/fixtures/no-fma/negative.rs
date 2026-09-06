//! Negative fixture. Two separate saturating operations, each individually
//! specified, with no hidden extra precision in between.
#![allow(dead_code)]

use polytope_fixed::Fx;

pub fn step(a: Fx, b: Fx, c: Fx) -> Fx {
    a.saturating_mul(b).saturating_add(c)
}
