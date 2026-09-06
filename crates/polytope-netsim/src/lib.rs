//! Deterministic network harness.
//!
//! Turmoil's virtual clock drives the simulation tick. Wall time never does.
//! An `Instant::now()` on the test path makes every scenario in this crate
//! non-reproducible, and the failure looks like flakiness rather than like a
//! bug, which is the worst possible way for it to present.

// PLAN.md G1: virtual clock, seeded RNG, in-memory sockets.
// PLAN.md G2: seed-driven loss, latency, partition, reordering.
// PLAN.md G3: two-node commitment-exchange scenarios under each fault class.
