//! The toy simulation -- PLAN.md E1 and E1b.
//!
//! A fixture, not a physics engine, and not a prototype of one (`SPEC.md`
//! section 3). Its whole job is to give the replay harness something to drive
//! that is complicated enough for a numeric divergence to show up in, and simple
//! enough that when one does, the cause is findable.
//!
//! 512 bodies in a square box. Constant gravity, elastic collisions against the
//! walls and against each other, a solver iteration count fixed at compile time,
//! and a pair ordering that is a pure function of the sorted entity set.
//!
//! # Two variants, one solver
//!
//! PLAN.md E1b asks for the `f64` variant to have "the same structure, the same
//! solver, the same ordering -- only the numeric type differs, so a divergence
//! isolates to numerics rather than logic". That is a claim about the code, so
//! the code is arranged to make it true rather than to assert it:
//!
//! | Module | Contents | Lint policy |
//! |---|---|---|
//! | [`scalar`] | `Scalar`, `Vec2` -- the numeric interface | sim (float ban) |
//! | [`body`] | `Body<S>` and its declared hash field order | sim (float ban) |
//! | [`input`] | The event wire format | sim (float ban) |
//! | [`sim`] | **The simulation.** Generic over `Scalar` | sim (float ban) |
//! | [`fixed`] | E1: `impl Scalar for Fx` | sim (float ban) |
//! | [`strict_f64`] | E1b: `impl Scalar for F64` | strict `f64` |
//!
//! `sim.rs` is compiled twice from one source. A divergence between the variants
//! therefore cannot come from the systems, their order, the pair ordering, the
//! constants or the input handling -- all of which are shared -- and can only
//! come from the arithmetic underneath. Two hand-written solvers would start
//! identical and drift, and the first red gate would cost a day establishing
//! which of the two possibilities it was.
//!
//! The float ban is what keeps the split honest. Every module above except
//! `strict_f64` is policed by `cargo xtask lint-determinism` under the ordinary
//! sim policy, so shared code physically cannot mention `f64`; the one subtree
//! that may is the one the lint was already configured to exempt, before this
//! code existed.
//!
//! # What the fixture exercises
//!
//! Deliberately more than "bodies bounce", because the point is to test the
//! foundation underneath:
//!
//! - **C1/C2** -- `Fx` arithmetic throughout E1, with saturation reported rather
//!   than tolerated.
//! - **C5** -- four `SimRng` call sites, each with its own purpose tag. Three
//!   `Bulk` (placement, launch, sizing) and one `Provable` (the radius of a body
//!   created by a `Spawn` event), so both derivation paths run inside a tick.
//! - **D1** -- spawn and despawn events reuse IDs and exercise generation
//!   counters; iteration is sorted-ID only, because that is the only API there
//!   is.
//! - **D2** -- a changing entity count changes the Merkle tree's shape, reaching
//!   the odd-node carry-up that a fixed population never does. Inclusion proofs
//!   are checked against live roots.
//! - **D3/D4** -- a real input log, so the hash stream depends on the recording
//!   and not only on the seed.
//! - **4.6** -- squared-magnitude comparison everywhere; the simulation contains
//!   no square root and calls no transcendental.
//!
//! # What it deliberately does not have
//!
//! No sleeping, no continuous collision detection, no positional correction, no
//! rotation, no mass variation, and no third axis. Each would add a way for the
//! two variants to differ for a reason that is not numeric, and none would make
//! the replay gate measure anything it does not already measure.
//!
//! The one exception is the uniform grid in [`sim::collide_pairs`], which is a
//! broadphase and is here only because `SPEC.md` section 9 budgets 512 bodies at
//! 1000 ticks per second and the naive all-pairs loop manages 411. It is the
//! cheapest structure that buys the budget: rebuilt from scratch every tick, no
//! persistence, no caching, and its cell is wide enough that the pair *set* it
//! yields is provably the naive one (`grid_finds_every_naive_pair`).

pub mod body;
pub mod fixed;
pub mod fuzz;
pub mod input;
pub mod logfile;
pub mod scalar;
pub mod scenario;
pub mod sim;
pub mod strict_f64;
pub mod trace;

pub use body::Body;
pub use input::Event;
pub use logfile::{LogFile, Variant};
pub use scalar::{Scalar, Vec2};
pub use sim::{BODY_COUNT, BOX_HALF, MAX_SPEED, SOLVER_ITERATIONS};
pub use trace::Trace;

#[cfg(test)]
mod tests;
