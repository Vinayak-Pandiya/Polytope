//! The sim thread, input and output channels, and section snapshots --
//! `SPEC.md` section 11.2. Empty until phase F.
//!
//! # Class: boundary
//!
//! The single permitted crossing between the sim and presentation domains.
//! `cargo xtask lint-determinism` rejects any other crate that reaches both.
//!
//! Sim to presentation is one-way. Presentation writes sim state only by
//! submitting input commands, and those carry integer voxel coordinates, never
//! rays and never `f32` (`SPEC.md` section 8.2). Sim state never lives in
//! Bevy's ECS; Bevy components may hold copies received from here.
//!
//! The sim runs on its own fixed 30 Hz clock on its own thread. Bevy's `Time`
//! never drives it.

pub mod present;
