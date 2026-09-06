//! Positive fixture: every construct here must be flagged.
//!
//! The attributes are deliberate. The lint never reads attributes, so an
//! `allow` cannot silence a finding -- this fixture is part of what proves it.
#![allow(clippy::all, dead_code)]

pub struct Body {
    pub x: f64,
    pub mass: f32,
}

#[allow(unused)]
pub fn step(dt: f32) -> f64 {
    let gravity: f64 = 9.81;
    (dt as f64) * gravity
}
