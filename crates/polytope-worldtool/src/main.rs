//! `gen` / `replay --verify` / `sections --dump` -- the world's command-line
//! tooling. No subcommands exist yet; they arrive with phases C and D.
//!
//! # Class: sim
//!
//! Treated like `polytope-testsim`: std is permitted, because this is where
//! file I/O lives, but every source rule of the determinism lint applies. Its
//! output -- chunk roots and per-tick world roots -- is the artifact the
//! worldgen and edit-replay gates compare across platforms.
//!
//! # Why it exits non-zero
//!
//! A placeholder gate tool must fail loudly. One that exits 0 can be wired into
//! CI and put a green check into history that covers nothing.

use std::process::ExitCode;

fn main() -> ExitCode {
    eprintln!("polytope-worldtool: no subcommands are implemented yet (PLAN.md phases C and D)");
    ExitCode::FAILURE
}
