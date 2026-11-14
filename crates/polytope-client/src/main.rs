//! The single-player client -- `SPEC.md` section 11. Empty until phase F.
//!
//! # Class: presentation
//!
//! Floats, SIMD, parallelism and Bevy are all permitted, and the determinism
//! lint does not scan this crate. It is never authoritative. It talks to the
//! world only through `polytope-bridge`: it submits input commands and renders
//! the snapshots it is handed.
//!
//! Targeting raycasts are `f32` and live here. The resolved target becomes an
//! integer voxel coordinate before it becomes an input command.

fn main() {}
