//! Deterministic fixed-point numerics for the Polytope simulation domain.
//!
//! # Why this crate is `no_std`
//!
//! `no_std` is not an embedded-target ambition; it is a compiler-enforced version
//! of three of this repository's invariants. Under `core` alone:
//!
//! - `f64::sin`, `f64::sqrt` and the rest of the libm-backed float methods do not
//!   exist, so [`CLAUDE.md`] invariant 3 cannot be violated by accident.
//! - `std::collections::HashMap`/`HashSet` do not exist, so invariant 4 has no
//!   way in.
//! - `std::time::Instant` does not exist, so wall-clock reads are impossible.
//!
//! The determinism lint (`cargo xtask lint-determinism`) still checks all of
//! these, because the lint also covers crates that do link `std`. Having the
//! compiler enforce them here as well is free.
//!
//! # Non-associativity
//!
//! Fixed-point multiplication is **not associative** under rounding:
//! `(a * b) * c` and `a * (b * c)` may differ by one unit in the last place.
//! This is correct behaviour, not a defect. Do not add an associativity property
//! test -- asserting it would be asserting something false. See
//! `VERIFICATION.md` section 1.1.
//!
//! [`CLAUDE.md`]: ../../../.claude/CLAUDE.md

#![no_std]

#[cfg(test)]
extern crate std;

// PLAN.md C1: Fx, FxSmall, FxAng.
// PLAN.md C2: saturating arithmetic, checked variants, FxAng::wrapping_add.
// PLAN.md C4: CORDIC/polynomial transcendentals.
// PLAN.md C5: counter-based PRNG.
