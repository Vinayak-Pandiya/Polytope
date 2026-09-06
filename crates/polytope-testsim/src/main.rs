//! Toy simulation and the record/replay CLI.
//!
//! This is a test fixture. It exists so the harness has something to drive, and
//! it should stay under ~500 lines and stay boring. If it starts to look like a
//! physics engine, that is scope creep (SPEC.md section 3).
//!
//! Unlike the crates below it, this one links std -- the record/replay log file
//! I/O lives here so that `polytope-sim-core` can stay `no_std`.

// PLAN.md E1: 512 bodies, Fx state, fixed solver iterations, deterministic pair order.
// PLAN.md E2: `record`, `replay --verify`, `hashes` subcommands.

fn main() {}
