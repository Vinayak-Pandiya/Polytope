//! The sim thread, input and output channels, and section snapshots --
//! `SPEC.md` section 11.2.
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

mod save;
mod sim;
mod source;
mod view;
mod world;

pub use polytope_sim_core::{
    Control, EYE_HEIGHT, EntityId, InputCommand, MaterialId, POS_FRAC_BITS, REACH, RejectReason,
    Rejection, SOLID_DENSITY, TICK_HZ, VoxelCoord, Y_MIN, tick_to_nanos,
};
pub use polytope_voxel::SectionIndex;
// `--record`: the log is written by the crate that reads it (PLAN.md F6).
pub use polytope_worldtool::replay::{Header, Recorder};
pub use save::{DEFAULT_WORLD, SaveMode, SaveRequest, SaveStatus};
pub use source::SourceFactory;
pub use view::VoxelView;
pub use world::worldgen_source;

pub use sim::{
    Bridge, BridgeConfig, Clock, EntitySnapshot, MAX_CATCH_UP, MAX_REJECTIONS, OUTPUT_CAPACITY,
    TickOutput,
};

#[cfg(test)]
mod tests;
