//! Positive fixture, scanned under the strict-`f64` policy (PLAN.md E1b) where
//! floats are legal -- so what is being tested is the libm rule alone and not
//! the float rule standing in for it.
#![allow(dead_code)]

pub fn via_crate(x: f64) -> f64 {
    libm::sin(x)
}

pub fn via_path(x: f64) -> f64 {
    f64::cos(x)
}

pub fn via_method(x: f64) -> f64 {
    x.atan2(1.0)
}
