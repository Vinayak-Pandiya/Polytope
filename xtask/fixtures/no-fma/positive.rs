//! Positive fixture. Both spellings of a fused multiply-add must be caught:
//! Rust never contracts FMA on its own, so an explicit call is the only way it
//! enters, and it changes the result.
#![allow(dead_code)]

use polytope_fixed::Fx;

pub fn method_form(a: Fx, b: Fx, c: Fx) -> Fx {
    a.mul_add(b, c)
}

pub fn path_form(a: Fx, b: Fx, c: Fx) -> Fx {
    Fx::mul_add(a, b, c)
}
