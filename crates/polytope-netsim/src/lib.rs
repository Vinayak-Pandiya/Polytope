//! Deterministic network harness -- PLAN.md phase G.
//!
//! Turmoil's virtual clock drives the simulation tick. Wall time never does.
//! An `Instant::now()` on the test path makes every scenario in this crate
//! non-reproducible, and the failure looks like flakiness rather than like a
//! bug, which is the worst possible way for it to present.
//!
//! # What turmoil is used for, and what it is not
//!
//! Used for: a virtual clock and in-memory sockets. That is the part worth
//! having, and there is no reasonable way to write it ourselves.
//!
//! Not used for: randomness of any kind. Turmoil can inject faults itself, and
//! every one of those entry points is on `xtask`'s `FORBIDDEN_APIS` denylist.
//! `VERIFICATION.md` deferral D1 sets out why: `Topology::delay` samples
//! `Exp<f64>` through a rejection loop whose iteration count depends on a
//! platform `exp()`, and rand documents `SmallRng` as non-portable, so the
//! number of draws per message -- and the RNG stream position after it -- can
//! differ between platforms. A harness built on that could be perfectly
//! deterministic on one machine and silently not across three, which is the
//! exact failure M0 exists to make impossible.
//!
//! So [`faults`] derives the whole fault pattern from `SimRng`, the same
//! counter-based generator the simulation uses, and applies it through turmoil's
//! manual controls at declared ticks. Containment by construction rather than by
//! suppression.
//!
//! **That containment has a load-bearing precondition: the link's latency must
//! be pinned.** An unconfigured turmoil link keeps its default `Exp(5)`
//! distribution over 0-100 ms, so leaving it alone is the same as opting into
//! the sampler. `scenario::drive` pins it to zero before the first tick and
//! reasserts it whenever the schedule changes it. The `FORBIDDEN_APIS` denylist
//! cannot enforce this -- an omission is not a call site -- so
//! `turmoil_rng_does_not_reach_the_transcript` is what holds the line: it runs
//! every scenario under several turmoil RNG seeds and requires the transcripts
//! to be identical. An earlier version of this crate failed that test.
//!
//! # Layout
//!
//! | Module | Contents |
//! |---|---|
//! | [`faults`] | `FaultSchedule` -- a pure function of `(seed, tick)` (G2) |
//! | [`transcript`] | The canonically encoded record of a run (G1) |
//! | [`scenario`] | The two-node driver and its fault application (G1, G3) |
//!
//! # Lint class
//!
//! `DeterminismRelevant` (`SPEC.md` section 8.1): every source rule except the
//! float ban, because turmoil and tokio require `std` and floats. The rules that
//! do apply are the ones that matter here -- no wall clock, no hash-container
//! iteration, no global RNG, and the turmoil denylist.

pub mod faults;
pub mod scenario;
pub mod transcript;

pub use faults::{FaultConfig, FaultSchedule, Faults};
pub use scenario::{Scenario, TICK};
pub use transcript::{Event, FaultTally, Node, Record, Transcript};

#[cfg(test)]
mod tests;
