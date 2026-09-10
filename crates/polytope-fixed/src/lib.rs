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
//! # Saturating by default
//!
//! Every operator impl saturates. `a + b` on [`Fx`] is [`Fx::saturating_add`],
//! not a wrapping or panicking add. That is unusual for a Rust numeric type and
//! it is deliberate: saturation is deterministic, wrapping silently produces
//! wrong physics, and a panic inside a sim tick is a worse failure than a
//! clamped value (`SPEC.md` section 4.2). Call sites that need to *detect* the
//! clamp use the `checked_*` methods.
//!
//! [`FxAng`] is the single exception. Angles wrap because one turn is the whole
//! `i32` range, so wrapping is not overflow -- it is the correct answer.
//!
//! # Rounding
//!
//! Multiplication rounds toward **negative infinity** and division truncates
//! toward **zero**. That asymmetry is inherited from the formulas in `SPEC.md`
//! section 4.2 -- an arithmetic right shift floors, an integer division
//! truncates -- and it is kept rather than smoothed over, because both are exact
//! and identical on every platform, which is the only property that matters
//! here.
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

mod ang;
mod fx;
#[cfg(test)]
mod reference;
mod small;

pub use ang::FxAng;
pub use fx::Fx;
pub use small::FxSmall;

// PLAN.md C4: CORDIC/polynomial transcendentals -- golden-tested against
// crates/polytope-fixed/reference/, see the `reference` module.
// PLAN.md C5: counter-based PRNG.

use core::fmt::{self, Write as _};

/// Writes a fixed-point magnitude as a decimal string, using only integer
/// arithmetic.
///
/// Shared by all three `Display` impls. `mag` is the *magnitude* (the value with
/// its sign already stripped) widened to `u128`, which is what makes
/// `i64::MIN` representable -- its absolute value does not fit back into `i64`.
///
/// Digits are produced by repeatedly multiplying the fractional part by ten and
/// taking the bits that carry above the binary point. That is exact: a
/// `frac_bits`-bit binary fraction has a terminating decimal expansion. The
/// output is truncated at `digits` places, which is a debugging convenience, not
/// a rounding rule -- nothing in the sim reads it back.
fn write_fixed(
    f: &mut fmt::Formatter<'_>,
    negative: bool,
    mag: u128,
    frac_bits: u32,
    digits: u32,
) -> fmt::Result {
    if negative {
        f.write_char('-')?;
    }
    write!(f, "{}", mag >> frac_bits)?;
    f.write_char('.')?;

    let mask = (1u128 << frac_bits) - 1;
    let mut frac = mag & mask;
    if frac == 0 {
        return f.write_char('0');
    }
    let mut emitted = 0;
    while emitted < digits && frac != 0 {
        frac *= 10;
        f.write_char((b'0' + (frac >> frac_bits) as u8) as char)?;
        frac &= mask;
        emitted += 1;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod testutil {
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    /// Committed proptest seed.
    ///
    /// `VERIFICATION.md` section 1.1 requires a fixed seed so that a property
    /// failure is reproducible from the repository alone. A random seed makes a
    /// numeric failure a story about luck.
    const SEED: [u8; 32] = *b"polytope-m0-fixed-point-seed-001";

    pub fn runner() -> TestRunner {
        TestRunner::new_with_rng(
            Config {
                cases: 4096,
                // The seed above is the reproduction mechanism; a persistence
                // file would be a second, uncommitted one.
                failure_persistence: None,
                ..Config::default()
            },
            TestRng::from_seed(RngAlgorithm::ChaCha, &SEED),
        )
    }
}
